use std::time::{SystemTime, UNIX_EPOCH};

use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use bytes::Bytes;
use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use veilgate_core::message::ChatMessage;
use veilgate_core::model::Locality;
use veilgate_routing::{RuleEngine, Selection};
use veilgate_services::gateway::{ChatRequest, ChatResponse, GatewayEvent};

use super::prompts::with_prompts;
use super::tools::with_tools;
use crate::dto::chat::{MAX_CHAT_MESSAGES, MAX_CHAT_TEXT_CHARACTERS, text_characters};
use crate::error::{ApiError, ApiResult, Checks, http_error_for};
use crate::extract::{Caller, Valid, Validate};
use crate::state::AppState;

pub const AUTO_MODEL: &str = "veilgate-auto";
pub const AGENT_PREFIX: &str = "agent:";
pub const LOCAL_MODEL: &str = "veilgate-local";
pub const CLOUD_MODEL: &str = "veilgate-cloud";
pub const EMBEDDING_MODEL: &str = "veilgate-embed";

fn default_model() -> String {
    AUTO_MODEL.into()
}

fn default_embedding_model() -> String {
    EMBEDDING_MODEL.into()
}

#[derive(Deserialize)]
pub struct OpenAiChatRequest {
    #[serde(default = "default_model")]
    model: String,
    messages: Vec<ChatMessage>,
    #[serde(default)]
    temperature: Option<f64>,
    #[serde(default)]
    stream: bool,
    #[serde(default)]
    stream_options: Option<Map<String, Value>>,
    #[serde(default)]
    max_tokens: Option<i64>,
    #[serde(default)]
    max_completion_tokens: Option<i64>,
    #[serde(default)]
    top_p: Option<f64>,
    #[serde(default)]
    stop: Option<Value>,
    #[serde(default)]
    presence_penalty: Option<f64>,
    #[serde(default)]
    frequency_penalty: Option<f64>,
    #[serde(default)]
    seed: Option<i64>,
    #[serde(default)]
    reasoning_effort: Option<String>,
    #[serde(default)]
    n: Option<i64>,
    #[serde(default)]
    tools: Option<Vec<Value>>,
}

impl Validate for OpenAiChatRequest {
    fn validate(&mut self, checks: &mut Checks) {
        if self.messages.is_empty() || self.messages.len() > MAX_CHAT_MESSAGES {
            checks.fail(
                "messages",
                format!("List should have between 1 and {MAX_CHAT_MESSAGES} items"),
            );
        }
        if let Some(t) = self.temperature {
            checks.range("temperature", t, 0.0, 2.0);
        }
        for (name, value) in [
            ("max_tokens", self.max_tokens),
            ("max_completion_tokens", self.max_completion_tokens),
        ] {
            if value.is_some_and(|v| v < 1) {
                checks.fail(name, "Input should be greater than or equal to 1");
            }
        }
        if let Some(p) = self.top_p {
            checks.range("top_p", p, 0.0, 1.0);
        }
        for (name, value) in [
            ("presence_penalty", self.presence_penalty),
            ("frequency_penalty", self.frequency_penalty),
        ] {
            if let Some(v) = value {
                checks.range(name, v, -2.0, 2.0);
            }
        }
        if let Some(stop) = &self.stop
            && !(stop.is_null()
                || stop.is_string()
                || stop
                    .as_array()
                    .is_some_and(|a| a.iter().all(Value::is_string)))
        {
            checks.fail("stop", "Input should be a valid string");
        }
        if let Some(effort) = &self.reasoning_effort
            && !["none", "minimal", "low", "medium", "high", "xhigh"].contains(&effort.as_str())
        {
            checks.fail(
                "reasoning_effort",
                "Input should be 'none', 'minimal', 'low', 'medium', 'high' or 'xhigh'",
            );
        }
    }
}

struct Rejected {
    status: u16,
    message: String,
    code: Option<&'static str>,
}

fn rejected(status: u16, message: impl Into<String>, code: Option<&'static str>) -> Rejected {
    Rejected {
        status,
        message: message.into(),
        code,
    }
}

pub fn error_response(status: u16, message: &str, code: Option<&str>) -> Response {
    let kind = if status < 500 {
        "invalid_request_error"
    } else if status != 503 {
        "server_error"
    } else {
        "service_unavailable"
    };
    (
        StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
        Json(json!({"error": {"message": message, "type": kind, "code": code}})),
    )
        .into_response()
}

fn resolve_model(name: &str, engine: &RuleEngine) -> Result<(Selection, Option<String>), Rejected> {
    match name {
        AUTO_MODEL | "auto" => return Ok((Selection::Auto, None)),
        LOCAL_MODEL => return Ok((Selection::Local, None)),
        CLOUD_MODEL => return Ok((Selection::Cloud, None)),
        _ => {}
    }
    if let Some((provider, _)) = engine.config().find_model(name)
        && engine.is_available(&provider.name)
    {
        return Ok((Selection::Auto, Some(name.to_string())));
    }
    Err(rejected(
        404,
        format!("The model '{name}' does not exist"),
        Some("model_not_found"),
    ))
}

fn to_gateway_request(
    body: &OpenAiChatRequest,
    engine: &RuleEngine,
) -> Result<(ChatRequest, Map<String, Value>), Rejected> {
    if body.n.is_some_and(|n| n != 1) {
        return Err(rejected(
            400,
            "Only n=1 is supported",
            Some("unsupported_parameter"),
        ));
    }
    if body.tools.as_ref().is_some_and(|t| !t.is_empty()) {
        return Err(rejected(
            400,
            "Tool calling is not supported yet",
            Some("unsupported_parameter"),
        ));
    }
    let mut request = ChatRequest::new(body.messages.clone());
    if let Some(agent) = body.model.strip_prefix(AGENT_PREFIX) {
        request.provider_selection = Selection::Auto;
        request.agent = Some(agent.to_string());
    } else {
        let (selection, model) = resolve_model(&body.model, engine)?;
        request.provider_selection = selection;
        request.model = model;
    }
    if let Some(temperature) = body.temperature {
        request.temperature = temperature;
    }
    if let Some(effort) = &body.reasoning_effort {
        request.reasoning_effort = Some(effort.clone());
    }
    if text_characters(&request.messages) > MAX_CHAT_TEXT_CHARACTERS {
        return Err(rejected(
            400,
            format!(
                "Value error, Message text exceeds the {MAX_CHAT_TEXT_CHARACTERS}-character limit"
            ),
            None,
        ));
    }
    let mut options = Map::new();
    let number = |v: f64| serde_json::Number::from_f64(v).map(Value::Number);
    let mut put = |name: &str, value: Option<Value>| {
        if let Some(value) = value {
            options.insert(name.to_string(), value);
        }
    };
    put("max_tokens", body.max_tokens.map(Value::from));
    put(
        "max_completion_tokens",
        body.max_completion_tokens.map(Value::from),
    );
    put("top_p", body.top_p.and_then(number));
    put("stop", body.stop.clone().filter(|v| !v.is_null()));
    put("presence_penalty", body.presence_penalty.and_then(number));
    put("frequency_penalty", body.frequency_penalty.and_then(number));
    put("seed", body.seed.map(Value::from));
    Ok((request, options))
}

fn usage(response: &ChatResponse) -> Value {
    response
        .usage
        .and_then(|u| u.generation)
        .map_or(Value::Null, |u| json!(u))
}

fn veilgate_details(response: &ChatResponse) -> Value {
    let mut routing = serde_json::to_value(&response.routing).unwrap_or(Value::Null);
    if let Some(list) = routing.get_mut("redactions").and_then(Value::as_array_mut) {
        for item in list {
            if let Some(map) = item.as_object_mut() {
                map.remove("value");
            }
        }
    }
    json!({
        "routing": routing,
        "performance": response.performance.map_or(Value::Null, |p| json!(p)),
    })
}

fn header_value(value: &Value) -> String {
    let text = match value {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    if text.is_ascii() {
        return text;
    }
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b" !#$&'()*+,-./:;=?@[]^_{|}~".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn routing_headers(routing: &Value, model: &str) -> HeaderMap {
    let get = |name: &str, default: Value| routing.get(name).cloned().unwrap_or(default);
    let mut pairs = vec![
        ("x-veilgate-provider", get("provider", json!(""))),
        ("x-veilgate-model", json!(model)),
        ("x-veilgate-route-reason", get("reason", json!(""))),
        (
            "x-veilgate-redacted-values",
            get("redacted_values", json!(0)),
        ),
    ];
    if let Some(from) = routing
        .get("fallback_from")
        .filter(|v| crate::state::truthy(v))
    {
        pairs.push(("x-veilgate-fallback-from", from.clone()));
    }
    let mut headers = HeaderMap::new();
    for (name, value) in pairs {
        if let Ok(value) = HeaderValue::from_str(&header_value(&value)) {
            headers.insert(HeaderName::from_static(name), value);
        }
    }
    headers
}

fn now_seconds() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

async fn list_models(State(state): State<AppState>, caller: Caller) -> ApiResult<Json<Value>> {
    let gateway = state.gateway().await.map_err(|_| ApiError::internal())?;
    let principal = caller.authenticate(&state).await?;
    let mut ids: Vec<String> = vec![AUTO_MODEL.into(), LOCAL_MODEL.into()];
    if gateway.engine().default_route(Locality::Cloud).is_some() {
        ids.push(CLOUD_MODEL.into());
    }
    for model in gateway.engine().models() {
        if !ids.contains(&model) {
            ids.push(model);
        }
    }
    if !gateway.embedding_model().is_empty() {
        ids.push(EMBEDDING_MODEL.into());
    }
    if let Some(store) = state.store() {
        for agent in store
            .list_tool_items(principal.user_id.as_deref(), Some("agent"))
            .await?
        {
            ids.push(format!("{AGENT_PREFIX}{}", agent.name));
        }
    }
    Ok(Json(json!({
        "object": "list",
        "data": ids.iter().map(|id| json!({
            "id": id, "object": "model", "created": 0, "owned_by": "veilgate",
        })).collect::<Vec<_>>(),
    })))
}

async fn create_chat_completion(
    State(state): State<AppState>,
    caller: Caller,
    Valid(body): Valid<OpenAiChatRequest>,
) -> ApiResult<Response> {
    let gateway = state.gateway().await.map_err(|_| ApiError::internal())?;
    let principal = caller.authenticate(&state).await?;
    let (request, options) = match to_gateway_request(&body, gateway.engine()) {
        Ok(pair) => pair,
        Err(error) => return Ok(error_response(error.status, &error.message, error.code)),
    };
    let request = with_prompts(&state, request, &principal).await;
    let request = match with_tools(&state, request, &principal).await {
        Ok(request) => request,
        Err(error) => {
            let message = match &error.detail {
                Value::String(text) => text.clone(),
                other => other.to_string(),
            };
            return Ok(error_response(error.status.as_u16(), &message, None));
        }
    };
    let created = now_seconds();

    if !body.stream {
        let response = match gateway.chat(request, Some(options), Some(principal)).await {
            Ok(response) => response,
            Err(error) => {
                let (status, message) = http_error_for(&error);
                return Ok(error_response(status, &message, None));
            }
        };
        let mut message = json!({"role": "assistant", "content": response.content});
        if let Some(reasoning) = response.reasoning.as_ref().filter(|r| !r.is_empty()) {
            message["reasoning_content"] = json!(reasoning);
        }
        let payload = json!({
            "id": format!("chatcmpl-veilgate-{}", response.id),
            "object": "chat.completion",
            "created": created,
            "model": response.model,
            "choices": [{
                "index": 0,
                "message": message,
                "finish_reason": response.finish_reason.clone().filter(|f| !f.is_empty())
                    .unwrap_or_else(|| "stop".into()),
            }],
            "usage": usage(&response),
            "veilgate": veilgate_details(&response),
        });
        let routing = serde_json::to_value(&response.routing).unwrap_or(Value::Null);
        let headers = routing_headers(&routing, &response.model);
        return Ok((headers, Json(payload)).into_response());
    }

    let mut events = gateway.events(request, true, Some(options), Some(principal));
    let mut routing = Value::Object(Map::new());
    let mut model = String::new();
    let mut completion_id = "chatcmpl-veilgate".to_string();
    let mut first: Option<GatewayEvent> = None;
    while let Some(event) = events.next().await {
        let event = match event {
            Ok(event) => event,
            Err(error) => {
                drop(events);
                let (status, message) = http_error_for(&error);
                return Ok(error_response(status, &message, None));
            }
        };
        match event.kind.as_str() {
            "analysis_started" => {
                let id = event.data.get("request_id").map(plain).unwrap_or_default();
                completion_id = format!("chatcmpl-veilgate-{id}");
            }
            "routed" => routing = Value::Object(event.data.clone()),
            "fallback" => {
                routing["provider"] = event.data.get("to").cloned().unwrap_or(Value::Null);
                routing["fallback_from"] = event.data.get("from").cloned().unwrap_or(Value::Null);
            }
            "generation_started" => {
                model = event.data.get("model").map(plain).unwrap_or_default();
            }
            "delta" | "thinking_delta" => {
                first = Some(event);
                break;
            }
            _ if event.response.is_some() => {
                first = Some(event);
                break;
            }
            _ => {}
        }
    }
    let include_usage = body
        .stream_options
        .as_ref()
        .and_then(|o| o.get("include_usage"))
        .is_some_and(crate::state::truthy);
    let headers = routing_headers(&routing, &model);
    let body = sse(first, events, completion_id, created, model, include_usage);
    let mut response = Response::new(Body::from_stream(body));
    let out = response.headers_mut();
    out.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/event-stream; charset=utf-8"),
    );
    out.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    out.insert(
        HeaderName::from_static("x-accel-buffering"),
        HeaderValue::from_static("no"),
    );
    out.extend(headers);
    Ok(response)
}

fn plain(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn sse(
    first: Option<GatewayEvent>,
    mut events: veilgate_services::gateway::GatewayStream,
    completion_id: String,
    created: i64,
    model: String,
    include_usage: bool,
) -> impl futures_util::Stream<Item = Result<Bytes, std::convert::Infallible>> {
    async_stream::stream! {
        let chunk = |delta: Value, finish: Value, extra: Option<(&str, Value)>| {
            let mut body = json!({
                "id": completion_id,
                "object": "chat.completion.chunk",
                "created": created,
                "model": model,
                "choices": [{"index": 0, "delta": delta, "finish_reason": finish}],
            });
            if let Some((key, value)) = extra {
                body[key] = value;
            }
            Bytes::from(format!("data: {}\n\n", body))
        };
        yield Ok(chunk(json!({"role": "assistant", "content": ""}), Value::Null, None));
        let mut pending = first.map(Ok);
        loop {
            let item = match pending.take() {
                Some(item) => item,
                None => match events.next().await {
                    Some(item) => item,
                    None => break,
                },
            };
            match item {
                Ok(event) => {
                    if event.kind == "delta" {
                        let text = event.data.get("content").cloned().unwrap_or(Value::Null);
                        yield Ok(chunk(json!({"content": text}), Value::Null, None));
                    } else if event.kind == "thinking_delta" {
                        let text = event.data.get("content").cloned().unwrap_or(Value::Null);
                        yield Ok(chunk(json!({"reasoning_content": text}), Value::Null, None));
                    } else if let Some(response) = &event.response {
                        let finish = response
                            .finish_reason
                            .clone()
                            .filter(|f| !f.is_empty())
                            .unwrap_or_else(|| "stop".into());
                        yield Ok(chunk(
                            json!({}),
                            json!(finish),
                            Some(("veilgate", veilgate_details(response))),
                        ));
                        if include_usage {
                            let payload = json!({
                                "id": completion_id,
                                "object": "chat.completion.chunk",
                                "created": created,
                                "model": model,
                                "choices": [],
                                "usage": usage(response),
                            });
                            yield Ok(Bytes::from(format!(
                                "data: {}\n\n",
                                payload
                            )));
                        }
                    }
                }
                Err(error) => {
                    let (status, message) = http_error_for(&error);
                    let payload = json!({"error": {
                        "message": message, "type": "server_error", "code": status,
                    }});
                    yield Ok(Bytes::from(format!(
                        "data: {}\n\n",
                        payload
                    )));
                    break;
                }
            }
        }
        drop(events);
        yield Ok(Bytes::from_static(b"data: [DONE]\n\n"));
    }
}

#[derive(Deserialize)]
pub struct OpenAiEmbeddingRequest {
    #[serde(default = "default_embedding_model")]
    model: String,
    input: Value,
    #[serde(default)]
    encoding_format: Option<String>,
    #[serde(default)]
    dimensions: Option<i64>,
}

impl Validate for OpenAiEmbeddingRequest {
    fn validate(&mut self, checks: &mut Checks) {
        let ints = |v: &Value| v.as_i64().is_some() && !v.is_boolean();
        let valid = match &self.input {
            Value::String(_) => true,
            Value::Array(items) => {
                items.iter().all(Value::is_string)
                    || items.iter().all(ints)
                    || items
                        .iter()
                        .all(|i| i.as_array().is_some_and(|a| a.iter().all(ints)))
            }
            _ => false,
        };
        if !valid {
            checks.fail("input", "Input should be a valid string");
        }
        if let Some(format) = &self.encoding_format
            && format != "float"
            && format != "base64"
        {
            checks.fail("encoding_format", "Input should be 'float' or 'base64'");
        }
        if self.dimensions.is_some_and(|d| d < 1) {
            checks.fail("dimensions", "Input should be greater than or equal to 1");
        }
    }
}

async fn create_embeddings(
    State(state): State<AppState>,
    caller: Caller,
    Valid(body): Valid<OpenAiEmbeddingRequest>,
) -> ApiResult<Response> {
    let gateway = state.gateway().await.map_err(|_| ApiError::internal())?;
    let principal = caller.authenticate(&state).await?;
    if body.model != EMBEDDING_MODEL && body.model != gateway.embedding_model() {
        return Ok(error_response(
            404,
            &format!(
                "The model '{}' does not exist; use '{EMBEDDING_MODEL}'",
                body.model
            ),
            Some("model_not_found"),
        ));
    }
    let total: usize = match &body.input {
        Value::String(text) => text.chars().count(),
        Value::Array(items) => items
            .iter()
            .filter_map(Value::as_str)
            .map(|t| t.chars().count())
            .sum(),
        _ => 0,
    };
    if total > 200_000 {
        return Ok(error_response(
            413,
            "Input exceeds 200,000 characters",
            None,
        ));
    }
    let mut options = Map::new();
    if let Some(format) = &body.encoding_format {
        options.insert("encoding_format".into(), json!(format));
    }
    if let Some(dimensions) = body.dimensions {
        options.insert("dimensions".into(), json!(dimensions));
    }
    match gateway.embed(body.input.clone(), options, &principal).await {
        Ok(result) => Ok(Json(result).into_response()),
        Err(error) => {
            let (status, message) = http_error_for(&error);
            Ok(error_response(status, &message, None))
        }
    }
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/models", get(list_models))
        .route("/v1/chat/completions", post(create_chat_completion))
        .route("/v1/embeddings", post(create_embeddings))
}
