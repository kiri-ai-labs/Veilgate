mod common;

use common::*;
use serde_json::{Value, json};

fn events(text: &str) -> (Vec<Value>, bool) {
    let mut chunks = Vec::new();
    let mut done = false;
    for line in text.lines() {
        let Some(data) = line.strip_prefix("data: ") else {
            continue;
        };
        if data == "[DONE]" {
            done = true;
        } else {
            chunks.push(serde_json::from_str(data).unwrap());
        }
    }
    (chunks, done)
}

fn content(chunks: &[Value]) -> String {
    chunks
        .iter()
        .filter_map(|c| c["choices"][0]["delta"]["content"].as_str())
        .collect()
}

async fn stream(stack: &Stack, text: &str) -> reqwest::Response {
    let mut body = user(text);
    body["stream"] = json!(true);
    stack.chat(None, body).await
}

#[tokio::test]
async fn the_answer_streams_as_chunks_and_ends_with_done() {
    let stack = Stack::start().await;
    mount_analysis(&stack.local, "simple").await;
    mount_stream(&stack.local, &["Hel", "lo ", "world"]).await;

    let response = stream(&stack, "hi").await;

    assert_eq!(response.status(), 200);
    assert!(
        response.headers()["content-type"]
            .to_str()
            .unwrap()
            .starts_with("text/event-stream")
    );
    let (chunks, done) = events(&response.text().await.unwrap());
    assert!(done);
    assert_eq!(content(&chunks), "Hello world");
    assert_eq!(
        chunks.last().unwrap()["choices"][0]["finish_reason"],
        "stop"
    );
    assert!(
        chunks
            .iter()
            .all(|c| c["object"] == "chat.completion.chunk")
    );
}

#[tokio::test]
async fn placeholders_split_across_chunks_are_restored_before_the_client_sees_them() {
    let stack = Stack::start().await;
    mount_analysis(&stack.local, "simple").await;
    mount_stream(&stack.local, &["Mail [EM", "AIL_", "1] now"]).await;

    let response = stream(&stack, "write to alex@example.com").await;

    let (chunks, done) = events(&response.text().await.unwrap());
    assert!(done);
    assert_eq!(content(&chunks), "Mail alex@example.com now");
    for chunk in &chunks {
        if let Some(text) = chunk["choices"][0]["delta"]["content"].as_str() {
            assert!(!text.contains('['), "{text}");
        }
    }
}

#[tokio::test]
async fn the_model_is_asked_to_stream() {
    let stack = Stack::start().await;
    mount_analysis(&stack.local, "simple").await;
    mount_stream(&stack.local, &["ok"]).await;

    stream(&stack, "hi").await.text().await.unwrap();

    assert_eq!(generations(&stack.local).await[0]["stream"], true);
}

#[tokio::test]
async fn a_failure_before_the_first_chunk_is_a_normal_error_response() {
    let stack = Stack::start().await;
    mount_analysis(&stack.local, "simple").await;
    mount_status(&stack.local, 400, json!({"error": {"message": "nope"}})).await;

    let response = stream(&stack, "hi").await;

    assert_eq!(response.status(), 502);
}
