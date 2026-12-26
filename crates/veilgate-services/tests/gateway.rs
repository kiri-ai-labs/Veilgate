mod common;

use std::sync::Arc;

use common::*;
use futures_util::StreamExt;
use serde_json::{Value, json};
use veilgate_config::settings::{AnalysisMode, OutputPiiAction};
use veilgate_core::error::GatewayError;
use veilgate_core::message::ChatMessage;
use veilgate_core::model::Locality;
use veilgate_privacy::pii::{
    FindOptions, PersonalDataMatch, clear_registered_finders, find_personal_data, register_finder,
};
use veilgate_privacy::redaction::placeholder::PLACEHOLDER_INSTRUCTION;
use veilgate_privacy::schemas::RequestAnalysis;
use veilgate_providers::ProviderError;
use veilgate_routing::Selection;
use veilgate_services::gateway::{
    ANALYSIS_BATCH_SEPARATOR, ChatRequest, GatewayEvent, GatewayService,
};

fn msg(role: &str, content: &str) -> ChatMessage {
    ChatMessage::text(role, content)
}

fn request(messages: Vec<ChatMessage>) -> ChatRequest {
    ChatRequest::new(messages)
}

fn user(content: &str) -> ChatRequest {
    request(vec![msg("user", content)])
}

fn cloud_user(content: &str) -> ChatRequest {
    let mut request = user(content);
    request.provider_selection = Selection::Cloud;
    request
}

async fn collect(service: &Arc<GatewayService>, request: ChatRequest) -> Vec<GatewayEvent> {
    service
        .events(request, true, None, None)
        .map(|e| e.unwrap())
        .collect()
        .await
}

async fn collect_err(service: &Arc<GatewayService>, request: ChatRequest) -> GatewayError {
    let mut events = service.events(request, true, None, None);
    while let Some(item) = events.next().await {
        if let Err(error) = item {
            return error;
        }
    }
    panic!("no error");
}

#[test]
fn chat_uses_local_provider_and_default_model() {
    run(async {
        let rig = make_service(Options::default()).await;
        let response = rig.service.chat(user("hi"), None, None).await.unwrap();
        assert_eq!(response.model, "resolved-model");
        assert_eq!(response.content, "hello");
        assert_eq!(response.provider, Locality::Local);
        assert!(!response.routing.contains_personal_data);
        assert_eq!(response.routing.provider, Locality::Local);
        assert_eq!(
            response.routing.reason,
            "Local model selected by the default routing policy."
        );
        assert_eq!(rig.analyzer.inputs(), ["hi"]);
        assert_eq!(rig.local.calls()[0].model, "local-default");
        assert!(rig.cloud.calls().is_empty());
    });
}

#[test]
fn chat_redacts_personal_data_before_a_manual_cloud_request() {
    run(async {
        let analyzer = FakeAnalyzer::new(analysis(true));
        let rig = make_service(Options {
            analyzer: Some(analyzer),
            ..Options::default()
        })
        .await;
        let req = cloud_user("Email alex@example.com");
        let response = rig.service.chat(req.clone(), None, None).await.unwrap();
        assert_eq!(response.provider, Locality::Cloud);
        assert_eq!(response.routing.redacted_values, 1);
        assert_eq!(
            rig.cloud.messages(0),
            json!([
                {"role": "system", "content": PLACEHOLDER_INSTRUCTION},
                {"role": "user", "content": "Email [EMAIL_1]"},
            ])
        );
        assert!(rig.local.calls().is_empty());
        assert_eq!(req.messages[0].content, json!("Email alex@example.com"));
    });
}

#[test]
fn chat_redacts_personal_data_before_sending_to_local_provider() {
    run(async {
        let rig = make_service(Options::default()).await;
        rig.service
            .chat(user("Call 0912-345-678"), None, None)
            .await
            .unwrap();
        let sent = rig.local.messages(0);
        assert_eq!(
            sent.as_array().unwrap()[1..],
            [json!({"role": "user", "content": "Call [TAIWAN_MOBILE_1]"})]
        );
        assert!(rig.cloud.calls().is_empty());
    });
}

#[test]
fn unredactable_personal_data_never_leaves_the_machine() {
    for contains in [true, false] {
        run(async move {
            let analyzer = FakeAnalyzer::new(RequestAnalysis {
                contains_personal_data: contains,
                personal_data_types: vec!["name".into()],
                personal_data_values: vec![],
                semantic_intent: None,
                usage: None,
            });
            let rig = make_service(Options {
                analyzer: Some(analyzer),
                ..Options::default()
            })
            .await;
            let response = rig
                .service
                .chat(cloud_user("My name is Alex"), None, None)
                .await
                .unwrap();
            assert_eq!(response.provider, Locality::Local);
            assert!(!rig.local.calls().is_empty() && rig.cloud.calls().is_empty());
            assert_eq!(
                response.routing.rule.as_deref(),
                Some("privacy.unredactable")
            );
        });
    }
}

#[test]
fn a_detector_must_confirm_an_analyzer_claim_without_values() {
    run(async {
        let analyzer = FakeAnalyzer::new(RequestAnalysis {
            contains_personal_data: true,
            personal_data_types: vec!["person_name".into()],
            personal_data_values: vec![],
            semantic_intent: None,
            usage: None,
        });
        register_finder(
            Arc::new(|text: &str| match text.find("Alex Chen") {
                Some(start) => vec![PersonalDataMatch::new(
                    "person_name",
                    "PERSON_NAME",
                    start,
                    start + 9,
                    "Alex Chen",
                )],
                None => vec![],
            }),
            ["person_name".to_string()],
        );
        let rig = make_service(Options {
            analyzer: Some(analyzer),
            ..Options::default()
        })
        .await;
        let plain = rig
            .service
            .chat(cloud_user("Design a router"), None, None)
            .await;
        let named = rig
            .service
            .chat(cloud_user("Design a router for Alex Chen"), None, None)
            .await;
        clear_registered_finders();
        let (plain, named) = (plain.unwrap(), named.unwrap());
        assert_eq!(plain.provider, Locality::Local);
        assert_eq!(plain.routing.rule.as_deref(), Some("privacy.unredactable"));
        assert_eq!(named.provider, Locality::Cloud);
        let last = rig.cloud.messages(rig.cloud.calls().len() - 1).to_string();
        assert!(!last.contains("Alex Chen"));
    });
}

#[test]
fn auto_stays_local_when_cloud_is_disabled() {
    run(async {
        let rig = make_service(Options {
            cloud_enabled: false,
            ..Options::default()
        })
        .await;
        let response = rig
            .service
            .chat(user("solve this"), None, None)
            .await
            .unwrap();
        assert_eq!(response.provider, Locality::Local);
        assert_eq!(rig.local.calls()[0].model, "local-default");
        assert!(rig.cloud.calls().is_empty());
    });
}

#[test]
fn chat_uses_the_requested_configured_model() {
    run(async {
        let rig = make_service(Options {
            ..Options::default()
        })
        .await;
        let mut req = user("solve this");
        req.model = Some("cloud-default".into());
        req.temperature = 0.7;
        let response = rig.service.chat(req, None, None).await.unwrap();
        assert_eq!(response.provider, Locality::Cloud);
        assert_eq!(rig.cloud.calls()[0].model, "cloud-default");
        assert_eq!(rig.cloud.calls()[0].temperature, 0.7);
        assert!(rig.local.calls().is_empty());
    });
}

#[test]
fn chat_rejects_models_that_are_not_configured() {
    run(async {
        let rig = make_service(Options::default()).await;
        let mut req = user("solve this");
        req.model = Some("o1-pro".into());
        let error = rig.service.chat(req, None, None).await.unwrap_err();
        assert!(matches!(error, GatewayError::ModelNotFound(_)));
        assert!(rig.cloud.calls().is_empty() && rig.local.calls().is_empty());
    });
}

#[test]
fn chat_rejects_missing_local_model() {
    run(async {
        let rig = make_service(Options {
            local_model: "",
            ..Options::default()
        })
        .await;
        let error = rig.service.chat(user("hi"), None, None).await.unwrap_err();
        assert!(
            matches!(&error, GatewayError::Configuration(m) if m.contains("No local model is configured"))
        );
        assert!(
            rig.analyzer.inputs().is_empty()
                && rig.local.calls().is_empty()
                && rig.cloud.calls().is_empty()
        );
    });
}

#[test]
fn chat_requires_text_user_message() {
    run(async {
        let rig = make_service(Options::default()).await;
        let mut message = msg("user", "");
        message.content =
            json!([{"type": "image_url", "image_url": {"url": "https://x.test/a.png"}}]);
        let error = rig
            .service
            .chat(request(vec![message]), None, None)
            .await
            .unwrap_err();
        assert!(
            matches!(&error, GatewayError::InvalidChatRequest(m) if m.contains("A text user message is required"))
        );
        assert!(rig.analyzer.inputs().is_empty() && rig.local.calls().is_empty());
    });
}

#[test]
fn chat_analyzes_untrusted_roles_and_text_parts() {
    run(async {
        let rig = make_service(Options::default()).await;
        let mut part = msg("user", "");
        part.content = json!([{"type": "text", "text": "from a part"}]);
        let mut req = request(vec![
            msg("system", "system prompt"),
            msg("user", "first"),
            msg("assistant", "answer"),
            msg("tool", "tool output"),
            msg("developer", "developer message"),
            part,
            msg("user", "second"),
        ]);
        req.provider_selection = Selection::Cloud;
        let response = rig.service.chat(req, None, None).await.unwrap();
        assert_eq!(response.provider, Locality::Cloud);
        assert_eq!(
            rig.analyzer.inputs(),
            [
                "second".to_string(),
                [
                    "system prompt",
                    "first",
                    "answer",
                    "tool output",
                    "developer message",
                    "from a part",
                ]
                .join(ANALYSIS_BATCH_SEPARATOR),
            ]
        );
    });
}

#[test]
fn opaque_message_parts_use_only_local_models() {
    run(async {
        let rig = make_service(Options::default()).await;
        let mut req = cloud_user("Describe this diagram");
        req.messages[0].content = json!([
            {"type": "text", "text": "Describe this diagram"},
            {"type": "image_url", "image_url": {"url": "https://example.invalid/diagram.png"}},
        ]);
        let response = rig.service.chat(req, None, None).await.unwrap();
        assert_eq!(response.provider, Locality::Local);
        assert_eq!(
            response.routing.rule.as_deref(),
            Some("privacy.uninspected_payload")
        );
        assert!(rig.cloud.calls().is_empty());
    });
}

fn value_analyzer() -> Arc<FakeAnalyzer> {
    Arc::new(FakeAnalyzer {
        analysis: std::sync::Mutex::new(analysis(false)),
        inputs: Default::default(),
        spot_name: Some("Alex Chen"),
    })
}

#[test]
fn long_conversations_need_at_most_two_analysis_calls() {
    run(async {
        let analyzer = value_analyzer();
        let rig = make_service(Options {
            analyzer: Some(analyzer.clone()),
            tweak: Box::new(|s| s.analysis_cache_size = 64),
            ..Options::default()
        })
        .await;
        let mut messages = Vec::new();
        for number in 0..8 {
            let text = if number == 2 {
                "Please email Alex Chen".to_string()
            } else {
                format!("question {number}")
            };
            messages.push(msg("user", &text));
            messages.push(msg("assistant", "ok"));
        }
        messages.push(msg("user", "and now?"));
        let response = rig
            .service
            .chat(request(messages.clone()), None, None)
            .await
            .unwrap();
        assert_eq!(analyzer.inputs().len(), 2);
        assert!(!rig.local.messages(0).to_string().contains("Alex Chen"));
        assert!(response.routing.contains_personal_data);

        messages.push(msg("assistant", "ok"));
        messages.push(msg("user", "one more"));
        rig.service
            .chat(request(messages), None, None)
            .await
            .unwrap();
        assert_eq!(analyzer.inputs()[2..], ["one more"]);
    });
}

#[test]
fn personal_data_without_values_in_a_batch_keeps_requests_local() {
    run(async {
        struct AddressAnalyzer(FakeAnalyzer);
        #[async_trait::async_trait]
        impl veilgate_services::analyzer::Analyzer for AddressAnalyzer {
            async fn analyze(&self, input: &str) -> Result<RequestAnalysis, GatewayError> {
                self.0.inputs.lock().unwrap().push(input.into());
                let found = input.contains("corner");
                let mut result = analysis(false);
                result.contains_personal_data = found;
                result.personal_data_types = if found {
                    vec!["address".into()]
                } else {
                    vec![]
                };
                Ok(result)
            }
        }
        let analyzer = Arc::new(AddressAnalyzer(
            Arc::try_unwrap(FakeAnalyzer::simple()).ok().unwrap(),
        ));
        let local = FakeProvider::new();
        let cloud = FakeProvider::new();
        let service = make_service(Options {
            local: Some(local),
            cloud: Some(cloud.clone()),
            analyzer_dyn: Some(analyzer),
            ..Options::default()
        })
        .await
        .service;
        let req = request(vec![
            msg("user", "I live on the corner near the station"),
            msg("assistant", "ok"),
            msg("user", "design a system for me"),
        ]);
        let response = service.chat(req, None, None).await.unwrap();
        assert_eq!(response.provider, Locality::Local);
        assert!(cloud.calls().is_empty());
    });
}

#[test]
fn earlier_messages_are_not_analyzed_again() {
    run(async {
        let rig = make_service(Options {
            tweak: Box::new(|s| s.analysis_cache_size = 16),
            ..Options::default()
        })
        .await;
        let first = vec![msg("user", "first question")];
        rig.service
            .chat(request(first.clone()), None, None)
            .await
            .unwrap();
        let mut later = first;
        later.push(msg("assistant", "a"));
        later.push(msg("user", "follow-up"));
        rig.service.chat(request(later), None, None).await.unwrap();
        assert_eq!(rig.analyzer.inputs(), ["first question", "follow-up", "a"]);
    });
}

#[test]
fn personal_data_in_earlier_messages_is_still_redacted() {
    run(async {
        let rig = make_service(Options::default()).await;
        let req = request(vec![
            msg("user", "my email is alex@example.com"),
            msg("assistant", "noted"),
            msg("user", "write a greeting"),
        ]);
        let response = rig.service.chat(req, None, None).await.unwrap();
        assert_eq!(response.routing.redacted_values, 1);
        let last = rig.local.messages(rig.local.calls().len() - 1).to_string();
        assert!(!last.contains("alex@example.com"));
    });
}

#[test]
fn chat_redacts_text_parts_in_multimodal_messages() {
    run(async {
        let rig = make_service(Options::default()).await;
        let mut multimodal = msg("user", "");
        multimodal.content = json!([
            {"type": "text", "text": "Email alex@example.com"},
            {"type": "image_url", "image_url": {"url": "https://example.com/x.png"}},
        ]);
        rig.service
            .chat(
                request(vec![msg("user", "Review this image"), multimodal]),
                None,
                None,
            )
            .await
            .unwrap();
        assert_eq!(
            rig.local.messages(0)[2]["content"][0]["text"],
            "Email [EMAIL_1]"
        );
    });
}

#[test]
fn chat_rejects_explicit_cloud_selection_without_cloud_provider() {
    run(async {
        let rig = make_service(Options {
            cloud_api_key: "",
            ..Options::default()
        })
        .await;
        let mut req = user("solve this");
        req.provider_selection = Selection::Cloud;
        let error = rig.service.chat(req, None, None).await.unwrap_err();
        assert!(
            matches!(&error, GatewayError::ProviderUnavailable(m) if m.contains("Cloud provider is unavailable"))
        );
        assert!(rig.local.calls().is_empty() && rig.cloud.calls().is_empty());
    });
}

#[test]
fn auto_stays_local_without_cloud_model() {
    run(async {
        let rig = make_service(Options {
            cloud_model: "",
            ..Options::default()
        })
        .await;
        assert_eq!(
            rig.service
                .chat(user("solve this"), None, None)
                .await
                .unwrap()
                .provider,
            Locality::Local
        );
        assert!(rig.cloud.calls().is_empty());
        let mut explicit = user("x");
        explicit.provider_selection = Selection::Cloud;
        let error = rig.service.chat(explicit, None, None).await.unwrap_err();
        assert!(
            matches!(&error, GatewayError::ProviderUnavailable(m) if m.contains("Cloud provider is unavailable"))
        );
    });
}

#[test]
fn chat_rejects_invalid_provider_response() {
    run(async {
        for (completion, message) in [
            (json!({"model": "m", "choices": []}), "no choices"),
            (
                json!({"model": "m", "choices": [{"message": {"content": null}}]}),
                "no text content",
            ),
        ] {
            let rig = make_service(Options {
                local: Some(FakeProvider::with(completion)),
                ..Options::default()
            })
            .await;
            let error = rig.service.chat(user("hi"), None, None).await.unwrap_err();
            assert!(
                matches!(&error, GatewayError::Unexpected(m) if m.contains(message)),
                "{error}"
            );
        }
    });
}

#[test]
fn chat_propagates_provider_failure() {
    run(async {
        let rig = make_service(Options {
            local: Some(FakeProvider::failing(ProviderError::Api("offline".into()))),
            ..Options::default()
        })
        .await;
        let error = rig.service.chat(user("hi"), None, None).await.unwrap_err();
        assert!(
            matches!(&error, GatewayError::ProviderRequest { message, .. } if message.contains("offline"))
        );
    });
}

#[test]
fn chat_request_rejects_invalid_payload() {
    for payload in [
        json!({"messages": [], "provider": "cloud"}),
        json!({"messages": "x"}),
    ] {
        let parsed: Result<ChatRequest, _> = serde_json::from_value(payload);
        assert!(parsed.is_err());
    }
}

fn stream_service(chunks: Vec<Value>) -> (Arc<FakeProvider>, Options) {
    let local = FakeProvider::new();
    local.set_chunks(chunks);
    let options = Options {
        local: Some(local.clone()),
        tweak: Box::new(|s| s.output_pii_action = OutputPiiAction::Off),
        ..Options::default()
    };
    (local, options)
}

#[test]
fn events_stream_text_deltas_then_result() {
    run(async {
        let (_, options) =
            stream_service(vec![text_chunk("Hel"), text_chunk("lo"), usage_chunk(2)]);
        let rig = make_service(options).await;
        let events = collect(&rig.service, user("hi")).await;
        let kinds: Vec<&str> = events.iter().map(|e| e.kind.as_str()).collect();
        assert_eq!(
            kinds,
            [
                "analysis_started",
                "analysis_completed",
                "routed",
                "generation_started",
                "delta",
                "delta",
                "result"
            ]
        );
        let deltas: Vec<&Value> = events
            .iter()
            .filter(|e| e.kind == "delta")
            .map(|e| &e.data["content"])
            .collect();
        assert_eq!(deltas, ["Hel", "lo"]);
        let result = events.last().unwrap().response.as_ref().unwrap();
        assert_eq!(result.content, "Hello");
        assert_eq!(result.model, "streamed-model");
        assert_eq!(
            result.usage.unwrap().generation.unwrap().completion_tokens,
            2
        );
        assert_eq!(events.last().unwrap().to_json()["data"]["content"], "Hello");
        assert!(rig.cloud.calls().is_empty());
    });
}

#[test]
fn events_stream_wraps_provider_failure() {
    run(async {
        let rig = make_service(Options {
            local: Some(FakeProvider::failing(ProviderError::Api("offline".into()))),
            ..Options::default()
        })
        .await;
        let error = collect_err(&rig.service, user("hi")).await;
        assert!(
            error
                .to_string()
                .contains("Model provider request failed: offline"),
            "{error}"
        );
    });
}

#[test]
fn chat_restores_placeholders_in_the_reply() {
    run(async {
        let local = FakeProvider::with(reply("I will email [EMAIL_1] today."));
        let rig = make_service(Options {
            local: Some(local.clone()),
            ..Options::default()
        })
        .await;
        let response = rig
            .service
            .chat(user("Write to alex@example.com"), None, None)
            .await
            .unwrap();
        assert_eq!(response.content, "I will email alex@example.com today.");
        assert!(!local.messages(0).to_string().contains("alex@example.com"));
    });
}

#[test]
fn requests_to_the_local_model_are_redacted_too() {
    run(async {
        let rig = make_service(Options::default()).await;
        let response = rig
            .service
            .chat(user("Call 0912-345-678"), None, None)
            .await
            .unwrap();
        assert!(!rig.local.messages(0).to_string().contains("0912-345-678"));
        assert_eq!(response.routing.redacted_values, 1);
    });
}

#[test]
fn same_value_gets_the_same_placeholder_across_turns() {
    run(async {
        let rig = make_service(Options::default()).await;
        let req = request(vec![
            msg("system", "Be brief."),
            msg("user", "Email alex@example.com"),
            msg("assistant", "Sent to alex@example.com."),
            msg("user", "Also cc sam@example.org and alex@example.com"),
        ]);
        rig.service.chat(req, None, None).await.unwrap();
        let sent = rig.local.messages(0);
        assert_eq!(
            sent[0]["content"],
            format!("Be brief.\n\n{PLACEHOLDER_INSTRUCTION}")
        );
        assert_eq!(sent[1]["content"], "Email [EMAIL_1]");
        assert_eq!(sent[2]["content"], "Sent to [EMAIL_1].");
        assert_eq!(sent[3]["content"], "Also cc [EMAIL_2] and [EMAIL_1]");
    });
}

#[test]
fn stream_restores_placeholders_split_across_chunks() {
    run(async {
        let (_, options) = stream_service(vec![
            text_chunk("Mail [EM"),
            text_chunk("AIL_"),
            text_chunk("1] now"),
        ]);
        let rig = make_service(options).await;
        let events = collect(&rig.service, user("alex@example.com")).await;
        let deltas: Vec<String> = events
            .iter()
            .filter(|e| e.kind == "delta")
            .map(|e| e.data["content"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(deltas.concat(), "Mail alex@example.com now");
        assert!(deltas.iter().all(|d| !d.contains('[')));
        assert_eq!(
            events.last().unwrap().response.as_ref().unwrap().content,
            "Mail alex@example.com now"
        );
    });
}

fn hybrid() -> Box<dyn FnOnce(&mut veilgate_config::settings::Settings)> {
    Box::new(|s| s.analysis_mode = AnalysisMode::Hybrid)
}

#[test]
fn hybrid_analysis_skips_the_model_when_the_request_stays_local() {
    run(async {
        let rig = make_service(Options {
            tweak: hybrid(),
            cloud_enabled: false,
            ..Options::default()
        })
        .await;
        let response = rig
            .service
            .chat(user("Translate this."), None, None)
            .await
            .unwrap();
        assert!(rig.analyzer.inputs().is_empty());
        assert_eq!(response.routing.analysis_source, "rules");
        assert_eq!(response.provider, Locality::Local);
        assert!(!rig.local.calls().is_empty());
    });
}

#[test]
fn hybrid_default_auto_skips_analysis_even_when_cloud_is_configured() {
    run(async {
        let rig = make_service(Options {
            tweak: hybrid(),
            ..Options::default()
        })
        .await;
        let response = rig.service.chat(user("hi"), None, None).await.unwrap();
        assert_eq!(response.provider, Locality::Local);
        assert_eq!(response.routing.analysis_source, "rules");
        assert!(rig.analyzer.inputs().is_empty());
        assert!(rig.cloud.calls().is_empty());
    });
}

#[test]
fn hybrid_analysis_uses_the_model_whenever_cloud_is_possible() {
    for (content, selection) in [
        ("Please design a system for billing", Selection::Cloud),
        ("hi", Selection::Cloud),
    ] {
        run(async move {
            let rig = make_service(Options {
                tweak: hybrid(),
                ..Options::default()
            })
            .await;
            let mut req = user(content);
            req.provider_selection = selection;
            let response = rig.service.chat(req, None, None).await.unwrap();
            assert_eq!(rig.analyzer.inputs(), [content]);
            assert_eq!(response.routing.analysis_source, "llm");
            assert!(!rig.cloud.calls().is_empty());
        });
    }
}

#[test]
fn hybrid_analysis_skips_the_model_when_local_is_forced() {
    run(async {
        let rig = make_service(Options {
            tweak: hybrid(),
            ..Options::default()
        })
        .await;
        let mut req = user("Please design a system");
        req.provider_selection = Selection::Local;
        let response = rig.service.chat(req, None, None).await.unwrap();
        assert!(rig.analyzer.inputs().is_empty());
        assert_eq!(response.provider, Locality::Local);
    });
}

#[test]
fn rules_mode_never_calls_the_analysis_model() {
    run(async {
        let rig = make_service(Options {
            tweak: Box::new(|s| s.analysis_mode = AnalysisMode::Rules),
            ..Options::default()
        })
        .await;
        let response = rig
            .service
            .chat(
                cloud_user("Compare these designs, mail a@b.com"),
                None,
                None,
            )
            .await
            .unwrap();
        assert!(rig.analyzer.inputs().is_empty());
        assert_eq!(response.routing.personal_data_types, ["email"]);
        assert_eq!(response.provider, Locality::Cloud);
        let sent = rig.cloud.messages(0);
        let last = sent.as_array().unwrap().last().unwrap();
        assert!(last["content"].as_str().unwrap().ends_with("[EMAIL_1]"));
    });
}

#[test]
fn analysis_results_are_cached_for_identical_input() {
    run(async {
        let rig = make_service(Options {
            tweak: Box::new(|s| s.analysis_cache_size = 8),
            ..Options::default()
        })
        .await;
        let first = rig.service.chat(user("hi"), None, None).await.unwrap();
        let second = rig.service.chat(user("hi"), None, None).await.unwrap();
        assert_eq!(rig.analyzer.inputs(), ["hi"]);
        assert_eq!(first.routing.analysis_source, "llm");
        assert_eq!(second.routing.analysis_source, "cache");
    });
}

#[test]
fn analysis_events_report_the_source() {
    run(async {
        let rig = make_service(Options {
            tweak: hybrid(),
            cloud_enabled: false,
            ..Options::default()
        })
        .await;
        let events = collect(&rig.service, user("Translate this.")).await;
        let completed = events
            .iter()
            .find(|e| e.kind == "analysis_completed")
            .unwrap();
        assert_eq!(completed.data["source"], "rules");
    });
}

#[test]
fn personal_data_inside_chinese_text_is_redacted_and_restored() {
    run(async {
        let analyzer = FakeAnalyzer::new(RequestAnalysis {
            contains_personal_data: true,
            personal_data_types: vec!["name".into(), "taiwan_mobile".into()],
            personal_data_values: vec!["Alice Chen".into()],
            semantic_intent: None,
            usage: None,
        });
        let cloud = FakeProvider::with(reply("已通知[PERSONAL_DATA_1]（[TAIWAN_MOBILE_1]）"));
        let rig = make_service(Options {
            analyzer: Some(analyzer),
            cloud: Some(cloud.clone()),
            tweak: hybrid(),
            ..Options::default()
        })
        .await;
        let text = "請通知Alice Chen，電話0912345678";
        let baseline = find_personal_data(text, &FindOptions::default());
        assert!(baseline.iter().all(|m| !m.value.contains("Alice")));
        assert!(baseline.iter().any(|m| m.value == "0912345678"));
        let response = rig
            .service
            .chat(cloud_user(text), None, None)
            .await
            .unwrap();
        assert_eq!(rig.analyzer.inputs(), [text]);
        let sent = cloud.messages(0);
        assert_eq!(
            sent.as_array().unwrap().last().unwrap()["content"],
            "請通知[PERSONAL_DATA_1]，電話[TAIWAN_MOBILE_1]"
        );
        assert_eq!(response.content, "已通知Alice Chen（0912345678）");
    });
}

#[test]
fn memory_is_summarized_by_the_local_model_only() {
    run(async {
        let rig = make_service(Options::default()).await;
        let memory = rig
            .service
            .summarize_memory(
                "- user is Alex",
                &[
                    ("user".into(), "I prefer Python".into()),
                    ("assistant".into(), "ok".into()),
                ],
            )
            .await
            .unwrap();
        assert_eq!(memory, "hello");
        assert!(rig.cloud.calls().is_empty());
        let sent = rig.local.messages(rig.local.calls().len() - 1);
        assert!(
            sent[0]["content"]
                .as_str()
                .unwrap()
                .contains("long-term memory")
        );
        let second = sent[1]["content"].as_str().unwrap();
        assert!(second.contains("- user is Alex") && second.contains("USER: I prefer Python"));
    });
}

#[test]
fn output_keeps_names_and_places_the_model_mentions() {
    run(async {
        let scans: Arc<std::sync::Mutex<Vec<String>>> = Default::default();
        let seen = scans.clone();
        register_finder(
            Arc::new(move |text: &str| {
                seen.lock().unwrap().push(text.to_string());
                text.match_indices("Bob Lee")
                    .map(|(i, m)| {
                        PersonalDataMatch::new("person_name", "PERSON_NAME", i, i + m.len(), m)
                    })
                    .collect()
            }),
            ["person_name".to_string()],
        );
        let words = "Ask Bob Lee about it, or call 0912-345-678 today. ";
        let local = FakeProvider::new();
        local.set_chunks(
            words
                .split(' ')
                .map(|w| text_chunk(&format!("{w} ")))
                .collect(),
        );
        let rig = make_service(Options {
            local: Some(local),
            tweak: Box::new(|s| s.output_pii_action = OutputPiiAction::Redact),
            ..Options::default()
        })
        .await;
        let events = collect(&rig.service, user("plan my day")).await;
        clear_registered_finders();
        let text = events
            .last()
            .unwrap()
            .response
            .as_ref()
            .unwrap()
            .content
            .clone();
        assert!(text.contains("Bob Lee") && !text.contains("[PERSON_NAME]"));
        assert!(!text.contains("0912-345-678") && text.contains("[TAIWAN_MOBILE]"));
        assert!(!scans.lock().unwrap().iter().any(|s| s.contains("Bob Lee")));
    });
}

#[test]
fn untraceable_findings_are_not_cached_for_shared_messages() {
    run(async {
        struct NameSpotter(std::sync::Mutex<Vec<String>>);
        #[async_trait::async_trait]
        impl veilgate_services::analyzer::Analyzer for NameSpotter {
            async fn analyze(&self, input: &str) -> Result<RequestAnalysis, GatewayError> {
                self.0.lock().unwrap().push(input.into());
                let found = input.contains("Lin");
                Ok(RequestAnalysis {
                    contains_personal_data: found,
                    personal_data_types: if found { vec!["name".into()] } else { vec![] },
                    personal_data_values: vec![],
                    semantic_intent: None,
                    usage: None,
                })
            }
        }
        let service = make_service(Options {
            analyzer_dyn: Some(Arc::new(NameSpotter(Default::default()))),
            tweak: Box::new(|s| s.analysis_cache_size = 16),
            ..Options::default()
        })
        .await
        .service;
        let shared = msg("system", "House rules: be brief.");
        let ask = |extra: Vec<ChatMessage>| {
            let mut messages = extra;
            messages.push(msg("user", "design a system"));
            let mut request = request(messages);
            request.provider_selection = Selection::Cloud;
            service.chat(request, None, None)
        };
        ask(vec![shared.clone(), msg("system", "Call me Lin.")])
            .await
            .unwrap();
        let other = ask(vec![shared]).await.unwrap();
        assert_eq!(other.provider, Locality::Cloud);
        assert!(other.routing.personal_data_types.is_empty());
    });
}

#[test]
fn system_messages_given_as_text_parts_are_merged_too() {
    run(async {
        let rig = make_service(Options::default()).await;
        let mut parts = msg("system", "");
        parts.content = json!([{"type": "text", "text": "You are a bot."}]);
        rig.service
            .chat(
                request(vec![
                    msg("system", "House rules."),
                    parts,
                    msg("user", "hi"),
                ]),
                None,
                None,
            )
            .await
            .unwrap();
        let sent = rig.local.messages(0);
        assert_eq!(
            sent[0],
            json!({"role": "system", "content": "House rules.\n\nYou are a bot."})
        );
        let roles: Vec<&str> = sent
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["role"].as_str().unwrap())
            .collect();
        assert_eq!(roles, ["system", "user"]);
    });
}
