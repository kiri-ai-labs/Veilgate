mod common;

use common::{Env, Reply, run};
use serde_json::{Value, json};

const TEXT: &str = "please design a system and email alex@example.com or call 0912-345-678";

fn messages() -> Value {
    json!([{"role": "user", "content": TEXT}])
}

fn sent(env: &Env) -> String {
    let last = env.cloud.messages(env.cloud.calls().len() - 1);
    last.as_array()
        .unwrap()
        .iter()
        .map(|m| m["content"].as_str().unwrap_or_default().to_string())
        .collect::<Vec<_>>()
        .join(" ")
}

async fn choose(env: &Env, token: &str, off: Value) -> Reply {
    env.user_put("/v1/veilgate/privacy/redaction", token, json!({"off": off}))
        .await
}

#[test]
fn everything_is_redacted_until_an_account_switches_a_type_off() {
    run(async {
        let env = Env::new().await;
        let alice = env.token("alice").await;
        let bob = env.token("bob").await;

        let shown = env
            .user_get("/v1/veilgate/privacy/redaction", &alice)
            .await
            .json();
        assert_eq!(shown["off"], json!([]));
        let types = shown["types"].to_string();
        assert!(types.contains("email") && types.contains("other"));

        let chat = |token: String| {
            let env = &env;
            async move {
                env.chat(Some(&token), json!({"messages": messages()}))
                    .await
                    .code()
            }
        };
        assert_eq!(chat(alice.clone()).await, 200);
        let text = sent(&env);
        assert!(
            !text.contains("alex@example.com") && !text.contains("0912-345-678"),
            "{text}"
        );

        assert_eq!(
            choose(&env, &alice, json!(["email"])).await.json()["off"],
            json!(["email"])
        );
        assert_eq!(chat(alice.clone()).await, 200);
        let text = sent(&env);
        assert!(
            text.contains("alex@example.com") && !text.contains("0912-345-678"),
            "{text}"
        );

        assert_eq!(chat(bob).await, 200);
        assert!(!sent(&env).contains("alex@example.com"));

        assert_eq!(choose(&env, &alice, json!(["nonsense"])).await.code(), 422);
        assert_eq!(env.get("/v1/veilgate/privacy/redaction").await.code(), 401);
    });
}

#[test]
fn the_result_lists_what_was_replaced() {
    run(async {
        let env = Env::new().await;
        let alice = env.token("alice").await;

        let routing = env
            .chat(Some(&alice), json!({"messages": messages()}))
            .await
            .json()["routing"]
            .clone();

        let redactions = routing["redactions"].as_array().unwrap();
        let kinds: Vec<&str> = redactions
            .iter()
            .map(|r| r["type"].as_str().unwrap())
            .collect();
        assert!(
            kinds.contains(&"email") && kinds.contains(&"taiwan_mobile"),
            "{kinds:?}"
        );
        let email = redactions.iter().find(|r| r["type"] == "email").unwrap();
        assert_eq!(email["value"], "alex@example.com");
        assert!(
            email["placeholder"]
                .as_str()
                .unwrap()
                .starts_with("[EMAIL_")
        );
        assert_eq!(routing["redacted_values"], redactions.len());
    });
}

#[test]
fn api_keys_have_their_own_choice_and_do_not_echo_values() {
    run(async {
        let env = Env::new().await;
        let alice = env.token("alice").await;
        let created = env
            .user_post("/v1/veilgate/keys", &alice, json!({"name": "app"}))
            .await
            .json();
        let key = created["key"].as_str().unwrap().to_string();
        assert_eq!(created["redact_off"], json!([]));

        let ask = || {
            let (env, key) = (&env, key.clone());
            async move {
                let response = env
                    .user_post(
                        "/v1/chat/completions",
                        &key,
                        json!({"model": "auto", "messages": messages()}),
                    )
                    .await;
                assert_eq!(response.code(), 200, "{}", response.text());
                response.json()
            }
        };
        let reply = ask().await;
        assert!(!sent(&env).contains("alex@example.com"));
        let redactions = reply["veilgate"]["routing"]["redactions"]
            .as_array()
            .unwrap();
        assert!(!redactions.is_empty() && redactions.iter().all(|r| r.get("value").is_none()));

        let id = created["id"].as_str().unwrap();
        let changed = env
            .user_put(
                &format!("/v1/veilgate/keys/{id}/redaction"),
                &alice,
                json!({"off": ["email"]}),
            )
            .await;
        assert_eq!(changed.json()["off"], json!(["email"]));
        ask().await;
        assert!(sent(&env).contains("alex@example.com"));
        let listed = env.user_get("/v1/veilgate/keys", &alice).await.json();
        assert_eq!(listed["data"][0]["redact_off"], json!(["email"]));
        let missing = env
            .user_put(
                "/v1/veilgate/keys/key_missing/redaction",
                &alice,
                json!({"off": []}),
            )
            .await;
        assert_eq!(missing.code(), 404);
    });
}
