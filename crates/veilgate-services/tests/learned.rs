//! The measured selection with several models, fed by what became of earlier
//! answers.

mod common;

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::*;
use serde_json::{Value, json};
use veilgate_config::routing::RoutingConfig;
use veilgate_config::settings::{AnalysisMode, Settings};
use veilgate_core::message::ChatMessage;
use veilgate_providers::{Provider, ProviderError};
use veilgate_routing::Selection;
use veilgate_services::analyzer::Analyzer;
use veilgate_services::gateway::{ChatRequest, ChatResponse, GatewayParts, GatewayService};
use veilgate_store::Store;
use veilgate_store::repo::api_keys::Principal;
use veilgate_store::repo::usage::{Scope, UsageRecord};
use veilgate_tools::netguard::ToolSettings;
use veilgate_tools::{ToolSpec, Toolset};

const EXPLAIN: &str = "Explain how rainbows form";
const TRANSLATE: &str = "Translate to English: 早安";
const NAMES: [&str; 4] = ["small", "large", "flash", "pro"];

struct Setup {
    service: Arc<GatewayService>,
    providers: HashMap<&'static str, Arc<FakeProvider>>,
    store: Store,
}

impl Setup {
    /// `small` and `large` run here, `flash` and `pro` in the cloud.
    async fn new() -> Self {
        Self::with(learning(), None).await
    }

    /// With an analyzer the requests are checked in hybrid mode.
    async fn with(measured_auto: Value, analyzer: Option<Arc<FakeAnalyzer>>) -> Self {
        let model = |name: &str, locality: &str| json!({"name": name, "locality": locality, "api_key": "k", "models": [{"id": name}]});
        let routing = RoutingConfig::from_value(json!({
            "providers": [
                model("small", "local"), model("large", "local"),
                model("flash", "cloud"), model("pro", "cloud"),
            ],
            "defaults": {
                "local": [{"provider": "small"}, {"provider": "large"}],
                "cloud": [{"provider": "flash"}, {"provider": "pro"}],
            },
            "analysis": {"provider": "small"},
            "privacy": {"never_cloud": ["credit_card"]},
            "measured_auto": measured_auto,
        }))
        .unwrap();
        let providers: HashMap<_, _> = NAMES
            .into_iter()
            .map(|name| (name, FakeProvider::with(reply(name))))
            .collect();
        let store = Store::memory().await.unwrap();
        let service = GatewayService::new(GatewayParts {
            settings: Settings {
                analysis_mode: match analyzer {
                    Some(_) => AnalysisMode::Hybrid,
                    None => AnalysisMode::Rules,
                },
                ..Settings::default()
            },
            routing,
            providers: providers
                .iter()
                .map(|(name, p)| (name.to_string(), p.clone() as Arc<dyn Provider>))
                .collect(),
            analyzer: analyzer.map(|a| a as Arc<dyn Analyzer>),
            usage_store: Some(store.clone()),
        })
        .await;
        Self {
            service,
            providers,
            store,
        }
    }

    /// `count` answers from some days ago, all rated the same or left alone.
    async fn history(&self, model: &str, task: &str, days: f64, rating: Option<i64>, count: usize) {
        self.past(model, task, days, rating, count, |_| {}).await;
    }

    async fn past(
        &self,
        model: &str,
        task: &str,
        days: f64,
        rating: Option<i64>,
        count: usize,
        tweak: impl Fn(&mut UsageRecord),
    ) {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        for _ in 0..count {
            let id = format!("past-{}", NEXT.fetch_add(1, Ordering::Relaxed));
            let mut record = UsageRecord::new(&id);
            record.provider_name = Some(model.into());
            record.price_model = Some(model.into());
            record.task = Some(task.into());
            record.created_at -= days * 86_400.0;
            tweak(&mut record);
            self.store.record(&record).await.unwrap();
            if let Some(rating) = rating {
                let scope = Scope::default();
                self.store.set_feedback(&id, rating, scope).await.unwrap();
            }
        }
        self.service.learn().await;
    }

    async fn all_bad(&self, models: &[&str]) {
        for model in models {
            self.history(model, "explain", 1.0, Some(-1), 6).await;
        }
    }

    async fn ability(&self, model: &str) -> Value {
        self.service.abilities("").await[model][0].clone()
    }

    async fn ask(&self, selection: Selection, text: &str) -> ChatResponse {
        let request = request(selection, text);
        self.service.chat(request, None, None).await.unwrap()
    }

    async fn auto(&self, text: &str) -> String {
        self.ask(Selection::Auto, text).await.content
    }
}

fn learning() -> Value {
    json!({"learn": true, "min_samples": 5, "min_quality": 0.7, "max_first_text_p95_ms": 5000})
}

fn request(selection: Selection, text: &str) -> ChatRequest {
    let mut request = ChatRequest::new(vec![ChatMessage::text("user", text)]);
    request.provider_selection = selection;
    request
}

#[test]
fn without_a_record_the_order_decides() {
    run(async {
        let setup = Setup::new().await;
        assert_eq!(setup.auto(EXPLAIN).await, "small");
        // One that did well in the cloud does not go before one here that
        // nobody has tried.
        setup.history("pro", "explain", 1.0, Some(1), 9).await;
        assert_eq!(setup.auto(EXPLAIN).await, "small");
        assert_eq!(setup.ask(Selection::Cloud, EXPLAIN).await.content, "pro");
    });
}

#[test]
fn a_model_that_does_badly_loses_that_kind_of_task_only() {
    run(async {
        let setup = Setup::new().await;
        setup.history("small", "explain", 1.0, Some(-1), 4).await;
        assert_eq!(setup.auto(EXPLAIN).await, "small");
        setup.history("small", "explain", 0.5, Some(-1), 1).await;
        let next = setup.ask(Selection::Auto, EXPLAIN).await;
        assert_eq!(next.content, "large");
        assert_eq!(
            next.routing.reason,
            "The others did badly at this kind of task; trying large."
        );
        assert_eq!(setup.auto(TRANSLATE).await, "small");

        setup.history("large", "explain", 1.0, Some(-1), 6).await;
        assert_eq!(setup.auto(EXPLAIN).await, "flash");
        assert_eq!(setup.ask(Selection::Local, EXPLAIN).await.content, "small");
    });
}

#[test]
fn of_equally_good_ones_the_cheapest_answers() {
    run(async {
        let setup = Setup::new().await;
        for name in ["flash", "pro"] {
            let cost = if name == "pro" { 0.001 } else { 0.02 };
            let priced = |r: &mut UsageRecord| r.cost_usd = cost;
            setup.past(name, "explain", 1.0, Some(1), 6, priced).await;
        }
        let answer = setup.ask(Selection::Cloud, EXPLAIN).await;
        assert_eq!(answer.content, "pro");
        assert_eq!(answer.routing.rule.as_deref(), Some("auto.learned"));
        // Displaying unrated answers does not change the default model.
        setup.history("large", "explain", 1.0, None, 25).await;
        assert_eq!(setup.auto(EXPLAIN).await, "small");
    });
}

#[test]
fn typical_latency_breaks_ties_and_p95_still_controls_standing() {
    run(async {
        let setup = Setup::new().await;
        let timed = |ms| move |record: &mut UsageRecord| record.first_text_ms = Some(ms);
        setup
            .past("small", "explain", 1.0, Some(1), 6, timed(300.0))
            .await;
        setup
            .past("large", "explain", 1.0, Some(1), 5, timed(120.0))
            .await;
        setup
            .past("large", "explain", 1.0, Some(1), 1, timed(2500.0))
            .await;

        assert_eq!(setup.ability("large").await["standing"], "good");
        assert_eq!(setup.auto(EXPLAIN).await, "large");

        setup
            .past("large", "explain", 1.0, Some(1), 1, timed(6000.0))
            .await;
        assert_eq!(setup.ability("large").await["standing"], "weak");
        assert_eq!(setup.auto(EXPLAIN).await, "small");
    });
}

#[test]
fn a_model_gets_another_chance_when_the_bad_answers_are_old() {
    run(async {
        let setup = Setup::new().await;
        setup.history("small", "explain", 45.0, Some(-1), 10).await;
        assert_eq!(setup.auto(EXPLAIN).await, "small");
        setup.history("small", "explain", 2.0, Some(-1), 10).await;
        assert_eq!(setup.auto(EXPLAIN).await, "large");
    });
}

#[test]
fn privacy_and_a_named_model_come_first() {
    run(async {
        let setup = Setup::new().await;
        setup.all_bad(&["small", "large"]).await;
        let text = format!("{EXPLAIN} to the owner of card 4111 1111 1111 1111");
        let kept = setup.ask(Selection::Auto, &text).await;
        assert_eq!(kept.routing.rule.as_deref(), Some("privacy.never_cloud"));
        assert!(setup.providers["flash"].calls().is_empty());
        let mut named = request(Selection::Auto, EXPLAIN);
        named.model = Some("small".into());
        let named = setup.service.chat(named, None, None).await.unwrap();
        assert_eq!(named.content, "small");
    });
}

#[test]
fn answering_again_asks_another_model_and_counts() {
    run(async {
        let setup = Setup::new().await;
        let first = setup.ask(Selection::Auto, EXPLAIN).await;
        let mut again = request(Selection::Auto, EXPLAIN);
        again.replaces = Some(first.id);
        let second = setup.service.chat(again, None, None).await.unwrap();
        assert_eq!(
            (first.content.as_str(), second.content.as_str()),
            ("small", "large")
        );
        let small = setup.ability("small").await;
        assert_eq!(
            (&small["task"], &small["redone"]),
            (&json!("explain"), &json!(1))
        );
        assert_eq!(small["standing"], "untested");
    });
}

#[test]
fn going_on_is_the_same_kind_of_task() {
    run(async {
        let setup = Setup::new().await;
        setup.history("small", "explain", 1.0, Some(-1), 6).await;
        let mut request = request(Selection::Auto, EXPLAIN);
        request
            .messages
            .push(ChatMessage::text("assistant", "Light bends."));
        request.messages.push(ChatMessage::text("user", "continue"));
        let answer = setup.service.chat(request, None, None).await.unwrap();
        assert_eq!(answer.content, "large");
    });
}

#[test]
fn profiles_written_by_hand_count_until_there_is_a_record() {
    run(async {
        let mut config = learning();
        config["profiles"] = json!([{
            "provider": "small", "model": "small", "intent": "explain", "samples": 20,
            "quality": 0.2, "generation_cost_usd": 0.0, "first_text_p95_ms": 100,
            "max_context_chars": 9000,
        }]);
        let setup = Setup::with(config, None).await;
        assert_eq!(setup.auto(EXPLAIN).await, "large");
        setup.history("small", "explain", 1.0, Some(1), 6).await;
        assert_eq!(setup.auto(EXPLAIN).await, "small");
    });
}

#[test]
fn much_better_answers_go_before_a_lower_price() {
    run(async {
        let setup = Setup::new().await;
        let priced = |cost: f64| move |r: &mut UsageRecord| r.cost_usd = cost;
        setup
            .past("flash", "explain", 1.0, Some(1), 9, priced(0.001))
            .await;
        setup
            .past("flash", "explain", 1.0, Some(-1), 3, priced(0.001))
            .await;
        assert_eq!(setup.ask(Selection::Cloud, EXPLAIN).await.content, "flash");
        setup
            .past("pro", "explain", 1.0, Some(1), 9, priced(0.02))
            .await;
        assert_eq!(setup.ask(Selection::Cloud, EXPLAIN).await.content, "pro");
        // One bad answer more or less does not make up for the price.
        setup
            .past("flash", "explain", 1.0, Some(1), 20, priced(0.001))
            .await;
        assert_eq!(setup.ask(Selection::Cloud, EXPLAIN).await.content, "flash");
    });
}

#[test]
fn answers_that_break_off_count_against_a_model() {
    run(async {
        let setup = Setup::new().await;
        let long = json!({"model": "m", "choices": [
            {"message": {"content": "Light"}, "finish_reason": "length"},
        ]});
        *setup.providers["small"].completion.lock().unwrap() = long;
        setup.auto(EXPLAIN).await;
        // Here whoever asked wanted it short.
        let limit = json!({"max_tokens": 5}).as_object().cloned();
        let short = request(Selection::Auto, EXPLAIN);
        setup.service.chat(short, limit, None).await.unwrap();
        let small = setup.ability("small").await;
        assert_eq!(
            (&small["answers"], &small["truncated"]),
            (&json!(2), &json!(1))
        );

        let broke_off = |r: &mut UsageRecord| r.truncated = true;
        // Somebody who likes such an answer knows better.
        setup
            .past("small", "explain", 0.5, Some(1), 5, broke_off)
            .await;
        assert_eq!(setup.ability("small").await["standing"], "good");
        setup
            .past("small", "explain", 0.5, None, 10, broke_off)
            .await;
        assert_eq!(setup.ability("small").await["standing"], "weak");
        assert_eq!(setup.auto(EXPLAIN).await, "large");
    });
}

/// Text whose kind of task the rules do not recognise.
const UNCLEAR: &str = "彩虹,寫信給 ann@example.com";

fn sees(intent: &str) -> Arc<FakeAnalyzer> {
    let mut found = analysis(false);
    found.semantic_intent = Some(intent.into());
    FakeAnalyzer::new(found)
}

#[test]
fn a_kind_of_task_that_only_the_local_model_recognises_counts_too() {
    run(async {
        let setup = Setup::with(learning(), Some(sees("explain"))).await;
        assert_eq!(setup.auto(UNCLEAR).await, "small");
        assert_eq!(setup.ability("small").await["task"], "explain");

        setup.all_bad(&["small", "large"]).await;
        assert_eq!(setup.auto(UNCLEAR).await, "flash");
        let sent = setup.providers["flash"].messages(0).to_string();
        assert!(!sent.contains("ann@example.com"), "{sent}");

        let other = Setup::with(learning(), Some(sees("translate"))).await;
        other.all_bad(&["small", "large"]).await;
        assert_eq!(other.auto(UNCLEAR).await, "small");
    });
}

#[test]
fn only_what_may_go_out_waits_for_the_full_check() {
    run(async {
        let analyzer = sees("explain");
        let setup = Setup::with(learning(), Some(analyzer.clone())).await;
        let checked = || analyzer.inputs().len();
        setup.auto(EXPLAIN).await;
        setup.ask(Selection::Local, EXPLAIN).await;
        assert_eq!(checked(), 0);

        // A tool may pass on what a model here writes.
        let settings = Arc::new(ToolSettings::from_settings(&Settings::default()));
        let mut toolset = Toolset::new(settings, 2, None);
        let spec = ToolSpec {
            name: "search".into(),
            description: String::new(),
            parameters: json!({"type": "object", "properties": {}}),
            run: Arc::new(|_| Box::pin(async { Ok(String::new()) })),
            source: "custom",
        };
        toolset.specs.insert(spec.name.clone(), spec);
        let mut with_tool = request(Selection::Local, EXPLAIN);
        with_tool.toolset = Some(Arc::new(toolset));
        setup.service.chat(with_tool, None, None).await.unwrap();
        assert_eq!(checked(), 1);

        setup.all_bad(&["small", "large"]).await;
        let text = "Explain how clouds form";
        assert_eq!(setup.auto(text).await, "flash");
        assert_eq!(checked(), 2);
        setup.ask(Selection::Local, "Explain how snow forms").await;
        assert_eq!(checked(), 2);
        setup.ask(Selection::Cloud, "Explain how hail forms").await;
        assert_eq!(checked(), 3);
    });
}

#[test]
fn the_best_of_the_others_steps_in() {
    run(async {
        let setup = Setup::new().await;
        let down = |name: &str| {
            let error = ProviderError::Connection(format!("{name} is down"));
            *setup.providers[name].error.lock().unwrap() = Some(error);
        };
        setup.all_bad(&["small", "large"]).await;
        down("flash");
        assert_eq!(setup.auto(EXPLAIN).await, "pro");

        // Now all did badly. One here goes first, and of those the better one.
        setup.all_bad(&["pro"]).await;
        setup.history("flash", "explain", 1.0, Some(1), 6).await;
        setup.history("large", "explain", 1.0, Some(1), 3).await;
        assert_eq!(setup.auto(EXPLAIN).await, "large");
    });
}

#[test]
fn what_fails_here_does_not_go_out_however_good_the_others_are() {
    run(async {
        let setup = Setup::new().await;
        setup.history("pro", "explain", 1.0, Some(1), 9).await;
        for name in ["small", "large"] {
            let error = ProviderError::Connection(format!("{name} is down"));
            *setup.providers[name].error.lock().unwrap() = Some(error);
        }
        let asked = request(Selection::Auto, EXPLAIN);
        assert!(setup.service.chat(asked, None, None).await.is_err());
        assert!(setup.providers["pro"].calls().is_empty());
    });
}

#[test]
fn nobody_decides_alone_for_the_others() {
    run(async {
        let setup = Setup::new().await;
        let by = |person: &'static str| move |r: &mut UsageRecord| r.user_id = Some(person.into());
        let ask = async |person: &str| {
            let principal = Principal {
                user_id: Some(person.into()),
                ..Principal::anonymous()
            };
            let asked = request(Selection::Auto, EXPLAIN);
            let answer = setup.service.chat(asked, None, Some(principal)).await;
            answer.unwrap().content
        };
        setup
            .past("small", "explain", 1.0, Some(-1), 20, by("ann"))
            .await;
        assert_eq!(ask("ann").await, "large");
        assert_eq!(ask("bob").await, "small");
        let standing = async |person: &str| {
            setup.service.abilities(person).await["small"][0]["standing"].clone()
        };
        assert_eq!(standing("ann").await, "weak");
        assert_eq!(standing("bob").await, "untested");

        setup
            .past("small", "explain", 1.0, Some(-1), 3, by("eve"))
            .await;
        assert_eq!(ask("bob").await, "large");
    });
}
