mod common;

use common::*;
use serde_json::{Value, json};
use wiremock::matchers::{body_string_contains, method, path};
use wiremock::{Mock, ResponseTemplate};

use veilgate_tools::demo_server as demo;

async fn serve_demo() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, demo::app()).await.unwrap() });
    format!("http://127.0.0.1:{port}/mcp")
}

fn tool_call(name: &str, arguments: &str) -> Value {
    json!({
        "id": "cmpl", "object": "chat.completion", "created": 0, "model": "upstream",
        "choices": [{"index": 0, "finish_reason": "tool_calls", "message": {
            "role": "assistant", "content": null,
            "tool_calls": [{"id": "call_0", "type": "function",
                            "function": {"name": name, "arguments": arguments}}]}}],
        "usage": {"prompt_tokens": 5, "completion_tokens": 2, "total_tokens": 7},
    })
}

async fn register(stack: &Stack) -> String {
    let reply: Value = stack
        .http
        .post(stack.url("/v1/veilgate/auth/register"))
        .json(&json!({"username": "alice", "password": "correct horse"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    reply["token"].as_str().unwrap().to_string()
}

async fn post(stack: &Stack, token: &str, path: &str, body: Value) -> reqwest::Response {
    stack
        .http
        .post(stack.url(&format!("/v1/veilgate/{path}")))
        .bearer_auth(token)
        .json(&body)
        .send()
        .await
        .unwrap()
}

#[tokio::test]
async fn an_agent_runs_an_mcp_tool_and_the_model_gets_its_result() {
    let url = serve_demo().await;
    let stack = Stack::with(&[("TOOL_ALLOWED_HOSTS", "127.0.0.1,localhost")]).await;
    mount_analysis(&stack.local).await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(body_string_contains("\"role\":\"tool\""))
        .respond_with(ResponseTemplate::new(200).set_body_json(completion("It is 4.")))
        .with_priority(2)
        .mount(&stack.local)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(tool_call("demo__word_count", r#"{"text": "a b c d"}"#)),
        )
        .with_priority(5)
        .mount(&stack.local)
        .await;
    let alice = register(&stack).await;

    let server = post(
        &stack,
        &alice,
        "mcp-servers",
        json!({"name": "demo", "url": url}),
    )
    .await;
    assert_eq!(server.status(), 200, "{}", server.text().await.unwrap());
    let agent = post(
        &stack,
        &alice,
        "agents",
        json!({"name": "adder", "tools": ["demo"]}),
    )
    .await;
    assert_eq!(agent.status(), 200);

    let answer: Value = post(
        &stack,
        &alice,
        "chat",
        json!({"agent": "adder", "messages": [{"role": "user", "content": "count the words in: a b c d"}]}),
    )
    .await
    .json()
    .await
    .unwrap();

    assert_eq!(answer["content"], "It is 4.", "{answer}");
    assert_eq!(
        answer["routing"]["classification"]["requirements"],
        json!(["tool_execution"])
    );
    assert_eq!(
        answer["routing"]["candidate_assessments"][0]["status"],
        "unverified_capability"
    );
    let sent = generations(&stack.local).await;
    let tools: Vec<&str> = sent[0]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["function"]["name"].as_str().unwrap())
        .collect();
    assert!(tools.contains(&"demo__word_count"), "{tools:?}");
    let follow_up = sent.last().unwrap()["messages"].as_array().unwrap().clone();
    let result = follow_up.iter().find(|m| m["role"] == "tool").unwrap();
    assert_eq!(result["content"], "4");
}

#[tokio::test]
async fn a_tool_can_be_run_by_hand_and_an_unreachable_server_is_refused() {
    let url = serve_demo().await;
    let stack = Stack::with(&[("TOOL_ALLOWED_HOSTS", "127.0.0.1,localhost")]).await;
    let alice = register(&stack).await;
    post(
        &stack,
        &alice,
        "mcp-servers",
        json!({"name": "demo", "url": url}),
    )
    .await;

    let ran: Value = post(
        &stack,
        &alice,
        "tools/run",
        json!({"name": "demo__reverse_text", "arguments": {"text": "abc"}}),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(ran["ok"], true, "{ran}");
    assert_eq!(ran["result"], "cba");

    let refused = post(
        &stack,
        &alice,
        "mcp-servers",
        json!({"name": "ghost", "url": "http://127.0.0.1:9/mcp"}),
    )
    .await;
    assert!(refused.status().is_client_error(), "{}", refused.status());
}

#[tokio::test]
async fn failed_generation_after_a_ticket_update_does_not_replay_the_update() {
    use wiremock::MockServer;
    use wiremock::matchers::body_json;

    let service = MockServer::start().await;
    let stack = Stack::with_routing(&[("TOOL_ALLOWED_HOSTS", "127.0.0.1")], |local, cloud| {
        Some(json!({
            "providers": [
                {"name": "local", "locality": "local", "base_url": format!("{}/v1", local.uri()),
                 "models": [{"id": "qwen"}, {"id": "backup"}]},
                {"name": "cloud", "locality": "cloud", "base_url": format!("{}/v1", cloud.uri()),
                 "api_key": "cloud-secret", "models": [{"id": "pro"}]}
            ],
            "defaults": {"local": {"provider": "local", "model": "qwen"},
                         "cloud": {"provider": "cloud"}},
            "analysis": {"provider": "local", "model": "qwen"}
        }))
    })
    .await;
    let alice = register(&stack).await;
    let created = post(&stack, &alice, "tools", json!({
        "name": "update_ticket",
        "description": "Set the state of a synthetic support ticket",
        "url": format!("{}/tickets/VG-112", service.uri()),
        "method": "POST",
        "parameters": {"type": "object", "properties": {"state": {"type": "string"}}, "required": ["state"]}
    })).await;
    assert_eq!(created.status(), 200, "{}", created.text().await.unwrap());

    Mock::given(method("POST"))
        .and(path("/tickets/VG-112"))
        .and(body_json(json!({"state": "resolved"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"state": "resolved"})))
        .expect(1)
        .mount(&service)
        .await;
    mount_analysis(&stack.local).await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(body_string_contains("\"role\":\"tool\""))
        .respond_with(ResponseTemplate::new(500))
        .with_priority(2)
        .mount(&stack.local)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(tool_call("update_ticket", r#"{"state":"resolved"}"#)),
        )
        .with_priority(5)
        .mount(&stack.local)
        .await;

    let response = post(&stack, &alice, "chat/stream", json!({
        "provider_selection": "cloud",
        "tools": ["update_ticket"],
        "messages": [{"role": "user", "content": "Update support ticket VG-112: set the state to resolved."}]
    })).await;
    let wire = response.text().await.unwrap();
    let events: Vec<Value> = wire
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(
        events
            .iter()
            .filter(|event| event["type"] == "tool_call")
            .count(),
        1,
        "{wire}"
    );
    assert!(
        events
            .iter()
            .any(|event| event["type"] == "tool_result" && event["ok"] == true),
        "{wire}"
    );
    assert_eq!(events.last().unwrap()["type"], "error", "{wire}");
    assert!(
        events.iter().all(|event| event["type"] != "fallback"),
        "{wire}"
    );
    let generated = generations(&stack.local).await;
    assert_eq!(generated.len(), 2);
    assert!(generated.iter().all(|call| call["model"] == "qwen"));
    assert!(generations(&stack.cloud).await.is_empty());
    service.verify().await;
}
