mod common;

use std::collections::HashMap;
use std::sync::Arc;

use common::{FakeAnalyzer, FakeProvider, reply, run, text_chunk};
use futures_util::StreamExt;
use serde_json::{Value, json};
use veilgate_config::routing::RoutingConfig;
use veilgate_config::settings::{AnalysisMode, OutputPiiAction, Settings};
use veilgate_core::message::ChatMessage;
use veilgate_core::model::{Level, Reasoning, Style, Thinking};
use veilgate_privacy::policy::RoutingPolicy;
use veilgate_providers::Provider;
use veilgate_services::analyzer::{Analyzer, RequestAnalyzer};
use veilgate_services::gateway::{ChatRequest, GatewayEvent, GatewayParts, GatewayService};

const ANALYSIS: &str = r#"{"complexity": "simple", "task_type": "general", "contains_personal_data": false, "personal_data_types": [], "personal_data_values": [], "reason": "ok"}"#;

async fn service_with(
    local: Arc<FakeProvider>,
    model: Value,
    show_thinking: bool,
    analyzer: Arc<FakeAnalyzer>,
) -> Arc<GatewayService> {
    let mut entry = json!({"id": "local-default"});
    for (k, v) in model.as_object().cloned().unwrap_or_default() {
        entry[k] = v;
    }
    let routing = RoutingConfig::from_value(json!({
        "providers": [{"name": "local", "locality": "local", "models": [entry]}],
        "defaults": {"local": {"provider": "local"}},
        "analysis": {"provider": "local"},
        "rules": [],
        "show_thinking": show_thinking,
    }))
    .unwrap();
    let mut providers: HashMap<String, Arc<dyn Provider>> = HashMap::new();
    providers.insert("local".into(), local.clone());
    GatewayService::new(GatewayParts {
        settings: Settings {
            analysis_mode: AnalysisMode::Llm,
            analysis_cache_size: 0,
            output_pii_action: OutputPiiAction::Off,
            ..Settings::default()
        },
        local_provider: local,
        cloud_provider: None,
        analyzer,
        policy: RoutingPolicy::new(true),
        routing: Some(routing),
        providers: Some(providers),
        usage_store: None,
    })
    .await
}

async fn service(
    chunks: Option<Vec<&str>>,
    completion: &str,
    model: Value,
    show: bool,
) -> (Arc<GatewayService>, Arc<FakeProvider>) {
    let local = FakeProvider::with(reply(completion));
    if let Some(chunks) = chunks {
        local.set_chunks(chunks.into_iter().map(text_chunk).collect());
    }
    let service = service_with(local.clone(), model, show, FakeAnalyzer::simple()).await;
    (service, local)
}

async fn chat(
    service: &Arc<GatewayService>,
    stream: bool,
    tweak: impl FnOnce(&mut ChatRequest),
) -> Vec<GatewayEvent> {
    let mut request = ChatRequest::new(vec![ChatMessage::text("user", "hi")]);
    tweak(&mut request);
    let mut events = service.events(request, stream, None, None);
    let mut out = Vec::new();
    while let Some(event) = events.next().await {
        out.push(event.unwrap());
    }
    out
}

fn deltas(events: &[GatewayEvent], kind: &str) -> String {
    events
        .iter()
        .filter(|e| e.kind == kind)
        .map(|e| e.data["content"].as_str().unwrap())
        .collect()
}

fn none() -> Value {
    json!({})
}

#[test]
fn the_answer_and_its_thinking_are_sent_apart() {
    run(async {
        let (service, _) = service(
            Some(vec!["<think>pla", "n it</th", "ink>\n\nHel", "lo"]),
            "hello",
            none(),
            true,
        )
        .await;

        let events = chat(&service, true, |_| {}).await;

        assert_eq!(deltas(&events, "delta"), "Hello");
        assert_eq!(deltas(&events, "thinking_delta"), "plan it");
        let response = events.last().unwrap().response.as_ref().unwrap();
        assert_eq!(response.content, "Hello");
        assert_eq!(response.reasoning.as_deref(), Some("plan it"));
    });
}

#[test]
fn thinking_a_server_sends_in_its_own_field_is_kept_apart_too() {
    run(async {
        let (service, local) = service(None, "hello", none(), true).await;
        local.set_chunks(vec![
            json!({"model": "m", "usage": null, "choices": [{"delta": {"reasoning_content": "weighing options"}}]}),
            text_chunk("Hello"),
        ]);

        let events = chat(&service, true, |_| {}).await;

        assert_eq!(deltas(&events, "thinking_delta"), "weighing options");
        let response = events.last().unwrap().response.as_ref().unwrap();
        assert_eq!(response.content, "Hello");
        assert_eq!(response.reasoning.as_deref(), Some("weighing options"));
    });
}

#[test]
fn a_model_that_opens_its_thinking_in_the_prompt_needs_no_taking_back() {
    run(async {
        let (service, _) = service(
            Some(vec!["Okay, the user says hi", ".</think>\n\nHel", "lo"]),
            "hello",
            json!({"reasoning": {"level": "high", "prefilled": true}}),
            true,
        )
        .await;

        let events = chat(&service, true, |_| {}).await;

        assert!(!events.iter().any(|e| e.kind == "reset"));
        assert_eq!(deltas(&events, "delta"), "Hello");
        let response = events.last().unwrap().response.as_ref().unwrap();
        assert_eq!(
            response.reasoning.as_deref(),
            Some("Okay, the user says hi.")
        );
    });
}

#[test]
fn the_thinking_shown_as_the_answer_is_taken_back_and_shown_as_thinking() {
    run(async {
        let (service, _) = service(
            Some(vec!["Okay, the user", " says hi.</think>", "\n\nHel", "lo"]),
            "hello",
            none(),
            true,
        )
        .await;

        let events = chat(&service, true, |_| {}).await;

        let at = events
            .iter()
            .position(|e| e.kind == "reset")
            .expect("a reset event");
        assert_eq!(deltas(&events[at..], "delta"), "Hello");
        let response = events.last().unwrap().response.as_ref().unwrap();
        assert_eq!(response.content, "Hello");
        assert_eq!(
            response.reasoning.as_deref(),
            Some("Okay, the user says hi.")
        );
    });
}

#[test]
fn the_thinking_of_a_whole_answer_is_returned_apart_from_it() {
    run(async {
        let (service, _) = service(None, "<think>plan</think>Hello", none(), true).await;

        let events = chat(&service, false, |_| {}).await;

        let response = events.last().unwrap().response.as_ref().unwrap();
        assert_eq!(response.content, "Hello");
        assert_eq!(response.reasoning.as_deref(), Some("plan"));
    });
}

#[test]
fn thinking_can_be_left_out_entirely() {
    run(async {
        let (service, _) = service(None, "<think>plan</think>Hello", none(), false).await;

        let events = chat(&service, false, |_| {}).await;

        let response = events.last().unwrap().response.as_ref().unwrap();
        assert_eq!(response.content, "Hello");
        assert_eq!(response.reasoning, None);
    });
}

#[test]
fn a_clients_reasoning_effort_reaches_the_model_as_a_level() {
    run(async {
        let (service, local) = service(None, "hello", none(), true).await;

        chat(&service, false, |r| r.reasoning_effort = Some("low".into())).await;

        let call = local.calls().pop().unwrap();
        assert_eq!(
            call.thinking,
            Some(Thinking {
                level: Level::Low,
                style: Style::Auto
            })
        );
    });
}

#[test]
fn the_dashboards_thinking_switch_is_a_level_too() {
    run(async {
        let (service, local) = service(None, "hello", none(), true).await;

        chat(&service, false, |r| r.thinking = Some("off".into())).await;
        assert_eq!(
            local.calls().pop().unwrap().thinking,
            Some(Thinking {
                level: Level::Off,
                style: Style::Auto
            })
        );
        chat(&service, false, |_| {}).await;
        assert_eq!(local.calls().pop().unwrap().thinking, None);
    });
}

#[test]
fn nothing_about_thinking_is_sent_by_default() {
    run(async {
        let (service, local) = service(None, "hello", none(), true).await;

        chat(&service, false, |_| {}).await;

        assert_eq!(local.calls().pop().unwrap().thinking, None);
    });
}

#[test]
fn the_analysis_never_thinks_and_has_room_to_answer() {
    run(async {
        let provider = FakeProvider::with(reply(ANALYSIS));
        let high = Reasoning {
            level: Level::High,
            ..Reasoning::default()
        };
        let analyzer = RequestAnalyzer::new(provider.clone(), "qwen", Some(high), Some(512));

        analyzer.analyze("hello").await.unwrap();

        let call = provider.calls().pop().unwrap();
        assert_eq!(call.options["max_tokens"], 512);
        assert_eq!(
            call.thinking,
            Some(Thinking {
                level: Level::Off,
                style: Style::Auto
            })
        );

        let plain = Reasoning {
            style: Style::None,
            ..Reasoning::default()
        };
        let provider = FakeProvider::with(reply(ANALYSIS));
        RequestAnalyzer::new(provider.clone(), "qwen", Some(plain), None)
            .analyze("hello")
            .await
            .unwrap();
        assert_eq!(provider.calls().pop().unwrap().thinking, None);
    });
}

#[test]
fn the_administrators_system_prompt_is_not_sent_to_the_analysis_model() {
    run(async {
        let analyzer = FakeAnalyzer::simple();
        let local = FakeProvider::new();
        let service = service_with(local, none(), true, analyzer.clone()).await;
        let mut request = ChatRequest::new(vec![
            ChatMessage::text("system", &"You are Kiri, the assistant. ".repeat(40)),
            ChatMessage::text("system", "Earlier: we talked about rotas."),
            ChatMessage::text("user", "what can you do"),
        ]);
        request.trusted_messages = 1;

        service.analyze(&request, "what can you do").await.unwrap();

        let sent = analyzer.inputs().join(" ");
        assert!(!sent.contains("You are Kiri"));
        assert!(sent.contains("rotas") && sent.contains("what can you do"));
    });
}
