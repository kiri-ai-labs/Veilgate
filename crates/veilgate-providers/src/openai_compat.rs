use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt;
use rand::Rng;
use reqwest::header::HeaderMap;
use serde_json::{Map, Value, json};
use veilgate_core::message::ChatMessage;
use veilgate_core::model::Locality;

use crate::provider::{
    ChatCompletion, ChatCompletionChunk, ChatRequest, ChunkStream, Provider, ProviderError,
};
use crate::reasoning::ways;
use crate::sse::SseDecoder;

const DEFAULT_BASE_URL: &str = "https://api.openai.com/v1";
/// A server that takes longer to accept a connection is not there.
const CONNECT_TIMEOUT: f64 = 5.0;
const MAX_RETRY_DELAY: f64 = 8.0;
const MAX_RETRY_AFTER: f64 = 60.0;
const THINKING_PARAMETERS: [&str; 6] = [
    "chat_template",
    "extra_body",
    "enable_thinking",
    "reasoning_effort",
    "/no_think",
    "/think",
];
const PARAMETER_REJECTIONS: [&str; 8] = [
    "unexpected keyword",
    "unrecognized",
    "unknown",
    "unsupported",
    "not supported",
    "extra inputs",
    "additional properties",
    "not permitted",
];
fn rejected_thinking(error: &ProviderError) -> bool {
    let ProviderError::Status { status, .. } = error else {
        return false;
    };
    let message = error.to_string().to_lowercase();
    matches!(status, 400 | 422 | 500 | 501)
        && THINKING_PARAMETERS
            .iter()
            .any(|field| message.contains(field))
        && PARAMETER_REJECTIONS
            .iter()
            .any(|reason| message.contains(reason))
}
#[derive(Debug, Clone)]
pub struct ClientConfig {
    pub api_key: String,
    pub base_url: Option<String>,
    pub timeout: f64,
    pub max_retries: u32,
    pub retry_base: Duration,
    /// Shared by the models of a gateway, so that those on one server also
    /// share its open connections.
    pub http: Option<reqwest::Client>,
}

impl ClientConfig {
    pub fn new(api_key: impl Into<String>, base_url: Option<String>) -> Self {
        Self {
            api_key: api_key.into(),
            base_url,
            timeout: 300.0,
            max_retries: 0,
            retry_base: Duration::from_millis(500),
            http: None,
        }
    }
}

/// `timeout` is the longest silence, in seconds.
pub fn http_client(timeout: f64) -> Result<reqwest::Client, ProviderError> {
    let seconds = |seconds: f64| Duration::from_secs_f64(seconds.max(0.001));
    reqwest::Client::builder()
        .connect_timeout(seconds(timeout.min(CONNECT_TIMEOUT)))
        .read_timeout(seconds(timeout))
        .user_agent("veilgate")
        .build()
        .map_err(|e| ProviderError::Connection(e.to_string()))
}

struct HttpClient {
    http: reqwest::Client,
    base_url: String,
    api_key: String,
    max_retries: u32,
    retry_base: Duration,
}

fn error_from_response(status: u16, text: &str) -> ProviderError {
    let text = text.trim();
    let body = serde_json::from_str::<Value>(text).ok();
    let message = match &body {
        Some(body) => format!("Error code: {status} - {body}"),
        None if text.is_empty() => format!("Error code: {status}"),
        None => text.to_string(),
    };
    ProviderError::Status {
        status,
        message,
        body,
    }
}

fn transport_error(error: &reqwest::Error) -> ProviderError {
    if error.is_timeout() {
        ProviderError::Timeout(error.to_string())
    } else {
        ProviderError::Connection(error.to_string())
    }
}

fn should_retry(status: u16, headers: &HeaderMap) -> bool {
    match headers.get("x-should-retry").and_then(|v| v.to_str().ok()) {
        Some("true") => return true,
        Some("false") => return false,
        _ => {}
    }
    matches!(status, 408 | 409 | 429) || status >= 500
}

fn retry_after(headers: &HeaderMap) -> Option<f64> {
    let seconds = headers
        .get("retry-after-ms")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<f64>().ok())
        .map(|ms| ms / 1000.0)
        .or_else(|| {
            headers
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.parse::<f64>().ok())
        })?;
    (seconds > 0.0 && seconds <= MAX_RETRY_AFTER).then_some(seconds)
}

impl HttpClient {
    fn new(config: &ClientConfig) -> Result<Self, ProviderError> {
        let http = match &config.http {
            Some(http) => http.clone(),
            None => http_client(config.timeout)?,
        };
        let base_url = config
            .base_url
            .clone()
            .filter(|b| !b.is_empty())
            .unwrap_or_else(|| DEFAULT_BASE_URL.to_string());
        Ok(Self {
            http,
            base_url: base_url.trim_end_matches('/').to_string(),
            api_key: config.api_key.clone(),
            max_retries: config.max_retries,
            retry_base: config.retry_base,
        })
    }

    fn backoff(&self, retries_done: u32) -> Duration {
        let base = self.retry_base.as_secs_f64();
        let delay =
            (base * 2f64.powi(retries_done.min(1000) as i32)).min(MAX_RETRY_DELAY.max(base));
        let jitter = 1.0 - 0.25 * rand::rng().random::<f64>();
        Duration::from_secs_f64(delay * jitter)
    }
    async fn send(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<&Value>,
        max_retries: u32,
    ) -> Result<reqwest::Response, ProviderError> {
        let url = format!("{}/{}", self.base_url, path.trim_start_matches('/'));
        let mut retries_done = 0;
        loop {
            let mut request = self
                .http
                .request(method.clone(), &url)
                .bearer_auth(&self.api_key);
            if let Some(body) = body {
                request = request.json(body);
            }
            match request.send().await {
                Ok(response) => {
                    let status = response.status().as_u16();
                    if response.status().is_success() {
                        return Ok(response);
                    }
                    let headers = response.headers().clone();
                    if retries_done < max_retries && should_retry(status, &headers) {
                        let wait = retry_after(&headers)
                            .map_or_else(|| self.backoff(retries_done), Duration::from_secs_f64);
                        retries_done += 1;
                        tokio::time::sleep(wait).await;
                        continue;
                    }
                    let text = response.text().await.unwrap_or_default();
                    return Err(error_from_response(status, &text));
                }
                Err(error) => {
                    if retries_done < max_retries {
                        let wait = self.backoff(retries_done);
                        retries_done += 1;
                        tokio::time::sleep(wait).await;
                        continue;
                    }
                    return Err(transport_error(&error));
                }
            }
        }
    }
}
fn request_body(
    model: &str,
    messages: &[ChatMessage],
    temperature: Option<f64>,
    options: &Map<String, Value>,
) -> Value {
    let mut body = Map::new();
    body.insert("model".into(), json!(model));
    body.insert("messages".into(), json!(messages));
    if let Some(t) = temperature {
        body.insert("temperature".into(), json!(t));
    }
    let mut extra = Map::new();
    for (key, value) in options {
        if key == "extra_body" {
            if let Value::Object(map) = value {
                extra.extend(map.clone());
            }
        } else {
            body.insert(key.clone(), value.clone());
        }
    }
    body.extend(extra);
    Value::Object(body)
}

pub struct OpenAiCompatibleProvider {
    client: HttpClient,
    name: String,
    locality: Locality,
    no_temperature: Mutex<HashSet<String>>,
    thinking_way: Mutex<HashMap<String, String>>,
}

impl OpenAiCompatibleProvider {
    pub fn new(
        config: &ClientConfig,
        name: impl Into<String>,
        locality: Locality,
    ) -> Result<Self, ProviderError> {
        Ok(Self {
            client: HttpClient::new(config)?,
            name: name.into(),
            locality,
            no_temperature: Mutex::new(HashSet::new()),
            thinking_way: Mutex::new(HashMap::new()),
        })
    }

    fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
        mutex.lock().unwrap_or_else(|e| e.into_inner())
    }
    async fn create_plain(
        &self,
        request: &ChatRequest,
        messages: &[ChatMessage],
        options: &Map<String, Value>,
    ) -> Result<reqwest::Response, ProviderError> {
        let model = request.model.as_str();
        let retries = if request.single_attempt || request.hurry.is_some() {
            0
        } else {
            self.client.max_retries
        };
        let post = async |temperature| {
            let body = request_body(model, messages, temperature, options);
            self.client
                .send(
                    reqwest::Method::POST,
                    "chat/completions",
                    Some(&body),
                    retries,
                )
                .await
        };
        if !Self::lock(&self.no_temperature).contains(model) {
            match post(Some(request.temperature)).await {
                Err(ProviderError::Status {
                    status: 400,
                    message,
                    ..
                }) if !request.single_attempt && message.to_lowercase().contains("temperature") => {
                    Self::lock(&self.no_temperature).insert(model.to_string());
                }
                other => return other,
            }
        }
        post(None).await
    }
    async fn create(
        &self,
        request: &ChatRequest,
        options: &Map<String, Value>,
    ) -> Result<reqwest::Response, ProviderError> {
        let model = request.model.as_str();
        let state = Self::lock(&self.thinking_way).get(model).cloned();
        if let (Some(thinking), true) = (&request.thinking, state.as_deref() != Some("")) {
            let mut candidates = ways(thinking, self.locality == Locality::Local);
            if let Some(tried) = state.as_deref().filter(|t| !t.is_empty()) {
                candidates.retain(|way| way.name == tried);
            }
            let mut last: Option<ProviderError> = None;
            for way in &candidates {
                let mut attempt = options.clone();
                attempt.extend(way.fields.clone());
                let messages = way.messages(&request.messages);
                match self.create_plain(request, &messages, &attempt).await {
                    Ok(response) => {
                        Self::lock(&self.thinking_way)
                            .insert(model.to_string(), way.name.to_string());
                        return Ok(response);
                    }
                    Err(error) if !request.single_attempt && rejected_thinking(&error) => {
                        last = Some(error)
                    }
                    Err(error) => return Err(error),
                }
            }
            Self::lock(&self.thinking_way).insert(model.to_string(), String::new());
            let tried: Vec<&str> = candidates.iter().map(|w| w.name).collect();
            let last = last.map(|e| e.to_string()).unwrap_or_default();
            tracing_warn(model, &tried.join(", "), &last);
        }
        self.create_plain(request, &request.messages, options).await
    }
}

fn tracing_warn(model: &str, tried: &str, last: &str) {
    let last: String = last.chars().take(300).collect();
    tracing::warn!(
        "Thinking cannot be controlled for {model}: the server refused every way tried ({tried}); \
         the last said: {last}. Requests go without it."
    );
}

fn json_error(error: &reqwest::Error) -> ProviderError {
    if error.is_timeout() {
        ProviderError::Timeout(error.to_string())
    } else if error.is_decode() {
        ProviderError::Api(format!("The server's reply could not be read: {error}"))
    } else {
        ProviderError::Connection(error.to_string())
    }
}

struct StreamState {
    bytes: futures_util::stream::BoxStream<'static, reqwest::Result<bytes::Bytes>>,
    decoder: SseDecoder,
    ready: std::collections::VecDeque<ChatCompletionChunk>,
    failure: Option<ProviderError>,
    saw_finish_reason: bool,
    done: bool,
}
fn chunk_stream(response: reqwest::Response) -> ChunkStream {
    let state = StreamState {
        bytes: response.bytes_stream().boxed(),
        decoder: SseDecoder::new(),
        ready: Default::default(),
        failure: None,
        saw_finish_reason: false,
        done: false,
    };
    Box::pin(futures_util::stream::try_unfold(
        state,
        |mut state| async move {
            loop {
                if let Some(chunk) = state.ready.pop_front() {
                    return Ok(Some((chunk, state)));
                }
                if let Some(error) = state.failure.take() {
                    return Err(error);
                }
                if state.done {
                    return Ok(None);
                }
                let Some(next) = state.bytes.next().await else {
                    if state.saw_finish_reason {
                        return Ok(None);
                    }
                    return Err(ProviderError::Connection(
                        "Stream ended without a completion marker".into(),
                    ));
                };
                let bytes = next.map_err(|e| transport_error(&e))?;
                for event in state.decoder.feed(&bytes) {
                    if event.data.trim() == "[DONE]" {
                        state.done = true;
                        break;
                    }
                    if event.data.is_empty() {
                        continue;
                    }
                    let data: Value = match serde_json::from_str(&event.data) {
                        Ok(data) => data,
                        Err(e) => {
                            state.failure = Some(ProviderError::Api(format!(
                                "Could not parse a stream event: {e}"
                            )));
                            state.done = true;
                            break;
                        }
                    };
                    if let Some(error) = data
                        .get("error")
                        .filter(|e| !e.is_null() && *e != &Value::Bool(false))
                    {
                        let message = error
                            .get("message")
                            .and_then(Value::as_str)
                            .map_or_else(|| error.to_string(), String::from);
                        state.failure = Some(ProviderError::Api(message));
                        state.done = true;
                        break;
                    }
                    let chunk = ChatCompletionChunk(data);
                    state.saw_finish_reason |= chunk
                        .finish_reason()
                        .is_some_and(|reason| !reason.trim().is_empty());
                    state.ready.push_back(chunk);
                }
            }
        },
    ))
}

#[async_trait]
impl Provider for OpenAiCompatibleProvider {
    fn name(&self) -> &str {
        &self.name
    }

    fn locality(&self) -> Locality {
        self.locality
    }

    async fn complete(&self, request: ChatRequest) -> Result<ChatCompletion, ProviderError> {
        let response = self.create(&request, &request.options).await?;
        let body: Value = response.json().await.map_err(|e| json_error(&e))?;
        Ok(ChatCompletion(body))
    }

    async fn stream(&self, request: ChatRequest) -> Result<ChunkStream, ProviderError> {
        let mut options = request.options.clone();
        options.insert("stream".into(), json!(true));
        options.insert("stream_options".into(), json!({"include_usage": true}));
        let Some(limit) = request.hurry else {
            return self.create(&request, &options).await.map(chunk_stream);
        };
        tokio::time::timeout(limit, async {
            let response = self.create(&request, &options).await?;
            let mut stream = chunk_stream(response);
            let mut opening = Vec::new();
            while let Some(chunk) = stream.next().await {
                let chunk = chunk?;
                let started = chunk.content().is_some_and(|text| !text.is_empty())
                    || !chunk.reasoning().is_empty()
                    || chunk.finish_reason().is_some()
                    || chunk
                        .delta()
                        .and_then(|delta| delta.get("tool_calls"))
                        .and_then(Value::as_array)
                        .is_some_and(|calls| !calls.is_empty());
                opening.push(Ok(chunk));
                if started {
                    break;
                }
            }
            let opened: ChunkStream = Box::pin(futures_util::stream::iter(opening).chain(stream));
            Ok(opened)
        })
        .await
        .map_err(|_| {
            let seconds = limit.as_secs_f64();
            ProviderError::Timeout(format!("nothing came within {seconds} seconds"))
        })?
    }

    async fn embed(
        &self,
        model: &str,
        input: Value,
        options: Map<String, Value>,
    ) -> Result<Value, ProviderError> {
        let mut body = Map::new();
        body.insert("model".into(), json!(model));
        body.insert("input".into(), input);
        body.extend(options);
        let response = self
            .client
            .send(
                reqwest::Method::POST,
                "embeddings",
                Some(&Value::Object(body)),
                self.client.max_retries,
            )
            .await?;
        response.json().await.map_err(|e| json_error(&e))
    }

    async fn health_check(&self) -> Result<(), ProviderError> {
        self.client
            .send(
                reqwest::Method::GET,
                "models",
                None,
                self.client.max_retries,
            )
            .await
            .map(|_| ())
    }
}
impl OpenAiCompatibleProvider {
    pub fn remembered_thinking_way(&self, model: &str) -> Option<String> {
        Self::lock(&self.thinking_way).get(model).cloned()
    }
}

#[cfg(test)]
mod tests;
