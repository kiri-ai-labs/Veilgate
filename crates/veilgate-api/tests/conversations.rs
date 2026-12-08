mod common;

use common::{Env, PASSWORD, Reply, run};
use rand::RngCore;
use serde_json::{Value, json};

pub fn conversation(id: &str, text: &str) -> Value {
    json!({
        "id": id,
        "title": format!("About {text}"),
        "updatedAt": 1,
        "turns": [{"id": "t1", "user": text}],
    })
}

fn with(mut value: Value, key: &str, extra: Value) -> Value {
    value[key] = extra;
    value
}

async fn sync(env: &Env, token: &str, body: Value) -> Reply {
    env.user_post("/v1/veilgate/conversations/sync", token, body)
        .await
}

async fn listing(env: &Env, token: &str, query: &str) -> Value {
    let path = if query.is_empty() {
        "/v1/veilgate/conversations".to_string()
    } else {
        format!("/v1/veilgate/conversations?{query}")
    };
    let response = env.user_get(&path, token).await;
    assert_eq!(response.code(), 200, "{}", response.text());
    response.json()
}

fn ids(value: &Value) -> Vec<String> {
    value["ids"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect()
}

#[test]
fn conversations_sync_across_sessions() {
    run(async {
        let env = Env::new().await;
        let laptop = env.token("alice").await;
        let phone = env.login("alice", PASSWORD).await.json()["token"]
            .as_str()
            .unwrap()
            .to_string();

        let saved = sync(
            &env,
            &laptop,
            json!({"save": [with(conversation("c1", "hello"), "memory", json!({"text": "likes tea"}))]}),
        )
        .await;
        assert_eq!(saved.code(), 200, "{}", saved.text());
        let first = listing(&env, &phone, "").await;
        assert_eq!(ids(&first), ["c1"]);
        assert_eq!(
            first["conversations"][0]["memory"],
            json!({"text": "likes tea"})
        );
        assert_eq!(first["unreadable"], 0);

        let since = first["server_time"].as_f64().unwrap();
        let q = format!("since={since:?}");
        assert_eq!(listing(&env, &phone, &q).await["conversations"], json!([]));
        sync(&env, &phone, json!({"save": [conversation("c2", "phone")]})).await;
        let later = listing(&env, &laptop, &q).await;
        let changed: Vec<_> = later["conversations"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["id"].clone())
            .collect();
        assert_eq!(changed, [json!("c2")]);
        let mut all = ids(&later);
        all.sort();
        assert_eq!(all, ["c1", "c2"]);

        sync(
            &env,
            &laptop,
            json!({"save": [conversation("c1", "edited")], "delete": ["c2"]}),
        )
        .await;
        let final_ = listing(&env, &phone, "").await;
        assert_eq!(ids(&final_), ["c1"]);
        assert_eq!(final_["conversations"][0]["turns"][0]["user"], "edited");
    });
}

#[test]
fn conversations_are_private_and_encrypted() {
    run(async {
        let env = Env::new().await;
        let alice = env.token("alice").await;
        let bob = env.token("bob").await;
        sync(
            &env,
            &alice,
            json!({"save": [conversation("c1", "my card 4111 1111 1111 1111")]}),
        )
        .await;

        assert!(ids(&listing(&env, &bob, "").await).is_empty());
        sync(&env, &bob, json!({"delete": ["c1"]})).await;
        assert_eq!(ids(&listing(&env, &alice, "").await), ["c1"]);

        let dump = env.store.dump_text().await.join("\n");
        assert!(!dump.contains("4111") && !dump.contains("About"));
    });
}

#[test]
fn conversation_sync_needs_a_session() {
    run(async {
        let env = Env::new().await;
        env.token("alice").await;
        assert_eq!(env.get("/v1/veilgate/conversations").await.code(), 401);
        assert_eq!(
            env.user_get("/v1/veilgate/conversations", "ugk_not_a_session")
                .await
                .code(),
            401
        );
    });
}

#[test]
fn conversation_validation_and_limits() {
    run(async {
        let env = Env::with(|s| s.conversation_storage_mb = 0.001).await;
        let token = env.token("alice").await;
        assert_eq!(
            sync(
                &env,
                &token,
                json!({"save": [conversation("bad id!", "hello")]})
            )
            .await
            .code(),
            422
        );
        assert_eq!(
            sync(&env, &token, json!({"delete": ["../x"]})).await.code(),
            422
        );
        let big = conversation("big", &"x".repeat(5_100_000));
        assert_eq!(sync(&env, &token, json!({"save": [big]})).await.code(), 413);

        let mut random = [0u8; 2000];
        rand::rng().fill_bytes(&mut random);
        let text: String = random.iter().map(|b| format!("{b:02x}")).collect();
        let full = sync(&env, &token, json!({"save": [conversation("c1", &text)]})).await;
        assert_eq!(full.code(), 507);
        assert!(ids(&listing(&env, &token, "").await).is_empty());
        assert_eq!(
            sync(&env, &token, json!({"delete": ["c1"]})).await.code(),
            200
        );
    });
}

#[test]
fn deleting_an_account_deletes_its_conversations() {
    run(async {
        let env = Env::new().await;
        env.token("admin").await;
        let token = env.token("alice").await;
        sync(&env, &token, json!({"save": [conversation("c1", "hello")]})).await;
        let response = env
            .as_user(
                axum::http::Method::DELETE,
                "/v1/veilgate/auth/me",
                &token,
                Some(json!({"password": PASSWORD})),
            )
            .await;
        assert_eq!(response.code(), 204);
        assert_eq!(env.store.raw_count("conversations").await, 0);
    });
}

#[test]
fn unreadable_conversations_are_skipped() {
    run(async {
        let env = Env::new().await;
        let token = env.token("alice").await;
        sync(
            &env,
            &token,
            json!({"save": [conversation("c1", "hello"), conversation("c2", "hello")]}),
        )
        .await;
        env.store
            .raw_exec(
                "UPDATE conversations SET data = ? WHERE id = 'c2'",
                Some(b"garbage"),
            )
            .await;
        let result = listing(&env, &token, "").await;
        let listed: Vec<_> = result["conversations"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["id"].clone())
            .collect();
        assert_eq!(listed, [json!("c1")]);
        assert_eq!(result["unreadable"], 1);
    });
}
