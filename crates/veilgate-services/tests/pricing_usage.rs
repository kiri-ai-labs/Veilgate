mod common;

use std::collections::HashMap;
use std::sync::Arc;

use common::*;
use serde_json::{Value, json};
use veilgate_config::routing::RoutingConfig;
use veilgate_config::settings::{AnalysisMode, Settings};
use veilgate_core::message::ChatMessage;
use veilgate_privacy::policy::RoutingPolicy;
use veilgate_providers::Provider;
use veilgate_routing::Selection;
use veilgate_services::gateway::{ChatRequest, GatewayParts, GatewayService};
use veilgate_services::pricing::PriceBook;
use veilgate_store::Store;
use veilgate_store::repo::usage::Scope;

async fn service(
    cloud_model: &str,
    usage: &Store,
    custom: Option<Vec<Value>>,
) -> Arc<GatewayService> {
    let local = FakeProvider::new();
    let cloud = FakeProvider::with(json!({
        "model": "m",
        "choices": [{"message": {"content": "hello"}}],
        "usage": {"prompt_tokens": 1_000_000, "completion_tokens": 1_000_000, "total_tokens": 0},
    }));
    let routing = RoutingConfig::from_value(json!({
        "providers": [
            {"name": "ollama", "locality": "local", "models": [{"id": "qwen"}]},
            {"name": "proxy", "locality": "cloud", "api_key": "k", "models": [{"id": cloud_model}]},
        ],
        "analysis": {"provider": "ollama"},
        "defaults": {"local": {"provider": "ollama"}, "cloud": {"provider": "proxy"}},
        "rules": [],
    }))
    .unwrap();
    let mut providers: HashMap<String, Arc<dyn Provider>> = HashMap::new();
    providers.insert("ollama".into(), local.clone());
    providers.insert("proxy".into(), cloud);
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
        usage_store: Some(usage.clone()),
    })
    .await;
    if let Some(custom) = custom {
        service.set_prices(PriceBook::new(custom));
    }
    service
}

async fn ask(service: &Arc<GatewayService>) {
    let mut request = ChatRequest::new(vec![ChatMessage::text("user", "hi")]);
    request.provider_selection = Selection::Cloud;
    service.chat(request, None, None).await.unwrap();
}

async fn last(usage: &Store) -> serde_json::Map<String, Value> {
    usage
        .recent(1, None, Scope::default())
        .await
        .unwrap()
        .remove(0)
}

fn close(value: &Value, expected: f64) -> bool {
    (value.as_f64().unwrap() - expected).abs() < 1e-9
}

#[test]
fn a_proxied_model_name_is_priced_from_the_list() {
    run(async {
        let usage = Store::memory().await.unwrap();
        ask(&service("anthropic/claude-haiku-5-5-20260101", &usage, None).await).await;
        let row = last(&usage).await;
        assert!(close(&row["cost_usd"], 0.10 + 0.50));
        assert_eq!(row["price_source"], "catalog");
        assert_eq!(row["price_match"], "claude-haiku-5-5");
    });
}

#[test]
fn a_model_with_no_known_price_claims_no_saving_and_is_reported() {
    run(async {
        let usage = Store::memory().await.unwrap();
        ask(&service("acme-secret-model", &usage, None).await).await;
        let row = last(&usage).await;
        assert_eq!(row["price_source"], "unknown");
        assert!(close(&row["cost_usd"], 0.0) && close(&row["baseline_cost_usd"], 0.0));
        let stats = usage.stats(1, 0, Scope::default()).await.unwrap();
        assert!(close(&stats["savings_usd"], 0.0));
        assert_eq!(
            stats["pricing"]["unknown"],
            json!([{"model": "acme-secret-model", "requests": 1}])
        );
        let other = Store::memory().await.unwrap();
        let priced = service(
            "acme-secret-model",
            &other,
            Some(vec![
                json!({"id": "acme-secret-model", "input": 2, "output": 4}),
            ]),
        )
        .await;
        ask(&priced).await;
        assert!(close(&last(&other).await["cost_usd"], 6.0));
    });
}

#[test]
fn a_fuzzy_match_is_flagged_in_the_stats() {
    run(async {
        let usage = Store::memory().await.unwrap();
        ask(&service("claud-haiku-5-5", &usage, None).await).await;
        let stats = usage.stats(1, 0, Scope::default()).await.unwrap();
        assert_eq!(
            stats["pricing"]["fuzzy"],
            json!([{"model": "claud-haiku-5-5", "matched": "claude-haiku-5-5", "requests": 1}])
        );
        assert_eq!(stats["pricing"]["unknown"], json!([]));
    });
}
