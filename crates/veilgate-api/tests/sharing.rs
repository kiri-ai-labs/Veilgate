mod common;

use axum::http::Method;
use common::{Env, run};
use serde_json::{Value, json};

fn conversation(id: &str, text: &str) -> Value {
    json!({
        "id": id,
        "title": format!("About {text}"),
        "updatedAt": 1,
        "turns": [{"id": "t1", "user": text}],
    })
}

fn answered(id: &str, answer: &str) -> Value {
    let mut item = conversation(id, "hello");
    item["memory"] = json!({"text": "private summary"});
    item["turns"][0]["result"] = json!({
        "content": answer,
        "model": "local-model",
        "provider": "local",
        "routing": {"complexity": "simple", "personal_data_types": ["email"]},
    });
    item
}

async fn listing(env: &Env, token: &str) -> Value {
    let response = env.user_get("/v1/veilgate/conversations", token).await;
    assert_eq!(response.code(), 200, "{}", response.text());
    response.json()
}

async fn chat_ids(env: &Env, token: &str) -> Vec<String> {
    listing(env, token).await["ids"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect()
}

async fn sync(env: &Env, token: &str, body: Value) -> common::Reply {
    env.user_post("/v1/veilgate/conversations/sync", token, body)
        .await
}

#[test]
fn share_links_show_a_snapshot() {
    run(async {
        let env = Env::new().await;
        let alice = env.token("alice").await;
        let bob = env.token("bob").await;
        let created = env
            .user_post(
                "/v1/veilgate/shares",
                &alice,
                json!({"conversation": answered("c1", "hi there")}),
            )
            .await;
        assert_eq!(created.code(), 200, "{}", created.text());
        let share_id = created.json()["id"].as_str().unwrap().to_string();
        assert_eq!(created.json()["visibility"], "accounts");
        let path = format!("/v1/veilgate/shares/{share_id}");

        assert_eq!(env.get(&path).await.code(), 401);
        let view = env.user_get(&path, &bob).await.json();
        assert_eq!(view["owner"], "alice");
        assert_eq!(view["is_owner"], false);
        assert_eq!(
            view["turns"],
            json!([{
                "id": "t1",
                "user": "hello",
                "author": null,
                "answer": "hi there",
                "model": "local-model",
                "provider": "local",
                "stopped": false,
            }])
        );
        let text = view.to_string();
        assert!(!text.contains("private summary") && !text.contains("personal_data_types"));

        let again = env
            .user_post(
                "/v1/veilgate/shares",
                &alice,
                json!({"conversation": answered("c1", "updated"), "visibility": "public"}),
            )
            .await;
        assert_eq!(again.json()["id"], share_id);
        assert_eq!(env.get(&path).await.json()["turns"][0]["answer"], "updated");

        let mine = env.user_get("/v1/veilgate/shares", &alice).await.json()["data"].clone();
        let conversations: Vec<_> = mine
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["conversation_id"].clone())
            .collect();
        assert_eq!(conversations, [json!("c1")]);
        assert_eq!(env.user_delete(&path, &bob).await.code(), 404);
        assert_eq!(env.user_delete(&path, &alice).await.code(), 204);
        assert_eq!(env.get(&path).await.code(), 404);
    });
}

async fn shared_chat(env: &Env, owner: &str, members: Value) -> String {
    let created = env
        .user_post(
            "/v1/veilgate/shared-chats",
            owner,
            json!({"conversation": answered("c1", "hi there"), "members": members}),
        )
        .await;
    assert_eq!(created.code(), 201, "{}", created.text());
    created.json()["id"].as_str().unwrap().to_string()
}

async fn chat(env: &Env, token: &str, chat_id: &str) -> Value {
    listing(env, token).await["conversations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == chat_id)
        .unwrap()
        .clone()
}

fn turn_ids(chat: &Value) -> Vec<Value> {
    chat["turns"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["id"].clone())
        .collect()
}

#[test]
fn shared_chats_merge_members_turns() {
    run(async {
        let env = Env::new().await;
        let alice = env.token("alice").await;
        let bob = env.token("bob").await;
        let carol = env.token("carol").await;
        let chat_id = shared_chat(&env, &alice, json!(["bob"])).await;

        let seen = chat(&env, &bob, &chat_id).await;
        assert_eq!(
            seen["shared"],
            json!({"owner": "alice", "members": ["alice", "bob"], "role": "member"})
        );
        assert!(!chat_ids(&env, &carol).await.contains(&chat_id));

        let alice_copy = chat(&env, &alice, &chat_id).await;
        for (token, copy, turn) in [(&alice, alice_copy, "a2"), (&bob, seen.clone(), "b2")] {
            let mut added = copy.clone();
            added["turns"]
                .as_array_mut()
                .unwrap()
                .push(json!({"id": turn, "user": turn}));
            assert_eq!(
                sync(&env, token, json!({"save": [added]})).await.code(),
                200
            );
        }
        let merged = chat(&env, &alice, &chat_id).await;
        assert_eq!(turn_ids(&merged), [json!("t1"), json!("a2"), json!("b2")]);

        let mut stale = seen.clone();
        stale["turns"] = json!([{"id": "t1", "user": "hello"}]);
        sync(
            &env,
            &bob,
            json!({"save": [stale], "removed_turns": {chat_id.clone(): ["a2"]}}),
        )
        .await;
        let after = chat(&env, &alice, &chat_id).await;
        assert_eq!(turn_ids(&after), [json!("t1"), json!("b2")]);
        assert_eq!(after["turns"][0]["result"]["content"], "hi there");

        assert_eq!(
            sync(&env, &carol, json!({"save": [seen]})).await.code(),
            403
        );
    });
}

#[test]
fn shared_chat_members_and_leaving() {
    run(async {
        let env = Env::new().await;
        let alice = env.token("alice").await;
        let bob = env.token("bob").await;
        let carol = env.token("carol").await;
        let chat_id = shared_chat(&env, &alice, json!(["bob"])).await;
        let path = format!("/v1/veilgate/shared-chats/{chat_id}");

        let patch = |token: String, body: Value| {
            let (env, path) = (&env, path.clone());
            async move { env.as_user(Method::PATCH, &path, &token, Some(body)).await }
        };
        assert_eq!(
            patch(bob.clone(), json!({"add": ["carol"]})).await.code(),
            403
        );
        assert_eq!(
            patch(alice.clone(), json!({"add": ["carol"]})).await.code(),
            200
        );
        assert!(chat_ids(&env, &carol).await.contains(&chat_id));
        assert_eq!(
            patch(alice.clone(), json!({"add": ["nobody"]}))
                .await
                .code(),
            404
        );

        sync(&env, &bob, json!({"delete": [chat_id.clone()]})).await;
        assert!(!chat_ids(&env, &bob).await.contains(&chat_id));
        assert_eq!(
            chat(&env, &alice, &chat_id).await["shared"]["members"],
            json!(["alice", "carol"])
        );

        assert_eq!(
            env.user_delete(&path, &alice).await.json(),
            json!({"status": "deleted"})
        );
        assert!(!chat_ids(&env, &carol).await.contains(&chat_id));
    });
}
