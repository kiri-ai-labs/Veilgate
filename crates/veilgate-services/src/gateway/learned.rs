//! Measures every model at every kind of task by what became of its answers,
//! so that the measured selection needs no profiles written by hand.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{Map, Value, json};
use veilgate_config::routing::{MeasuredAuto, MeasuredRoute};
use veilgate_core::model::Locality;
use veilgate_routing::{Route, Selection};
use veilgate_store::Store;
use veilgate_store::repo::usage::Reception;

use super::{
    ChatRequest, Context, GatewayService, Intent, RequestClassification, classify, locked,
};

/// An explicit rating carries more weight than a retry or an interrupted answer.
const REDONE: f64 = 0.5;
/// After this many days an answer counts half, so that a model that did badly
/// gets another chance.
const HALF_LIFE_DAYS: f64 = 30.0;
const REMEMBERED_DAYS: f64 = 120.0;
const REMEMBERED_ANSWERS: i64 = 5000;
const LEARN_EVERY: Duration = Duration::from_secs(60);
/// Conversations grow, so what was seen says something about twice as much.
const LEAST_CONTEXT: usize = 8000;

/// The kinds of task that a model can be measured at.
const TASKS: [(Intent, &str); 7] = [
    (Intent::Summarize, "summarize"),
    (Intent::Translate, "translate"),
    (Intent::Rewrite, "rewrite"),
    (Intent::Extract, "extract"),
    (Intent::Explain, "explain"),
    (Intent::Create, "create"),
    (Intent::Compare, "compare"),
];

fn task_of(intent: Intent) -> Option<&'static str> {
    TASKS
        .iter()
        .find(|(i, _)| *i == intent)
        .map(|(_, name)| *name)
}

/// The kind of task of a request. "Go on" is the same kind as what it follows.
pub(super) fn task(
    request: &ChatRequest,
    classification: &RequestClassification,
) -> Option<&'static str> {
    if classification.intent != Intent::Unknown || classification.context == Context::Standalone {
        return task_of(classification.intent);
    }
    let messages = &request.messages;
    let latest = messages.iter().rposition(|m| m.role == "user")?;
    let before = messages[..latest].iter().rposition(|m| m.role == "user")?;
    let earlier = ChatRequest::new(messages[..=before].to_vec());
    task_of(classify::classify(&earlier).intent)
}

/// What one person made of the answers.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Voice {
    good: f64,
    bad: f64,
}

impl Voice {
    fn samples(self) -> f64 {
        self.good + self.bad
    }

    fn quality(self) -> f64 {
        if self.samples() > 0.0 {
            self.good / self.samples()
        } else {
            0.0
        }
    }

    /// For comparing models: a few answers do not yet prove much.
    fn careful_quality(self) -> f64 {
        (self.good + 1.5) / (self.samples() + 2.0)
    }
}

#[derive(Debug, Default)]
struct Tally {
    voices: HashMap<String, Voice>,
    cost: f64,
    weight: f64,
    first_text: Vec<f64>,
    context: usize,
    answers: u64,
    up: u64,
    down: u64,
    redone: u64,
    truncated: u64,
}

impl Tally {
    fn add(&mut self, r: &Reception) {
        let weight = 0.5_f64.powf(r.age_days / HALF_LIFE_DAYS);
        self.answers += 1;
        self.cost += weight * r.cost_usd;
        self.weight += weight;
        self.first_text.extend(r.first_text_ms);
        self.context = self.context.max(r.context_chars.max(0) as usize);
        let voice = self.voices.entry(r.person.clone()).or_default();
        match r.rating {
            Some(rating) if rating > 0 => {
                self.up += 1;
                voice.good += weight;
            }
            Some(_) => {
                self.down += 1;
                voice.bad += weight;
            }
            None if r.replaced => {
                self.redone += 1;
                voice.bad += weight * REDONE;
            }
            None if r.truncated => {
                self.truncated += 1;
                voice.bad += weight * REDONE;
            }
            // Displaying an answer provides no evidence of its quality.
            None => {}
        }
    }

    /// What counts for one person: all that they said themselves, and of
    /// anybody else at most `most`.
    fn heard_by(&self, person: &str, most: f64) -> Voice {
        let mut heard = Voice::default();
        for (name, voice) in &self.voices {
            let share = if name == person || voice.samples() <= most {
                1.0
            } else {
                most / voice.samples()
            };
            heard.good += voice.good * share;
            heard.bad += voice.bad * share;
        }
        heard
    }

    fn first_text_p95(&self) -> f64 {
        let at = (self.first_text.len() as f64 * 0.95).ceil() as usize;
        self.first_text
            .get(at.saturating_sub(1))
            .copied()
            .unwrap_or(0.0)
    }

    fn median_first_text(&self) -> f64 {
        let len = self.first_text.len();
        if len == 0 {
            return 0.0;
        }
        let lower = self.first_text[(len - 1) / 2];
        let upper = self.first_text[len / 2];
        lower.midpoint(upper)
    }
}

/// How a model does at one kind of task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Standing {
    Good,
    Untested,
    Weak,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Measured {
    standing: Standing,
    quality: f64,
    cost: f64,
    rank_first_text: f64,
}

const UNTESTED: Measured = Measured {
    standing: Standing::Untested,
    quality: 0.0,
    cost: 0.0,
    rank_first_text: 0.0,
};

type Key = (String, String, String);

/// What became of the answers of every model, by provider, model and task.
#[derive(Debug, Default)]
pub(super) struct TrackRecord(HashMap<Key, Tally>);

impl TrackRecord {
    pub async fn load(store: Option<&Store>) -> Self {
        let mut record = Self::default();
        let Some(store) = store else {
            return record;
        };
        match store.receptions(REMEMBERED_DAYS, REMEMBERED_ANSWERS).await {
            Ok(received) => {
                for r in &received {
                    let key = (r.provider.clone(), r.model.clone(), r.task.clone());
                    record.0.entry(key).or_default().add(r);
                }
                for tally in record.0.values_mut() {
                    tally.first_text.sort_by(f64::total_cmp);
                }
            }
            Err(e) => tracing::error!("Could not read how answers were received: {e}"),
        }
        record
    }

    /// Past answers, or else a profile that was written by hand.
    fn measure(
        &self,
        config: &MeasuredAuto,
        route: &Route,
        task: &str,
        context: usize,
        person: &str,
    ) -> Measured {
        let (provider, model) = (&route.provider.name, &route.model.id);
        let standing = |quality: f64, first_text: f64| {
            if quality >= config.min_quality && first_text <= config.max_first_text_p95_ms {
                Standing::Good
            } else {
                Standing::Weak
            }
        };
        let key = (provider.clone(), model.clone(), task.to_string());
        let enough = config.min_samples as f64;
        // Nobody decides alone for the others.
        let known = self
            .0
            .get(&key)
            .map(|t| (t, t.heard_by(person, enough / 2.0)));
        if let Some((tally, voice)) = known
            // An answer from today counts a hair less than one.
            && voice.samples().round() >= enough
        {
            let measured = Measured {
                standing: standing(voice.quality(), tally.first_text_p95()),
                quality: voice.careful_quality(),
                cost: tally.cost / tally.weight,
                rank_first_text: tally.median_first_text(),
            };
            let seen = (tally.context * 2).max(LEAST_CONTEXT);
            return match measured.standing {
                Standing::Good if context > seen => UNTESTED,
                _ => measured,
            };
        }
        let written = |p: &&MeasuredRoute| {
            p.provider == *provider
                && route.model.answers_to(&p.model)
                && p.intent == task
                && p.samples >= config.min_samples
                && context <= p.max_context_chars
        };
        config
            .profiles
            .iter()
            .find(written)
            .map_or(UNTESTED, |p| Measured {
                standing: standing(p.quality, p.first_text_p95_ms),
                quality: p.quality,
                cost: p.generation_cost_usd,
                // Hand-authored profiles only provide the tail measurement.
                rank_first_text: p.first_text_p95_ms,
            })
    }
}

/// How much better a cloud model has to be when none is good.
const HOME_ADVANTAGE: f64 = 0.1;
/// Models that are this close in quality differ in what they cost.
const AS_GOOD: f64 = 0.1;

/// A model that may answer and how it does at the task.
type Candidate = (Route, Measured);

/// Good ones first: of those that are about as good as the best, the cheapest
/// and then the fastest. A model here that nobody has tried goes before any in
/// the cloud. Weak ones come last, by how they did. Equal ones keep their order.
fn rank(models: &mut [Candidate]) {
    let good = |m: &Measured| m.standing == Standing::Good;
    let best_on = |side: Locality| {
        models
            .iter()
            .filter(|(route, m)| good(m) && route.locality() == side)
            .map(|(_, m)| m.quality)
            .fold(0.0, f64::max)
    };
    let (here, there) = (best_on(Locality::Local), best_on(Locality::Cloud));
    let place = |(route, m): &Candidate| {
        let far = route.locality() == Locality::Cloud;
        if m.standing == Standing::Weak {
            let hope = m.quality + if far { 0.0 } else { HOME_ADVANTAGE };
            return [1.0, -hope, 0.0, 0.0, 0.0, 0.0];
        }
        let best = if far { there } else { here };
        let behind = good(m) && m.quality < best - AS_GOOD;
        let yes = |yes: bool| f64::from(u8::from(yes));
        let cost = if behind { -m.quality } else { m.cost };
        [
            0.0,
            yes(far),
            yes(!good(m)),
            yes(behind),
            cost,
            m.rank_first_text,
        ]
    };
    models.sort_by(|a, b| {
        let pairs = place(a).into_iter().zip(place(b));
        pairs.fold(Ordering::Equal, |order, (a, b)| {
            order.then_with(|| a.total_cmp(&b))
        })
    });
}

/// The model that should answer, and what led to it.
struct Picked {
    route: Route,
    standing: Standing,
    /// Another one did badly at this kind of task.
    some_weak: bool,
    /// The last answer is asked for again.
    another: bool,
}

fn is_named(request: &ChatRequest) -> bool {
    let name = request.model.as_deref();
    name.is_some_and(|name| !name.is_empty())
}

/// Whether this model gave the answer that was not good enough.
fn was_given_by(request: &ChatRequest, route: &Route) -> bool {
    let before = request.background.not_again.as_ref();
    before.is_some_and(|(p, m)| *p == route.provider.name && *m == route.model.id)
}

impl GatewayService {
    fn learns(&self) -> Option<&MeasuredAuto> {
        let config = self.routing().measured_auto.as_ref();
        config.filter(|config| config.learn)
    }

    /// Looks again at what became of the answers.
    pub async fn learn(&self) {
        if self.learns().is_none() {
            return;
        }
        *locked(&self.learned_at) = Instant::now();
        let record = TrackRecord::load(self.usage_store.as_ref()).await;
        *self.record_of.write().unwrap_or_else(|p| p.into_inner()) = record;
    }

    pub(super) fn learn_when_due(self: &Arc<Self>) {
        if self.learns().is_some() && locked(&self.learned_at).elapsed() >= LEARN_EVERY {
            *locked(&self.learned_at) = Instant::now();
            let service = self.clone();
            tokio::spawn(async move { service.learn().await });
        }
    }

    fn measured(
        &self,
        config: &MeasuredAuto,
        request: &ChatRequest,
        classification: &RequestClassification,
        task: Option<&str>,
        routes: impl IntoIterator<Item = Route>,
    ) -> Vec<Candidate> {
        let record = self.record_of.read().unwrap_or_else(|p| p.into_inner());
        let context = classification.context_chars;
        let person = &request.background.person;
        routes
            .into_iter()
            .map(|route| {
                let measured = task.map_or(UNTESTED, |task| {
                    record.measure(config, &route, task, context, person)
                });
                (route, measured)
            })
            .collect()
    }

    /// The best model of these sides for this kind of task.
    fn pick(
        &self,
        config: &MeasuredAuto,
        request: &ChatRequest,
        classification: &RequestClassification,
        task: Option<&str>,
        sides: &[Locality],
    ) -> Option<Picked> {
        let routes = sides.iter().flat_map(|side| self.engine.chain(*side));
        let mut models = self.measured(config, request, classification, task, routes);
        if self.settings.enforce_model_capabilities {
            let fits = |(route, _): &Candidate| {
                classification.incompatible_payload(&route.model).is_none()
            };
            if models.iter().any(fits) {
                models.retain(fits);
            }
        }
        let some_weak = models.iter().any(|(_, m)| m.standing == Standing::Weak);
        let another =
            models.len() > 1 && models.iter().any(|(route, _)| was_given_by(request, route));
        if another {
            models.retain(|(route, _)| !was_given_by(request, route));
        }
        rank(&mut models);
        let (route, measured) = models.into_iter().next()?;
        Some(Picked {
            route,
            standing: measured.standing,
            some_weak,
            another,
        })
    }

    /// Whether nothing can come of a request that would send it out, so that
    /// it needs no more than the quick check.
    pub(super) fn stays_here(
        &self,
        request: &ChatRequest,
        classification: &RequestClassification,
    ) -> bool {
        let Some(config) = self.learns() else {
            return false;
        };
        // A tool may send out what a model here puts into it.
        if request.toolset.as_ref().is_some_and(|t| !t.is_empty()) {
            return false;
        }
        match request.provider_selection {
            Selection::Local => return true,
            Selection::Auto if !is_named(request) => {}
            Selection::Auto | Selection::Cloud => return false,
        }
        // The analysis may still find out what an unclear request is about.
        let tasks: Vec<Option<&str>> = if classification.intent == Intent::Unknown {
            let any = TASKS.iter().map(|(_, task)| Some(*task));
            any.chain([None]).collect()
        } else {
            vec![task(request, classification)]
        };
        let sides = [Locality::Local, Locality::Cloud];
        tasks.into_iter().all(|task| {
            self.pick(config, request, classification, task, &sides)
                .is_none_or(|picked| picked.route.locality() == Locality::Local)
        })
    }

    /// Substitutes that do well at this kind of task go first, those on `side`
    /// before the others. The ones that do badly are the last resort.
    pub(super) fn best_first(
        &self,
        request: &ChatRequest,
        classification: &RequestClassification,
        side: Locality,
        routes: Vec<Route>,
    ) -> Vec<Route> {
        let Some(config) = self.learns().filter(|_| routes.len() > 1) else {
            return routes;
        };
        let task = task(request, classification);
        let mut models = self.measured(config, request, classification, task, routes);
        rank(&mut models);
        models.sort_by_key(|(route, m)| {
            let last = m.standing == Standing::Weak || was_given_by(request, route);
            (last, !last && route.locality() != side)
        });
        models.into_iter().map(|(route, _)| route).collect()
    }

    /// The model that has done best at this kind of task. `default` is what
    /// the measured profiles or the order came to.
    pub(super) fn by_record(
        &self,
        request: &ChatRequest,
        classification: &RequestClassification,
        default: Route,
        cloud_allowed: bool,
    ) -> Route {
        let Some(config) = self.learns().filter(|_| !is_named(request)) else {
            return default;
        };
        let kept_here = default
            .rule
            .as_deref()
            .is_some_and(|rule| rule.starts_with("privacy."));
        let sides: &[Locality] = match request.provider_selection {
            _ if kept_here => &[Locality::Local],
            Selection::Auto if cloud_allowed => &[Locality::Local, Locality::Cloud],
            Selection::Auto | Selection::Local => &[Locality::Local],
            Selection::Cloud => &[Locality::Cloud],
        };
        let task = task(request, classification);
        let picked = self.pick(config, request, classification, task, sides);
        let Some(Picked {
            route: best,
            standing,
            some_weak,
            another,
        }) = picked
        else {
            return default;
        };
        if kept_here {
            return Route {
                reason: default.reason,
                rule: default.rule,
                ..best
            };
        }
        let name = best.model.public_id();
        let reason = match standing {
            _ if another => format!("The last answer was not good enough; asked {name} instead."),
            Standing::Good => {
                format!("{name} did well at this kind of task before.")
            }
            Standing::Untested if some_weak => {
                format!("The others did badly at this kind of task; trying {name}.")
            }
            Standing::Untested if best.same_model(&default) => return default,
            Standing::Untested => format!("{name} is the next model."),
            Standing::Weak => format!("No model did well at this kind of task; {name} did best."),
        };
        Route {
            reason,
            rule: Some("auto.learned".into()),
            ..best
        }
    }

    /// How every chat model does at each kind of task, by provider. The counts
    /// are everybody's; the standing is the one that decides for this person.
    pub async fn abilities(&self, person: &str) -> Value {
        let unused = MeasuredAuto::learned();
        let config = self.learns().unwrap_or(&unused);
        let record = TrackRecord::load(self.usage_store.as_ref()).await;
        let mut out = Map::new();
        for route in self.engine.models() {
            let (provider, model) = (&route.provider.name, &route.model.id);
            let tasks: Vec<Value> = TASKS
                .iter()
                .filter_map(|(_, task)| {
                    let key = (provider.clone(), model.clone(), task.to_string());
                    let tally = record.0.get(&key)?;
                    let measured = record.measure(config, &route, task, 0, person);
                    Some(json!({
                        "task": task,
                        "standing": measured.standing,
                        "answers": tally.answers,
                        "good": tally.up,
                        "bad": tally.down,
                        "redone": tally.redone,
                        "truncated": tally.truncated,
                    }))
                })
                .collect();
            if let Some(all) = out
                .entry(provider.clone())
                .or_insert_with(|| json!([]))
                .as_array_mut()
            {
                all.extend(tasks);
            }
        }
        Value::Object(out)
    }
}
