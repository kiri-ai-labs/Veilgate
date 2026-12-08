use serde_json::json;
use veilgate_config::Settings;
use veilgate_core::model::Locality;
use veilgate_store::repo::model_config::{StoredModels, from_settings, public_view, to_routing};

fn local() -> serde_json::Value {
    json!({"base_url": "http://localhost:11434/v1", "model": "qwen3:8b"})
}

fn cloud() -> serde_json::Value {
    json!({"base_url": "https://api.example.com/v1", "api_key": "sk-test-1234567890", "model": "big"})
}

fn coder() -> serde_json::Value {
    json!({"id": "coder", "name": "Code model", "locality": "cloud",
           "base_url": "https://code.example.com/v1", "api_key": "sk-coder-key-0001",
           "model": "code-xl"})
}

#[test]
fn configuration_saved_with_presets_keeps_the_active_provider() {
    let mut old_local = local();
    old_local["preset"] = json!("ollama");
    let mut claude = cloud();
    claude["model"] = json!("claude");
    let stored = StoredModels::from_value(json!({
        "local": old_local,
        "cloud_enabled": true,
        "cloud_active": "anthropic",
        "cloud": {"openai": {"model": "gpt"}, "anthropic": claude},
    }))
    .unwrap();
    assert_eq!(stored.cloud.base.model, "claude");
    assert!(stored.active_cloud().is_some());
}

#[test]
fn env_settings_seed_the_first_configuration() {
    let settings = Settings::from_map(
        &[
            ("LOCAL_BASE_URL", "http://localhost:11434/v1"),
            ("LOCAL_MODEL", "qwen"),
            ("CLOUD_API_KEY", "AIza-key"),
            (
                "CLOUD_BASE_URL",
                "https://generativelanguage.googleapis.com/v1beta/openai/",
            ),
            ("CLOUD_MODEL", "gemini-flash"),
        ]
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect(),
    )
    .unwrap();
    let seeded = from_settings(&settings);
    assert_eq!(seeded.local.base.model, "qwen");
    assert!(seeded.cloud_enabled && seeded.cloud.base.model == "gemini-flash");
    let routing = to_routing(&seeded);
    let localities: Vec<Locality> = routing.providers.iter().map(|p| p.locality).collect();
    assert_eq!(localities, [Locality::Local, Locality::Cloud]);
}

#[test]
fn no_cloud_when_disabled() {
    let stored = StoredModels::from_value(json!({"local": local(), "cloud": cloud()})).unwrap();
    let names: Vec<_> = to_routing(&stored)
        .providers
        .into_iter()
        .map(|p| p.name)
        .collect();
    assert_eq!(names, ["local"]);
}

#[test]
fn a_separate_analysis_model_analyzes_requests() {
    let mut with_analysis = local();
    with_analysis["analysis_model"] = json!("qwen3:1.7b");
    let stored = StoredModels::from_value(json!({"local": with_analysis})).unwrap();
    let routing = to_routing(&stored);
    assert_eq!(routing.analysis.model.as_deref(), Some("qwen3:1.7b"));
    assert_eq!(
        routing.resolve(&routing.defaults.local).unwrap().1.id,
        "qwen3:8b"
    );
}

#[test]
fn rules_send_matching_requests_to_extra_models_first() {
    let stored = StoredModels::from_value(json!({
        "local": local(), "cloud_enabled": true, "cloud": cloud(), "extra": [coder()],
        "rules": [
            {"name": "code", "when": {"task_type": ["coding"]}, "target": "coder"},
            {"name": "short", "when": {"max_chars": 40}, "target": "local"},
        ],
    }))
    .unwrap();
    let routing = to_routing(&stored);
    let names: Vec<_> = routing.rules.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["code", "short", "moderate-or-complex-to-cloud"]);
    let provider = routing.provider("extra-coder").unwrap();
    assert_eq!(provider.locality, Locality::Cloud);
    assert_eq!(provider.models[0].id, "code-xl");
}

#[test]
fn rules_to_a_disabled_cloud_are_skipped() {
    let stored = StoredModels::from_value(json!({
        "local": local(),
        "rules": [{"name": "big", "when": {"complexity": ["complex"]}, "target": "cloud"}],
    }))
    .unwrap();
    assert!(to_routing(&stored).rules.is_empty());
}

#[test]
fn rules_must_point_at_a_known_model() {
    let error = StoredModels::from_value(json!({
        "local": local(), "rules": [{"name": "x", "target": "nope"}],
    }))
    .unwrap_err();
    assert!(error.contains("unknown model"), "{error}");
}

#[test]
fn display_order_is_saved_and_repaired() {
    let legacy = StoredModels::from_value(json!({"local": local(), "extra": [coder()]})).unwrap();
    assert_eq!(legacy.order, ["local", "cloud", "coder"]);
    let stored = StoredModels::from_value(json!({
        "local": local(), "extra": [coder()],
        "order": ["coder", "ghost", "coder", "local"],
    }))
    .unwrap();
    assert_eq!(stored.order, ["coder", "local", "cloud"]);
}

#[test]
fn public_view_never_contains_keys() {
    let stored = StoredModels::from_value(json!({
        "local": local(), "cloud_enabled": true, "cloud": cloud(), "extra": [coder()],
    }))
    .unwrap();
    let view = public_view(&stored);
    let text = view.to_string();
    assert!(!text.contains("sk-test-1234567890") && !text.contains("sk-coder-key-0001"));
    assert_eq!(view["cloud"]["has_api_key"], true);
    assert_eq!(view["cloud"]["api_key_hint"], "…7890");
    assert_eq!(view["local"]["has_api_key"], false);
}

#[test]
fn extra_models_are_validated() {
    let mut bad = coder();
    bad["id"] = json!("Bad Id");
    assert!(StoredModels::from_value(json!({"local": local(), "extra": [bad]})).is_err());
    let duplicate = StoredModels::from_value(json!({
        "local": local(), "extra": [coder(), coder()],
    }));
    assert!(duplicate.unwrap_err().contains("must be different"));
}
