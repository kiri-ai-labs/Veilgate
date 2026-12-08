mod analyze;
mod generate;
mod helpers;
mod types;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use async_stream::try_stream;
use futures_util::StreamExt;
use futures_util::stream::BoxStream;
use serde_json::{Map, Value, json};
use veilgate_config::routing::{RoutingConfig, config_from_settings};
use veilgate_config::settings::{AnalysisMode, InjectionAction, OutputPiiAction, Settings};
use veilgate_core::error::GatewayError;
use veilgate_core::id::new_uuid;
use veilgate_core::message::ChatMessage;
use veilgate_core::model::Locality;
use veilgate_privacy::cache::AnalysisCache;
use veilgate_privacy::guard::{OutputGuard, check_injection};
use veilgate_privacy::pii::{
    CustomFinder, FindOptions, find_personal_data, has_slow_finders, supported_types,
};
use veilgate_privacy::policy::RoutingPolicy;
use veilgate_privacy::prompts::MEMORY_SYSTEM_PROMPT;
use veilgate_privacy::redaction::RedactionVault;
use veilgate_privacy::redaction::placeholder::PLACEHOLDER_INSTRUCTION;
use veilgate_privacy::schemas::RequestAnalysis;
use veilgate_privacy::thinking::strip_thinking;
use veilgate_providers::embeddings::prompt_tokens;
use veilgate_providers::{ChatRequest as ProviderRequest, Provider};
use veilgate_routing::{CircuitBreaker, Route, RuleEngine};
use veilgate_store::Store;
use veilgate_store::repo::api_keys::Principal;
use veilgate_store::repo::usage::{UsageRecord, token_cost};

use crate::analyzer::Analyzer;
use crate::pricing::{Price, PriceBook};

pub use helpers::{ANALYSIS_BATCH_SEPARATOR, message_texts, user_texts};
pub use types::{
    ChatRequest, ChatResponse, GatewayEvent, PerformanceStats, Redaction, RoutingInfo, UsageStats,
};

pub const READINESS_CACHE_SECONDS: f64 = 10.0;
pub const MAX_TOOL_CALLS: usize = 8;
pub const TOOL_PREVIEW_CHARS: usize = 2000;
pub const MAX_ANALYSIS_INPUT_CHARACTERS: usize = 32_000;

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
    pub local_provider: Arc<dyn Provider>,
    pub cloud_provider: Option<Arc<dyn Provider>>,
    pub analyzer: Arc<dyn Analyzer>,
    pub policy: RoutingPolicy,
    pub routing: Option<RoutingConfig>,
    pub providers: Option<HashMap<String, Arc<dyn Provider>>>,
    pub usage_store: Option<Store>,
}

#[derive(Clone)]
pub(crate) struct PreparedChat {
    pub analysis: RequestAnalysis,
    pub route: Route,
    pub provider: Arc<dyn Provider>,
    pub messages: Vec<ChatMessage>,
    pub vault: SharedVault,
    pub redact_off: Vec<String>,
}

impl PreparedChat {
    pub fn locality(&self) -> Locality {
        self.route.locality()
    }

    pub fn model(&self) -> &str {
        &self.route.model.id
    }

    pub fn public_model(&self) -> &str {
        self.route.model.public_id()
    }

    fn vault_len(&self) -> usize {
        locked(&self.vault).len()
    }

    fn redactions(&self) -> Vec<Redaction> {
        locked(&self.vault)
            .entries()
            .iter()
            .map(|e| Redaction {
                placeholder: e.placeholder.clone(),
                kind: e.kind.clone(),
                value: e.value.clone(),
            })
            .collect()
    }
}

pub struct GatewayService {
    pub(crate) settings: Settings,
    usage_store: Option<Store>,
    prices: RwLock<PriceBook>,
    analyzer: Arc<dyn Analyzer>,
    configured: bool,
    providers: HashMap<String, Arc<dyn Provider>>,
    engine: RuleEngine,
    breakers: Mutex<HashMap<String, CircuitBreaker>>,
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
            local_provider,
            cloud_provider,
            analyzer,
            policy,
            routing,
            providers,
            usage_store,
        } = parts;
        let configured = routing.is_some() || !settings.local_model.is_empty();
        let (routing, providers) = match routing {
            Some(routing) => (routing, providers.unwrap_or_default()),
            None => {
                let routing = config_from_settings(
                    &settings,
                    policy.cloud_enabled() && cloud_provider.is_some(),
                );
                let mut map: HashMap<String, Arc<dyn Provider>> = HashMap::new();
                map.insert("local".into(), local_provider);
                if let Some(cloud) = cloud_provider {
                    map.insert("cloud".into(), cloud);
                }
                (routing, map)
            }
        };
        let engine = RuleEngine::with_available(routing, providers.keys().cloned().collect());
        let prices = PriceBook::load(usage_store.as_ref()).await;
        let cache = AnalysisCache::new(
            settings.analysis_cache_size as usize,
            settings.analysis_cache_ttl_seconds,
        );
        Arc::new(Self {
            settings,
            usage_store,
            prices: RwLock::new(prices),
            analyzer,
            configured,
            providers,
            engine,
            breakers: Mutex::new(HashMap::new()),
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

    pub fn configured(&self) -> bool {
        self.configured
    }

    pub fn embedding_model(&self) -> &str {
        &self.settings.embedding_model
    }

    pub async fn readiness(&self) -> bool {
        self.readiness_problem().await.is_none()
    }

    pub async fn readiness_problem(&self) -> Option<String> {
        if !self.configured {
            return Some("No local model is configured; set one on the Models page".into());
        }
        {
            let (checked_at, problem) = &*locked(&self.readiness);
            if let Some(at) = checked_at
                && at.elapsed() < Duration::from_secs_f64(READINESS_CACHE_SECONDS)
            {
                return problem.clone();
            }
        }
        let problem = self.check_providers().await;
        *locked(&self.readiness) = (Some(Instant::now()), problem.clone());
        problem
    }

    async fn check_providers(&self) -> Option<String> {
        for (name, provider) in &self.providers {
            if let Err(error) = provider.health_check().await {
                tracing::warn!("Provider {name} is not reachable: {error}");
                return Some(format!(
                    "Provider '{name}' is not reachable; see the server logs"
                ));
            }
        }
        None
    }

    pub async fn embed(
        &self,
        input: Value,
        options: Map<String, Value>,
        principal: &Principal,
    ) -> Result<Value, GatewayError> {
        let model = self.embedding_model().to_string();
        if model.is_empty() {
            return Err(GatewayError::Configuration(
                "No embedding model is configured; an administrator can set one on the Models page"
                    .into(),
            ));
        }
        let route = self.engine.default_route(Locality::Local).ok_or_else(|| {
            GatewayError::ProviderUnavailable("Local provider is unavailable".into())
        })?;
        let provider = self.provider_for(&route)?;
        let mut record = UsageRecord::new(new_uuid());
        record.api_key_id = principal.api_key_id.clone();
        record.user_id = principal.user_id.clone();
        record.provider = Some("local".into());
        record.provider_name = Some(route.provider.name.clone());
        record.model = Some(model.clone());
        record.task_type = Some("embedding".into());
        let started = Instant::now();
        match provider.embed(&model, input, options).await {
            Err(error) => {
                record.status = "error".into();
                record.error = Some(error.name().into());
                self.save(&record).await;
                let message = format!("Embedding request failed: {error}");
                Err(if error.is_outage() {
                    GatewayError::ProviderOutage {
                        message,
                        status_code: error.status_code(),
                    }
                } else {
                    GatewayError::ProviderRequest {
                        message,
                        status_code: error.status_code(),
                    }
                })
            }
            Ok(result) => {
                record.prompt_tokens = prompt_tokens(&result) as i64;
                let ms = started.elapsed().as_secs_f64() * 1000.0;
                record.generation_ms = ms;
                record.total_ms = ms;
                self.save(&record).await;
                Ok(result)
            }
        }
    }

    pub async fn summarize_memory(
        &self,
        previous: &str,
        messages: &[(String, String)],
    ) -> Result<String, GatewayError> {
        if !self.configured {
            return Err(GatewayError::Configuration(
                "No local model is configured; an administrator can set one on the Models page"
                    .into(),
            ));
        }
        let route = self.engine.default_route(Locality::Local).ok_or_else(|| {
            GatewayError::ProviderUnavailable("Local provider is unavailable".into())
        })?;
        let transcript = messages
            .iter()
            .map(|(role, content)| format!("{}: {content}", role.to_uppercase()))
            .collect::<Vec<_>>()
            .join("\n\n");
        let shown = if previous.is_empty() {
            "(empty)"
        } else {
            previous
        };
        let mut request = ProviderRequest::new(
            route.model.id.clone(),
            vec![
                ChatMessage::text("system", MEMORY_SYSTEM_PROMPT),
                ChatMessage::text(
                    "user",
                    &format!("Current memory:\n{shown}\n\nOlder messages:\n{transcript}"),
                ),
            ],
        );
        request.temperature = 0.2;
        request.thinking = route.model.reasoning.thinking(None, true);
        let completion = self
            .provider_for(&route)?
            .complete(request)
            .await
            .map_err(|error| {
                let message = format!("Updating the memory failed: {error}");
                if error.is_outage() {
                    GatewayError::ProviderOutage {
                        message,
                        status_code: error.status_code(),
                    }
                } else {
                    GatewayError::ProviderRequest {
                        message,
                        status_code: error.status_code(),
                    }
                }
            })?;
        let content = completion.content().map(strip_thinking);
        match content {
            Some(text) if !text.trim().is_empty() => Ok(text.trim().to_string()),
            _ => Err(GatewayError::ProviderRequest {
                message: "The local model returned an empty memory".into(),
                status_code: None,
            }),
        }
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
        let principal = principal.unwrap_or_else(default_principal);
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

    async fn save(&self, record: &UsageRecord) {
        let Some(store) = &self.usage_store else {
            return;
        };
        let saved = async {
            store.record(record).await?;
            store
                .append_audit(
                    &format!("request.{}", record.status),
                    Some(&record.id),
                    &Value::Object(helpers::audit_detail(record)),
                )
                .await
        };
        if let Err(error) = saved.await {
            tracing::error!("Could not record usage: {error}");
        }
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
            let user_input = self.validated_user_input(&request)?;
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
            if force_local.is_some() {
                request.provider_selection = veilgate_routing::Selection::Local;
                request.model = None;
            }

            yield GatewayEvent::new("analysis_started", json!({"request_id": with_record(&record, |r| r.id.clone())}));
            let (analysis, analysis_ms, analysis_source) = self.analyze(&request, &user_input).await?;
            yield GatewayEvent::new("analysis_completed", json!({
                "source": analysis_source,
                "complexity": analysis.complexity,
                "task_type": analysis.task_type,
                "contains_personal_data": analysis.contains_personal_data,
                "personal_data_types": analysis.personal_data_types,
            }));
            with_record(&record, |r| {
                r.task_type = Some(serde_json::to_value(analysis.task_type).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default());
                r.complexity = Some(serde_json::to_value(analysis.complexity).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default());
                r.analysis_source = Some(analysis_source.to_string());
                r.personal_data_types = analysis.personal_data_types.clone();
                r.analysis_ms = analysis_ms;
            });

            let mut prepared = if has_slow_finders() {
                let (service, req, ana, off) = (self.clone(), request.clone(), analysis.clone(), principal.redact_off.clone());
                tokio::task::spawn_blocking(move || service.prepare(&req, &ana, &off))
                    .await
                    .map_err(|e| GatewayError::Unexpected(e.to_string()))??
            } else {
                self.prepare(&request, &analysis, &principal.redact_off)?
            };
            if let Some((reason, rule)) = &force_local
                && prepared.route.rule.as_deref() != Some("privacy.never_cloud")
            {
                prepared.route.reason = reason.clone();
                prepared.route.rule = Some(rule.clone());
            }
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
                "complexity": analysis.complexity,
                "redacted_values": prepared.vault_len(),
                "redactions": prepared.redactions(),
            }));

            let generation_started = Instant::now();
            let mut attempt: Option<PreparedChat> = Some(prepared.clone());
            let mut fallback_from: Option<Locality> = None;
            let mut result: Option<generate::Generated> = None;
            while let Some(current) = attempt.take() {
                let next_attempt = if fallback_from.is_none() {
                    self.fallback_for(&request, &current, analysis_source)?
                } else {
                    None
                };
                if !self.breaker_allows(&current.route.provider.name) {
                    let Some(next) = next_attempt else {
                        Err(GatewayError::ProviderUnavailable(format!(
                            "The {} provider is temporarily unavailable",
                            current.route.provider.name
                        )))?;
                        unreachable!()
                    };
                    fallback_from = Some(current.locality());
                    yield fallback_event(&current, &next, "circuit open");
                    note_route(&record, &next);
                    with_record(&record, |r| r.fallback_from = Some(current.locality().as_str().into()));
                    attempt = Some(next);
                    continue;
                }

                yield GatewayEvent::new("generation_started", json!({
                    "provider": current.locality(),
                    "provider_name": current.route.provider.name,
                    "model": current.public_model(),
                }));
                let mut emitted_text = false;
                let mut failure: Option<GatewayError> = None;
                {
                    let mut generating = Box::pin(self.generate(current.clone(), request.clone(), stream, options.clone(), guard.clone()));
                    while let Some(item) = generating.next().await {
                        match item {
                            Ok(generate::Item::Done(done)) => result = Some(done),
                            Ok(generate::Item::Event(event)) => {
                                emitted_text = true;
                                if event.kind == "tool_result" {
                                    self.audit_tool(&record, &event.data).await;
                                }
                                yield event;
                            }
                            Err(error) => {
                                failure = Some(error);
                                break;
                            }
                        }
                    }
                }
                if let Some(error) = failure {
                    if matches!(error, GatewayError::ProviderOutage { .. } | GatewayError::ProviderTimeout(_)) {
                        self.breaker_failure(&current.route.provider.name);
                        let Some(next) = next_attempt.filter(|_| !emitted_text) else {
                            Err(error)?;
                            unreachable!()
                        };
                        if let Some(g) = &guard {
                            locked(g).discard_pending();
                        }
                        fallback_from = Some(current.locality());
                        yield fallback_event(&current, &next, &error.to_string());
                        note_route(&record, &next);
                        with_record(&record, |r| r.fallback_from = Some(current.locality().as_str().into()));
                        attempt = Some(next);
                        continue;
                    }
                    Err(error)?;
                }
                self.breaker_success(&current.route.provider.name);
                prepared = current;
                break;
            }
            let result = result.ok_or_else(|| GatewayError::Unexpected("Model provider returned no result".into()))?;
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
            let response = ChatResponse {
                id: with_record(&record, |r| r.id.clone()),
                model: resolved_model,
                content,
                reasoning: Some(result.reasoning).filter(|r| !r.is_empty()),
                finish_reason: result.finish_reason,
                provider: prepared.locality(),
                routing: RoutingInfo {
                    complexity: analysis.complexity,
                    task_type: analysis.task_type,
                    contains_personal_data: analysis.contains_personal_data,
                    personal_data_types: analysis.personal_data_types.clone(),
                    provider: prepared.locality(),
                    provider_name: prepared.route.provider.name.clone(),
                    rule: prepared.route.rule.clone(),
                    reason: prepared.route.reason.clone(),
                    redacted_values: prepared.vault_len(),
                    redactions: prepared.redactions(),
                    analysis_source: analysis_source.to_string(),
                    fallback_from,
                    injection_signals,
                    output_findings,
                },
                usage: Some(UsageStats { analysis: analysis.usage, generation: result.usage }),
                performance: Some(PerformanceStats {
                    analysis_ms,
                    generation_ms,
                    total_ms: total_started.elapsed().as_secs_f64() * 1000.0,
                }),
            };
            let snapshot = with_record(&record, |r| {
                self.fill_record(r, &response, &prepared);
                r.clone()
            });
            self.save(&snapshot).await;
            yield GatewayEvent::result(response);
        }
    }

    async fn key_restriction(&self, principal: &Principal) -> Option<(String, String)> {
        crate::budget::key_restriction(self.usage_store.as_ref(), principal).await
    }

    fn fill_record(
        &self,
        record: &mut UsageRecord,
        response: &ChatResponse,
        prepared: &PreparedChat,
    ) {
        let usage = response.usage.and_then(|u| u.generation);
        let prompt_tokens = usage.map_or(0, |u| u.prompt_tokens);
        let completion_tokens = usage.map_or(0, |u| u.completion_tokens);
        let model = &prepared.route.model;
        let config = self.engine.config();
        let baseline = config.defaults.cloud.as_ref();
        let baseline_model = baseline
            .and_then(|target| config.resolve(target))
            .map(|(_, m)| m);
        let prices = self.prices.read().unwrap_or_else(|p| p.into_inner());
        let price = prices.resolve(
            &[
                &model.id,
                model.alias.as_deref().unwrap_or(""),
                &response.model,
            ],
            prepared.locality() == Locality::Local,
            model.input_cost_per_million,
            model.output_cost_per_million,
        );
        let baseline_price = match baseline_model {
            Some(m) => prices.resolve(
                &[&m.id, m.alias.as_deref().unwrap_or("")],
                false,
                m.input_cost_per_million,
                m.output_cost_per_million,
            ),
            None => Price::default(),
        };
        record.provider = Some(prepared.locality().as_str().into());
        record.provider_name = Some(prepared.route.provider.name.clone());
        record.model = Some(response.model.clone());
        record.rule = prepared.route.rule.clone();
        record.fallback_from = response.routing.fallback_from.map(|l| l.as_str().into());
        record.prompt_tokens = prompt_tokens as i64;
        record.completion_tokens = completion_tokens as i64;
        if let Some(p) = &response.performance {
            record.generation_ms = p.generation_ms;
            record.total_ms = p.total_ms;
        }
        record.cost_usd = token_cost(prompt_tokens, completion_tokens, price.input, price.output);
        record.baseline_cost_usd = token_cost(
            prompt_tokens,
            completion_tokens,
            baseline_price.input,
            baseline_price.output,
        );
        if !price.known() {
            record.baseline_cost_usd = record.cost_usd;
        }
        record.price_source = Some(price.label());
        record.price_model = Some(model.id.clone());
        record.price_match = price.matched.clone();
        record.baseline_source = Some(if baseline_model.is_some() {
            baseline_price.label()
        } else {
            "none".into()
        });
        record.baseline_model = baseline_price
            .matched
            .clone()
            .or_else(|| baseline_model.map(|m| m.id.clone()));
    }

    async fn audit_tool(&self, record: &SharedRecord, data: &Map<String, Value>) {
        let Some(store) = &self.usage_store else {
            return;
        };
        let (id, user_id, api_key_id) = with_record(record, |r| {
            (r.id.clone(), r.user_id.clone(), r.api_key_id.clone())
        });
        let detail = json!({
            "tool": data.get("name"),
            "ok": data.get("ok"),
            "ms": data.get("ms"),
            "user_id": user_id,
            "api_key_id": api_key_id,
        });
        if let Err(error) = store.append_audit("tool.call", Some(&id), &detail).await {
            tracing::error!("Could not audit a tool call: {error}");
        }
    }

    fn allowed_output_values(
        &self,
        request: &ChatRequest,
        analysis: &RequestAnalysis,
        prepared: &PreparedChat,
    ) -> Vec<String> {
        let mut allowed: Vec<String> = Vec::new();
        for text in helpers::message_texts(&request.messages) {
            for found in find_personal_data(&text, &FindOptions::default()) {
                allowed.push(found.value);
            }
        }
        allowed.extend(analysis.personal_data_values.iter().cloned());
        allowed.extend(locked(&prepared.vault).values());
        allowed
    }

    fn breaker_allows(&self, provider: &str) -> bool {
        self.with_breaker(provider, |b| b.allow())
    }

    fn breaker_failure(&self, provider: &str) {
        self.with_breaker(provider, |b| b.record_failure());
    }

    fn breaker_success(&self, provider: &str) {
        self.with_breaker(provider, |b| b.record_success());
    }

    fn with_breaker<R>(&self, provider: &str, f: impl FnOnce(&mut CircuitBreaker) -> R) -> R {
        let mut breakers = locked(&self.breakers);
        let breaker = breakers.entry(provider.to_string()).or_insert_with(|| {
            CircuitBreaker::new(
                self.settings.circuit_failure_threshold,
                Duration::from_secs_f64(self.settings.circuit_cooldown_seconds.max(0.0)),
            )
        });
        f(breaker)
    }

    pub fn provider_status(&self) -> Vec<(String, String)> {
        let mut names: Vec<&String> = self.providers.keys().collect();
        names.sort();
        names
            .into_iter()
            .map(|name| {
                let state = self.with_breaker(name, |b| b.state().as_str().to_string());
                (name.clone(), state)
            })
            .collect()
    }

    fn fallback_for(
        &self,
        request: &ChatRequest,
        prepared: &PreparedChat,
        analysis_source: &str,
    ) -> Result<Option<PreparedChat>, GatewayError> {
        if request.provider_selection != veilgate_routing::Selection::Auto {
            return Ok(None);
        }
        let analysis = &prepared.analysis;
        if prepared.locality() == Locality::Cloud {
            let Some(mut route) = self.engine.default_route(Locality::Local) else {
                return Ok(None);
            };
            if !self.settings.fallback_to_local {
                return Ok(None);
            }
            route.reason = "Cloud provider unavailable; fell back to the local model.".into();
            let provider = self.provider_for(&route)?;
            return Ok(Some(PreparedChat {
                route,
                provider,
                ..prepared.clone()
            }));
        }
        let Some(mut route) = self.engine.default_route(Locality::Cloud) else {
            return Ok(None);
        };
        if !(self.settings.fallback_to_cloud
            && self.providers.contains_key(&route.provider.name)
            && analysis_source != "rules"
            && !analysis.contains_personal_data)
        {
            return Ok(None);
        }
        let mut vault = RedactionVault::new(
            &analysis.personal_data_values,
            CustomFinder::Installed,
            &prepared.redact_off,
        );
        route.reason = "Local provider unavailable; fell back to the cloud model.".into();
        let provider = self.provider_for(&route)?;
        let messages = self.redacted_messages(request, &mut vault);
        Ok(Some(PreparedChat {
            route,
            provider,
            messages,
            vault: Arc::new(Mutex::new(vault)),
            ..prepared.clone()
        }))
    }

    fn provider_for(&self, route: &Route) -> Result<Arc<dyn Provider>, GatewayError> {
        self.providers
            .get(&route.provider.name)
            .cloned()
            .ok_or_else(|| {
                GatewayError::ProviderUnavailable(format!(
                    "The {} provider is unavailable",
                    route.provider.name
                ))
            })
    }

    fn validated_user_input(&self, request: &ChatRequest) -> Result<String, GatewayError> {
        if !self.configured {
            return Err(GatewayError::Configuration(
                "No local model is configured; an administrator can set one on the Models page"
                    .into(),
            ));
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
        Ok(user_input)
    }

    fn route(
        &self,
        request: &ChatRequest,
        analysis: &RequestAnalysis,
    ) -> Result<Route, GatewayError> {
        let chars: usize = helpers::message_texts(&request.messages)
            .iter()
            .map(|t| t.chars().count())
            .sum();
        self.engine.decide(
            analysis,
            request.provider_selection,
            request.model.as_deref(),
            chars as u64,
        )
    }

    fn prepare(
        &self,
        request: &ChatRequest,
        analysis: &RequestAnalysis,
        redact_off: &[String],
    ) -> Result<PreparedChat, GatewayError> {
        let mut route = self.route(request, analysis)?;
        if route.locality() == Locality::Cloud && !redactable(analysis) {
            let local = self.engine.default_route(Locality::Local).ok_or_else(|| {
                GatewayError::PrivacyRedaction(
                    "Detected personal data could not be safely redacted".into(),
                )
            })?;
            route = Route {
                provider: local.provider,
                model: local.model,
                reason: "Personal data could not be redacted reliably; kept on the local model."
                    .into(),
                rule: Some("privacy.unredactable".into()),
            };
        }
        let provider = self.provider_for(&route)?;
        let mut vault = RedactionVault::new(
            &analysis.personal_data_values,
            CustomFinder::Installed,
            redact_off,
        );
        let messages = self.redacted_messages(request, &mut vault);
        Ok(PreparedChat {
            analysis: analysis.clone(),
            route,
            provider,
            messages,
            vault: Arc::new(Mutex::new(vault)),
            redact_off: redact_off.to_vec(),
        })
    }

    fn redacted_messages(
        &self,
        request: &ChatRequest,
        vault: &mut RedactionVault,
    ) -> Vec<ChatMessage> {
        let all = helpers::message_texts(&request.messages);
        vault.reserve(all.iter().map(String::as_str));
        let trusted_count = request.trusted_messages.min(request.messages.len());
        let trusted_texts = helpers::message_texts(&request.messages[..trusted_count]);
        vault.allow_words(trusted_texts.iter().map(String::as_str));
        let mut messages = Vec::with_capacity(request.messages.len());
        for (position, message) in request.messages.iter().enumerate() {
            let trusted = position < request.trusted_messages;
            let mut redacted = message.clone();
            match &message.content {
                Value::String(text) => {
                    redacted.content = Value::String(vault.redact(text, trusted));
                }
                Value::Array(parts) => {
                    let mut out = Vec::with_capacity(parts.len());
                    for part in parts {
                        let mut part = part.clone();
                        if let Some(object) = part.as_object_mut()
                            && let Some(Value::String(text)) = object.get("text")
                        {
                            let replaced = vault.redact(&text.clone(), trusted);
                            object.insert("text".into(), Value::String(replaced));
                        }
                        out.push(part);
                    }
                    redacted.content = Value::Array(out);
                }
                _ => {}
            }
            messages.push(redacted);
        }
        let mut messages = helpers::merged_system_messages(messages);
        if !vault.is_empty() {
            messages = helpers::with_system_instruction(messages, PLACEHOLDER_INSTRUCTION);
        }
        messages
    }
}

fn redactable(analysis: &RequestAnalysis) -> bool {
    if has_slow_finders() {
        return true;
    }
    let mut covered = supported_types();
    covered.remove("address");
    let unredactable_types = analysis
        .personal_data_types
        .iter()
        .any(|t| !covered.contains(&t.to_lowercase()));
    if unredactable_types && analysis.personal_data_values.is_empty() {
        return false;
    }
    !(analysis.contains_personal_data
        && analysis.personal_data_types.is_empty()
        && analysis.personal_data_values.is_empty())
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

fn note_route(record: &SharedRecord, prepared: &PreparedChat) {
    with_record(record, |r| {
        r.provider = Some(prepared.locality().as_str().into());
        r.provider_name = Some(prepared.route.provider.name.clone());
        r.model = Some(prepared.public_model().to_string());
        r.rule = prepared.route.rule.clone();
    });
}

fn fallback_event(failed: &PreparedChat, fallback: &PreparedChat, reason: &str) -> GatewayEvent {
    GatewayEvent::new(
        "fallback",
        json!({
            "from": failed.locality(),
            "to": fallback.locality(),
            "from_provider": failed.route.provider.name,
            "to_provider": fallback.route.provider.name,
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

#[allow(dead_code)]
fn analysis_mode_name(mode: AnalysisMode) -> &'static str {
    match mode {
        AnalysisMode::Llm => "llm",
        AnalysisMode::Rules => "rules",
        AnalysisMode::Hybrid => "hybrid",
    }
}
