mod common;

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use axum::http::Method;
use common::{Env, FakeProvider, Options, Reply, env_for, make_service, run, sse_chunks};
use serde_json::{Value, json};
use veilgate_config::routing::RoutingConfig;
use veilgate_config::settings::{AnalysisMode, Settings};
use veilgate_core::error::GatewayError;
use veilgate_core::model::{Complexity, TaskType};
use veilgate_privacy::policy::RoutingPolicy;
use veilgate_privacy::schemas::RequestAnalysis;
use veilgate_providers::{Provider, ProviderError};
use veilgate_services::analyzer::Analyzer;
use veilgate_services::gateway::{GatewayParts, GatewayService};

struct SimpleAnalyzer;

#[async_trait]
impl Analyzer for SimpleAnalyzer {
    async fn analyze(&self, user_input: &str) -> Result<RequestAnalysis, GatewayError> {
        let personal = user_input.contains('@');
        Ok(RequestAnalysis {
            contains_personal_data: personal,
            personal_data_types: if personal {
                vec!["email".into()]
            } else {
                vec![]
            },
            personal_data_values: vec![],
            complexity: if user_input.contains("design") {
                Complexity::Complex
            } else {
                Complexity::Simple
            },
            task_type: TaskType::General,
            reason: "test".into(),
            usage: None,
        })
    }
}

fn echo(name: &str, reply: &str) -> Arc<FakeProvider> {
    FakeProvider::with(json!({
        "model": format!("{name}-resolved"),
        "choices": [{"message": {"content": reply}, "finish_reason": "stop"}],
        "usage": {"prompt_tokens": 4, "completion_tokens": 2, "total_tokens": 6},
    }))
}

fn echo_stream(name: &str, reply: &str) -> Vec<Value> {
    let model = format!("{name}-resolved");
    let mut chunks: Vec<Value> = reply
        .chars()
        .collect::<Vec<_>>()
        .chunks(4)
        .map(|piece| {
            json!({"model": model, "usage": null,
                   "choices": [{"delta": {"content": piece.iter().collect::<String>()}, "finish_reason": null}]})
        })
        .collect();
    chunks.push(json!({"model": model, "usage": null,
                       "choices": [{"delta": {"content": null}, "finish_reason": "stop"}]}));
    chunks.push(json!({"model": model,
                       "usage": {"prompt_tokens": 4, "completion_tokens": 3, "total_tokens": 7},
                       "choices": []}));
    chunks
}

struct Gateway {
    env: Env,
}

async fn gateway_with(gateway_api_key: &str, cloud: bool) -> Gateway {
    let (local, cloud_provider) = (echo("local", "Hello there"), echo("cloud", "Hello there"));
    local.set_chunks(echo_stream("local", "Hello there"));
    cloud_provider.set_chunks(echo_stream("cloud", "Hello there"));
    let key = if cloud { "cloud-key" } else { "" };
    let rig = make_service(Options {
        local_model: "local-model",
        cloud_model: "cloud-model",
        cloud_api_key: key,
        local: Some(local.clone()),
        cloud: Some(cloud_provider.clone()),
        analyzer_dyn: Some(Arc::new(SimpleAnalyzer)),
        ..Options::default()
    })
    .await;
    let settings = Settings {
        local_model: "local-model".into(),
        cloud_model: "cloud-model".into(),
        cloud_api_key: key.into(),
        gateway_api_key: gateway_api_key.into(),
        ..Settings::default()
    };
    Gateway {
        env: env_for(settings, rig.service, local, cloud_provider).await,
    }
}

async fn gateway() -> Gateway {
    gateway_with("", true).await
}

impl Gateway {
    async fn complete(&self, body: Value) -> Reply {
        self.env.post("/v1/chat/completions", body).await
    }

    async fn ask(&self, model: &str, content: Value) -> Reply {
        self.complete(json!({"model": model, "messages": [{"role": "user", "content": content}]}))
            .await
    }
}

#[test]
fn chat_completion_matches_openai_shape() {
    run(async {
        let g = gateway().await;
        let raw = g.ask("veilgate-auto", json!("hi")).await;
        let completion = raw.json();

        assert_eq!(raw.code(), 200, "{}", raw.text());
        assert_eq!(completion["object"], "chat.completion");
        assert_eq!(
            completion["choices"][0]["message"]["content"],
            "Hello there"
        );
        assert_eq!(completion["choices"][0]["finish_reason"], "stop");
        assert_eq!(completion["model"], "local-resolved");
        assert_eq!(completion["usage"]["total_tokens"], 6);
        assert_eq!(raw.header("x-veilgate-provider"), Some("local"));
        assert_eq!(completion["veilgate"]["routing"]["provider"], "local");
        assert!(g.env.cloud.calls().is_empty());
    });
}

#[test]
fn streaming_completion_yields_sdk_chunks_and_usage() {
    run(async {
        let g = gateway().await;
        let reply = g
            .complete(json!({
                "model": "veilgate-auto",
                "messages": [{"role": "user", "content": "please design a system"}],
                "stream": true,
                "stream_options": {"include_usage": true},
            }))
            .await;
        assert_eq!(reply.code(), 200, "{}", reply.text());
        assert!(
            reply
                .header("content-type")
                .unwrap()
                .starts_with("text/event-stream")
        );
        let (chunks, done) = sse_chunks(&reply.text());

        assert!(done);
        let text: String = chunks
            .iter()
            .filter_map(|c| c["choices"][0]["delta"]["content"].as_str())
            .collect();
        assert_eq!(text, "Hello there");
        assert_eq!(chunks[0]["choices"][0]["delta"]["role"], "assistant");
        let finishes: Vec<&Value> = chunks
            .iter()
            .filter(|c| !c["choices"].as_array().unwrap().is_empty())
            .map(|c| &c["choices"][0]["finish_reason"])
            .collect();
        assert_eq!(*finishes.last().unwrap(), "stop");
        let last = chunks.last().unwrap();
        assert_eq!(last["choices"], json!([]));
        assert_eq!(last["usage"]["completion_tokens"], 3);
        assert!(!g.env.cloud.calls().is_empty() && g.env.local.calls().is_empty());
    });
}

#[test]
fn model_aliases_and_configured_names_pick_the_provider() {
    run(async {
        let g = gateway().await;
        for (model, provider) in [
            ("veilgate-cloud", "cloud"),
            ("veilgate-local", "local"),
            ("cloud-model", "cloud"),
            ("local-model", "local"),
        ] {
            let raw = g.ask(model, json!("hi")).await;
            assert_eq!(raw.header("x-veilgate-provider"), Some(provider), "{model}");
        }
    });
}

#[test]
fn unknown_model_returns_openai_not_found() {
    run(async {
        let g = gateway().await;
        let raw = g.ask("gpt-nope", json!("hi")).await;
        assert_eq!(raw.code(), 404);
        assert_eq!(raw.json()["error"]["code"], "model_not_found");
    });
}

#[test]
fn tool_calling_is_rejected_clearly() {
    run(async {
        let g = gateway().await;
        let raw = g
            .complete(json!({
                "model": "veilgate-auto",
                "messages": [{"role": "user", "content": "hi"}],
                "tools": [{"type": "function", "function": {"name": "f", "parameters": {"type": "object"}}}],
            }))
            .await;
        assert_eq!(raw.code(), 400);
        assert!(
            raw.json()["error"]["message"]
                .as_str()
                .unwrap()
                .contains("Tool calling"),
            "{}",
            raw.text()
        );
    });
}

#[test]
fn generation_options_are_forwarded_to_the_provider() {
    run(async {
        let g = gateway().await;
        g.complete(json!({
            "model": "veilgate-local",
            "messages": [{"role": "user", "content": "hi"}],
            "max_tokens": 50, "top_p": 0.5, "stop": ["END"], "temperature": 0.9,
        }))
        .await;

        let calls = g.env.local.calls();
        let call = &calls[0];
        assert_eq!(call.options["max_tokens"], 50);
        assert_eq!(call.options["top_p"], 0.5);
        assert_eq!(call.options["stop"], json!(["END"]));
        assert!((call.temperature - 0.9).abs() < 1e-9);
    });
}

#[test]
fn personal_data_is_redacted_upstream_and_restored_for_the_client() {
    run(async {
        let g = gateway().await;
        *g.env.cloud.completion.lock().unwrap() = json!({
            "model": "cloud-resolved",
            "choices": [{"message": {"content": "Sent to [EMAIL_1]."}, "finish_reason": "stop"}],
            "usage": {"prompt_tokens": 4, "completion_tokens": 2, "total_tokens": 6},
        });

        let completion = g
            .ask("veilgate-cloud", json!("Email alex@example.com"))
            .await
            .json();

        assert_eq!(
            completion["choices"][0]["message"]["content"],
            "Sent to alex@example.com."
        );
        assert!(
            !g.env
                .cloud
                .messages(0)
                .to_string()
                .contains("alex@example.com")
        );
    });
}

#[test]
fn bearer_token_is_accepted_as_the_gateway_key() {
    run(async {
        let g = gateway_with("secret", true).await;
        let body =
            json!({"model": "veilgate-auto", "messages": [{"role": "user", "content": "hi"}]});
        let ok = g
            .env
            .user_post("/v1/chat/completions", "secret", body.clone())
            .await;
        assert_eq!(ok.code(), 200, "{}", ok.text());
        assert!(!ok.json()["choices"].as_array().unwrap().is_empty());
        let wrong = g.env.user_post("/v1/chat/completions", "wrong", body).await;
        assert_eq!(wrong.code(), 401);
    });
}

#[test]
fn models_endpoint_lists_aliases_and_configured_models() {
    run(async {
        let g = gateway().await;
        let listed = g.env.get("/v1/models").await.json();
        let ids: Vec<&str> = listed["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["id"].as_str().unwrap())
            .collect();
        assert_eq!(listed["object"], "list");
        assert_eq!(
            ids,
            [
                "veilgate-auto",
                "veilgate-local",
                "veilgate-cloud",
                "local-model",
                "cloud-model"
            ]
        );
    });
}

#[test]
fn streaming_request_errors_get_an_http_status() {
    run(async {
        let g = gateway_with("", false).await;
        let reply = g
            .complete(json!({
                "model": "veilgate-cloud",
                "messages": [{"role": "user", "content": "hi"}],
                "stream": true,
            }))
            .await;
        assert_eq!(reply.code(), 503, "{}", reply.text());
    });
}

#[test]
fn dashboard_config_endpoint() {
    run(async {
        let g = gateway().await;
        let body = g.env.get("/v1/veilgate/config").await.json();

        assert_eq!(body["local_model"], "local-model");
        assert_eq!(body["cloud_enabled"], true);
        assert_eq!(body["redact_local"], true);
    });
}

#[test]
fn streaming_fallback_is_reported_in_headers() {
    run(async {
        let g = gateway().await;
        *g.env.cloud.error.lock().unwrap() =
            Some(ProviderError::Connection("Connection error.".into()));

        let reply = g
            .complete(json!({
                "model": "veilgate-auto",
                "messages": [{"role": "user", "content": "please design a system"}],
                "stream": true,
            }))
            .await;
        let (chunks, _) = sse_chunks(&reply.text());
        let text: String = chunks
            .iter()
            .filter_map(|c| c["choices"][0]["delta"]["content"].as_str())
            .collect();

        assert_eq!(text, "Hello there");
        assert_eq!(reply.header("x-veilgate-provider"), Some("local"));
        assert_eq!(reply.header("x-veilgate-fallback-from"), Some("cloud"));
    });
}

fn routing_config(rules: Value) -> RoutingConfig {
    RoutingConfig::from_value(json!({
        "providers": [
            {"name": "ollama", "locality": "local", "models": [{"id": "qwen"}]},
            {"name": "gemini", "locality": "cloud", "api_key": "k",
             "models": [{"id": "flash", "output_cost_per_million": 2.5}, {"id": "pro"}]},
        ],
        "defaults": {"local": {"provider": "ollama"}, "cloud": {"provider": "gemini"}},
        "analysis": {"provider": "ollama"},
        "privacy": {"never_cloud": ["taiwan_id"]},
        "rules": rules,
    }))
    .unwrap()
}

async fn routed_env(rules: Value) -> Env {
    let (local, gemini) = (echo("local", "Hello there"), echo("gemini", "Hello there"));
    gemini.set_chunks(echo_stream("gemini", "Hello there"));
    local.set_chunks(echo_stream("local", "Hello there"));
    let mut providers: HashMap<String, Arc<dyn Provider>> = HashMap::new();
    providers.insert("ollama".into(), local.clone());
    providers.insert("gemini".into(), gemini.clone());
    let settings = Settings {
        analysis_mode: AnalysisMode::Llm,
        analysis_cache_size: 0,
        ..Settings::default()
    };
    let service = GatewayService::new(GatewayParts {
        settings: settings.clone(),
        local_provider: local.clone(),
        cloud_provider: None,
        analyzer: Arc::new(SimpleAnalyzer),
        policy: RoutingPolicy::new(false),
        routing: Some(routing_config(rules)),
        providers: Some(providers),
        usage_store: None,
    })
    .await;
    env_for(settings, service, local, gemini).await
}

#[test]
fn routing_config_models_are_listed_and_can_be_pinned() {
    run(async {
        let env = routed_env(json!([])).await;
        let listed = env.get("/v1/models").await.json();
        let ids: Vec<&str> = listed["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["id"].as_str().unwrap())
            .collect();
        let raw = env
            .post(
                "/v1/chat/completions",
                json!({"model": "pro", "messages": [{"role": "user", "content": "hi"}]}),
            )
            .await;

        assert_eq!(
            ids,
            [
                "veilgate-auto",
                "veilgate-local",
                "veilgate-cloud",
                "qwen",
                "flash",
                "pro"
            ]
        );
        assert_eq!(env.cloud.calls()[0].model, "pro");
        assert_eq!(raw.header("x-veilgate-provider"), Some("cloud"));
    });
}

#[test]
fn non_ascii_rule_names_do_not_break_response_headers() {
    run(async {
        let env = routed_env(
            json!([{"name": "長文送雲端", "when": {}, "route": {"provider": "gemini"}}]),
        )
        .await;
        for stream in [false, true] {
            let response = env
                .send(
                    Method::POST,
                    "/v1/chat/completions",
                    &[],
                    Some(json!({"model": "veilgate-auto", "stream": stream, "messages": [{"role": "user", "content": "hi"}]})),
                )
                .await;
            assert_eq!(response.code(), 200, "{}", response.text());
            let reason = response.header("x-veilgate-route-reason").unwrap();
            let decoded =
                url::form_urlencoded::parse(format!("r={}", reason.replace('+', "%2B")).as_bytes())
                    .next()
                    .unwrap()
                    .1
                    .into_owned();
            assert_eq!(decoded, "Matched rule '長文送雲端'.");
        }
    });
}

#[test]
fn text_content_parts_are_accepted() {
    run(async {
        let g = gateway().await;
        let completion = g
            .ask(
                "veilgate-local",
                json!([{"type": "text", "text": "hi there"}]),
            )
            .await
            .json();
        assert_eq!(
            completion["choices"][0]["message"]["content"],
            "Hello there"
        );
    });
}
