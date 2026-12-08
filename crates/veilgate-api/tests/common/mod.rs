#![allow(dead_code)]
use std::sync::{Arc, Mutex, MutexGuard};

use async_trait::async_trait;
use futures_util::stream;
use serde_json::{Map, Value, json};
use veilgate_config::settings::{AnalysisMode, Settings};
use veilgate_core::error::GatewayError;
use veilgate_core::model::{Complexity, Locality, TaskType};
use veilgate_privacy::policy::RoutingPolicy;
use veilgate_privacy::schemas::RequestAnalysis;
use veilgate_providers::{
    ChatCompletion, ChatCompletionChunk, ChatRequest as ProviderRequest, ChunkStream, Provider,
    ProviderError,
};
use veilgate_services::analyzer::Analyzer;
use veilgate_services::gateway::{GatewayParts, GatewayService};

pub fn reply(content: &str) -> Value {
    json!({"model": "m", "choices": [{"message": {"content": content}}]})
}

pub struct FakeProvider {
    pub completion: Mutex<Value>,
    pub error: Mutex<Option<ProviderError>>,
    pub calls: Mutex<Vec<ProviderRequest>>,
    pub chunks: Mutex<Vec<Value>>,
    pub locality: Locality,
}

impl FakeProvider {
    pub fn new() -> Arc<Self> {
        Self::with(
            json!({"model": "resolved-model", "choices": [{"message": {"content": "hello"}}]}),
        )
    }

    pub fn with(completion: Value) -> Arc<Self> {
        Arc::new(Self {
            completion: Mutex::new(completion),
            error: Mutex::new(None),
            calls: Mutex::new(Vec::new()),
            chunks: Mutex::new(Vec::new()),
            locality: Locality::Local,
        })
    }

    pub fn failing(error: ProviderError) -> Arc<Self> {
        let provider = Self::new();
        *provider.error.lock().unwrap() = Some(error);
        provider
    }

    pub fn calls(&self) -> Vec<ProviderRequest> {
        self.calls.lock().unwrap().clone()
    }

    pub fn set_chunks(&self, chunks: Vec<Value>) {
        *self.chunks.lock().unwrap() = chunks;
    }

    pub fn messages(&self, call: usize) -> Value {
        serde_json::to_value(&self.calls()[call].messages).unwrap()
    }
}

#[async_trait]
impl Provider for FakeProvider {
    fn name(&self) -> &str {
        "fake"
    }

    fn locality(&self) -> Locality {
        self.locality
    }

    async fn complete(&self, request: ProviderRequest) -> Result<ChatCompletion, ProviderError> {
        self.calls.lock().unwrap().push(request);
        if let Some(error) = self.error.lock().unwrap().clone() {
            return Err(error);
        }
        Ok(ChatCompletion(self.completion.lock().unwrap().clone()))
    }

    async fn stream(&self, request: ProviderRequest) -> Result<ChunkStream, ProviderError> {
        self.calls.lock().unwrap().push(request);
        if let Some(error) = self.error.lock().unwrap().clone() {
            return Err(error);
        }
        let chunks: Vec<_> = self
            .chunks
            .lock()
            .unwrap()
            .iter()
            .cloned()
            .map(|c| Ok(ChatCompletionChunk(c)))
            .collect();
        Ok(Box::pin(stream::iter(chunks)))
    }

    async fn embed(
        &self,
        _model: &str,
        _input: Value,
        _options: Map<String, Value>,
    ) -> Result<Value, ProviderError> {
        Ok(json!({"data": [], "usage": {"prompt_tokens": 3}}))
    }

    async fn health_check(&self) -> Result<(), ProviderError> {
        Ok(())
    }
}

pub fn text_chunk(text: &str) -> Value {
    json!({"model": "streamed-model", "usage": null, "choices": [{"delta": {"content": text}}]})
}

pub fn usage_chunk(completion_tokens: u64) -> Value {
    json!({
        "model": "streamed-model",
        "usage": {"prompt_tokens": 3, "completion_tokens": completion_tokens, "total_tokens": 3 + completion_tokens},
        "choices": [],
    })
}

pub fn analysis(contains_personal_data: bool, complexity: Complexity) -> RequestAnalysis {
    RequestAnalysis {
        contains_personal_data,
        personal_data_types: if contains_personal_data {
            vec!["email".into()]
        } else {
            vec![]
        },
        personal_data_values: vec![],
        complexity,
        task_type: TaskType::General,
        reason: "Test analysis.".into(),
        usage: None,
    }
}

pub struct FakeAnalyzer {
    pub analysis: Mutex<RequestAnalysis>,
    pub inputs: Mutex<Vec<String>>,
    pub spot_name: Option<&'static str>,
}

impl FakeAnalyzer {
    pub fn new(analysis: RequestAnalysis) -> Arc<Self> {
        Arc::new(Self {
            analysis: Mutex::new(analysis),
            inputs: Mutex::new(Vec::new()),
            spot_name: None,
        })
    }

    pub fn simple() -> Arc<Self> {
        Self::new(RequestAnalysis {
            reason: "Simple general request.".into(),
            ..analysis(false, Complexity::Simple)
        })
    }

    pub fn inputs(&self) -> Vec<String> {
        self.inputs.lock().unwrap().clone()
    }
}

#[async_trait]
impl Analyzer for FakeAnalyzer {
    async fn analyze(&self, user_input: &str) -> Result<RequestAnalysis, GatewayError> {
        self.inputs.lock().unwrap().push(user_input.into());
        let mut result = self.analysis.lock().unwrap().clone();
        if let Some(name) = self.spot_name {
            let found = user_input.contains(name);
            result.contains_personal_data = found;
            result.personal_data_types = if found { vec!["name".into()] } else { vec![] };
            result.personal_data_values = if found { vec![name.into()] } else { vec![] };
        }
        Ok(result)
    }
}

pub struct Rig {
    pub service: Arc<GatewayService>,
    pub local: Arc<FakeProvider>,
    pub cloud: Arc<FakeProvider>,
    pub analyzer: Arc<FakeAnalyzer>,
}

pub struct Options {
    pub local_model: &'static str,
    pub cloud_model: &'static str,
    pub cloud_api_key: &'static str,
    pub local: Option<Arc<FakeProvider>>,
    pub cloud: Option<Arc<FakeProvider>>,
    pub cloud_dyn: Option<Arc<dyn Provider>>,
    pub local_dyn: Option<Arc<dyn Provider>>,
    pub analyzer: Option<Arc<FakeAnalyzer>>,
    pub analyzer_dyn: Option<Arc<dyn Analyzer>>,
    pub cloud_enabled: bool,
    pub usage_store: Option<veilgate_store::Store>,
    pub tweak: Box<dyn FnOnce(&mut Settings)>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            local_model: "local-default",
            cloud_model: "cloud-default",
            cloud_api_key: "cloud-key",
            local: None,
            cloud: None,
            cloud_dyn: None,
            local_dyn: None,
            analyzer: None,
            analyzer_dyn: None,
            cloud_enabled: true,
            usage_store: None,
            tweak: Box::new(|_| {}),
        }
    }
}

pub async fn make_service(options: Options) -> Rig {
    let local = options.local.unwrap_or_else(FakeProvider::new);
    let cloud = options.cloud.unwrap_or_else(FakeProvider::new);
    let analyzer = options.analyzer.unwrap_or_else(FakeAnalyzer::simple);
    let mut settings = Settings {
        local_model: options.local_model.into(),
        cloud_model: options.cloud_model.into(),
        cloud_api_key: options.cloud_api_key.into(),
        analysis_mode: AnalysisMode::Llm,
        analysis_cache_size: 0,
        ..Settings::default()
    };
    (options.tweak)(&mut settings);
    let service = GatewayService::new(GatewayParts {
        settings,
        local_provider: options.local_dyn.unwrap_or_else(|| local.clone()),
        cloud_provider: if options.cloud_api_key.is_empty() {
            None
        } else {
            Some(options.cloud_dyn.unwrap_or_else(|| cloud.clone()))
        },
        analyzer: options.analyzer_dyn.unwrap_or_else(|| analyzer.clone()),
        policy: RoutingPolicy::new(options.cloud_enabled),
        routing: None,
        providers: None,
        usage_store: options.usage_store,
    })
    .await;
    Rig {
        service,
        local,
        cloud,
        analyzer,
    }
}

pub fn run<F: std::future::Future>(body: F) -> F::Output {
    static LOCK: Mutex<()> = Mutex::new(());
    let _guard: MutexGuard<'_, ()> = LOCK.lock().unwrap_or_else(|p| p.into_inner());
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(body)
}

pub struct FailsMidStream {
    pub text: String,
    pub calls: Mutex<usize>,
}

#[async_trait]
impl Provider for FailsMidStream {
    fn name(&self) -> &str {
        "fails-mid-stream"
    }

    fn locality(&self) -> Locality {
        Locality::Cloud
    }

    async fn complete(&self, _request: ProviderRequest) -> Result<ChatCompletion, ProviderError> {
        Err(ProviderError::Connection("down".into()))
    }

    async fn stream(&self, _request: ProviderRequest) -> Result<ChunkStream, ProviderError> {
        *self.calls.lock().unwrap() += 1;
        let items = vec![
            Ok(ChatCompletionChunk(text_chunk(&self.text))),
            Err(ProviderError::Connection("Connection error.".into())),
        ];
        Ok(Box::pin(stream::iter(items)))
    }

    async fn embed(
        &self,
        _model: &str,
        _input: Value,
        _options: Map<String, Value>,
    ) -> Result<Value, ProviderError> {
        Ok(json!({}))
    }

    async fn health_check(&self) -> Result<(), ProviderError> {
        Ok(())
    }
}

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use http_body_util::BodyExt;
use tower::ServiceExt;
use veilgate_api::AppState;
use veilgate_store::Store;

pub const CHAT: &str = "please design a system";

pub struct Env {
    pub app: axum::Router,
    pub state: AppState,
    pub store: Store,
    pub service: Arc<GatewayService>,
    pub local: Arc<FakeProvider>,
    pub cloud: Arc<FakeProvider>,
}

pub struct Reply {
    pub status: StatusCode,
    pub headers: axum::http::HeaderMap,
    pub bytes: Vec<u8>,
}

impl Reply {
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.bytes)
            .unwrap_or_else(|e| panic!("not JSON ({e}): {}", self.text()))
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.bytes).into_owned()
    }

    pub fn code(&self) -> u16 {
        self.status.as_u16()
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|v| v.to_str().ok())
    }
}

impl Env {
    pub async fn new() -> Self {
        Self::with(|_| {}).await
    }

    pub async fn with(tweak: impl FnOnce(&mut Settings) + 'static) -> Self {
        Self::build(Options::default(), tweak).await
    }

    pub async fn build(mut options: Options, tweak: impl FnOnce(&mut Settings) + 'static) -> Self {
        let store = Store::memory().await.unwrap();
        options.usage_store = Some(store.clone());
        if options.analyzer.is_none() {
            options.analyzer = Some(FakeAnalyzer::new(analysis(false, Complexity::Complex)));
        }
        let mut settings = Settings::default();
        tweak(&mut settings);
        let rig = make_service(options).await;
        let state =
            AppState::with_parts(settings, Some(store.clone()), Some(rig.service.clone())).unwrap();
        Self {
            app: veilgate_api::app(state.clone()),
            state,
            store,
            service: rig.service,
            local: rig.local,
            cloud: rig.cloud,
        }
    }

    pub async fn send(
        &self,
        method: Method,
        path: &str,
        headers: &[(&str, &str)],
        body: Option<Value>,
    ) -> Reply {
        let mut builder = Request::builder().method(method).uri(path);
        for (k, v) in headers {
            builder = builder.header(*k, *v);
        }
        let request = match body {
            Some(b) => builder
                .header("content-type", "application/json")
                .body(Body::from(b.to_string())),
            None => builder.body(Body::empty()),
        }
        .unwrap();
        let response = self.app.clone().oneshot(request).await.unwrap();
        let (parts, body) = response.into_parts();
        Reply {
            status: parts.status,
            headers: parts.headers,
            bytes: body.collect().await.unwrap().to_bytes().to_vec(),
        }
    }

    pub async fn get(&self, path: &str) -> Reply {
        self.send(Method::GET, path, &[], None).await
    }

    pub async fn get_as(&self, path: &str, key: &str) -> Reply {
        self.send(Method::GET, path, &[("x-api-key", key)], None)
            .await
    }

    pub async fn post(&self, path: &str, body: Value) -> Reply {
        self.send(Method::POST, path, &[], Some(body)).await
    }

    pub async fn post_as(&self, path: &str, key: &str, body: Value) -> Reply {
        self.send(Method::POST, path, &[("x-api-key", key)], Some(body))
            .await
    }

    pub async fn delete_as(&self, path: &str, key: &str) -> Reply {
        self.send(Method::DELETE, path, &[("x-api-key", key)], None)
            .await
    }

    pub async fn create_key(&self, admin: Option<&str>, extra: Value) -> Value {
        let mut body = json!({"name": "team"});
        for (k, v) in extra.as_object().cloned().unwrap_or_default() {
            body[k] = v;
        }
        let headers: Vec<(&str, &str)> = admin.map(|a| ("x-api-key", a)).into_iter().collect();
        let reply = self
            .send(Method::POST, "/v1/veilgate/keys", &headers, Some(body))
            .await;
        assert_eq!(reply.code(), 201, "{}", reply.text());
        reply.json()
    }

    pub async fn chat(&self, key: Option<&str>, extra: Value) -> Reply {
        let mut body = json!({"messages": [{"role": "user", "content": CHAT}]});
        for (k, v) in extra.as_object().cloned().unwrap_or_default() {
            body[k] = v;
        }
        let bearer = key.map(|k| format!("Bearer {k}"));
        let headers: Vec<(&str, &str)> = bearer
            .as_deref()
            .map(|b| ("authorization", b))
            .into_iter()
            .collect();
        self.send(Method::POST, "/v1/veilgate/chat", &headers, Some(body))
            .await
    }

    pub async fn as_user(
        &self,
        method: Method,
        path: &str,
        token: &str,
        body: Option<Value>,
    ) -> Reply {
        let bearer = format!("Bearer {token}");
        self.send(method, path, &[("authorization", &bearer)], body)
            .await
    }

    pub async fn user_get(&self, path: &str, token: &str) -> Reply {
        self.as_user(Method::GET, path, token, None).await
    }

    pub async fn user_post(&self, path: &str, token: &str, body: Value) -> Reply {
        self.as_user(Method::POST, path, token, Some(body)).await
    }

    pub async fn user_put(&self, path: &str, token: &str, body: Value) -> Reply {
        self.as_user(Method::PUT, path, token, Some(body)).await
    }

    pub async fn user_delete(&self, path: &str, token: &str) -> Reply {
        self.as_user(Method::DELETE, path, token, None).await
    }

    pub async fn register(&self, username: &str, password: &str) -> Reply {
        self.post(
            "/v1/veilgate/auth/register",
            json!({"username": username, "password": password}),
        )
        .await
    }

    pub async fn login(&self, username: &str, password: &str) -> Reply {
        self.post(
            "/v1/veilgate/auth/login",
            json!({"username": username, "password": password}),
        )
        .await
    }

    pub async fn token(&self, username: &str) -> String {
        let reply = self.register(username, PASSWORD).await;
        assert_eq!(reply.code(), 201, "{}", reply.text());
        reply.json()["token"].as_str().unwrap().to_string()
    }
}

pub const PASSWORD: &str = "correct horse";

pub async fn blank_env(tweak: impl FnOnce(&mut Settings)) -> Env {
    let store = Store::memory().await.unwrap();
    let mut settings = Settings::default();
    tweak(&mut settings);
    let state = AppState::with_parts(settings, Some(store.clone()), None).unwrap();
    let base = Env::new().await;
    Env {
        app: veilgate_api::app(state.clone()),
        state,
        store,
        ..base
    }
}

pub async fn env_for(
    settings: Settings,
    service: Arc<GatewayService>,
    local: Arc<FakeProvider>,
    cloud: Arc<FakeProvider>,
) -> Env {
    let state = AppState::with_parts(settings, None, Some(service.clone())).unwrap();
    Env {
        app: veilgate_api::app(state.clone()),
        state,
        store: Store::memory().await.unwrap(),
        service,
        local,
        cloud,
    }
}

pub fn sse_chunks(text: &str) -> (Vec<Value>, bool) {
    let mut chunks = Vec::new();
    let mut done = false;
    for line in text.lines() {
        if let Some(data) = line.strip_prefix("data: ") {
            if data == "[DONE]" {
                done = true;
            } else {
                chunks.push(serde_json::from_str(data).unwrap());
            }
        }
    }
    (chunks, done)
}

pub struct Script {
    pub steps: Mutex<std::collections::VecDeque<Value>>,
    pub calls: Mutex<Vec<ProviderRequest>>,
}

impl Script {
    pub fn new(steps: Vec<Value>) -> Arc<Self> {
        Arc::new(Self {
            steps: Mutex::new(steps.into()),
            calls: Mutex::new(Vec::new()),
        })
    }

    pub fn calls(&self) -> Vec<ProviderRequest> {
        self.calls.lock().unwrap().clone()
    }

    pub fn messages(&self, call: usize) -> Vec<Value> {
        self.calls()[call]
            .messages
            .iter()
            .map(|m| serde_json::to_value(m).unwrap())
            .collect()
    }
}

#[async_trait]
impl Provider for Script {
    fn name(&self) -> &str {
        "script"
    }

    fn locality(&self) -> Locality {
        Locality::Cloud
    }

    async fn complete(&self, request: ProviderRequest) -> Result<ChatCompletion, ProviderError> {
        self.calls.lock().unwrap().push(request);
        let step = self.steps.lock().unwrap().pop_front();
        step.map(ChatCompletion)
            .ok_or_else(|| ProviderError::Connection("the script ran out".into()))
    }

    async fn stream(&self, _request: ProviderRequest) -> Result<ChunkStream, ProviderError> {
        Err(ProviderError::Connection("not scripted".into()))
    }

    async fn embed(
        &self,
        _m: &str,
        _i: Value,
        _o: Map<String, Value>,
    ) -> Result<Value, ProviderError> {
        Ok(json!({}))
    }

    async fn health_check(&self) -> Result<(), ProviderError> {
        Ok(())
    }
}

pub fn completion(content: Option<&str>, calls: &[(&str, &str)]) -> Value {
    let tool_calls: Vec<Value> = calls
        .iter()
        .enumerate()
        .map(|(position, (name, arguments))| {
            json!({"id": format!("call_{position}"), "type": "function",
                   "function": {"name": name, "arguments": arguments}})
        })
        .collect();
    json!({
        "id": "cmpl", "object": "chat.completion", "created": 0, "model": "cloud-model",
        "choices": [{
            "index": 0,
            "finish_reason": if tool_calls.is_empty() { "stop" } else { "tool_calls" },
            "message": {
                "role": "assistant",
                "content": content,
                "tool_calls": if tool_calls.is_empty() { Value::Null } else { Value::Array(tool_calls) },
            },
        }],
        "usage": {"prompt_tokens": 5, "completion_tokens": 2, "total_tokens": 7},
    })
}

pub async fn scripted_env(
    steps: Vec<Value>,
    tweak: impl FnOnce(&mut Settings) + 'static,
) -> (Env, Arc<Script>) {
    let script = Script::new(steps);
    let env = Env::build(
        Options {
            local_dyn: Some(script.clone()),
            cloud_dyn: Some(script.clone()),
            ..Options::default()
        },
        tweak,
    )
    .await;
    (env, script)
}
