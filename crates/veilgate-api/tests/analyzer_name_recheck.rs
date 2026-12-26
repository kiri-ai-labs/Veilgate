use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{Map, Value, json};
use veilgate_config::routing::RoutingConfig;
use veilgate_config::settings::Settings;
use veilgate_core::model::Locality;
use veilgate_privacy::schemas::RequestAnalysis;
use veilgate_providers::{ChatCompletion, ChatRequest, ChunkStream, Provider, ProviderError};
use veilgate_routing::RuleEngine;
use veilgate_services::analyzer::{Analyzer, RequestAnalyzer};
use veilgate_services::health::Health;

const EMPTY: &str =
    r#"{"contains_personal_data": false, "personal_data_types": [], "personal_data_values": []}"#;
const NAMED: &str = r#"{"contains_personal_data": true, "personal_data_types": ["person_name"], "personal_data_values": ["王小明"]}"#;
const ABSENT: &str = r#"{"contains_personal_data": true, "personal_data_types": ["person_name"], "personal_data_values": ["陳大文"]}"#;
const PLACE: &str = r#"{"contains_personal_data": true, "personal_data_types": ["person_name"], "personal_data_values": ["台北車站"]}"#;
const PLAIN_TASK: &str = "請幫我整理今天的會議重點";
const NAMED_TASK: &str = "請把會議紀錄寄給王小明";
const PLACE_TASK: &str = "請在台北車站等我";

struct Queued {
    locality: Locality,
    replies: Mutex<VecDeque<Value>>,
    calls: Mutex<Vec<ChatRequest>>,
}

impl Queued {
    fn new(locality: Locality, replies: &[&str]) -> Arc<Self> {
        Arc::new(Self {
            locality,
            replies: Mutex::new(replies.iter().copied().map(reply).collect()),
            calls: Mutex::new(Vec::new()),
        })
    }

    fn calls(&self) -> Vec<ChatRequest> {
        self.calls.lock().unwrap().clone()
    }
}

#[async_trait]
impl Provider for Queued {
    fn name(&self) -> &str {
        "queued"
    }

    fn locality(&self) -> Locality {
        self.locality
    }

    async fn complete(&self, request: ChatRequest) -> Result<ChatCompletion, ProviderError> {
        self.calls.lock().unwrap().push(request);
        let next = self.replies.lock().unwrap().pop_front();
        next.map(ChatCompletion)
            .ok_or_else(|| ProviderError::Connection("the queue ran out".into()))
    }

    async fn stream(&self, _request: ChatRequest) -> Result<ChunkStream, ProviderError> {
        Err(ProviderError::Connection("not queued".into()))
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

fn reply(content: &str) -> Value {
    json!({"model": "m", "choices": [{"message": {"content": content}}]})
}

fn block_on<F: Future>(body: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(body)
}

fn name_focused(call: &ChatRequest) -> bool {
    serde_json::to_string(&call.messages)
        .unwrap()
        .contains("Name focus")
}

async fn analyze(provider: &Arc<Queued>, name_recheck: bool, input: &str) -> RequestAnalysis {
    let settings = Settings {
        analysis_name_recheck: name_recheck,
        ..Settings::default()
    };
    let engine = RuleEngine::new(
        RoutingConfig::from_value(json!({
            "providers": [{"name": "queued", "locality": "local", "models": [{"id": "qwen"}]}],
            "defaults": {"local": {"provider": "queued"}},
            "analysis": {"provider": "queued"},
        }))
        .unwrap(),
    );
    let route = engine.resolve(&engine.config().analysis[0]).unwrap();
    let provider: Arc<dyn Provider> = provider.clone();
    let health = Health::new(
        &settings,
        HashMap::from([("queued".to_string(), provider.clone())]),
    );
    RequestAnalyzer::new(vec![(route, provider)], &settings, health)
        .analyze(input)
        .await
        .unwrap()
}

#[test]
fn flag_off_gives_one_call_for_han_text_without_names() {
    block_on(async {
        let provider = Queued::new(Locality::Local, &[EMPTY, NAMED]);

        let result = analyze(&provider, false, PLAIN_TASK).await;

        let calls = provider.calls();
        assert_eq!(calls.len(), 1);
        assert!(!name_focused(&calls[0]));
        assert!(!result.contains_personal_data);
        assert!(result.personal_data_values.is_empty());
    });
}

#[test]
fn flag_on_local_rechecks_once_with_name_focus() {
    block_on(async {
        let provider = Queued::new(Locality::Local, &[EMPTY, EMPTY]);

        analyze(&provider, true, PLAIN_TASK).await;

        let calls = provider.calls();
        assert_eq!(calls.len(), 2);
        assert!(!name_focused(&calls[0]));
        assert!(name_focused(&calls[1]));
    });
}

#[test]
fn exact_name_from_the_recheck_is_merged() {
    block_on(async {
        let provider = Queued::new(Locality::Local, &[EMPTY, NAMED]);

        let result = analyze(&provider, true, NAMED_TASK).await;

        assert_eq!(provider.calls().len(), 2);
        assert!(result.contains_personal_data);
        assert!(
            result
                .personal_data_types
                .iter()
                .any(|t| t == "person_name")
        );
        assert!(result.personal_data_values.iter().any(|v| v == "王小明"));
    });
}

#[test]
fn an_existing_grounded_name_skips_the_recheck() {
    block_on(async {
        let provider = Queued::new(Locality::Local, &[NAMED]);

        let result = analyze(&provider, true, NAMED_TASK).await;

        assert_eq!(provider.calls().len(), 1);
        assert_eq!(result.personal_data_values, ["王小明"]);
    });
}

#[test]
fn recheck_error_preserves_the_primary_result() {
    block_on(async {
        let provider = Queued::new(Locality::Local, &[EMPTY]);

        let result = analyze(&provider, true, PLAIN_TASK).await;

        assert_eq!(provider.calls().len(), 2);
        assert!(!result.contains_personal_data);
        assert!(result.personal_data_values.is_empty());
    });
}

#[test]
fn name_missing_from_the_input_is_rejected() {
    block_on(async {
        let provider = Queued::new(Locality::Local, &[EMPTY, ABSENT]);

        let result = analyze(&provider, true, PLAIN_TASK).await;

        assert_eq!(provider.calls().len(), 2);
        assert!(!result.personal_data_values.iter().any(|v| v == "陳大文"));
        assert!(
            !result
                .personal_data_types
                .iter()
                .any(|t| t == "person_name")
        );
    });
}

#[test]
fn public_place_from_the_recheck_is_rejected() {
    block_on(async {
        let provider = Queued::new(Locality::Local, &[EMPTY, PLACE]);

        let result = analyze(&provider, true, PLACE_TASK).await;

        assert_eq!(provider.calls().len(), 2);
        assert!(!result.personal_data_values.iter().any(|v| v == "台北車站"));
        assert!(
            !result
                .personal_data_types
                .iter()
                .any(|t| t == "person_name")
        );
    });
}
