mod common;

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use common::{FakeAnalyzer, FakeProvider, Options, analysis, blank_env, make_service, run};
use serde_json::json;
use veilgate_config::routing::RoutingConfig;
use veilgate_config::settings::{AnalysisMode, Settings};
use veilgate_core::message::ChatMessage;
use veilgate_core::model::{Complexity, Locality, TaskType};
use veilgate_privacy::policy::RoutingPolicy;
use veilgate_privacy::schemas::RequestAnalysis;
use veilgate_providers::Provider;
use veilgate_services::gateway::{ChatRequest, GatewayParts, GatewayService};

fn config() -> RoutingConfig {
    RoutingConfig::from_value(json!({
        "providers": [
            {"name": "ollama", "locality": "local", "models": [{"id": "qwen"}]},
            {"name": "gemini", "locality": "cloud", "api_key": "k",
             "models": [{"id": "flash", "output_cost_per_million": 2.5}, {"id": "pro"}]},
        ],
        "defaults": {"local": {"provider": "ollama"}, "cloud": {"provider": "gemini"}},
        "analysis": {"provider": "ollama"},
        "privacy": {"never_cloud": ["taiwan_id"]},
        "rules": [
            {"name": "code", "when": {"task_type": ["coding"], "complexity": ["complex"]},
             "route": {"provider": "gemini", "model": "pro"}},
            {"name": "long", "when": {"min_chars": 100}, "route": {"provider": "gemini"}},
        ],
    }))
    .unwrap()
}

fn user(text: &str) -> ChatRequest {
    ChatRequest::new(vec![ChatMessage::text("user", text)])
}

#[test]
fn gateway_uses_routing_config_with_several_models() {
    run(async {
        let ollama = FakeProvider::new();
        let gemini = FakeProvider::new();
        let mut found = analysis(false, Complexity::Complex);
        found.task_type = TaskType::Coding;
        let mut providers: HashMap<String, Arc<dyn Provider>> = HashMap::new();
        providers.insert("ollama".into(), ollama.clone());
        providers.insert("gemini".into(), gemini.clone());
        let service = GatewayService::new(GatewayParts {
            settings: Settings {
                analysis_mode: AnalysisMode::Llm,
                ..Settings::default()
            },
            local_provider: ollama.clone(),
            cloud_provider: None,
            analyzer: FakeAnalyzer::new(found),
            policy: RoutingPolicy::new(true),
            routing: Some(config()),
            providers: Some(providers),
            usage_store: None,
        })
        .await;

        let response = service.chat(user("fix bug"), None, None).await.unwrap();

        assert_eq!(gemini.calls()[0].model, "pro");
        assert_eq!(response.provider, Locality::Cloud);
        assert_eq!(response.routing.provider_name, "gemini");
        assert_eq!(response.routing.rule.as_deref(), Some("code"));
        assert!(ollama.calls().is_empty());
    });
}

#[test]
fn providers_without_api_keys_are_disabled() {
    run(async {
        let example = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../routing.example.yaml")
            .to_string_lossy()
            .into_owned();
        if std::env::var("GEMINI_API_KEY").is_ok() {
            return;
        }

        let env = blank_env(|s| s.routing_config = example.clone()).await;
        let service = env.state.gateway().await.unwrap();
        assert!(service.engine().is_available("ollama"));
        assert!(!service.engine().is_available("gemini"));
        assert!(service.engine().default_route(Locality::Cloud).is_none());

        let text = std::fs::read_to_string(&example)
            .unwrap()
            .replace("GEMINI_API_KEY", "PATH");
        let path = std::env::temp_dir().join("veilgate-routing-with-key.yaml");
        std::fs::write(&path, text).unwrap();
        let env = blank_env(|s| s.routing_config = path.to_string_lossy().into_owned()).await;
        let service = env.state.gateway().await.unwrap();
        assert!(service.engine().is_available("ollama"));
        assert!(service.engine().is_available("gemini"));
        assert!(service.engine().default_route(Locality::Cloud).is_some());
        let _ = std::fs::remove_file(path);
    });
}

#[test]
fn unredactable_personal_data_is_refused_without_a_local_model() {
    run(async {
        let found = RequestAnalysis {
            contains_personal_data: true,
            personal_data_types: vec!["name".into()],
            personal_data_values: vec![],
            complexity: Complexity::Complex,
            task_type: TaskType::General,
            reason: "A name was detected.".into(),
            usage: None,
        };
        let cloud = FakeProvider::new();
        let mut providers: HashMap<String, Arc<dyn Provider>> = HashMap::new();
        providers.insert("gemini".into(), cloud.clone());
        let service = GatewayService::new(GatewayParts {
            settings: Settings {
                analysis_mode: AnalysisMode::Llm,
                ..Settings::default()
            },
            local_provider: FakeProvider::new(),
            cloud_provider: None,
            analyzer: FakeAnalyzer::new(found),
            policy: RoutingPolicy::new(true),
            routing: Some(config()),
            providers: Some(providers),
            usage_store: None,
        })
        .await;

        let err = service
            .chat(user(&"x ".repeat(80)), None, None)
            .await
            .unwrap_err();

        assert!(
            err.to_string().contains("could not be safely redacted"),
            "{err}"
        );
        assert!(cloud.calls().is_empty());
    });
}

fn ask(texts: &[&str]) -> ChatRequest {
    let mut messages = Vec::new();
    for (index, text) in texts.iter().enumerate() {
        if index > 0 {
            messages.push(ChatMessage::text("assistant", "…"));
        }
        messages.push(ChatMessage::text("user", text));
    }
    ChatRequest::new(messages)
}

fn hybrid(s: &mut Settings) {
    s.analysis_mode = AnalysisMode::Hybrid;
}

fn llm(s: &mut Settings) {
    s.analysis_mode = AnalysisMode::Llm;
}

#[test]
fn hybrid_skips_the_model_only_when_the_rules_are_sure() {
    run(async {
        let rig = make_service(Options {
            analyzer: Some(FakeAnalyzer::new(analysis(false, Complexity::Complex))),
            tweak: Box::new(hybrid),
            ..Options::default()
        })
        .await;

        let sure = rig
            .service
            .chat(ask(&["謝謝！"]), None, None)
            .await
            .unwrap();
        let unsure = rig
            .service
            .chat(ask(&["為什麼 TCP 需要三次握手"]), None, None)
            .await
            .unwrap();

        assert_eq!(rig.analyzer.inputs(), ["為什麼 TCP 需要三次握手"]);
        assert_eq!(sure.routing.analysis_source, "rules");
        assert_eq!(sure.provider, Locality::Local);
        assert_eq!(unsure.routing.complexity, Complexity::Complex);
        assert_eq!(unsure.provider, Locality::Cloud);
    });
}

#[test]
fn the_rules_overrule_the_model_when_they_are_sure() {
    run(async {
        let rig = make_service(Options {
            analyzer: Some(FakeAnalyzer::new(analysis(false, Complexity::Simple))),
            tweak: Box::new(llm),
            ..Options::default()
        })
        .await;

        let response = rig
            .service
            .chat(ask(&["幫我設計一個會員系統"]), None, None)
            .await
            .unwrap();

        assert_eq!(response.routing.complexity, Complexity::Complex);
        assert_eq!(response.provider, Locality::Cloud);
    });
}

#[test]
fn an_unclear_follow_up_is_judged_with_the_request_before_it() {
    run(async {
        let rig = make_service(Options {
            analyzer: Some(FakeAnalyzer::new(analysis(false, Complexity::Complex))),
            tweak: Box::new(hybrid),
            ..Options::default()
        })
        .await;

        rig.service
            .chat(
                ask(&[
                    "我想開早午餐店，預算 250 萬",
                    "如果預算砍到 150 萬要怎麼改？",
                ]),
                None,
                None,
            )
            .await
            .unwrap();

        assert!(
            rig.analyzer.inputs().contains(
                &"我想開早午餐店，預算 250 萬\n\n如果預算砍到 150 萬要怎麼改？".to_string()
            )
        );
    });
}
