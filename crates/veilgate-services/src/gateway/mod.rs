mod analyze;
mod charge;
mod classify;
mod escalate;
mod generate;
mod helpers;
mod learned;
mod measured;
mod prepared;
mod private;
mod readiness;
mod record;
mod types;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use async_stream::try_stream;
use futures_util::StreamExt;
use futures_util::stream::BoxStream;
use serde_json::{Map, Value, json};
use veilgate_config::routing::RoutingConfig;
use veilgate_config::settings::{InjectionAction, OutputPiiAction, Settings};
use veilgate_core::error::GatewayError;
use veilgate_core::id::new_uuid;
use veilgate_core::model::Locality;
use veilgate_privacy::cache::AnalysisCache;
use veilgate_privacy::guard::{OutputGuard, check_injection};
use veilgate_privacy::pii::{has_slow_finders, matched_custom_types};
use veilgate_privacy::redaction::RedactionVault;
use veilgate_privacy::schemas::RequestAnalysis;
use veilgate_providers::Provider;
use veilgate_routing::{Route, RuleEngine, Selection};
use veilgate_store::Store;
use veilgate_store::repo::api_keys::Principal;
use veilgate_store::repo::usage::{Scope, UsageRecord};

use crate::analyzer::{Analyzer, RequestAnalyzer};
use crate::health::Health;
use crate::pricing::PriceBook;

pub use classify::{
    AttachmentReference, CandidateAssessment, CandidateStatus, Context, Disposition, Intent,
    IntentSource, Operation, RequestClassification, Requirement, classify as classify_request,
};
pub use helpers::{ANALYSIS_BATCH_SEPARATOR, message_texts, user_texts};
use learned::TrackRecord;
use prepared::PreparedChat;
use record::note_route;
pub use types::{
    ChatRequest, ChatResponse, FailedModel, GatewayEvent, PerformanceStats, Redaction, RoutingInfo,
    UsageStats,
};

pub const MAX_TOOL_CALLS: usize = 8;
pub const TOOL_PREVIEW_CHARS: usize = 2000;
pub const MAX_ANALYSIS_INPUT_CHARACTERS: usize = 32_000;

const UNCONFIGURED: &str =
    "No local model is configured; an administrator can set one on the Models page";

type SharedVault = Arc<Mutex<RedactionVault>>;
type SharedGuard = Arc<Mutex<OutputGuard>>;
type SharedRecord = Arc<Mutex<UsageRecord>>;
pub type GatewayStream = BoxStream<'static, Result<GatewayEvent, GatewayError>>;

fn locked<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn with_record<R>(record: &SharedRecord, f: impl FnOnce(&mut UsageRecord) -> R) -> R {
    f(&mut locked(record))
}

pub struct GatewayParts {
    pub settings: Settings,
    /// Without a local default nothing can be answered yet.
    pub routing: RoutingConfig,
    /// The working providers of `routing`, by name.
    pub providers: HashMap<String, Arc<dyn Provider>>,
    /// Without one the models of `routing.analysis` are asked.
    pub analyzer: Option<Arc<dyn Analyzer>>,
    pub usage_store: Option<Store>,
}

pub struct GatewayService {
    pub(crate) settings: Settings,
    usage_store: Option<Store>,
    prices: RwLock<PriceBook>,
    analyzer: Arc<dyn Analyzer>,
    providers: HashMap<String, Arc<dyn Provider>>,
    engine: RuleEngine,
    health: Arc<Health>,
    record_of: RwLock<TrackRecord>,
    learned_at: Mutex<Instant>,
    readiness: Mutex<(Option<Instant>, Option<String>)>,
    analysis_cache: Mutex<AnalysisCache>,
}

struct CancelGuard {
    service: Arc<GatewayService>,
    record: SharedRecord,
    finished: bool,
}

impl Drop for CancelGuard {
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        let mut record = locked(&self.record).clone();
        record.status = "cancelled".into();
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let service = self.service.clone();
            handle.spawn(async move { service.save(&record).await });
        }
    }
}

impl GatewayService {
    pub async fn new(parts: GatewayParts) -> Arc<Self> {
        let GatewayParts {
            settings,
            routing,
            providers,
            analyzer,
            usage_store,
        } = parts;
        let engine = RuleEngine::with_available(routing, providers.keys().cloned().collect());
        let health = Health::new(&settings, providers.clone());
        let analyzer = analyzer.unwrap_or_else(|| {
            let models = (engine.config().analysis.iter())
                .filter_map(|target| engine.resolve(target))
                .filter_map(|route| Some((providers.get(&route.provider.name)?.clone(), route)))
                .map(|(provider, route)| (route, provider))
                .collect();
            Arc::new(RequestAnalyzer::new(models, &settings, health.clone()))
        });
        let prices = PriceBook::load(usage_store.as_ref()).await;
        let record_of = TrackRecord::load(usage_store.as_ref()).await;
        let cache = AnalysisCache::new(
            settings.analysis_cache_size as usize,
            settings.analysis_cache_ttl_seconds,
        );
        Arc::new(Self {
            settings,
            usage_store,
            prices: RwLock::new(prices),
            analyzer,
            providers,
            engine,
            health,
            record_of: RwLock::new(record_of),
            learned_at: Mutex::new(Instant::now()),
            readiness: Mutex::new((None, None)),
            analysis_cache: Mutex::new(cache),
        })
    }

    pub fn routing(&self) -> &RoutingConfig {
        self.engine.config()
    }

    pub fn engine(&self) -> &RuleEngine {
        &self.engine
    }

    pub fn set_prices(&self, prices: PriceBook) {
        *self.prices.write().unwrap_or_else(|p| p.into_inner()) = prices;
    }

    /// Every request needs a model on this machine: it answers whatever may
    /// not leave.
    pub fn configured(&self) -> bool {
        !self.routing().defaults.local.is_empty()
    }

    pub async fn chat(
        self: &Arc<Self>,
        request: ChatRequest,
        options: Option<Map<String, Value>>,
        principal: Option<Principal>,
    ) -> Result<ChatResponse, GatewayError> {
        self.chat_with(request, options, principal, |_| {}).await
    }

    pub async fn chat_with(
        self: &Arc<Self>,
        request: ChatRequest,
        options: Option<Map<String, Value>>,
        principal: Option<Principal>,
        mut progress: impl FnMut(&GatewayEvent),
    ) -> Result<ChatResponse, GatewayError> {
        let mut events = self.events(request, false, options, principal);
        while let Some(event) = events.next().await {
            let event = event?;
            if let Some(response) = event.response {
                return Ok(*response);
            }
            progress(&event);
        }
        Err(GatewayError::Unexpected(
            "Gateway finished without a response".into(),
        ))
    }

    pub fn events(
        self: &Arc<Self>,
        request: ChatRequest,
        stream: bool,
        options: Option<Map<String, Value>>,
        principal: Option<Principal>,
    ) -> GatewayStream {
        let service = self.clone();
        let mut principal = principal.unwrap_or_else(default_principal);
        if principal.monthly_budget_usd.is_none() && principal.user_id.is_some() {
            principal.monthly_budget_usd = self.settings.default_account_monthly_budget_usd;
        }
        let options = options.unwrap_or_default();
        Box::pin(try_stream! {
            let mut record = UsageRecord::new(new_uuid());
            record.api_key_id = principal.api_key_id.clone();
            record.user_id = principal.user_id.clone();
            let record: SharedRecord = Arc::new(Mutex::new(record));
            let mut guard = CancelGuard { service: service.clone(), record: record.clone(), finished: false };
            let mut inner = Box::pin(service.clone().run(request, stream, options, record.clone(), principal));
            while let Some(item) = inner.next().await {
                match item {
                    Ok(event) => {
                        if event.response.is_some() {
                            guard.finished = true;
                        }
                        yield event;
                    }
                    Err(error) => {
                        guard.finished = true;
                        let snapshot = with_record(&record, |r| {
                            if r.status == "ok" {
                                r.status = "error".into();
                            }
                            r.error = Some(error.name().into());
                            r.clone()
                        });
                        service.save(&snapshot).await;
                        Err(error)?;
                    }
                }
            }
            guard.finished = true;
        })
    }

    fn run(
        self: Arc<Self>,
        request: ChatRequest,
        stream: bool,
        options: Map<String, Value>,
        record: SharedRecord,
        principal: Principal,
    ) -> impl futures_util::Stream<Item = Result<GatewayEvent, GatewayError>> + Send {
        try_stream! {
            let total_started = Instant::now();
            let mut request = request;
            self.check_input(&request)?;
            self.learn_when_due();
            request.background.person = person(&principal);
            request.background.not_again = self.note_replaced(&request, &principal).await;
            let injection_action = self.settings.injection_action;
            let mut force_local = self.key_restriction(&principal).await;
            if injection_action != InjectionAction::Off {
                let injection = check_injection(&helpers::user_texts(&request.messages));
                if injection.detected() {
                    with_record(&record, |r| r.injection_signals = injection.signals.clone());
                    yield GatewayEvent::new("guard", json!({
                        "kind": "injection",
                        "signals": injection.signals,
                        "action": injection_action_name(injection_action),
                    }));
                    if injection_action == InjectionAction::Block {
                        with_record(&record, |r| r.status = "blocked".into());
                        Err(GatewayError::PolicyViolation(
                            "Request blocked: it looks like a prompt-injection attempt".into(),
                        ))?;
                    }
                    if injection_action == InjectionAction::Local {
                        force_local = Some((
                            "Possible prompt injection; kept on the local model.".to_string(),
                            "guard.injection".to_string(),
                        ));
                    }
                }
            }
            let trusted = request.trusted_messages.min(request.messages.len());
            if force_local.is_none()
                && (helpers::has_unscanned_payload(&request.messages[trusted..])
                    || request.toolset.as_ref().is_some_and(|tools| !tools.is_empty()))
            {
                force_local = Some((
                    "The request includes data that cannot be fully inspected for cloud use.".into(),
                    "privacy.uninspected_payload".into(),
                ));
            }
            if force_local.is_some() {
                self.keep_here(&mut request);
            }

            yield GatewayEvent::new("analysis_started", json!({"request_id": with_record(&record, |r| r.id.clone())}));
            let classification_started = Instant::now();
            let mut classification = classify::classify(&request);
            let classification_ms = classification_started.elapsed().as_secs_f64() * 1000.0;
            if self.settings.ask_for_missing_context
                && classification.disposition == Disposition::NeedsClarification
            {
                let latest_uses_cjk = helpers::user_texts(&request.messages)
                    .last().is_some_and(|text| text.chars().any(|ch| ('\u{3400}'..='\u{9fff}').contains(&ch)));
                let question = if latest_uses_cjk {
                    "可以貼上或補充你指的內容嗎？"
                } else {
                    "Could you share the content you are referring to?"
                };
                Err(GatewayError::ClarificationRequired(question.into()))?;
            }
            let preflight_started = Instant::now();
            let auto_choice = if force_local.is_none()
                && with_record(&record, |r| r.injection_signals.is_empty())
            {
                self.auto_choice(&request, &options, &classification, &principal).await
            } else {
                None
            };
            let preflight_ms = if auto_choice.is_some() {
                self.keep_here(&mut request);
                preflight_started.elapsed().as_secs_f64() * 1000.0
            } else {
                0.0
            };
            request.background.stays_here = auto_choice.is_some() || self.stays_here(&request, &classification);
            let (mut analysis, analysis_ms, analysis_source, unresolved) =
                self.analyze_classified(&request, &classification).await?;
            let analysis_ms = analysis_ms + preflight_ms;
            if unresolved && force_local.is_none() {
                // Keep the explanatory policy rule and prevent cloud selection by any router.
                force_local = Some((
                    "Personal data could not be redacted reliably; kept on the local model.".into(),
                    "privacy.unredactable".into(),
                ));
                self.keep_here(&mut request);
            }
            self.add_custom_types(&request, &mut analysis);
            classification.apply_model_intent(analysis.semantic_intent.as_deref());
            yield GatewayEvent::new("analysis_completed", json!({
                "classification": classification,
                "classification_ms": classification_ms,
                "analysis_ms": analysis_ms,
                "source": analysis_source,
                "contains_personal_data": analysis.contains_personal_data,
                "personal_data_types": analysis.personal_data_types,
            }));
            with_record(&record, |r| {
                r.analysis_source = Some(analysis_source.to_string());
                r.personal_data_types = analysis.personal_data_types.clone();
                r.analysis_ms = analysis_ms;
                r.task = learned::task(&request, &classification).map(str::to_string);
                r.context_chars = classification.context_chars as i64;
            });

            let routing_request = auto_choice.as_ref().filter(|_| force_local.is_none()).map(|choice| {
                let mut selected = request.clone();
                selected.model = Some(choice.route.model.public_id().to_string());
                selected
            });
            let mut prepared = self
                .clone()
                .prepare_masked(routing_request.as_ref().unwrap_or(&request), &analysis, &principal, &classification)
                .await
                .map_err(|error| {
                    if matches!(error, GatewayError::ProviderUnavailable(_))
                        && force_local.as_ref().is_some_and(|(_, rule)| rule == "privacy.unredactable")
                    {
                        GatewayError::PrivacyRedaction(
                            "Detected personal data could not be safely redacted".into(),
                        )
                    } else {
                        error
                    }
                })?;
            if let Some((reason, rule)) = &force_local {
                if let Some(policy_reason) = self.engine.never_cloud_reason(&analysis) {
                    prepared.route.reason = policy_reason;
                    prepared.route.rule = Some("privacy.never_cloud".into());
                } else {
                    prepared.route.reason = reason.clone();
                    prepared.route.rule = Some(rule.clone());
                }
            }
            if let Some(choice) = &auto_choice
                && force_local.is_none()
                && prepared.route.same_model(&choice.route)
            {
                prepared.route.rule = Some(choice.rule.into());
                prepared.route.reason = choice.reason.into();
            }
            let cloud_blocked = auto_choice.is_some() || force_local.is_some()
                || !self.cloud_allowed(&analysis);
            let candidates = classify::assess_candidates(
                &self.engine, &request, &classification, cloud_blocked,
            );
            with_record(&record, |r| r.redacted_values = prepared.vault_len() as i64);
            note_route(&record, &prepared);
            let output_action = self.settings.output_pii_action;
            let guard: Option<SharedGuard> = if output_action != OutputPiiAction::Off {
                let allowed = self.allowed_output_values(&request, &analysis, &prepared);
                Some(Arc::new(Mutex::new(OutputGuard::new(&allowed, output_action == OutputPiiAction::Redact))))
            } else {
                None
            };
            yield GatewayEvent::new("routed", json!({
                "provider": prepared.locality(),
                "provider_name": prepared.route.provider.name,
                "model": prepared.public_model(),
                "rule": prepared.route.rule,
                "reason": prepared.route.reason,
                "candidate_assessments": candidates,
                "redacted_values": prepared.vault_len(),
                "redactions": prepared.redactions(),
            }));

            if self.settings.enforce_model_capabilities
                && let Some(requirement) = classification.incompatible_payload(&prepared.route.model)
            {
                Err(GatewayError::UnsupportedModelCapability(format!(
                    "Model '{}' has no declared support for {}",
                    prepared.public_model(), requirement.label(),
                )))?;
            }

            let request_id = with_record(&record, |r| r.id.clone());
            let generation_started = Instant::now();
            let mut first_text_ms = None;
            let mut failed: Vec<Route> = Vec::new();
            let result = loop {
                let name = &prepared.route.provider.name;
                let mut emitted = false;
                // While another model can take over, nobody waits for this one.
                let hurry = self
                    .next_route(&request, &classification, &prepared.route, &failed, |r| self.health.responds(r))
                    .map(|_| Duration::from_secs_f64(self.settings.fallback_after_seconds));
                let ask = match hurry {
                    Some(_) => self.health.responds(&prepared.route),
                    None => self.health.worth_a_try(&prepared.route),
                };
                let (error, reason) = if ask {
                    yield GatewayEvent::new("generation_started", json!({
                        "provider": prepared.locality(),
                        "provider_name": name,
                        "model": prepared.public_model(),
                    }));
                    let mut outcome = Err(GatewayError::Unexpected("Model provider returned no result".into()));
                    {
                        let params = generate::GenerationParameters {
                            options: &options,
                            hurry,
                            principal: &principal,
                            request_id: &request_id,
                        };
                        let mut generating = Box::pin(self.generate(
                            prepared.clone(), request.clone(), stream, guard.clone(), params,
                        ));
                        while let Some(item) = generating.next().await {
                            match item {
                                Ok(generate::Item::Done(done)) => outcome = Ok(done),
                                Ok(generate::Item::Event(event)) => {
                                    // Tool calls may have side effects, so they must not be replayed.
                                    emitted |= matches!(event.kind.as_str(), "delta" | "tool_call" | "tool_result");
                                    if stream && event.kind == "delta" && first_text_ms.is_none()
                                        && event.data.get("content").and_then(Value::as_str).is_some_and(|text| !text.is_empty())
                                    {
                                        first_text_ms = Some(total_started.elapsed().as_secs_f64() * 1000.0);
                                    }
                                    if event.kind == "tool_result" {
                                        self.audit_tool(&record, &event.data).await;
                                    }
                                    yield event;
                                }
                                Err(error) => {
                                    outcome = Err(error);
                                    break;
                                }
                            }
                        }
                    }
                    match outcome {
                        Ok(done) => {
                            self.health.worked(&prepared.route);
                            break done;
                        }
                        Err(error) if is_outage(&error) => {
                            self.health.failed(&prepared.route, &error);
                            let reason = Some(error.to_string());
                            (error, reason)
                        }
                        Err(error) => Err(error)?,
                    }
                } else {
                    let error = GatewayError::ProviderUnavailable(format!(
                        "The {name} provider is temporarily unavailable"
                    ));
                    (error, None)
                };

                failed.push(prepared.route.clone());
                let next = if emitted { None } else { self.next_attempt(&request, &classification, &prepared, &failed)? };
                let next = match next {
                    Some(next) => next,
                    None => Err(error)?,
                };
                if let Some(g) = &guard {
                    locked(g).discard_pending();
                }
                if reason.is_some() {
                    yield GatewayEvent::bare("reset");
                }
                yield fallback_event(&prepared, &next, reason.as_deref().unwrap_or("circuit open"));
                note_route(&record, &next);
                with_record(&record, |r| r.fallback_from = Some(failed[0].locality().as_str().into()));
                prepared = next;
            };
            let content = result.content;
            let resolved_model = prepared.route.model.alias.clone().unwrap_or(result.model);
            let generation_ms = generation_started.elapsed().as_secs_f64() * 1000.0;
            let output_findings = guard.as_ref().map(|g| locked(g).findings.clone()).unwrap_or_default();
            if !output_findings.is_empty() {
                yield GatewayEvent::new("guard", json!({
                    "kind": "output",
                    "types": output_findings,
                    "action": output_action_name(output_action),
                }));
            }
            let injection_signals = with_record(&record, |r| {
                r.output_redactions = output_findings.len() as i64;
                r.injection_signals.clone()
            });
            let preview = prepared.upstream_preview(&request, &options);
            let response = ChatResponse {
                id: with_record(&record, |r| r.id.clone()),
                model: resolved_model,
                content,
                reasoning: Some(result.reasoning).filter(|r| !r.is_empty()),
                finish_reason: result.finish_reason,
                provider: prepared.locality(),
                upstream_preview: preview.clone().and_then(Result::ok),
                upstream_preview_omitted: preview.and_then(Result::err),
                routing: RoutingInfo {
                    classification,
                    classification_ms,
                    candidate_assessments: candidates,
                    contains_personal_data: analysis.contains_personal_data,
                    personal_data_types: analysis.personal_data_types.clone(),
                    provider: prepared.locality(),
                    provider_name: prepared.route.provider.name.clone(),
                    rule: prepared.route.rule.clone(),
                    reason: prepared.route.reason.clone(),
                    redacted_values: prepared.vault_len(),
                    redactions: prepared.redactions(),
                    analysis_source: analysis_source.to_string(),
                    fallback_from: failed.first().map(Route::locality),
                    failed_models: failed.iter().map(FailedModel::from).collect(),
                    injection_signals,
                    output_findings,
                },
                usage: Some(UsageStats { analysis: analysis.usage, generation: result.usage }),
                performance: Some(PerformanceStats {
                    analysis_ms,
                    generation_ms,
                    first_text_ms,
                    total_ms: total_started.elapsed().as_secs_f64() * 1000.0,
                }),
            };
            let limited = ["max_tokens", "max_completion_tokens"].iter().any(|key| options.contains_key(*key))
                || (prepared.locality() == Locality::Cloud
                    && (principal.monthly_budget_usd.is_some() || self.settings.site_monthly_budget_usd.is_some()));
            let snapshot = with_record(&record, |r| {
                self.fill_record(r, &response, &prepared);
                r.truncated = !limited && response.finish_reason.as_deref() == Some("length");
                r.clone()
            });
            self.save(&snapshot).await;
            if let Some(choice) = auto_choice
                && let (Some(store), Some(fingerprint)) = (&self.usage_store, choice.fingerprint)
                && prepared.route.rule.as_deref() == Some(choice.rule)
                && failed.is_empty()
                && !response.content.trim().is_empty()
                && response.finish_reason.as_deref() == Some("stop")
                && response.routing.output_findings.is_empty()
                && let Err(error) = store.record_auto_route(&fingerprint, &response.id).await
            {
                tracing::warn!("Could not record local escalation: {error}");
            }
            yield GatewayEvent::result(response);
        }
    }

    /// Only a local model may answer. The one that was asked for still may,
    /// if it is one.
    fn keep_here(&self, request: &mut ChatRequest) {
        request.provider_selection = Selection::Local;
        request.model = request
            .model
            .take()
            .filter(|name| self.engine.named(name, Some(Locality::Local)).is_some());
    }

    /// Kinds that a custom rule finds, when they decide where the request goes.
    fn add_custom_types(&self, request: &ChatRequest, analysis: &mut RequestAnalysis) {
        let keep_local = &self.engine.config().privacy.never_cloud;
        if keep_local.is_empty() {
            return;
        }
        let trusted = request.trusted_messages.min(request.messages.len());
        let texts = helpers::message_texts(&request.messages[trusted..]);
        let matched = matched_custom_types(texts.iter().map(String::as_str), keep_local);
        for kind in keep_local {
            if matched.contains(kind) && !analysis.personal_data_types.contains(kind) {
                analysis.personal_data_types.push(kind.clone());
            }
        }
        analysis.contains_personal_data |= !matched.is_empty();
    }

    /// Slow custom rules run on a thread of their own.
    async fn prepare_masked(
        self: Arc<Self>,
        request: &ChatRequest,
        analysis: &RequestAnalysis,
        principal: &Principal,
        classification: &RequestClassification,
    ) -> Result<PreparedChat, GatewayError> {
        if !has_slow_finders() {
            return self.prepare(request, analysis, &principal.redact_off, classification);
        }
        let (request, analysis) = (request.clone(), analysis.clone());
        let (off, classification) = (principal.redact_off.clone(), classification.clone());
        tokio::task::spawn_blocking(move || {
            self.prepare(&request, &analysis, &off, &classification)
        })
        .await
        .map_err(|e| GatewayError::Unexpected(e.to_string()))?
    }

    /// The first substitute that was not tried yet and can take the request.
    fn next_route(
        &self,
        request: &ChatRequest,
        classification: &RequestClassification,
        route: &Route,
        failed: &[Route],
        ready: impl Fn(&Route) -> bool,
    ) -> Option<Route> {
        self.substitutes(request, classification, route)
            .into_iter()
            .find(|other| {
                !failed.iter().any(|tried| tried.same_model(other))
                    && (!self.settings.enforce_model_capabilities
                        || classification.incompatible_payload(&other.model).is_none())
                    && ready(other)
            })
    }

    /// The same request for the next model that may answer it: one that
    /// responds, or else one that did not fail too often.
    fn next_attempt(
        &self,
        request: &ChatRequest,
        classification: &RequestClassification,
        prepared: &PreparedChat,
        failed: &[Route],
    ) -> Result<Option<PreparedChat>, GatewayError> {
        let next = |ready: &dyn Fn(&Route) -> bool| {
            self.next_route(request, classification, &prepared.route, failed, ready)
        };
        let next = next(&|route| self.health.responds(route))
            .or_else(|| next(&|route| self.health.worth_a_try(route)));
        let Some(mut route) = next else {
            return Ok(None);
        };
        let names: Vec<_> = failed.iter().map(|other| other.model.public_id()).collect();
        route.reason = format!(
            "{} could not answer; fell back to {}.",
            names.join(", "),
            route.model.public_id()
        );
        let provider = self.provider_for(&route)?;
        Ok(Some(PreparedChat {
            route,
            provider,
            ..prepared.clone()
        }))
    }

    /// An answer that is asked for again was not good enough. The model that
    /// gave it, so that another one is asked.
    async fn note_replaced(
        &self,
        request: &ChatRequest,
        principal: &Principal,
    ) -> Option<(String, String)> {
        let (store, id) = (self.usage_store.as_ref()?, request.replaces.as_ref()?);
        let (api_key_id, user_id) = principal.usage_scope();
        let scope = Scope {
            api_key_id,
            user_id,
        };
        store.mark_replaced(id, scope).await.unwrap_or_else(|e| {
            tracing::error!("Could not note a repeated request: {e}");
            None
        })
    }

    async fn key_restriction(&self, principal: &Principal) -> Option<(String, String)> {
        let restriction =
            crate::budget::key_restriction(self.usage_store.as_ref(), principal).await;
        if restriction.is_some() {
            return restriction;
        }
        let limit = self.settings.site_monthly_budget_usd?;
        if let Some(store) = &self.usage_store {
            match store.site_month_spend().await {
                Ok(spend) if spend < limit => return None,
                Ok(_) => {
                    return Some((
                        "The site's monthly cloud budget is used up.".into(),
                        "site.budget".into(),
                    ));
                }
                Err(error) => tracing::error!("Could not verify site cloud budget: {error}"),
            }
        }
        Some((
            "Cloud budget could not be verified; using local models only.".into(),
            "budget.unavailable".into(),
        ))
    }

    fn check_input(&self, request: &ChatRequest) -> Result<(), GatewayError> {
        if !self.configured() {
            return Err(GatewayError::Configuration(UNCONFIGURED.into()));
        }
        let user_input = helpers::user_texts(&request.messages).join("\n");
        if user_input.is_empty() {
            return Err(GatewayError::InvalidChatRequest(
                "A text user message is required".into(),
            ));
        }
        if user_input.chars().count() > MAX_ANALYSIS_INPUT_CHARACTERS {
            return Err(GatewayError::RequestTooLarge(format!(
                "User text exceeds the {MAX_ANALYSIS_INPUT_CHARACTERS}-character limit"
            )));
        }
        Ok(())
    }
}

/// Who asks, the way it is noted in the usage records.
pub fn person(principal: &Principal) -> String {
    let id = principal.user_id.as_ref().or(principal.api_key_id.as_ref());
    id.cloned().unwrap_or_default()
}

fn default_principal() -> Principal {
    Principal {
        api_key_id: None,
        allow_cloud: true,
        monthly_budget_usd: None,
        rate_limit_per_minute: None,
        user_id: None,
        username: None,
        is_admin: false,
        redact_off: Vec::new(),
    }
}

/// Another model may do better.
fn is_outage(error: &GatewayError) -> bool {
    matches!(
        error,
        GatewayError::ProviderOutage { .. } | GatewayError::ProviderTimeout(_)
    )
}

fn fallback_event(failed: &PreparedChat, fallback: &PreparedChat, reason: &str) -> GatewayEvent {
    GatewayEvent::new(
        "fallback",
        json!({
            "from": failed.locality(),
            "to": fallback.locality(),
            "from_provider": failed.route.provider.name,
            "to_provider": fallback.route.provider.name,
            "from_model": failed.public_model(),
            "to_model": fallback.public_model(),
            "reason": reason,
        }),
    )
}

fn injection_action_name(action: InjectionAction) -> &'static str {
    match action {
        InjectionAction::Off => "off",
        InjectionAction::Flag => "flag",
        InjectionAction::Local => "local",
        InjectionAction::Block => "block",
    }
}

fn output_action_name(action: OutputPiiAction) -> &'static str {
    match action {
        OutputPiiAction::Off => "off",
        OutputPiiAction::Flag => "flag",
        OutputPiiAction::Redact => "redact",
    }
}
