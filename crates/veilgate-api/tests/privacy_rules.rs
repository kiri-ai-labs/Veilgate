mod common;

use common::{Env, blank_env, run};
use serde_json::{Value, json};
use veilgate_privacy::pii::{find_personal_data, set_custom_finder};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

const ANALYSIS: &str = r#"{"contains_personal_data": false, "personal_data_types": [], "personal_data_values": [], "complexity": "complex", "task_type": "general", "reason": "x"}"#;

fn rule(extra: Value) -> Value {
    let mut base = json!({"name": "Project", "kind": "keyword", "pattern": "Falcon"});
    for (k, v) in extra.as_object().unwrap() {
        base[k] = v.clone();
    }
    base
}

async fn model_server() -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(|request: &Request| {
            let body: Value = serde_json::from_slice(&request.body).unwrap();
            let messages = body["messages"].as_array().unwrap();
            let text = if messages[0]["content"]
                .as_str()
                .unwrap_or_default()
                .contains("request analysis component")
            {
                ANALYSIS.to_string()
            } else {
                format!("Falcon plan: {}", messages.last().unwrap()["content"].as_str().unwrap_or_default())
            };
            ResponseTemplate::new(200).set_body_json(json!({
                "id": "x", "object": "chat.completion", "created": 0, "model": "m",
                "choices": [{"index": 0, "message": {"role": "assistant", "content": text}, "finish_reason": "stop"}],
            }))
        })
        .mount(&server)
        .await;
    server
}

struct PrivacyEnv {
    env: Env,
    admin: String,
    local: MockServer,
    cloud: MockServer,
}

impl PrivacyEnv {
    async fn new() -> Self {
        let env = blank_env(|_| {}).await;
        let admin = env.token("alice").await;
        let (local, cloud) = (model_server().await, model_server().await);
        let saved = env
            .user_put(
                "/v1/veilgate/models",
                &admin,
                json!({
                    "cloud_enabled": true,
                    "local": {"base_url": format!("{}/v1", local.uri()), "model": "qwen3:8b"},
                    "cloud": {"base_url": format!("{}/v1", cloud.uri()), "api_key": "sk-test-1234567890", "model": "big"},
                }),
            )
            .await;
        assert_eq!(saved.code(), 200, "{}", saved.text());
        Self {
            env,
            admin,
            local,
            cloud,
        }
    }

    async fn save(&self, privacy: Value) -> common::Reply {
        self.env
            .user_put("/v1/veilgate/privacy", &self.admin, privacy)
            .await
    }

    async fn ask(&self, text: &str) -> Value {
        let reply = self
            .env
            .chat(
                Some(&self.admin),
                json!({"messages": [{"role": "user", "content": text}]}),
            )
            .await;
        assert_eq!(reply.code(), 200, "{}", reply.text());
        reply.json()
    }

    async fn cloud_sent(&self) -> String {
        let requests = self.cloud.received_requests().await.unwrap();
        let body: Value = serde_json::from_slice(&requests.last().unwrap().body).unwrap();
        body["messages"].to_string()
    }

    fn finish(self) {
        set_custom_finder(None, Vec::new());
        let _ = (&self.local,);
    }
}

#[test]
fn custom_terms_never_reach_the_cloud_and_come_back_in_the_reply() {
    run(async {
        let env = PrivacyEnv::new().await;
        assert_eq!(
            env.save(json!({"rules": [rule(json!({}))]})).await.code(),
            200
        );
        let reply = env.ask("Compare the Falcon rollout architecture").await;
        let sent = env.cloud_sent().await;
        assert!(
            !sent.contains("Falcon") && sent.contains("[PROJECT_1]"),
            "{sent}"
        );
        assert!(
            reply["content"]
                .as_str()
                .unwrap()
                .contains("Falcon rollout architecture"),
            "{reply}"
        );
        env.finish();
    });
}

#[test]
fn keep_local_rules_stay_on_the_local_model() {
    run(async {
        let env = PrivacyEnv::new().await;
        env.save(json!({"rules": [rule(json!({"keep_local": true}))]}))
            .await;
        let falcon = env.ask("Compare the Falcon rollout architecture").await;
        assert_eq!(falcon["provider"], "local");
        assert_eq!(falcon["routing"]["rule"], "privacy.never_cloud");
        let email = env.ask("Compare the mail architecture for a@b.co").await;
        assert_eq!(email["provider"], "cloud");
        assert!(!env.cloud_sent().await.contains("a@b.co"));
        let plain = env.ask("Compare the rollout architecture").await;
        assert_eq!(plain["provider"], "cloud");
        env.finish();
    });
}

#[test]
fn try_it_previews_without_saving() {
    run(async {
        let env = PrivacyEnv::new().await;
        let preview = env
            .env
            .user_post(
                "/v1/veilgate/privacy/test",
                &env.admin,
                json!({"text": "Falcon ships to a@b.co", "settings": {"rules": [rule(json!({"keep_local": true}))]}}),
            )
            .await
            .json();
        assert_eq!(preview["redacted"], "[PROJECT_1] ships to [EMAIL_1]");
        assert_eq!(preview["keeps_local"], json!(["custom:project"]));
        assert!(find_personal_data("Falcon", &Default::default()).is_empty());
        env.finish();
    });
}

#[test]
fn try_it_never_changes_what_other_requests_detect() {
    run(async {
        let env = PrivacyEnv::new().await;
        env.save(json!({"rules": [rule(json!({}))]})).await;
        let preview = env
            .env
            .user_post(
                "/v1/veilgate/privacy/test",
                &env.admin,
                json!({"text": "Osprey ships", "settings": {"rules": [rule(json!({"name": "Bird", "pattern": "Osprey"}))]}}),
            )
            .await
            .json();
        assert_eq!(preview["redacted"], "[BIRD_1] ships");
        let found: Vec<String> = find_personal_data("Falcon", &Default::default())
            .into_iter()
            .map(|m| m.value)
            .collect();
        assert_eq!(found, ["Falcon"]);
        env.finish();
    });
}

#[test]
fn only_administrators_manage_privacy() {
    run(async {
        let env = PrivacyEnv::new().await;
        let member = env.env.token("bob").await;
        assert_eq!(
            env.env
                .user_get("/v1/veilgate/privacy", &member)
                .await
                .code(),
            403
        );
        let view = env
            .env
            .user_get("/v1/veilgate/privacy", &env.admin)
            .await
            .json();
        assert_eq!(view, json!({"rules": []}));
        env.finish();
    });
}
