mod common;

use axum::http::Method;
use common::{Env, Reply, run};
use serde_json::{Value, json};
use veilgate_api::AppState;
use veilgate_config::settings::Settings;
use veilgate_core::model::{Complexity, Level, Locality, TaskType};
use veilgate_privacy::schemas::RequestAnalysis;
use veilgate_routing::engine::{RuleEngine, Selection};
use veilgate_store::Store;
use veilgate_store::repo::model_config::{StoredModels, to_routing};
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

pub fn local() -> Value {
    json!({"base_url": "http://localhost:11434/v1", "model": "qwen3:8b"})
}

pub fn cloud() -> Value {
    json!({"base_url": "https://api.example.com/v1", "api_key": "sk-test-1234567890", "model": "big"})
}

fn coder() -> Value {
    json!({
        "id": "coder", "name": "Code model", "locality": "cloud",
        "base_url": "https://code.example.com/v1", "api_key": "sk-coder-key-0001",
        "model": "code-xl",
    })
}

fn body(overrides: Value) -> Value {
    let mut out = json!({"local": local(), "cloud_enabled": false, "cloud": {}});
    for (k, v) in overrides.as_object().unwrap() {
        out[k] = v.clone();
    }
    out
}

fn merged(base: Value, extra: Value) -> Value {
    let mut out = base;
    for (k, v) in extra.as_object().unwrap() {
        out[k] = v.clone();
    }
    out
}

fn without(value: Value, key: &str) -> Value {
    let mut out = value;
    out.as_object_mut().unwrap().remove(key);
    out
}

struct ModelsEnv {
    env: Env,
    admin: String,
}

impl ModelsEnv {
    async fn new() -> Self {
        Self::with(|_| {}).await
    }

    async fn with(tweak: impl FnOnce(&mut Settings)) -> Self {
        let store = Store::memory().await.unwrap();
        let mut settings = Settings::default();
        tweak(&mut settings);
        let state = AppState::with_parts(settings, Some(store.clone()), None).unwrap();
        let base = Env::new().await;
        let env = Env {
            app: veilgate_api::app(state.clone()),
            state,
            store,
            ..base
        };
        let admin = env.token("alice").await;
        Self { env, admin }
    }

    async fn put(&self, payload: Value) -> Reply {
        self.put_as(payload, &self.admin).await
    }

    async fn put_as(&self, payload: Value, token: &str) -> Reply {
        self.env
            .user_put("/v1/veilgate/models", token, payload)
            .await
    }

    async fn get(&self) -> Reply {
        self.env.user_get("/v1/veilgate/models", &self.admin).await
    }

    async fn stored(&self) -> StoredModels {
        self.env.state.current_models().await.0
    }

    async fn engine_has(&self, locality: Locality) -> bool {
        let gateway = self.env.state.gateway().await.unwrap();
        gateway.engine().default_route(locality).is_some()
    }
}

#[test]
fn only_administrators_see_or_change_models() {
    run(async {
        let env = ModelsEnv::new().await;
        let member = env.env.token("bob").await;
        assert_eq!(
            env.env
                .user_get("/v1/veilgate/models", &member)
                .await
                .code(),
            403
        );
        assert_eq!(env.put_as(body(json!({})), &member).await.code(), 403);
        assert_eq!(env.env.get("/v1/veilgate/models").await.code(), 403);
    });
}

#[test]
fn saved_models_drive_the_gateway_without_a_restart() {
    run(async {
        let env = ModelsEnv::new().await;
        assert_eq!(env.get().await.json()["source"], "env");

        let saved = env
            .put(body(json!({
                "cloud_enabled": true,
                "cloud": merged(cloud(), json!({"alias": "Smart"})),
                "local": merged(local(), json!({"alias": "House"})),
            })))
            .await;
        assert_eq!(saved.code(), 200, "{}", saved.text());

        let config = env
            .env
            .user_get("/v1/veilgate/config", &env.admin)
            .await
            .json();
        assert_eq!(config["local_model"], "House");
        assert_eq!(config["cloud_model"], "Smart");
        assert_eq!(config["cloud_enabled"], true);
        let gateway = env.env.state.gateway().await.unwrap();
        let route = gateway.engine().default_route(Locality::Cloud).unwrap();
        assert_eq!(
            route.provider.base_url.as_deref(),
            Some("https://api.example.com/v1")
        );
        assert_eq!(route.model.id, "big");
    });
}

#[test]
fn api_keys_are_never_returned_and_kept_when_omitted() {
    run(async {
        let env = ModelsEnv::new().await;
        env.put(body(json!({
            "cloud_enabled": true,
            "cloud": merged(cloud(), json!({"api_key": "AIza-secret-abcd"})),
        })))
        .await;

        let view = env.get().await.json();
        assert!(!view.to_string().contains("AIza-secret-abcd"));
        assert_eq!(view["config"]["cloud"]["has_api_key"], true);
        assert_eq!(view["config"]["cloud"]["api_key_hint"], "…abcd");

        let raw = env.env.store.load_setting("models").await.unwrap().unwrap();
        let raw = raw["cloud"]["api_key"].as_str().unwrap().to_string();
        assert!(raw.starts_with("enc:v1:") && !raw.contains("AIza"));

        env.put(body(json!({
            "cloud_enabled": true,
            "cloud": {"base_url": cloud()["base_url"], "model": "other"},
        })))
        .await;
        assert_eq!(env.stored().await.cloud.base.api_key, "AIza-secret-abcd");
        assert_eq!(env.stored().await.cloud.base.model, "other");
        env.put(body(json!({"cloud": {"api_key": ""}}))).await;
        assert_eq!(env.stored().await.cloud.base.api_key, "");
    });
}

#[test]
fn turning_the_cloud_off_keeps_its_settings() {
    run(async {
        let env = ModelsEnv::new().await;
        env.put(body(json!({"cloud_enabled": true, "cloud": cloud()})))
            .await;
        env.put(body(json!({"cloud_enabled": false}))).await;

        assert!(!env.engine_has(Locality::Cloud).await);
        assert_eq!(env.stored().await.cloud.base.model, "big");
    });
}

#[test]
fn cloud_cannot_be_turned_on_without_url_key_and_model() {
    run(async {
        let env = ModelsEnv::new().await;
        for missing in ["base_url", "api_key", "model"] {
            let response = env
                .put(body(
                    json!({"cloud_enabled": true, "cloud": without(cloud(), missing)}),
                ))
                .await;
            assert_eq!(response.code(), 422, "{missing}");
        }
        let bad_url = env
            .put(body(
                json!({"local": merged(local(), json!({"base_url": "localhost:11434"}))}),
            ))
            .await;
        assert_eq!(bad_url.code(), 422);
    });
}

#[test]
fn routing_file_takes_precedence() {
    run(async {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("routing.yaml");
        let env = ModelsEnv::with(|s| s.routing_config = file.to_string_lossy().into_owned()).await;
        assert_eq!(env.get().await.json()["source"], "routing_file");
        assert_eq!(env.put(body(json!({}))).await.code(), 409);
    });
}

#[test]
fn test_and_list_use_the_saved_key_unless_one_is_given() {
    run(async {
        let server = MockServer::start().await;
        let base = format!("{}/v1", server.uri());
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .and(header("authorization", "Bearer saved-key-9999"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": "x", "object": "chat.completion", "created": 0, "model": "gemini-a",
                "choices": [{"index": 0, "message": {"role": "assistant", "content": "ok"}, "finish_reason": "stop"}],
            })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .and(header("authorization", "Bearer typed-key"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "object": "list",
                "data": [{"id": "models/gemini-b"}, {"id": "models/gemini-a"}],
            })))
            .expect(1)
            .mount(&server)
            .await;

        let env = ModelsEnv::new().await;
        env.put(body(json!({"cloud": merged(cloud(), json!({"api_key": "saved-key-9999", "base_url": base}))})))
            .await;
        let probe = json!({"target": "cloud", "base_url": format!("{base}/"), "model": "gemini-a"});
        let tested = env
            .env
            .user_post("/v1/veilgate/models/test", &env.admin, probe.clone())
            .await;
        assert_eq!(tested.json()["ok"], true, "{}", tested.text());
        let listed = env
            .env
            .user_post(
                "/v1/veilgate/models/list",
                &env.admin,
                merged(probe.clone(), json!({"api_key": "typed-key"})),
            )
            .await;
        assert_eq!(
            listed.json()["models"],
            json!(["gemini-a", "gemini-b"]),
            "{}",
            listed.text()
        );

        let elsewhere = env
            .env
            .user_post(
                "/v1/veilgate/models/test",
                &env.admin,
                merged(
                    probe.clone(),
                    json!({"base_url": "https://evil.example/v1"}),
                ),
            )
            .await;
        assert_eq!(elsewhere.code(), 422);
        assert_eq!(server.received_requests().await.unwrap().len(), 2);
    });
}

#[test]
fn a_failed_test_reports_the_error() {
    run(async {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .respond_with(
                ResponseTemplate::new(401)
                    .set_body_json(json!({"error": {"message": "invalid api key"}})),
            )
            .mount(&server)
            .await;
        let env = ModelsEnv::new().await;
        let base = format!("{}/v1", server.uri());
        env.put(body(json!({"cloud": merged(cloud(), json!({"api_key": "saved-key-9999", "base_url": base}))})))
            .await;
        let failed = env
            .env
            .user_post(
                "/v1/veilgate/models/test",
                &env.admin,
                json!({"target": "cloud", "base_url": base, "model": "gemini-a"}),
            )
            .await
            .json();
        assert_eq!(failed["ok"], false);
        assert!(
            failed["error"]
                .as_str()
                .unwrap()
                .contains("invalid api key"),
            "{failed}"
        );
    });
}

#[test]
fn unconfigured_gateway_points_to_the_models_page() {
    run(async {
        let env = ModelsEnv::new().await;
        let response = env.env.chat(Some(&env.admin), json!({})).await;
        assert_eq!(response.code(), 503);
        assert!(
            response.json()["detail"]
                .as_str()
                .unwrap()
                .contains("Models page")
        );
    });
}

#[test]
fn extra_models_save_keep_their_keys_and_route() {
    run(async {
        let env = ModelsEnv::new().await;
        let rules =
            json!([{"name": "code", "when": {"complexity": ["complex"]}, "target": "coder"}]);
        let saved = env
            .put(body(json!({"extra": [coder()], "rules": rules})))
            .await;
        assert_eq!(saved.code(), 200, "{}", saved.text());
        let view = env.get().await.json()["config"].clone();
        assert_eq!(view["extra"][0]["api_key_hint"], "…0001");
        assert!(!view.to_string().contains("sk-coder"));
        assert_eq!(view["rules"][0]["target"], "coder");

        env.put(body(
            json!({"extra": [without(coder(), "api_key")], "rules": rules}),
        ))
        .await;
        assert_eq!(
            env.stored().await.extra[0].cloud.base.api_key,
            "sk-coder-key-0001"
        );
        let gateway = env.env.state.gateway().await.unwrap();
        assert!(gateway.engine().is_available("extra-coder"));
    });
}

#[test]
fn display_order_round_trips_and_does_not_change_routing() {
    run(async {
        let env = ModelsEnv::new().await;
        let rules =
            json!([{"name": "code", "when": {"complexity": ["complex"]}, "target": "coder"}]);
        let plain = env
            .put(body(json!({"extra": [coder()], "rules": rules})))
            .await;
        assert_eq!(
            plain.json()["config"]["order"],
            json!(["local", "cloud", "coder"])
        );
        let providers = |env: &ModelsEnv| {
            let state = env.env.state.clone();
            async move {
                let gateway = state.gateway().await.unwrap();
                gateway
                    .engine()
                    .config()
                    .providers
                    .iter()
                    .map(|p| (p.name.clone(), gateway.engine().is_available(&p.name)))
                    .collect::<Vec<_>>()
            }
        };
        let before = providers(&env).await;

        let saved = env
            .put(body(
                json!({"extra": [coder()], "rules": rules, "order": ["coder", "cloud", "local"]}),
            ))
            .await;
        assert_eq!(saved.code(), 200, "{}", saved.text());
        assert_eq!(
            env.get().await.json()["config"]["order"],
            json!(["coder", "cloud", "local"])
        );
        assert_eq!(providers(&env).await, before);
    });
}

#[test]
fn incomplete_extra_models_and_bad_rules_are_refused() {
    run(async {
        let env = ModelsEnv::new().await;
        let response = env
            .put(body(json!({"extra": [without(coder(), "api_key")]})))
            .await;
        assert_eq!(response.code(), 422);
        assert!(
            response.json()["detail"]
                .as_str()
                .unwrap()
                .contains("API key"),
            "{}",
            response.text()
        );
        let bad = env
            .put(body(json!({"rules": [{"name": "x", "target": "ghost"}]})))
            .await;
        assert_eq!(bad.code(), 422);
        assert!(
            bad.json()["detail"]
                .as_str()
                .unwrap()
                .contains("unknown model"),
            "{}",
            bad.text()
        );
    });
}

fn route(cloud_from: &str, complexity: Complexity) -> Locality {
    let stored = StoredModels::from_value(json!({
        "local": local(), "cloud_enabled": true, "cloud": cloud(), "cloud_from": cloud_from,
    }))
    .unwrap();
    let analysis = RequestAnalysis {
        contains_personal_data: false,
        personal_data_types: vec![],
        personal_data_values: vec![],
        complexity,
        task_type: TaskType::General,
        reason: "test".into(),
        usage: None,
    };
    RuleEngine::new(to_routing(&stored))
        .decide(&analysis, Selection::Auto, None, 0)
        .unwrap()
        .provider
        .locality
}

#[test]
fn cloud_from_complex_keeps_moderate_requests_local() {
    run(async {
        assert_eq!(route("moderate", Complexity::Moderate), Locality::Cloud);
        assert_eq!(route("complex", Complexity::Moderate), Locality::Local);
        assert_eq!(route("complex", Complexity::Complex), Locality::Cloud);

        let env = ModelsEnv::new().await;
        let saved = env
            .put(body(
                json!({"cloud_enabled": true, "cloud": cloud(), "cloud_from": "complex"}),
            ))
            .await;
        assert_eq!(saved.code(), 200, "{}", saved.text());
        assert_eq!(env.get().await.json()["config"]["cloud_from"], "complex");
    });
}

#[test]
fn thinking_settings_are_saved_per_model_and_reach_the_routing() {
    run(async {
        let env = ModelsEnv::new().await;

        let saved = env
            .put(body(json!({
                "cloud_enabled": true,
                "cloud": merged(cloud(), json!({"reasoning": {"level": "high"}})),
                "local": merged(local(), json!({"reasoning": {"level": "off"}})),
                "show_thinking": false,
            })))
            .await;

        assert_eq!(saved.code(), 200, "{}", saved.text());
        let view = env.get().await.json()["config"].clone();
        assert_eq!(view["local"]["reasoning"]["level"], "off");
        assert_eq!(view["show_thinking"], false);
        assert_eq!(view["cloud"]["reasoning"]["level"], "high");
        let gateway = env.env.state.gateway().await.unwrap();
        let routing = gateway.engine().config();
        assert!(!routing.show_thinking);
        assert_eq!(routing.providers[0].models[0].reasoning.level, Level::Off);

        let again = env
            .put(body(json!({"local": merged(local(), json!({"alias": "House"})), "show_thinking": false})))
            .await;
        assert_eq!(again.json()["config"]["local"]["reasoning"]["level"], "off");

        let bad = env
            .put(body(
                json!({"local": merged(local(), json!({"reasoning": {"level": "extreme"}}))}),
            ))
            .await;
        assert_eq!(bad.code(), 422);
        let _ = Method::GET;
    });
}
