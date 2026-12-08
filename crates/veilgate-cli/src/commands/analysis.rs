use anyhow::{Result, bail};
use futures_util::{StreamExt, stream};
use serde_json::{Value, json};
use veilgate_api::AppState;
use veilgate_config::settings::AnalysisMode;
use veilgate_core::model::Complexity;
use veilgate_services::gateway::ChatRequest;

use super::serve::{init_tracing, load_settings};

async fn state(always_ask: bool) -> Result<AppState> {
    init_tracing();
    let mut settings = load_settings()?;
    if always_ask {
        settings.analysis_mode = AnalysisMode::Llm;
    }
    AppState::new(settings)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))
}

fn name<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|v| v.as_str().map(String::from))
        .unwrap_or_default()
}

fn request(messages: Vec<Value>, trusted: usize) -> Result<ChatRequest> {
    Ok(serde_json::from_value(
        json!({"messages": messages, "trusted_messages": trusted}),
    )?)
}

pub async fn check_routing(limit: Option<usize>) -> Result<()> {
    let state = state(false).await?;
    let gateway = state.gateway().await.map_err(|e| anyhow::anyhow!(e))?;
    let mut cases: Vec<Value> = serde_json::from_str(veilgate_privacy::complexity::CASES_JSON)?;
    if let Some(limit) = limit {
        cases.truncate(limit);
    }
    let total = cases.len();
    if total == 0 {
        bail!("There are no requests to check.");
    }
    let results: Vec<_> = stream::iter(cases.into_iter().enumerate())
        .map(|(number, case)| {
            let gateway = gateway.clone();
            async move {
                let text = case["text"].as_str().unwrap_or_default().to_string();
                let mut messages = Vec::new();
                if let Some(previous) = case["previous"].as_str().filter(|p| !p.is_empty()) {
                    messages.push(json!({"role": "user", "content": previous}));
                    messages.push(json!({"role": "assistant", "content": "…"}));
                }
                messages.push(json!({"role": "user", "content": text}));
                let joined = messages
                    .iter()
                    .filter(|m| m["role"] == "user")
                    .filter_map(|m| m["content"].as_str())
                    .collect::<Vec<_>>()
                    .join("\n");
                let outcome = match request(messages, 0) {
                    Ok(request) => gateway
                        .analyze(&request, &joined)
                        .await
                        .map(|(analysis, _, source)| (analysis.complexity, source))
                        .map_err(|e| e.to_string()),
                    Err(e) => Err(e.to_string()),
                };
                if (number + 1) % 25 == 0 {
                    eprintln!("  {}/{total}", number + 1);
                }
                (case, outcome)
            }
        })
        .buffer_unordered(4)
        .collect()
        .await;

    let mut sources: std::collections::BTreeMap<&str, usize> = Default::default();
    let mut wrong = Vec::new();
    for (case, outcome) in &results {
        let label = case["label"].as_str().unwrap_or_default();
        match outcome {
            Ok((complexity, source)) => {
                *sources.entry(source).or_default() += 1;
                if (*complexity == Complexity::Simple) != (label == "simple") {
                    wrong.push((*source, name(complexity), label, case));
                }
            }
            Err(message) => bail!("The analysis failed: {message}"),
        }
    }
    let right = total - wrong.len();
    println!(
        "{right}/{total} right ({:.1}%)",
        right as f64 * 100.0 / total as f64
    );
    let decided: Vec<String> = sources.iter().map(|(k, v)| format!("{k} {v}")).collect();
    println!("decided by: {}", decided.join(", "));
    for (source, got, label, case) in wrong {
        let text: String = case["text"]
            .as_str()
            .unwrap_or_default()
            .chars()
            .take(100)
            .collect();
        println!("  [{source}] got {got}, expected {label}: {text:?}");
    }
    Ok(())
}

pub async fn diagnose_analysis(
    turns: Vec<String>,
    with_system_prompt: bool,
    always_ask: bool,
) -> Result<()> {
    let state = state(always_ask).await?;
    let gateway = state.gateway().await.map_err(|e| anyhow::anyhow!(e))?;
    println!("== Analysis setup");
    println!("   mode                 {:?}", state.settings.analysis_mode);
    println!(
        "   analysis model       {} (ANALYSIS_MAX_TOKENS={})",
        state.settings.local_model, state.settings.analysis_max_tokens
    );

    let system = if with_system_prompt {
        veilgate_api::routes::prompts::system_prompt(&state).await
    } else {
        String::new()
    };
    let mut messages: Vec<Value> = Vec::new();
    if !system.is_empty() {
        messages.push(json!({"role": "system", "content": system}));
    }
    let trusted = messages.len();
    let mut failures = 0;
    for (number, turn) in turns.iter().enumerate() {
        messages.push(json!({"role": "user", "content": turn}));
        println!("\n== Message {}: {turn:?}", number + 1);
        match gateway
            .analyze(&request(messages.clone(), trusted)?, turn)
            .await
        {
            Ok((analysis, millis, source)) => {
                let types = if analysis.personal_data_types.is_empty() {
                    "none".to_string()
                } else {
                    format!("{:?}", analysis.personal_data_types)
                };
                println!(
                    "\n   RESULT ({millis:.0} ms, by {source}): difficulty={} task={} personal_data={types}",
                    name(&analysis.complexity),
                    name(&analysis.task_type),
                );
            }
            Err(error) => {
                failures += 1;
                println!("\n   FAILED: {error}");
            }
        }
        messages.push(json!({"role": "assistant", "content": "(an earlier answer)"}));
    }
    println!("\n== Summary");
    if failures == 0 {
        println!("   Every message was analyzed.");
    } else {
        println!("   {failures} of {} message(s) failed.", turns.len());
        println!("   - If the analysis model's reply starts with thinking text or is cut off,");
        println!(
            "     turn thinking off for this model (Models page -> Thinking) or raise ANALYSIS_MAX_TOKENS."
        );
        println!(
            "   - If the request itself failed, check the server logs for the rejected parameter."
        );
    }
    Ok(())
}
