mod common;

use common::*;
use serde_json::{Value, json};

#[tokio::test]
async fn the_gateway_key_is_required_and_rejected_requests_reach_no_model() {
    let stack = Stack::with(&[("GATEWAY_API_KEY", "gw-secret")]).await;
    mount_analysis(&stack.local, "simple").await;
    mount_answer(&stack.local, "hello").await;

    assert_eq!(stack.chat(None, user("hi")).await.status(), 401);
    assert_eq!(stack.chat(Some("wrong"), user("hi")).await.status(), 401);
    assert!(received(&stack.local).await.is_empty());

    let ok = stack.chat(Some("gw-secret"), user("hi")).await;
    assert_eq!(ok.status(), 200);
    let body: Value = ok.json().await.unwrap();
    assert_eq!(body["choices"][0]["message"]["content"], "hello");
}

#[tokio::test]
async fn keys_made_by_the_admin_work_until_they_are_revoked() {
    let stack = Stack::with(&[("ADMIN_API_KEY", "admin-secret")]).await;
    mount_analysis(&stack.local, "simple").await;
    mount_answer(&stack.local, "hello").await;

    let denied = stack
        .http
        .post(stack.url("/v1/veilgate/keys"))
        .json(&json!({"name": "team"}))
        .send()
        .await
        .unwrap();
    assert_eq!(denied.status(), 401);

    let created: Value = stack
        .http
        .post(stack.url("/v1/veilgate/keys"))
        .header("x-api-key", "admin-secret")
        .json(&json!({"name": "team"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let key = created["key"].as_str().unwrap().to_string();
    let id = created["id"].as_str().unwrap().to_string();
    assert!(key.starts_with("ugk_"));

    assert_eq!(stack.chat(None, user("hi")).await.status(), 401);
    assert_eq!(stack.chat(Some(&key), user("hi")).await.status(), 200);

    let revoked = stack
        .http
        .delete(stack.url(&format!("/v1/veilgate/keys/{id}")))
        .header("x-api-key", "admin-secret")
        .send()
        .await
        .unwrap();
    assert!(revoked.status().is_success(), "{}", revoked.status());
    assert_eq!(stack.chat(Some(&key), user("hi")).await.status(), 401);
}

#[tokio::test]
async fn accounts_get_a_session_token_that_opens_their_own_pages() {
    let stack = Stack::start().await;
    let registered = stack
        .http
        .post(stack.url("/v1/veilgate/auth/register"))
        .json(&json!({"username": "alice", "password": "correct horse"}))
        .send()
        .await
        .unwrap();
    assert_eq!(registered.status(), 201);
    let token = registered.json::<Value>().await.unwrap()["token"]
        .as_str()
        .unwrap()
        .to_string();

    let login = stack
        .http
        .post(stack.url("/v1/veilgate/auth/login"))
        .json(&json!({"username": "alice", "password": "wrong password"}))
        .send()
        .await
        .unwrap();
    assert_eq!(login.status(), 401);

    let me = stack
        .http
        .get(stack.url("/v1/veilgate/auth/me"))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    assert_eq!(me.status(), 200);
    assert_eq!(me.json::<Value>().await.unwrap()["username"], "alice");
    let anonymous = stack
        .http
        .get(stack.url("/v1/veilgate/auth/me"))
        .send()
        .await
        .unwrap();
    assert_eq!(anonymous.status(), 401);
}
