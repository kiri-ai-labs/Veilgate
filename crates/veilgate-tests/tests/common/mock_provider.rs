use serde_json::{Value, json};
use wiremock::matchers::{body_string_contains, method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

pub fn completion(content: &str) -> Value {
    json!({
        "id": "cmpl-1", "object": "chat.completion", "created": 0, "model": "upstream",
        "choices": [{"index": 0, "finish_reason": "stop",
                     "message": {"role": "assistant", "content": content}}],
        "usage": {"prompt_tokens": 5, "completion_tokens": 2, "total_tokens": 7},
    })
}

pub fn analysis(complexity: &str) -> Value {
    completion(
        &json!({
            "complexity": complexity, "task_type": "general",
            "contains_personal_data": false, "personal_data_types": [],
            "personal_data_values": [], "reason": "mock",
        })
        .to_string(),
    )
}

pub fn sse(parts: &[&str]) -> String {
    let mut body = String::new();
    for part in parts {
        let chunk = json!({"id": "c", "object": "chat.completion.chunk", "model": "upstream",
                           "choices": [{"index": 0, "delta": {"content": part}}]});
        body += &format!("data: {chunk}\n\n");
    }
    let last = json!({"id": "c", "object": "chat.completion.chunk", "model": "upstream",
                      "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}],
                      "usage": {"prompt_tokens": 5, "completion_tokens": 2, "total_tokens": 7}});
    body + &format!("data: {last}\n\ndata: [DONE]\n\n")
}

pub async fn mount_analysis(server: &MockServer, complexity: &str) {
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(body_string_contains("personal_data_values"))
        .respond_with(ResponseTemplate::new(200).set_body_json(analysis(complexity)))
        .with_priority(1)
        .mount(server)
        .await;
}

pub async fn mount_answer(server: &MockServer, content: &str) {
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(completion(content)))
        .with_priority(5)
        .mount(server)
        .await;
}

pub async fn mount_stream(server: &MockServer, parts: &[&str]) {
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(sse(parts)),
        )
        .with_priority(5)
        .mount(server)
        .await;
}

pub async fn mount_status(server: &MockServer, status: u16, body: Value) {
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(ResponseTemplate::new(status).set_body_json(body))
        .with_priority(5)
        .mount(server)
        .await;
}

pub async fn received(server: &MockServer) -> Vec<Value> {
    server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|r: &Request| serde_json::from_slice(&r.body).unwrap_or(Value::Null))
        .collect()
}

pub async fn generations(server: &MockServer) -> Vec<Value> {
    received(server)
        .await
        .into_iter()
        .filter(|b| !b.to_string().contains("personal_data_values"))
        .collect()
}
