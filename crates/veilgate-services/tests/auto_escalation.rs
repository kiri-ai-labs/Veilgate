mod common;

use std::sync::Arc;

use common::{FakeProvider, reply};
use serde_json::json;
use veilgate_config::routing::RoutingConfig;
use veilgate_config::settings::{AnalysisMode, Settings};
use veilgate_core::message::ChatMessage;
use veilgate_providers::Provider;
use veilgate_routing::Selection;
use veilgate_services::gateway::{ChatRequest, GatewayParts, GatewayService};
use veilgate_store::Store;
use veilgate_store::repo::api_keys::Principal;
use veilgate_store::repo::usage::Scope;

async fn gateway(
    store: Store,
    small: Arc<FakeProvider>,
    large: Arc<FakeProvider>,
    remote: Arc<FakeProvider>,
) -> Arc<GatewayService> {
    let routing = RoutingConfig::from_value(json!({
        "providers": [
            {"name": "small", "locality": "local", "models": [{"id": "small"}]},
            {"name": "large", "locality": "local", "models": [{"id": "large"}]},
            {"name": "remote", "locality": "cloud", "models": [{"id": "remote"}]},
        ],
        "defaults": {"local": {"provider": "small"}, "cloud": {"provider": "remote"}},
        "analysis": {"provider": "small"},
    }))
    .unwrap();
    GatewayService::new(GatewayParts {
        settings: Settings {
            analysis_mode: AnalysisMode::Rules,
            auto_escalation_local_model: "large".into(),
            ..Settings::default()
        },
        routing,
        providers: [
            ("small".into(), small as Arc<dyn Provider>),
            ("large".into(), large as Arc<dyn Provider>),
            ("remote".into(), remote as Arc<dyn Provider>),
        ]
        .into(),
        analyzer: None,
        usage_store: Some(store),
    })
    .await
}

fn user(id: &str) -> Principal {
    Principal {
        user_id: Some(id.into()),
        ..Principal::anonymous()
    }
}

#[tokio::test]
async fn a_rated_upgrade_survives_restart_and_only_reuses_the_same_scoped_request() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("choices.db");
    let path = path.to_str().unwrap();
    let store = Store::open(path).await.unwrap();
    let small = FakeProvider::with(reply(
        r#"{"complexity":"complex","verdict":"likely_defective"}"#,
    ));
    let mut answer = reply("A stronger answer");
    answer["choices"][0]["finish_reason"] = json!("stop");
    let large = FakeProvider::with(answer);
    let remote = FakeProvider::new();
    let service = gateway(store.clone(), small.clone(), large.clone(), remote.clone()).await;
    let request = ChatRequest::new(vec![ChatMessage::text("user", "Explain a complex topic.")]);
    let scope = Scope {
        user_id: Some("alice"),
        api_key_id: None,
    };

    let first = service
        .chat(request.clone(), None, Some(user("alice")))
        .await
        .unwrap();
    assert_eq!(first.routing.rule.as_deref(), Some("auto.local_escalated"));
    assert_eq!(small.calls().len(), 1);
    let unrated = service
        .chat(request.clone(), None, Some(user("alice")))
        .await
        .unwrap();
    assert_eq!(
        unrated.routing.rule.as_deref(),
        Some("auto.local_escalated")
    );
    assert_eq!(small.calls().len(), 2);
    assert!(store.set_feedback(&first.id, 1, scope).await.unwrap());
    drop(service);
    drop(store);

    let store = Store::open(path).await.unwrap();
    let service = gateway(store.clone(), small.clone(), large.clone(), remote.clone()).await;
    let remembered = service
        .chat(request.clone(), None, Some(user("alice")))
        .await
        .unwrap();
    assert_eq!(
        remembered.routing.rule.as_deref(),
        Some("auto.local_remembered")
    );
    assert_eq!(small.calls().len(), 2);
    let other_user = service
        .chat(request.clone(), None, Some(user("bob")))
        .await
        .unwrap();
    assert_eq!(
        other_user.routing.rule.as_deref(),
        Some("auto.local_escalated")
    );
    let mut other_context = request.clone();
    other_context
        .messages
        .insert(0, ChatMessage::text("system", "Use a different approach."));
    let changed = service
        .chat(other_context, None, Some(user("alice")))
        .await
        .unwrap();
    assert_eq!(
        changed.routing.rule.as_deref(),
        Some("auto.local_escalated")
    );

    assert!(store.set_feedback(&remembered.id, -1, scope).await.unwrap());
    let reconsidered = service
        .chat(request.clone(), None, Some(user("alice")))
        .await
        .unwrap();
    assert_eq!(
        reconsidered.routing.rule.as_deref(),
        Some("auto.local_escalated")
    );
    assert_eq!(small.calls().len(), 5);

    let mut manual = request;
    manual.provider_selection = Selection::Local;
    let manual = service
        .chat(manual, None, Some(user("alice")))
        .await
        .unwrap();
    assert_eq!(manual.routing.provider_name, "small");
    assert_eq!(remote.calls().len(), 0);
}

#[tokio::test]
async fn an_uncertain_preflight_stays_on_the_base_model() {
    let small = FakeProvider::with(reply(r#"{"complexity":"unknown","verdict":"unknown"}"#));
    let large = FakeProvider::new();
    let remote = FakeProvider::new();
    let service = gateway(
        Store::memory().await.unwrap(),
        small.clone(),
        large.clone(),
        remote.clone(),
    )
    .await;
    let request = ChatRequest::new(vec![ChatMessage::text("user", "Summarize the paragraph.")]);
    let answer = service.chat(request, None, None).await.unwrap();
    assert_eq!(answer.routing.rule.as_deref(), Some("auto.local_preflight"));
    assert_eq!(answer.routing.provider_name, "small");
    assert_eq!(small.calls().len(), 2);
    let options = serde_json::from_value(json!({"stop": ["end"]})).unwrap();
    let request = ChatRequest::new(vec![ChatMessage::text("user", "Summarize the paragraph.")]);
    let with_stop = service.chat(request, Some(options), None).await.unwrap();
    assert_ne!(
        with_stop.routing.rule.as_deref(),
        Some("auto.local_preflight")
    );
    assert_eq!(small.calls().len(), 3);
    assert!(large.calls().is_empty() && remote.calls().is_empty());
}
