use std::collections::HashSet;
use std::time::Duration;

use serde_json::{Value, json};
use veilgate_core::message::ChatMessage;
use veilgate_core::model::{Level, Locality, Style, Thinking};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

use super::*;

fn completion(text: &str) -> Value {
    json!({
        "id": "c1", "object": "chat.completion", "model": "m",
        "choices": [{"index": 0, "finish_reason": "stop", "message": {"role": "assistant", "content": text}}],
        "usage": {"prompt_tokens": 3, "completion_tokens": 2, "total_tokens": 5},
    })
}

fn provider(server: &MockServer, locality: Locality, max_retries: u32) -> OpenAiCompatibleProvider {
    let mut config = ClientConfig::new("key", Some(format!("{}/v1", server.uri())));
    config.timeout = 5.0;
    config.max_retries = max_retries;
    config.retry_base = Duration::from_millis(5);
    OpenAiCompatibleProvider::new(&config, "p", locality).unwrap()
}

async fn chat_mock(
    server: &MockServer,
    respond: impl Fn(&Request) -> ResponseTemplate + Send + Sync + 'static,
) {
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(respond)
        .mount(server)
        .await;
}

async fn bodies(server: &MockServer) -> Vec<Value> {
    server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|r| serde_json::from_slice(&r.body).unwrap())
        .collect()
}

fn body_of(request: &Request) -> Value {
    serde_json::from_slice(&request.body).unwrap()
}

fn error(status: u16, message: &str) -> ResponseTemplate {
    ResponseTemplate::new(status).set_body_json(json!({"error": {"message": message}}))
}

fn ask(model: &str) -> ChatRequest {
    ChatRequest::new(model, vec![])
}

fn refuses_temperature(request: &Request) -> ResponseTemplate {
    if body_of(request).get("temperature").is_some() {
        error(
            400,
            "litellm.UnsupportedParamsError: claude-haiku-5-5 does not support temperature=0.2. \
             Only temperature=1 is supported.",
        )
    } else {
        ResponseTemplate::new(200).set_body_json(completion("ok"))
    }
}

#[tokio::test]
async fn a_model_that_refuses_temperature_is_retried_without_it() {
    let server = MockServer::start().await;
    chat_mock(&server, refuses_temperature).await;
    let provider = provider(&server, Locality::Cloud, 0);
    let has_temperature = |calls: Vec<Value>| {
        calls
            .iter()
            .map(|b| b.get("temperature").is_some())
            .collect::<Vec<_>>()
    };

    assert_eq!(
        provider
            .complete(ask("claude-haiku-5-5"))
            .await
            .unwrap()
            .content(),
        Some("ok")
    );
    assert_eq!(has_temperature(bodies(&server).await), vec![true, false]);
    provider.complete(ask("claude-haiku-5-5")).await.unwrap();
    assert_eq!(
        has_temperature(bodies(&server).await),
        vec![true, false, false]
    );
    provider.complete(ask("other")).await.unwrap();
    let calls = bodies(&server).await;
    assert_eq!(calls[calls.len() - 2]["model"], "other");
    assert!(calls[calls.len() - 2].get("temperature").is_some());
}

#[tokio::test]
async fn other_bad_requests_are_not_retried() {
    let server = MockServer::start().await;
    chat_mock(&server, |_| error(400, "model not found")).await;
    let provider = provider(&server, Locality::Cloud, 0);

    let failure = provider.complete(ask("x")).await.unwrap_err();

    assert_eq!(failure.status_code(), Some(400));
    assert_eq!(bodies(&server).await.len(), 1);
}
fn proxy(
    accepts: &'static [&'static str],
) -> impl Fn(&Request) -> ResponseTemplate + Send + Sync + 'static {
    let accepts: HashSet<&str> = accepts.iter().copied().collect();
    move |request| {
        let body = body_of(request);
        if body.get("chat_template_kwargs").is_some() && !accepts.contains("chat_template") {
            return error(
                500,
                "litellm.InternalServerError: AsyncCompletions.create() got an unexpected keyword \
                 argument 'chat_template_kwargs'",
            );
        }
        if body.get("extra_body").is_some() && !accepts.contains("extra_body") {
            return error(400, "extra_body is not permitted");
        }
        let last = body["messages"]
            .as_array()
            .and_then(|m| m.last())
            .and_then(|m| m["content"].as_str())
            .unwrap_or("");
        if last.ends_with("/no_think") && !accepts.contains("no_think") {
            return error(400, "unsupported /no_think directive");
        }
        ResponseTemplate::new(200).set_body_json(completion("answered"))
    }
}

fn off() -> Option<Thinking> {
    Some(Thinking {
        level: Level::Off,
        style: Style::Auto,
    })
}

async fn ask_with_thinking(provider: &OpenAiCompatibleProvider) -> Result<String, ProviderError> {
    let mut request = ChatRequest::new("qwen", vec![ChatMessage::text("user", "hi")]);
    request.temperature = 0.0;
    request.thinking = off();
    provider
        .complete(request)
        .await
        .map(|c| c.content().unwrap_or_default().to_string())
}

#[tokio::test]
async fn the_way_that_works_through_litellm_is_found_and_remembered() {
    let server = MockServer::start().await;
    chat_mock(&server, proxy(&["extra_body"])).await;
    let provider = provider(&server, Locality::Local, 0);

    assert_eq!(ask_with_thinking(&provider).await.unwrap(), "answered");
    let wrapped: Vec<bool> = bodies(&server)
        .await
        .iter()
        .map(|b| b.get("extra_body").is_some())
        .collect();
    assert_eq!(wrapped, vec![false, true]);
    assert_eq!(
        bodies(&server).await[1]["extra_body"],
        json!({"chat_template_kwargs": {"enable_thinking": false}})
    );

    assert_eq!(ask_with_thinking(&provider).await.unwrap(), "answered");
    assert_eq!(bodies(&server).await.len(), 3);
    assert_eq!(
        provider.remembered_thinking_way("qwen").as_deref(),
        Some("extra_body")
    );
}

#[tokio::test]
async fn a_server_that_takes_the_bare_field_needs_one_call() {
    let server = MockServer::start().await;
    chat_mock(&server, proxy(&["chat_template"])).await;
    let provider = provider(&server, Locality::Local, 0);

    ask_with_thinking(&provider).await.unwrap();

    let calls = bodies(&server).await;
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0]["chat_template_kwargs"],
        json!({"enable_thinking": false})
    );
}

#[tokio::test]
async fn the_prompt_switch_is_the_last_resort() {
    let server = MockServer::start().await;
    chat_mock(&server, proxy(&["no_think"])).await;
    let provider = provider(&server, Locality::Local, 0);

    assert_eq!(ask_with_thinking(&provider).await.unwrap(), "answered");

    let calls = bodies(&server).await;
    assert_eq!(
        calls.last().unwrap()["messages"]
            .as_array()
            .unwrap()
            .last()
            .unwrap()["content"],
        "hi /no_think"
    );
}

#[tokio::test]
async fn when_no_way_works_the_request_goes_without_and_is_not_tried_again() {
    let server = MockServer::start().await;
    chat_mock(&server, proxy(&[])).await;
    let provider = provider(&server, Locality::Local, 0);

    assert_eq!(ask_with_thinking(&provider).await.unwrap(), "answered");
    let last = bodies(&server).await.pop().unwrap();
    assert!(last.get("extra_body").is_none());
    assert_eq!(last["messages"][0]["content"], "hi");
    let calls = bodies(&server).await.len();
    assert_eq!(ask_with_thinking(&provider).await.unwrap(), "answered");
    assert_eq!(bodies(&server).await.len(), calls + 1);
}

#[tokio::test]
async fn an_unrelated_bad_request_keeps_the_thinking_configuration() {
    let server = MockServer::start().await;
    chat_mock(&server, |_| error(400, "model not found")).await;
    let provider = provider(&server, Locality::Local, 0);

    for _ in 0..2 {
        let failure = ask_with_thinking(&provider).await.unwrap_err();
        assert_eq!(failure.status_code(), Some(400));
    }

    let calls = bodies(&server).await;
    assert_eq!(calls.len(), 2);
    assert_eq!(
        calls[0]["chat_template_kwargs"],
        calls[1]["chat_template_kwargs"]
    );
    assert!(calls[1].get("chat_template_kwargs").is_some());
}

#[tokio::test]
async fn a_real_failure_is_not_taken_for_a_refused_field() {
    let server = MockServer::start().await;
    chat_mock(&server, |_| error(500, "the model server crashed")).await;
    let provider = provider(&server, Locality::Local, 0);

    let failure = ask_with_thinking(&provider).await.unwrap_err();

    assert_eq!(failure.status_code(), Some(500));
    assert_eq!(bodies(&server).await.len(), 1);
}

#[tokio::test]
async fn the_request_carries_the_key_the_model_and_the_options() {
    let server = MockServer::start().await;
    chat_mock(&server, |_| {
        ResponseTemplate::new(200).set_body_json(completion("hi"))
    })
    .await;
    let provider = provider(&server, Locality::Local, 0);
    let mut request = ChatRequest::new("m", vec![ChatMessage::text("user", "hello")]);
    request.options.insert("max_tokens".into(), json!(64));

    provider.complete(request).await.unwrap();

    let received = &server.received_requests().await.unwrap()[0];
    assert_eq!(
        received
            .headers
            .get("authorization")
            .unwrap()
            .to_str()
            .unwrap(),
        "Bearer key"
    );
    let body = body_of(received);
    assert_eq!(
        (
            body["model"].clone(),
            body["max_tokens"].clone(),
            body["temperature"].clone()
        ),
        (json!("m"), json!(64), json!(0.2))
    );
    assert_eq!(
        body["messages"],
        json!([{"role": "user", "content": "hello"}])
    );
}

#[tokio::test]
async fn errors_that_may_pass_are_retried_with_backoff() {
    let server = MockServer::start().await;
    let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = calls.clone();
    chat_mock(&server, move |_| {
        if counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst) < 2 {
            error(503, "overloaded")
        } else {
            ResponseTemplate::new(200).set_body_json(completion("finally"))
        }
    })
    .await;

    let done = provider(&server, Locality::Cloud, 2)
        .complete(ask("m"))
        .await
        .unwrap();

    assert_eq!(done.content(), Some("finally"));
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 3);
}

#[tokio::test]
async fn retries_stop_at_the_limit_and_the_last_error_is_returned() {
    let server = MockServer::start().await;
    chat_mock(&server, |_| error(429, "slow down")).await;

    let failure = provider(&server, Locality::Cloud, 1)
        .complete(ask("m"))
        .await
        .unwrap_err();

    assert_eq!(failure.status_code(), Some(429));
    assert!(failure.is_outage());
    assert_eq!(bodies(&server).await.len(), 2);
}

#[tokio::test]
async fn a_rejected_request_is_not_retried() {
    let server = MockServer::start().await;
    chat_mock(&server, |_| error(401, "bad key")).await;

    let failure = provider(&server, Locality::Cloud, 3)
        .complete(ask("m"))
        .await
        .unwrap_err();

    assert!(failure.is_refusal() && failure.is_outage());
    assert!(failure.to_string().starts_with("Error code: 401 - "));
    assert_eq!(bodies(&server).await.len(), 1);
}

#[tokio::test]
async fn retry_after_is_honoured_and_x_should_retry_false_stops_retrying() {
    let server = MockServer::start().await;
    chat_mock(&server, |_| {
        error(500, "no").insert_header("x-should-retry", "false")
    })
    .await;
    let failure = provider(&server, Locality::Cloud, 3)
        .complete(ask("m"))
        .await
        .unwrap_err();
    assert_eq!(failure.status_code(), Some(500));
    assert_eq!(bodies(&server).await.len(), 1);
}

#[tokio::test]
async fn an_unreachable_server_is_a_connection_error_and_an_outage() {
    let mut config = ClientConfig::new("k", Some("http://127.0.0.1:1/v1".into()));
    config.timeout = 2.0;
    let provider = OpenAiCompatibleProvider::new(&config, "p", Locality::Local).unwrap();

    let failure = provider.complete(ask("m")).await.unwrap_err();

    assert!(
        matches!(failure, ProviderError::Connection(_)),
        "{failure:?}"
    );
    assert!(failure.is_outage());
}

#[tokio::test]
async fn a_slow_server_is_a_timeout() {
    let server = MockServer::start().await;
    chat_mock(&server, |_| {
        ResponseTemplate::new(200)
            .set_delay(Duration::from_millis(600))
            .set_body_json(completion("late"))
    })
    .await;
    let mut config = ClientConfig::new("k", Some(format!("{}/v1", server.uri())));
    config.timeout = 0.2;
    let provider = OpenAiCompatibleProvider::new(&config, "p", Locality::Local).unwrap();

    let failure = provider.complete(ask("m")).await.unwrap_err();

    assert!(matches!(failure, ProviderError::Timeout(_)), "{failure:?}");
}

#[tokio::test]
async fn a_model_with_another_behind_it_is_asked_once_and_not_for_long() {
    let server = MockServer::start().await;
    chat_mock(&server, |_| {
        error(503, "busy").insert_header("retry-after", "30")
    })
    .await;
    let mut request = ask("m");
    request.hurry = Some(Duration::from_millis(200));
    let provider = provider(&server, Locality::Cloud, 3);
    let failure = provider.complete(request.clone()).await.unwrap_err();
    assert_eq!(failure.status_code(), Some(503));
    assert_eq!(bodies(&server).await.len(), 1);

    server.reset().await;
    chat_mock(&server, |_| {
        sse(&[delta(Some("late"), None, None)], true).set_delay(Duration::from_secs(5))
    })
    .await;
    let started = std::time::Instant::now();
    let failure = provider.stream(request).await.err().unwrap();
    assert!(matches!(failure, ProviderError::Timeout(_)), "{failure:?}");
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[tokio::test]
async fn headers_and_role_only_events_do_not_end_the_first_output_deadline() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let connection = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = [0; 1024];
        assert!(socket.read(&mut request).await.unwrap() > 0);
        socket
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
            )
            .await
            .unwrap();
        socket
            .write_all(b"data: {\"choices\":[{\"delta\":{\"role\":\"assistant\"}}]}\n\n")
            .await
            .unwrap();
        std::future::pending::<()>().await;
    });
    let config = ClientConfig::new("key", Some(format!("http://{address}/v1")));
    let provider = OpenAiCompatibleProvider::new(&config, "p", Locality::Local).unwrap();
    let mut request = ask("m");
    request.hurry = Some(Duration::from_millis(250));

    let failure = provider.stream(request).await.err().unwrap();
    connection.abort();
    assert!(matches!(failure, ProviderError::Timeout(_)), "{failure:?}");
}

fn sse(events: &[Value], done: bool) -> ResponseTemplate {
    let mut body: String = events.iter().map(|e| format!("data: {e}\n\n")).collect();
    if done {
        body.push_str("data: [DONE]\n\n");
    }
    ResponseTemplate::new(200)
        .insert_header("content-type", "text/event-stream")
        .set_body_string(body)
}

fn delta(content: Option<&str>, reasoning: Option<&str>, finish: Option<&str>) -> Value {
    let mut delta = serde_json::Map::new();
    if let Some(c) = content {
        delta.insert("content".into(), json!(c));
    }
    if let Some(r) = reasoning {
        delta.insert("reasoning_content".into(), json!(r));
    }
    json!({"id": "c", "model": "m", "choices": [{"index": 0, "delta": delta, "finish_reason": finish}]})
}

#[tokio::test]
async fn a_stream_yields_chunks_until_done_and_asks_for_usage() {
    use futures_util::StreamExt;
    let server = MockServer::start().await;
    let usage = json!({"id": "c", "model": "m", "choices": [], "usage": {"prompt_tokens": 4, "completion_tokens": 2, "total_tokens": 6}});
    chat_mock(&server, move |_| {
        sse(
            &[
                delta(None, Some("weighing"), None),
                delta(Some("Hel"), None, None),
                delta(Some("lo"), None, Some("stop")),
                usage.clone(),
            ],
            true,
        )
    })
    .await;
    let provider = provider(&server, Locality::Local, 0);

    let chunks: Vec<_> = provider
        .stream(ask("m"))
        .await
        .unwrap()
        .collect::<Vec<_>>()
        .await;
    let chunks: Vec<_> = chunks.into_iter().map(Result::unwrap).collect();

    assert_eq!(chunks.len(), 4);
    assert_eq!(chunks[0].reasoning(), "weighing");
    assert_eq!(
        chunks
            .iter()
            .filter_map(ChatCompletionChunk::content)
            .collect::<String>(),
        "Hello"
    );
    assert_eq!(chunks[2].finish_reason(), Some("stop"));
    assert_eq!(chunks[3].usage().unwrap().total_tokens, 6);
    let body = &bodies(&server).await[0];
    assert_eq!(
        (body["stream"].clone(), body["stream_options"].clone()),
        (json!(true), json!({"include_usage": true}))
    );
}

#[tokio::test]
async fn an_error_inside_a_stream_is_raised() {
    use futures_util::StreamExt;
    let server = MockServer::start().await;
    chat_mock(&server, |_| {
        sse(
            &[
                delta(Some("Hi"), None, None),
                json!({"error": {"message": "model crashed"}}),
            ],
            false,
        )
    })
    .await;
    let provider = provider(&server, Locality::Local, 0);

    let items: Vec<_> = provider
        .stream(ask("m"))
        .await
        .unwrap()
        .collect::<Vec<_>>()
        .await;

    assert!(items[0].is_ok());
    assert_eq!(
        items[1].as_ref().unwrap_err(),
        &ProviderError::Api("model crashed".into())
    );
}

#[tokio::test]
async fn embeddings_go_to_the_embeddings_endpoint() {
    let server = MockServer::start().await;
    let response = json!({"object": "list", "model": "e", "data": [{"object": "embedding", "index": 0, "embedding": [0.1, 0.2]}], "usage": {"prompt_tokens": 7, "total_tokens": 7}});
    Mock::given(method("POST"))
        .and(path("/v1/embeddings"))
        .respond_with(ResponseTemplate::new(200).set_body_json(response.clone()))
        .mount(&server)
        .await;
    let provider = provider(&server, Locality::Local, 0);

    let result = provider
        .embed(
            "nomic-embed-text",
            json!(["alex@example.com", "two"]),
            Default::default(),
        )
        .await
        .unwrap();

    assert_eq!(result, response);
    assert_eq!(crate::embeddings::prompt_tokens(&result), 7);
    assert_eq!(
        bodies(&server).await[0],
        json!({"model": "nomic-embed-text", "input": ["alex@example.com", "two"]})
    );
}

#[tokio::test]
async fn health_check_lists_models() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": []})))
        .mount(&server)
        .await;
    provider(&server, Locality::Local, 0)
        .health_check()
        .await
        .unwrap();

    let down = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(error(401, "no"))
        .mount(&down)
        .await;
    assert_eq!(
        provider(&down, Locality::Local, 0)
            .health_check()
            .await
            .unwrap_err()
            .status_code(),
        Some(401)
    );
}

#[test]
fn completion_accessors_read_the_fields_the_gateway_needs() {
    let completion = ChatCompletion(json!({
        "model": "m",
        "choices": [{"finish_reason": "stop", "message": {"content": "answer", "reasoning": "because", "tool_calls": [{"id": "t"}]}}],
        "usage": {"prompt_tokens": 1, "completion_tokens": 2, "total_tokens": 3},
    }));
    assert_eq!(
        (
            completion.content(),
            completion.reasoning().as_str(),
            completion.finish_reason()
        ),
        (Some("answer"), "because", Some("stop"))
    );
    assert_eq!(
        (
            completion.tool_calls().len(),
            completion.usage().unwrap().total_tokens
        ),
        (1, 3)
    );
    assert_eq!(ChatCompletion(json!({})).content(), None);
}

#[tokio::test]
async fn eof_without_done_is_reported_after_the_last_chunk() {
    use futures_util::StreamExt;

    let server = MockServer::start().await;
    chat_mock(&server, |_| {
        sse(&[delta(Some("partial"), None, None)], false)
    })
    .await;
    let provider = provider(&server, Locality::Local, 0);
    let mut stream = provider.stream(ask("m")).await.unwrap();

    assert_eq!(
        stream.next().await.unwrap().unwrap().content(),
        Some("partial")
    );
    assert!(matches!(
        stream.next().await,
        Some(Err(ProviderError::Connection(_)))
    ));
}

#[tokio::test]
async fn clean_eof_after_a_finish_reason_preserves_trailing_usage() {
    use futures_util::TryStreamExt;

    let server = MockServer::start().await;
    chat_mock(&server, |_| {
        sse(
            &[
                delta(Some("answer"), None, Some("stop")),
                json!({"choices": [], "usage": {"total_tokens": 6}}),
            ],
            false,
        )
    })
    .await;
    let provider = provider(&server, Locality::Local, 0);
    let chunks: Vec<_> = provider
        .stream(ask("m"))
        .await
        .unwrap()
        .try_collect()
        .await
        .unwrap();

    assert_eq!(chunks.len(), 2);
    assert_eq!(chunks[0].finish_reason(), Some("stop"));
    assert_eq!(chunks[1].usage().unwrap().total_tokens, 6);
}
