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
    pub analyzer: Option<Arc<FakeAnalyzer>>,
    pub cloud_enabled: bool,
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
            analyzer: None,
            cloud_enabled: true,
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
        local_provider: local.clone(),
        cloud_provider: if options.cloud_api_key.is_empty() {
            None
        } else {
            Some(options.cloud_dyn.unwrap_or_else(|| cloud.clone()))
        },
        analyzer: analyzer.clone(),
        policy: RoutingPolicy::new(options.cloud_enabled),
        routing: None,
        providers: None,
        usage_store: None,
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
