mod common;

use std::collections::HashMap;
use std::sync::Arc;

use common::{Env, FakeAnalyzer, FakeProvider, Options, analysis, env_for, run, text_chunk};
use futures_util::StreamExt;
use serde_json::{Value, json};
use veilgate_config::routing::RoutingConfig;
use veilgate_config::settings::{AnalysisMode, OutputPiiAction, Settings};
use veilgate_core::message::ChatMessage;
use veilgate_core::model::Complexity;
use veilgate_privacy::policy::RoutingPolicy;
use veilgate_providers::{Provider, ProviderError};
use veilgate_services::gateway::{ChatRequest, GatewayParts, GatewayService};
use veilgate_store::Store;
use veilgate_store::repo::usage::Scope;

fn request() -> ChatRequest {
    ChatRequest::new(vec![ChatMessage::text("user", "hi")])
}

async fn recent(store: &Store, limit: i64) -> Vec<serde_json::Map<String, Value>> {
    store.recent(limit, None, Scope::default()).await.unwrap()
}

#[test]
fn failed_requests_are_recorded_with_the_error_type() {
    run(async {
        let local = FakeProvider::new();
        *local.error.lock().unwrap() = Some(ProviderError::Status {
            status: 400,
            message: "x".into(),
            body: None,
        });
        let env = Env::build(
            Options {
                local: Some(local),
                analyzer: Some(FakeAnalyzer::new(analysis(false, Complexity::Simple))),
                cloud_api_key: "",
                cloud_enabled: false,
                ..Options::default()
            },
            |_| {},
        )
        .await;

        assert!(env.service.chat(request(), None, None).await.is_err());

        let row = recent(&env.store, 1).await.remove(0);
        assert_eq!(row["status"], "error");
        assert_eq!(row["error"], "ProviderRequest");
    });
}

#[test]
fn local_answers_save_against_the_cloud_baseline() {
    run(async {
        let store = Store::memory().await.unwrap();
        let local = FakeProvider::with(json!({
            "model": "m", "choices": [{"message": {"content": "hello"}}],
            "usage": {"prompt_tokens": 0, "completion_tokens": 1_000_000, "total_tokens": 0},
        }));
        let routing = RoutingConfig::from_value(json!({
            "providers": [
                {"name": "ollama", "locality": "local", "models": [{"id": "qwen"}]},
                {"name": "gemini", "locality": "cloud", "api_key": "k",
                 "models": [{"id": "flash", "output_cost_per_million": 2.5}, {"id": "pro"}]},
            ],
            "defaults": {"local": {"provider": "ollama"}, "cloud": {"provider": "gemini"}},
            "analysis": {"provider": "ollama"},
            "rules": [],
        }))
        .unwrap();
        let mut providers: HashMap<String, Arc<dyn Provider>> = HashMap::new();
        providers.insert("ollama".into(), local.clone());
        providers.insert("gemini".into(), FakeProvider::new());
        let service = GatewayService::new(GatewayParts {
            settings: Settings {
                analysis_mode: AnalysisMode::Llm,
                ..Settings::default()
            },
            local_provider: local,
            cloud_provider: None,
            analyzer: FakeAnalyzer::simple(),
            policy: RoutingPolicy::new(true),
            routing: Some(routing),
            providers: Some(providers),
            usage_store: Some(store.clone()),
        })
        .await;

        service.chat(request(), None, None).await.unwrap();

        let stats = store.stats(1, 0, Scope::default()).await.unwrap();
        assert_eq!(stats["cost_usd"].as_f64().unwrap(), 0.0);
        assert!(
            (stats["savings_usd"].as_f64().unwrap() - 2.5).abs() < 1e-9,
            "{stats:?}"
        );
    });
}

#[test]
fn requests_closed_mid_stream_are_recorded_as_cancelled() {
    run(async {
        let local = FakeProvider::new();
        local.set_chunks(vec![
            text_chunk(&"x ".repeat(40)),
            text_chunk(&"y ".repeat(40)),
        ]);
        let env = Env::build(
            Options {
                local: Some(local),
                analyzer: Some(FakeAnalyzer::new(analysis(false, Complexity::Simple))),
                cloud_api_key: "",
                cloud_enabled: false,
                tweak: Box::new(|s| s.output_pii_action = OutputPiiAction::Off),
                ..Options::default()
            },
            |_| {},
        )
        .await;
        let mut events = env.service.events(request(), true, None, None);
        while let Some(event) = events.next().await {
            if event.unwrap().kind == "delta" {
                break;
            }
        }
        drop(events);
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;

        let rows = recent(&env.store, 5).await;
        let seen: Vec<_> = rows
            .iter()
            .map(|r| (r["status"].clone(), r["provider"].clone()))
            .collect();
        assert_eq!(seen, [(json!("cancelled"), json!("local"))]);
    });
}

#[test]
fn completed_requests_stay_completed_after_the_stream_is_closed() {
    run(async {
        let env = Env::new().await;
        env.service.chat(request(), None, None).await.unwrap();
        assert_eq!(recent(&env.store, 5).await[0]["status"], "ok");
    });
}

#[test]
fn stats_requests_and_feedback_endpoints() {
    run(async {
        let env = Env::new().await;
        let chat = env.chat(None, json!({})).await.json();

        let stats = env.get("/v1/veilgate/stats?days=7").await.json();
        let recent = env.get("/v1/veilgate/requests?limit=5").await.json()["data"].clone();
        let vote = env
            .post(
                "/v1/veilgate/feedback",
                json!({"request_id": chat["id"], "rating": 1}),
            )
            .await;
        let unknown = env
            .post(
                "/v1/veilgate/feedback",
                json!({"request_id": "nope", "rating": -1}),
            )
            .await;
        let invalid = env
            .post(
                "/v1/veilgate/feedback",
                json!({"request_id": chat["id"], "rating": 5}),
            )
            .await;

        assert_eq!(stats["completed"], 1);
        assert_eq!(recent[0]["id"], chat["id"]);
        assert_eq!(vote.code(), 204);
        assert_eq!(unknown.code(), 404);
        assert_eq!(invalid.code(), 422);
        assert_eq!(
            env.get("/v1/veilgate/requests").await.json()["data"][0]["rating"],
            1
        );
    });
}

#[test]
fn usage_endpoints_report_when_tracking_is_disabled() {
    run(async {
        let base = Env::new().await;
        let env = env_for(
            Settings::default(),
            base.service.clone(),
            base.local.clone(),
            base.cloud.clone(),
        )
        .await;
        assert_eq!(env.get("/v1/veilgate/stats").await.code(), 404);
    });
}

#[test]
fn openai_ids_match_the_recorded_request() {
    run(async {
        let env = Env::new().await;
        let body = env
            .post(
                "/v1/chat/completions",
                json!({"model": "veilgate-auto", "messages": [{"role": "user", "content": "hi"}]}),
            )
            .await
            .json();
        let recorded = env.get("/v1/veilgate/requests").await.json()["data"][0]["id"]
            .as_str()
            .unwrap()
            .to_string();
        assert_eq!(body["id"], format!("chatcmpl-veilgate-{recorded}"));
    });
}
