//! More than one model on each side: which one answers, and what happens when
//! it does not.

mod common;

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use common::*;
use futures_util::StreamExt;
use serde_json::{Value, json};
use veilgate_config::routing::RoutingConfig;
use veilgate_config::settings::{AnalysisMode, Settings};
use veilgate_core::error::GatewayError;
use veilgate_core::message::ChatMessage;
use veilgate_core::model::Locality;
use veilgate_providers::{Provider, ProviderError};
use veilgate_routing::Selection;
use veilgate_services::gateway::{ChatRequest, ChatResponse, GatewayParts, GatewayService};

const NAMES: [&str; 5] = ["small", "large", "flash", "pro", "manual"];

struct Models {
    service: Arc<GatewayService>,
    providers: HashMap<&'static str, Arc<FakeProvider>>,
}

impl Models {
    async fn new() -> Self {
        Self::with(|_| {}, json!({})).await
    }

    /// `small` and `large` run here, `flash` and `pro` in the cloud; `manual`
    /// only answers when it is asked for.
    async fn with(tweak: impl FnOnce(&mut Settings), capabilities: Value) -> Self {
        let provider = |name: &str, locality: &str| {
            json!({"name": name, "locality": locality, "api_key": "k",
                   "models": [{"id": name, "capabilities": capabilities[name]}]})
        };
        let targets = |names: [&str; 2]| names.map(|name| json!({"provider": name}));
        let routing = RoutingConfig::from_value(json!({
            "providers": [
                provider("small", "local"), provider("large", "local"),
                provider("flash", "cloud"), provider("pro", "cloud"), provider("manual", "cloud"),
            ],
            "defaults": {"local": targets(["small", "large"]), "cloud": targets(["flash", "pro"])},
            "analysis": targets(["small", "large"]),
            "privacy": {"never_cloud": ["credit_card"]},
        }))
        .unwrap();
        let providers: HashMap<_, _> = NAMES
            .into_iter()
            .map(|name| (name, FakeProvider::with(reply(name))))
            .collect();
        let mut settings = Settings {
            analysis_mode: AnalysisMode::Rules,
            circuit_failure_threshold: 2,
            ..Settings::default()
        };
        tweak(&mut settings);
        let service = GatewayService::new(GatewayParts {
            settings,
            routing,
            providers: providers
                .iter()
                .map(|(name, p)| (name.to_string(), p.clone() as Arc<dyn Provider>))
                .collect(),
            analyzer: None,
            usage_store: None,
        })
        .await;
        Self { service, providers }
    }

    fn down(&self, names: &[&str]) {
        for name in names {
            self.fails(name, ProviderError::Connection(format!("{name} is down")));
        }
    }

    fn fails(&self, name: &str, error: ProviderError) {
        *self.providers[name].error.lock().unwrap() = Some(error);
    }

    async fn ask(
        &self,
        selection: Selection,
        model: Option<&str>,
    ) -> Result<ChatResponse, GatewayError> {
        self.service.chat(ask(selection, model), None, None).await
    }

    fn tried(&self) -> Vec<&'static str> {
        NAMES
            .into_iter()
            .filter(|name| !self.providers[name].calls().is_empty())
            .collect()
    }
}

fn ask(selection: Selection, model: Option<&str>) -> ChatRequest {
    let mut request = ChatRequest::new(vec![ChatMessage::text("user", "design a system")]);
    request.provider_selection = selection;
    request.model = model.map(str::to_string);
    request
}

fn failed(response: &ChatResponse) -> Vec<&str> {
    let failed = &response.routing.failed_models;
    failed.iter().map(|f| f.model.as_str()).collect()
}

#[test]
fn the_next_model_of_the_same_side_steps_in() {
    run(async {
        let models = Models::new().await;
        models.down(&["small", "flash"]);

        let local = models.ask(Selection::Auto, None).await.unwrap();
        assert_eq!(local.content, "large");
        assert_eq!(failed(&local), ["small"]);
        assert_eq!(local.routing.fallback_from, Some(Locality::Local));
        assert_eq!(
            local.routing.reason,
            "small could not answer; fell back to large."
        );

        let cloud = models.ask(Selection::Cloud, None).await.unwrap();
        assert_eq!(
            (cloud.provider, cloud.content.as_str()),
            (Locality::Cloud, "pro")
        );
        assert_eq!(failed(&cloud), ["flash"]);
    });
}

#[test]
fn what_stays_here_is_never_sent_out_instead() {
    run(async {
        for selection in [Selection::Auto, Selection::Local] {
            let models = Models::new().await;
            models.down(&["small", "large"]);
            let error = models.ask(selection, None).await.unwrap_err();
            assert!(error.to_string().contains("large is down"), "{error}");
            assert_eq!(models.tried(), ["small", "large"]);
        }
    });
}

#[test]
fn a_choice_of_side_is_kept_when_all_its_models_are_down() {
    run(async {
        let models = Models::new().await;
        models.down(&["flash", "pro"]);
        models.ask(Selection::Cloud, None).await.unwrap_err();
        assert_eq!(models.tried(), ["flash", "pro"]);
    });
}

#[test]
fn a_model_that_was_asked_for_has_no_substitute() {
    run(async {
        for name in ["flash", "manual"] {
            let models = Models::new().await;
            models.down(&[name]);
            models.ask(Selection::Auto, Some(name)).await.unwrap_err();
            assert_eq!(models.tried(), [name]);
        }
        let models = Models::new().await;
        let other_side = models.ask(Selection::Local, Some("flash")).await;
        assert!(matches!(other_side, Err(GatewayError::ModelNotFound(_))));
        assert!(models.tried().is_empty());
    });
}

#[test]
fn a_model_that_keeps_failing_is_skipped_for_a_while() {
    run(async {
        let models = Models::new().await;
        models.down(&["small"]);
        for _ in 0..3 {
            let answer = models.ask(Selection::Local, None).await.unwrap();
            assert_eq!(answer.content, "large");
            assert_eq!(failed(&answer), ["small"]);
        }
        assert_eq!(models.providers["small"].calls().len(), 2);
    });
}

#[test]
fn each_step_is_reported_while_it_happens() {
    run(async {
        let models = Models::new().await;
        models.down(&["small"]);
        models.providers["large"].set_chunks(vec![text_chunk("hello")]);
        let events: Vec<_> = models
            .service
            .events(ask(Selection::Auto, None), true, None, None)
            .map(|event| event.unwrap())
            .collect()
            .await;
        let kinds: Vec<_> = events.iter().map(|e| e.kind.as_str()).collect();
        assert_eq!(
            kinds,
            [
                "analysis_started",
                "analysis_completed",
                "routed",
                "generation_started",
                "reset",
                "fallback",
                "generation_started",
                "delta",
                "result"
            ]
        );
        let step = &events[5].data;
        assert_eq!(
            (&step["from"], &step["to"]),
            (&json!("local"), &json!("local"))
        );
        assert_eq!(step["from_model"], "small");
        assert_eq!(step["to_model"], "large");
    });
}

#[test]
fn an_image_requires_a_capable_local_model() {
    run(async {
        let image = || {
            let mut request = ask(Selection::Cloud, None);
            request.messages[0].content = json!([
                {"type": "text", "text": "What is on the ticket?"},
                {"type": "image_url", "image_url": {"url": "https://example.com/ticket.png"}},
            ]);
            request
        };
        let enforce = |s: &mut Settings| s.enforce_model_capabilities = true;
        let models = Models::with(
            enforce,
            json!({"small": [], "large": ["image"], "pro": ["image"]}),
        )
        .await;
        let answer = models.service.chat(image(), None, None).await.unwrap();
        assert_eq!(answer.content, "large");
        assert_eq!(answer.provider, Locality::Local);
        assert!(answer.routing.failed_models.is_empty());
        assert_eq!(
            answer.routing.rule.as_deref(),
            Some("privacy.uninspected_payload")
        );
        assert!(models.providers["flash"].calls().is_empty());
        assert!(models.providers["pro"].calls().is_empty());

        let mut pinned = image();
        pinned.provider_selection = Selection::Local;
        pinned.model = Some("small".into());
        let error = models.service.chat(pinned, None, None).await.unwrap_err();
        assert!(matches!(error, GatewayError::UnsupportedModelCapability(_)));
    });
}

#[test]
fn every_model_says_why_it_was_or_was_not_used() {
    run(async {
        let models = Models::new().await;
        let assess = async |request: ChatRequest| {
            let answer = models.service.chat(request, None, None).await.unwrap();
            let routing = serde_json::to_value(&answer.routing).unwrap();
            let list = routing["candidate_assessments"].as_array().unwrap().clone();
            list.iter()
                .map(|c| {
                    format!(
                        "{}:{}",
                        c["model"].as_str().unwrap(),
                        c["status"].as_str().unwrap()
                    )
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(
            assess(ask(Selection::Auto, None)).await,
            [
                "small:eligible",
                "large:eligible",
                "flash:needs_egress_check",
                "pro:needs_egress_check"
            ]
        );
        assert_eq!(
            assess(ask(Selection::Auto, Some("manual"))).await,
            [
                "small:excluded_by_selection",
                "large:excluded_by_selection",
                "flash:excluded_by_selection",
                "pro:excluded_by_selection",
                "manual:needs_egress_check"
            ]
        );
        let mut card = ask(Selection::Cloud, None);
        card.messages[0].content = json!("Is 4111 1111 1111 1111 a valid card?");
        assert_eq!(
            assess(card).await,
            [
                "small:eligible",
                "large:eligible",
                "flash:excluded_by_policy",
                "pro:excluded_by_policy"
            ]
        );
    });
}

#[test]
fn the_gateway_is_ready_while_each_side_has_a_model_that_works() {
    run(async {
        let models = Models::new().await;
        models.down(&["large", "flash", "manual"]);
        assert_eq!(models.service.readiness_problem().await, None);

        let models = Models::new().await;
        models.down(&["flash", "pro"]);
        let problem = models.service.readiness_problem().await.unwrap();
        assert!(problem.starts_with("Provider 'flash' is not reachable"));

        let models = Models::new().await;
        models.down(&["small", "large"]);
        let problem = models.service.readiness_problem().await.unwrap();
        assert!(problem.starts_with("Provider 'small' is not reachable"));
    });
}

#[test]
fn the_memory_is_written_by_the_next_local_model() {
    run(async {
        let models = Models::new().await;
        models.down(&["small"]);
        let turns = [("user".to_string(), "I like tea".to_string())];
        let memory = models.service.summarize_memory("", &turns).await.unwrap();
        assert_eq!(memory, "large");
        assert_eq!(models.tried(), ["small", "large"]);
    });
}

const NOTHING_FOUND: &str =
    r#"{"contains_personal_data": false, "personal_data_types": [], "personal_data_values": []}"#;

#[test]
fn the_next_local_model_looks_for_personal_data() {
    run(async {
        let models = Models::with(|s| s.analysis_mode = AnalysisMode::Llm, json!({})).await;
        *models.providers["large"].completion.lock().unwrap() = reply(NOTHING_FOUND);
        models.down(&["small"]);
        for asked in 1..=3 {
            let mut request = ask(Selection::Cloud, None);
            request.messages = vec![ChatMessage::text("user", &format!("design {asked}"))];
            let response = models.service.chat(request, None, None).await.unwrap();
            assert_eq!(response.content, "flash");
            assert!(response.routing.failed_models.is_empty());
        }
        // After two failures the one that is down no longer holds the others up.
        assert_eq!(models.providers["small"].calls().len(), 2);
        assert_eq!(models.providers["large"].calls().len(), 3);
    });
}

#[test]
fn nothing_leaves_while_no_model_can_look_for_personal_data() {
    run(async {
        let models = Models::with(|s| s.analysis_mode = AnalysisMode::Llm, json!({})).await;
        models.down(&["small", "large"]);
        for _ in 0..3 {
            let error = models.ask(Selection::Cloud, None).await.unwrap_err();
            assert!(error.to_string().starts_with("Request analysis failed"));
        }
        assert_eq!(models.tried(), ["small", "large"]);

        // An answer that is no analysis is as good as none.
        let models = Models::with(|s| s.analysis_mode = AnalysisMode::Llm, json!({})).await;
        models.ask(Selection::Cloud, None).await.unwrap_err();
        assert_eq!(models.tried(), ["small", "large"]);
    });
}

/// How often each of them was asked.
fn asked<const N: usize>(models: &Models, names: [&str; N]) -> [usize; N] {
    names.map(|name| models.providers[name].calls().len())
}

#[test]
fn one_wait_or_refusal_is_enough_while_another_model_answers() {
    let refusal = |status| ProviderError::Status {
        status,
        message: "no".into(),
        body: None,
    };
    run(async move {
        for error in [
            ProviderError::Timeout("slow".into()),
            refusal(401),
            refusal(404),
        ] {
            let models = Models::with(|s| s.circuit_failure_threshold = 9, json!({})).await;
            models.fails("flash", error);
            for _ in 0..3 {
                let response = models.ask(Selection::Cloud, None).await.unwrap();
                assert_eq!(response.content, "pro");
                assert_eq!(failed(&response), ["flash"]);
            }
            assert_eq!(asked(&models, ["flash", "pro"]), [1, 3]);
            // Asked for by name there is no other, so it is asked again.
            models
                .ask(Selection::Cloud, Some("flash"))
                .await
                .unwrap_err();
            assert_eq!(asked(&models, ["flash"]), [2]);
        }
    });
}

#[test]
fn only_a_model_with_another_behind_it_is_hurried() {
    run(async {
        let models = Models::new().await;
        models.down(&["flash"]);
        models.ask(Selection::Cloud, None).await.unwrap();
        let hurry = |name: &str| models.providers[name].calls()[0].hurry;
        assert_eq!(hurry("flash"), Some(Duration::from_secs(60)));
        assert_eq!(hurry("pro"), None);
        models.ask(Selection::Cloud, Some("manual")).await.unwrap();
        assert_eq!(hurry("manual"), None);
    });
}

#[test]
fn a_model_that_is_back_is_found_without_anyone_waiting() {
    run(async {
        let models = Models::with(|s| s.circuit_cooldown_seconds = 0.05, json!({})).await;
        let answer = async || models.ask(Selection::Cloud, None).await.unwrap().content;
        models.fails("flash", ProviderError::Timeout("slow".into()));
        assert_eq!(answer().await, "pro");
        // Still down: it is looked at in the background and stays out.
        for _ in 0..2 {
            tokio::time::sleep(Duration::from_millis(80)).await;
            assert_eq!(answer().await, "pro");
        }
        assert_eq!(asked(&models, ["flash"]), [1]);
        tokio::time::sleep(Duration::from_millis(20)).await;

        *models.providers["flash"].error.lock().unwrap() = None;
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert_eq!(answer().await, "pro");
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(answer().await, "flash");
    });
}

#[test]
fn the_chat_and_the_analysis_know_the_same() {
    run(async {
        let models = Models::with(|s| s.analysis_mode = AnalysisMode::Llm, json!({})).await;
        *models.providers["large"].completion.lock().unwrap() = reply(NOTHING_FOUND);
        models.fails("small", ProviderError::Timeout("slow".into()));
        let response = models.ask(Selection::Local, None).await.unwrap();
        assert_eq!(failed(&response), ["small"]);
        // The analysis found out, so the chat did not have to.
        assert_eq!(asked(&models, ["small", "large"]), [1, 2]);
    });
}
