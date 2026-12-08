mod common;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use common::{Env, FakeAnalyzer, FakeProvider, Options, analysis, env_for, make_service, run};
use serde_json::{Map, Value, json};
use veilgate_config::routing::config_from_settings;
use veilgate_config::settings::Settings;
use veilgate_core::model::{Complexity, Locality};
use veilgate_providers::{
    ChatCompletion, ChatRequest as ProviderRequest, ChunkStream, Provider, ProviderError,
};

fn hi() -> Value {
    json!([{"role": "user", "content": "hi"}])
}

async fn aliased() -> Env {
    let (local, cloud) = (FakeProvider::new(), FakeProvider::new());
    let rig = make_service(Options {
        local_model: "qwen2.5:7b",
        cloud_model: "gpt-real",
        local: Some(local.clone()),
        cloud: Some(cloud.clone()),
        analyzer: Some(FakeAnalyzer::new(analysis(false, Complexity::Simple))),
        tweak: Box::new(|s| {
            s.local_model_alias = "house-model".into();
            s.cloud_model_alias = "smart".into();
        }),
        ..Options::default()
    })
    .await;
    let settings = Settings {
        local_model: "qwen2.5:7b".into(),
        local_model_alias: "house-model".into(),
        cloud_model: "gpt-real".into(),
        cloud_model_alias: "smart".into(),
        cloud_api_key: "cloud-key".into(),
        ..Settings::default()
    };
    env_for(settings, rig.service, local, cloud).await
}

#[test]
fn alias_replaces_the_model_name_everywhere_clients_look() {
    run(async {
        let env = aliased().await;
        let listed = env.get("/v1/models").await.json();
        let ids: Vec<&str> = listed["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["id"].as_str().unwrap())
            .collect();
        assert!(ids.contains(&"house-model") && ids.contains(&"smart"));
        assert!(!ids.contains(&"qwen2.5:7b") && !ids.contains(&"gpt-real"));

        let raw = env
            .post(
                "/v1/chat/completions",
                json!({"model": "veilgate-local", "messages": hi()}),
            )
            .await;
        assert_eq!(raw.json()["model"], "house-model");
        assert_eq!(raw.header("x-veilgate-model"), Some("house-model"));
        assert_eq!(env.local.calls().last().unwrap().model, "qwen2.5:7b");

        let config = env.get("/v1/veilgate/config").await.json();
        assert_eq!(config["local_model"], "house-model");
        assert_eq!(config["cloud_model"], "smart");
    });
}

#[test]
fn alias_and_real_name_both_select_the_model() {
    run(async {
        let env = aliased().await;
        for name in ["smart", "gpt-real"] {
            let raw = env
                .post(
                    "/v1/chat/completions",
                    json!({"model": name, "messages": hi()}),
                )
                .await;
            assert_eq!(raw.header("x-veilgate-provider"), Some("cloud"), "{name}");
            assert_eq!(env.cloud.calls().last().unwrap().model, "gpt-real");
        }
    });
}

#[test]
fn streamed_events_use_the_alias() {
    run(async {
        let env = aliased().await;
        env.local.set_chunks(vec![common::text_chunk("hi")]);
        let text = env
            .post(
                "/v1/veilgate/chat/stream",
                json!({"messages": hi(), "provider_selection": "local"}),
            )
            .await
            .text();
        assert!(!text.contains("\"model\":\"qwen2.5:7b\""), "{text}");
        assert!(text.contains("\"model\":\"house-model\""), "{text}");
    });
}

#[test]
fn local_and_cloud_may_share_a_model_name() {
    let settings = Settings {
        local_model: "gemma3:4b".into(),
        cloud_model: "gemma3:4b".into(),
        cloud_api_key: "key".into(),
        ..Settings::default()
    };
    let config = config_from_settings(&settings, true);
    let ids: Vec<&str> = config
        .providers
        .iter()
        .map(|p| p.models[0].id.as_str())
        .collect();
    assert_eq!(ids, ["gemma3:4b", "gemma3:4b"]);
}

struct Embedder {
    inner: Arc<FakeProvider>,
    embedded: Mutex<Vec<(String, Value)>>,
}

impl Embedder {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: FakeProvider::new(),
            embedded: Mutex::new(vec![]),
        })
    }

    fn embedded(&self) -> Vec<(String, Value)> {
        self.embedded.lock().unwrap().clone()
    }
}

#[async_trait]
impl Provider for Embedder {
    fn name(&self) -> &str {
        "embedder"
    }
    fn locality(&self) -> Locality {
        self.inner.locality()
    }
    async fn complete(&self, r: ProviderRequest) -> Result<ChatCompletion, ProviderError> {
        self.inner.complete(r).await
    }
    async fn stream(&self, r: ProviderRequest) -> Result<ChunkStream, ProviderError> {
        self.inner.stream(r).await
    }
    async fn embed(
        &self,
        model: &str,
        input: Value,
        _o: Map<String, Value>,
    ) -> Result<Value, ProviderError> {
        let count = input.as_array().map_or(1, Vec::len);
        self.embedded
            .lock()
            .unwrap()
            .push((model.to_string(), input));
        Ok(json!({
            "object": "list", "model": model,
            "data": (0..count).map(|i| json!({"object": "embedding", "index": i, "embedding": [0.1, 0.2, 0.3]})).collect::<Vec<_>>(),
            "usage": {"prompt_tokens": 7, "total_tokens": 7},
        }))
    }
    async fn health_check(&self) -> Result<(), ProviderError> {
        Ok(())
    }
}

async fn embed_env(embedding_model: &'static str) -> (Env, Arc<Embedder>, Arc<Embedder>) {
    let (local, cloud) = (Embedder::new(), Embedder::new());
    let env = Env::build(
        Options {
            local_dyn: Some(local.clone()),
            cloud_dyn: Some(cloud.clone()),
            local_model: "local-model",
            cloud_model: "cloud-model",
            tweak: Box::new(move |s| s.embedding_model = embedding_model.into()),
            ..Options::default()
        },
        move |s| {
            s.embedding_model = embedding_model.into();
            s.local_model = "local-model".into();
            s.cloud_model = "cloud-model".into();
        },
    )
    .await;
    (env, local, cloud)
}

#[test]
fn embeddings_run_on_the_local_model_only() {
    run(async {
        let (env, local, cloud) = embed_env("nomic-embed-text").await;
        let result = env
            .post(
                "/v1/embeddings",
                json!({"model": "veilgate-embed", "input": ["alex@example.com", "two"]}),
            )
            .await
            .json();

        assert_eq!(result["data"].as_array().unwrap().len(), 2);
        assert_eq!(result["data"][0]["embedding"], json!([0.1, 0.2, 0.3]));
        let (model, input) = local.embedded().pop().unwrap();
        assert_eq!(model, "nomic-embed-text");
        assert_eq!(input, json!(["alex@example.com", "two"]));
        assert!(cloud.embedded().is_empty());
        let listed = env.get("/v1/models").await.json();
        assert!(
            listed["data"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m["id"] == "veilgate-embed")
        );
        let stats = env.store.stats(1, 0, Default::default()).await.unwrap();
        assert_eq!(stats["requests"], 1);
        assert_eq!(stats["prompt_tokens"], 7);
    });
}

#[test]
fn the_configured_model_name_also_works() {
    run(async {
        let (env, local, _) = embed_env("nomic-embed-text").await;
        env.post(
            "/v1/embeddings",
            json!({"model": "nomic-embed-text", "input": "hello"}),
        )
        .await;
        assert_eq!(local.embedded().pop().unwrap().1, json!("hello"));
    });
}

#[test]
fn unknown_or_unconfigured_embedding_model() {
    run(async {
        let (env, _, _) = embed_env("nomic-embed-text").await;
        let unknown = env
            .post(
                "/v1/embeddings",
                json!({"model": "text-embedding-3-small", "input": "x"}),
            )
            .await;
        assert_eq!(unknown.code(), 404);
        let (env, _, _) = embed_env("").await;
        let unset = env
            .post(
                "/v1/embeddings",
                json!({"model": "veilgate-embed", "input": "x"}),
            )
            .await;
        assert!(unset.code() >= 400);
        assert!(unset.text().contains("Models page"), "{}", unset.text());
    });
}
