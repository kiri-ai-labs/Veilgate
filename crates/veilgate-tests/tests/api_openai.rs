mod common;

use common::*;
use serde_json::{Value, json};

#[tokio::test]
async fn models_lists_the_automatic_route_and_the_configured_models() {
    let stack = Stack::start().await;

    let body: Value = stack
        .http
        .get(stack.url("/v1/models"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    assert_eq!(body["object"], "list");
    let ids: Vec<&str> = body["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap())
        .collect();
    assert!(ids.contains(&"veilgate-auto"), "{ids:?}");
    assert!(ids.contains(&"qwen") && ids.contains(&"pro"), "{ids:?}");
}

#[tokio::test]
async fn a_chat_completion_has_the_openai_shape_and_the_veilgate_headers() {
    let stack = Stack::start().await;
    mount_analysis(&stack.local, "simple").await;
    mount_answer(&stack.local, "Hello there").await;

    let response = stack.chat(None, user("hi")).await;

    assert_eq!(response.status(), 200);
    assert_eq!(response.headers()["x-veilgate-provider"], "local");
    let body: Value = response.json().await.unwrap();
    assert_eq!(body["object"], "chat.completion");
    assert_eq!(body["choices"][0]["message"]["role"], "assistant");
    assert_eq!(body["choices"][0]["message"]["content"], "Hello there");
    assert_eq!(body["choices"][0]["finish_reason"], "stop");
    assert!(body["id"].as_str().unwrap().starts_with("chatcmpl-"));
    assert_eq!(body["usage"]["total_tokens"], 7);
    assert_eq!(generations(&stack.local).await[0]["model"], "qwen");
}

#[tokio::test]
async fn personal_data_never_reaches_the_model_and_comes_back_in_the_answer() {
    let stack = Stack::start().await;
    mount_analysis(&stack.local, "simple").await;
    mount_answer(&stack.local, "I will write to [EMAIL_1] today").await;

    let response = stack.chat(None, user("Please mail alex@example.com")).await;

    let body: Value = response.json().await.unwrap();
    assert_eq!(
        body["choices"][0]["message"]["content"],
        "I will write to alex@example.com today"
    );
    for call in received(&stack.local).await {
        assert!(!call.to_string().contains("alex@example.com"), "{call}");
    }
    let sent = &generations(&stack.local).await[0];
    assert!(sent["messages"].to_string().contains("[EMAIL_1]"), "{sent}");
}

#[tokio::test]
async fn upstream_failures_become_a_502_that_does_not_echo_the_upstream() {
    let stack = Stack::start().await;
    mount_analysis(&stack.local, "simple").await;
    mount_status(
        &stack.local,
        400,
        json!({"error": {"message": "bad input"}}),
    )
    .await;

    let response = stack.chat(None, user("hi")).await;

    assert_eq!(response.status(), 502);
    let body: Value = response.json().await.unwrap();
    let message = body["error"]["message"].as_str().unwrap();
    assert_eq!(message, "Model provider request failed (HTTP 400)");
    assert!(!body.to_string().contains("bad input"));
}

#[tokio::test]
async fn an_invalid_request_is_a_validation_error() {
    let stack = Stack::start().await;

    let response = stack.chat(None, json!({"model": "veilgate-auto"})).await;

    assert_eq!(response.status(), 422);
    assert!(received(&stack.local).await.is_empty());
}
