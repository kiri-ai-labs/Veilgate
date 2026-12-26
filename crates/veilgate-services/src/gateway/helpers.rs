use serde_json::{Map, Value, json};
use veilgate_core::message::ChatMessage;
use veilgate_privacy::rules::rule_analysis;
use veilgate_privacy::schemas::RequestAnalysis;
use veilgate_store::repo::usage::UsageRecord;

pub const ANALYSIS_BATCH_SEPARATOR: &str = "\n\n-----\n\n";

pub fn dedup<T: PartialEq>(items: impl IntoIterator<Item = T>) -> Vec<T> {
    let mut out: Vec<T> = Vec::new();
    for item in items {
        if !out.contains(&item) {
            out.push(item);
        }
    }
    out
}

pub fn message_texts(messages: &[ChatMessage]) -> Vec<String> {
    let mut texts = Vec::new();
    for message in messages {
        match &message.content {
            Value::String(text) => texts.push(text.clone()),
            Value::Array(parts) => texts.extend(parts.iter().filter_map(|part| {
                part.as_object()
                    .and_then(|p| p.get("text"))
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })),
            _ => {}
        }
    }
    texts
}

pub fn user_texts(messages: &[ChatMessage]) -> Vec<String> {
    texts_of_roles(messages, &["user"])
}

/// Only plain text is covered by message analysis and redaction.
pub fn has_unscanned_payload(messages: &[ChatMessage]) -> bool {
    messages.iter().any(|message| {
        !message.extra.is_empty()
            || !matches!(
                message.role.as_str(),
                "user" | "assistant" | "system" | "developer" | "tool"
            )
            || match &message.content {
                Value::String(_) | Value::Null => false,
                Value::Array(parts) => parts.iter().any(|part| {
                    !part.as_object().is_some_and(|part| {
                        part.len() == 2
                            && part.get("type").and_then(Value::as_str) == Some("text")
                            && part.get("text").is_some_and(Value::is_string)
                    })
                }),
                _ => true,
            }
    })
}

fn texts_of_roles(messages: &[ChatMessage], roles: &[&str]) -> Vec<String> {
    let chosen: Vec<ChatMessage> = messages
        .iter()
        .filter(|m| roles.contains(&m.role.as_str()))
        .cloned()
        .collect();
    message_texts(&chosen)
}

pub fn merge(latest: &RequestAnalysis, analyses: &[RequestAnalysis]) -> RequestAnalysis {
    let mut merged = latest.clone();
    merged.contains_personal_data = analyses.iter().any(|a| a.contains_personal_data);
    merged.personal_data_types = dedup(analyses.iter().flat_map(|a| a.personal_data_types.clone()));
    merged.personal_data_values =
        dedup(analyses.iter().flat_map(|a| a.personal_data_values.clone()));
    merged
}

pub fn share_of_batch(text: &str, batch: &RequestAnalysis) -> RequestAnalysis {
    let rules = rule_analysis(text);
    let values: Vec<String> = batch
        .personal_data_values
        .iter()
        .filter(|v| text.contains(v.as_str()))
        .cloned()
        .collect();
    let unplaced = batch.contains_personal_data && batch.personal_data_values.is_empty();
    let from_batch: Vec<String> = if !values.is_empty() || unplaced {
        batch.personal_data_types.clone()
    } else {
        Vec::new()
    };
    let types = dedup(
        from_batch
            .into_iter()
            .chain(rules.personal_data_types.clone()),
    );
    let mut share = rules.clone();
    share.contains_personal_data = !values.is_empty() || !types.is_empty() || unplaced;
    share.personal_data_values = dedup(values.into_iter().chain(rules.personal_data_values));
    share.personal_data_types = types;
    share.usage = None;
    share
}

fn system_text(message: &ChatMessage) -> Option<String> {
    if message.role != "system" && message.role != "developer" {
        return None;
    }
    match &message.content {
        Value::String(text) => Some(text.clone()),
        Value::Array(parts)
            if parts
                .iter()
                .all(|p| p.get("type").and_then(Value::as_str) == Some("text")) =>
        {
            Some(
                parts
                    .iter()
                    .map(|p| match p.get("text") {
                        None => String::new(),
                        Some(Value::String(s)) => s.clone(),
                        Some(other) => other.to_string(),
                    })
                    .collect::<Vec<_>>()
                    .join("\n"),
            )
        }
        _ => None,
    }
}

pub fn merged_system_messages(messages: Vec<ChatMessage>) -> Vec<ChatMessage> {
    let mut texts = Vec::new();
    for message in &messages {
        match system_text(message) {
            Some(text) => texts.push(text),
            None => break,
        }
    }
    if texts.len() < 2 {
        return messages;
    }
    let mut out = vec![ChatMessage::text("system", &texts.join("\n\n"))];
    out.extend(messages.into_iter().skip(texts.len()));
    out
}

pub fn with_system_instruction(
    mut messages: Vec<ChatMessage>,
    instruction: &str,
) -> Vec<ChatMessage> {
    for message in &mut messages {
        if message.role == "system"
            && let Value::String(text) = &message.content
        {
            message.content = Value::String(format!("{text}\n\n{instruction}"));
            return messages;
        }
    }
    messages.insert(0, ChatMessage::text("system", instruction));
    messages
}

pub fn audit_detail(record: &UsageRecord) -> Map<String, Value> {
    let mut detail = Map::new();
    let mut put = |name: &str, value: Value| {
        detail.insert(name.into(), value);
    };
    put("api_key_id", json!(record.api_key_id));
    put("status", json!(record.status));
    put("error", json!(record.error));
    put("provider", json!(record.provider));
    put("provider_name", json!(record.provider_name));
    put("model", json!(record.model));
    put("rule", json!(record.rule));
    put("analysis_source", json!(record.analysis_source));
    put("personal_data_types", json!(record.personal_data_types));
    put("redacted_values", json!(record.redacted_values));
    put("fallback_from", json!(record.fallback_from));
    put("injection_signals", json!(record.injection_signals));
    put("output_redactions", json!(record.output_redactions));
    put("prompt_tokens", json!(record.prompt_tokens));
    put("completion_tokens", json!(record.completion_tokens));
    put("cost_usd", json!(record.cost_usd));
    detail
}
