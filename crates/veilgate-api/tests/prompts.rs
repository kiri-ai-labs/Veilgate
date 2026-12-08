mod common;

use std::sync::Arc;

use common::{Env, run};
use regex::Regex;
use serde_json::{Value, json};
use veilgate_api::routes::prompts::DEFAULT_SYSTEM_PROMPT;
use veilgate_privacy::pii::{PersonalDataMatch, clear_registered_finders, register_finder};

const SYSTEM_PROMPT: &str = "Answer in Traditional Chinese.";
const INSTRUCTIONS: &str = "I am a nurse; keep answers short.";

fn question() -> Value {
    json!({"role": "user", "content": "please design a system"})
}

async fn set_prompts(env: &Env, token: &str) {
    let saved = env
        .user_put(
            "/v1/veilgate/system-prompt",
            token,
            json!({"text": SYSTEM_PROMPT}),
        )
        .await;
    assert_eq!(saved.code(), 200, "{}", saved.text());
    let saved = env
        .user_put(
            "/v1/veilgate/auth/me/instructions",
            token,
            json!({"text": format!("  {INSTRUCTIONS}\n")}),
        )
        .await;
    assert_eq!(saved.json(), json!({"text": INSTRUCTIONS}));
}

fn last_cloud_messages(env: &Env) -> Value {
    env.cloud.messages(env.cloud.calls().len() - 1)
}

fn system(env: &Env) -> String {
    let messages = last_cloud_messages(env);
    assert_eq!(messages[0]["role"], "system");
    messages[0]["content"].as_str().unwrap().to_string()
}

#[test]
fn the_default_system_prompt_names_the_assistant_kiri() {
    run(async {
        let env = Env::new().await;
        let alice = env.token("alice").await;

        assert_eq!(env.chat(Some(&alice), json!({})).await.code(), 200);
        assert_eq!(
            last_cloud_messages(&env),
            json!([{"role": "system", "content": DEFAULT_SYSTEM_PROMPT}, question()])
        );
        let shown = env
            .user_get("/v1/veilgate/system-prompt", &alice)
            .await
            .json();
        assert_eq!(
            shown,
            json!({"text": DEFAULT_SYSTEM_PROMPT, "default": DEFAULT_SYSTEM_PROMPT})
        );

        env.user_put("/v1/veilgate/system-prompt", &alice, json!({"text": ""}))
            .await;
        assert_eq!(env.chat(Some(&alice), json!({})).await.code(), 200);
        assert_eq!(last_cloud_messages(&env), json!([question()]));
    });
}

#[test]
fn prompts_stack_in_order_as_one_system_message() {
    run(async {
        let env = Env::new().await;
        let alice = env.token("alice").await;
        let bob = env.token("bob").await;
        set_prompts(&env, &alice).await;

        let memory = json!({"role": "system", "content": "Earlier: we discussed rotas."});
        let response = env
            .chat(
                Some(&alice),
                json!({"messages": [memory, question()], "conversation_prompt": " Use metric units. "}),
            )
            .await;
        assert_eq!(response.code(), 200, "{}", response.text());
        assert_eq!(
            last_cloud_messages(&env),
            json!([
                {
                    "role": "system",
                    "content": format!(
                        "{SYSTEM_PROMPT}\n\nThe user's custom instructions:\n{INSTRUCTIONS}\n\n\
                         Instructions for this conversation:\nUse metric units.\n\n\
                         Earlier: we discussed rotas."
                    ),
                },
                question(),
            ])
        );

        assert_eq!(env.chat(Some(&bob), json!({})).await.code(), 200);
        assert_eq!(
            last_cloud_messages(&env),
            json!([{"role": "system", "content": SYSTEM_PROMPT}, question()])
        );
    });
}

#[test]
fn api_keys_get_only_the_system_prompt() {
    run(async {
        let env = Env::new().await;
        let alice = env.token("alice").await;
        set_prompts(&env, &alice).await;
        let key = env
            .user_post("/v1/veilgate/keys", &alice, json!({"name": "app"}))
            .await
            .json()["key"]
            .as_str()
            .unwrap()
            .to_string();

        let response = env
            .user_post(
                "/v1/chat/completions",
                &key,
                json!({"model": "auto", "messages": [question()]}),
            )
            .await;

        assert_eq!(response.code(), 200, "{}", response.text());
        assert_eq!(
            last_cloud_messages(&env)[0],
            json!({"role": "system", "content": SYSTEM_PROMPT})
        );
    });
}

#[test]
fn personal_data_in_instructions_is_redacted_like_any_text() {
    run(async {
        let env = Env::new().await;
        let alice = env.token("alice").await;
        env.user_put(
            "/v1/veilgate/auth/me/instructions",
            &alice,
            json!({"text": "Reply to alex@example.com"}),
        )
        .await;

        assert_eq!(env.chat(Some(&alice), json!({})).await.code(), 200);
        let sent = system(&env);
        assert!(
            !sent.contains("alex@example.com") && sent.contains("[EMAIL_1]"),
            "{sent}"
        );
    });
}

#[test]
fn instructions_are_encrypted() {
    run(async {
        let env = Env::new().await;
        let alice = env.token("alice").await;
        let bob = env.token("bob").await;
        set_prompts(&env, &alice).await;

        let dump = env.store.dump_text().await;
        assert!(dump.iter().any(|v| v.starts_with("enc:v1:")));
        assert!(dump.iter().all(|v| !v.contains("nurse")));
        let me = "/v1/veilgate/auth/me/instructions";
        assert_eq!(
            env.user_get(me, &alice).await.json(),
            json!({"text": INSTRUCTIONS})
        );
        assert_eq!(env.user_get(me, &bob).await.json(), json!({"text": ""}));
        assert_eq!(env.get(me).await.code(), 401);
        assert!(
            env.user_get("/v1/veilgate/auth/me", &alice)
                .await
                .json()
                .get("instructions")
                .is_none()
        );
    });
}

#[test]
fn only_administrators_set_the_system_prompt() {
    run(async {
        let env = Env::new().await;
        let alice = env.token("alice").await;
        let bob = env.token("bob").await;
        let url = "/v1/veilgate/system-prompt";

        assert_eq!(
            env.user_put(url, &bob, json!({"text": "x"})).await.code(),
            403
        );
        assert_eq!(env.user_get(url, &bob).await.code(), 403);
        let too_long = json!({"text": "x".repeat(8001)});
        assert_eq!(env.user_put(url, &alice, too_long).await.code(), 422);

        env.user_put(url, &alice, json!({"text": SYSTEM_PROMPT}))
            .await;
        assert_eq!(
            env.user_get(url, &alice).await.json()["text"],
            SYSTEM_PROMPT
        );
        let details: Vec<Value> = env
            .store
            .audit_entries(None, 1000)
            .await
            .unwrap()
            .into_iter()
            .filter(|e| e.event == "system_prompt_updated")
            .map(|e| e.detail)
            .collect();
        assert_eq!(details.len(), 1);
        assert_eq!(details[0]["characters"], 30, "{}", details[0]);
        assert!(!details[0].to_string().contains("Chinese"));
    });
}

fn finder(pattern: &'static str) -> veilgate_privacy::pii::Finder {
    let re = Regex::new(pattern).unwrap();
    Arc::new(move |text: &str| {
        re.find_iter(text)
            .map(|m| {
                PersonalDataMatch::new("person_name", "PERSON_NAME", m.start(), m.end(), m.as_str())
            })
            .collect()
    })
}

#[test]
fn name_recognition_does_not_mask_words_in_the_system_prompt() {
    run(async {
        register_finder(
            finder("Personality|Gateway|Alex"),
            vec!["person_name".to_string()],
        );
        let env = Env::new().await;
        let alice = env.token("alice").await;
        env.user_put(
            "/v1/veilgate/system-prompt",
            &alice,
            json!({"text": "# Personality\nYou are the Gateway assistant."}),
        )
        .await;

        let response = env
            .chat(
                Some(&alice),
                json!({"messages": [{"role": "user", "content": "please design a system for Alex"}]}),
            )
            .await;

        assert_eq!(response.code(), 200, "{}", response.text());
        let sent = last_cloud_messages(&env);
        let sent = sent.as_array().unwrap();
        let system: Vec<String> = sent
            .iter()
            .filter(|m| m["role"] == "system")
            .map(|m| m["content"].to_string())
            .collect();
        let system = system.join(" ");
        let user = sent.iter().find(|m| m["role"] == "user").unwrap()["content"]
            .as_str()
            .unwrap();
        assert!(
            system.contains("# Personality") && system.contains("Gateway assistant"),
            "{system}"
        );
        assert!(
            !user.contains("Alex") && user.contains("[PERSON_NAME_"),
            "{user}"
        );
        clear_registered_finders();
    });
}

#[test]
fn words_the_system_prompt_uses_are_not_taken_for_names_in_history() {
    run(async {
        register_finder(finder("Gateway|Alex"), vec!["person_name".to_string()]);
        let env = Env::new().await;
        let alice = env.token("alice").await;
        env.user_put(
            "/v1/veilgate/system-prompt",
            &alice,
            json!({"text": "You are Kiri of the Gateway."}),
        )
        .await;
        let history = json!([
            {"role": "user", "content": "who are you"},
            {"role": "assistant", "content": "I live in the Gateway."},
            {"role": "user", "content": "please design a system for Alex"},
        ]);

        assert_eq!(
            env.chat(Some(&alice), json!({"messages": history}))
                .await
                .code(),
            200
        );

        let sent: Vec<String> = last_cloud_messages(&env)
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["content"].as_str().unwrap_or_default().to_string())
            .collect();
        let sent = sent.join(" ");
        assert!(sent.contains("I live in the Gateway."), "{sent}");
        assert!(
            !sent.contains("Alex") && sent.contains("[PERSON_NAME_1]"),
            "{sent}"
        );
        clear_registered_finders();
    });
}
