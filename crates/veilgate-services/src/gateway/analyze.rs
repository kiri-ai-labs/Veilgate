use std::time::{Duration, Instant};

use futures_util::future::join;
use veilgate_config::settings::AnalysisMode;
use veilgate_core::error::GatewayError;
use veilgate_core::message::ChatMessage;
use veilgate_core::model::Locality;
use veilgate_core::usage::TokenUsage;
use veilgate_privacy::pii::{FindOptions, find_personal_data, value_pattern};
use veilgate_privacy::rules::rule_analysis;
use veilgate_privacy::schemas::RequestAnalysis;
use veilgate_routing::Selection;

use super::helpers::{
    ANALYSIS_BATCH_SEPARATOR, dedup, merge, message_texts, share_of_batch, user_texts,
};
use super::{
    ChatRequest, Context, GatewayService, Intent, RequestClassification, classify, locked,
};
use crate::analyzer::IntentInput;

const OPTIONAL_INTENT_TIMEOUT: Duration = Duration::from_secs(5);
const HISTORY_TURNS: usize = 4;
const HISTORY_TURN_CHARS: usize = 1500;
const CURRENT_TURN_CHARS: usize = 12_000;

fn bounded_text(text: String, limit: usize) -> String {
    let count = text.chars().count();
    if count <= limit {
        return text;
    }
    let edges = (limit - 3) / 2;
    let mut bounded: String = text.chars().take(edges).collect();
    bounded.push_str(" … ");
    bounded.extend(text.chars().skip(count - edges));
    bounded
}

fn intent_input(request: &ChatRequest, classification: &RequestClassification) -> IntentInput {
    let turns: Vec<_> = request
        .messages
        .iter()
        .enumerate()
        .filter(|(_, message)| matches!(message.role.as_str(), "user" | "assistant"))
        .collect();
    let Some(latest) = turns
        .iter()
        .rposition(|(_, message)| message.role == "user")
    else {
        return IntentInput {
            current: String::new(),
            history: Vec::new(),
        };
    };
    let mut history: Vec<_> = turns[..latest]
        .iter()
        .enumerate()
        .filter(|(_, (index, _))| *index >= request.trusted_messages)
        .rev()
        .filter_map(|(turn, (_, message))| {
            let text = message_texts(std::slice::from_ref(*message)).join("\n");
            (!text.trim().is_empty()).then(|| {
                (
                    turn,
                    ChatMessage::text(&message.role, &bounded_text(text, HISTORY_TURN_CHARS)),
                )
            })
        })
        .take(HISTORY_TURNS)
        .collect();
    if let Some(reference) = classification
        .reference_turn_index
        .filter(|turn| *turn < latest)
        && !history.iter().any(|(turn, _)| *turn == reference)
    {
        let (index, message) = turns[reference];
        if index >= request.trusted_messages {
            let text = message_texts(std::slice::from_ref(message)).join("\n");
            if history.len() == HISTORY_TURNS {
                history.pop();
            }
            history.push((
                reference,
                ChatMessage::text(&message.role, &bounded_text(text, HISTORY_TURN_CHARS)),
            ));
        }
    }
    history.reverse();
    IntentInput {
        current: bounded_text(
            message_texts(std::slice::from_ref(turns[latest].1)).join("\n"),
            CURRENT_TURN_CHARS,
        ),
        history: history.into_iter().map(|(_, message)| message).collect(),
    }
}

#[derive(Default)]
struct Results(Vec<(String, RequestAnalysis)>);

impl Results {
    fn set(&mut self, key: &str, value: RequestAnalysis) {
        match self.0.iter_mut().find(|(k, _)| k == key) {
            Some(slot) => slot.1 = value,
            None => self.0.push((key.to_string(), value)),
        }
    }

    fn get(&self, key: &str) -> Option<&RequestAnalysis> {
        self.0.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    fn values(&self) -> Vec<RequestAnalysis> {
        self.0.iter().map(|(_, v)| v.clone()).collect()
    }
}

impl GatewayService {
    pub async fn analyze(
        &self,
        request: &ChatRequest,
        _user_input: &str,
    ) -> Result<(RequestAnalysis, f64, &'static str), GatewayError> {
        let (analysis, milliseconds, source, _) = self
            .analyze_classified(request, &classify::classify(request))
            .await?;
        Ok((analysis, milliseconds, source))
    }

    pub(super) async fn analyze_classified(
        &self,
        request: &ChatRequest,
        classification: &RequestClassification,
    ) -> Result<(RequestAnalysis, f64, &'static str, bool), GatewayError> {
        let started = Instant::now();
        let ms = |started: Instant| started.elapsed().as_secs_f64() * 1000.0;
        let mode = self.settings.analysis_mode;
        let latest = user_texts(&request.messages).pop().unwrap_or_default();
        let trusted = request.trusted_messages.min(request.messages.len());
        let mut texts = message_texts(&request.messages[trusted..]);
        texts.push(latest.clone());
        let texts = dedup(texts);

        let engine = self.engine.config();
        let use_evidence = engine.measured_auto.is_some();
        // Ordinary Auto starts with the local default, whose substitutes are also local.
        // Evidence-based routing, a requested model, or tools can change that guarantee.
        let no_tools = request
            .toolset
            .as_ref()
            .is_none_or(|tools| tools.is_empty());
        let default_local = !use_evidence
            && request.provider_selection == Selection::Auto
            && request.model.is_none()
            && no_tools;
        let semantic_input = (mode != AnalysisMode::Rules
            && !(mode == AnalysisMode::Hybrid && default_local)
            && classification.context != Context::MissingReference
            && (classification.intent == Intent::Unknown || mode == AnalysisMode::Llm))
            .then(|| intent_input(request, classification));
        let semantic_cache_key = semantic_input
            .as_ref()
            .map(|input| format!("semantic-intent:v2\0{}", serde_json::json!([latest, input])));
        let rules_only = mode == AnalysisMode::Rules
            || (mode == AnalysisMode::Hybrid
                && (request.background.stays_here
                    || default_local
                    || (no_tools
                        && !use_evidence
                        && (request.provider_selection == Selection::Local
                            || (request.model.is_none()
                                && self.engine.default_route(Locality::Cloud).is_none())))));
        if rules_only {
            let rules: Vec<_> = texts.iter().map(|text| rule_analysis(text)).collect();
            let mut analysis = merge(&rules[0], &rules);
            if let (Some(input), Some(key)) = (&semantic_input, &semantic_cache_key) {
                let cached = locked(&self.analysis_cache).get(key);
                let (suggestion, source) = if let Some(cached) = cached {
                    (Some(cached), "cache")
                } else {
                    let observed = tokio::time::timeout(
                        OPTIONAL_INTENT_TIMEOUT,
                        self.analyzer.analyze_with_intent(&latest, input),
                    )
                    .await
                    .ok()
                    .and_then(Result::ok);
                    if let Some(observed) = &observed {
                        self.cache_latest_analysis(&latest, Some(key), observed);
                    }
                    (observed, "llm")
                };
                if let Some(suggestion) = suggestion {
                    let mut all = rules;
                    all.push(suggestion.clone());
                    analysis = merge(&suggestion, &all);
                    let unresolved = unresolved_privacy(&suggestion, &[&latest]);
                    return Ok((analysis, ms(started), source, unresolved));
                }
            }
            return Ok((analysis, ms(started), "rules", false));
        }

        let mut results = Results::default();
        let mut missing: Vec<String> = Vec::new();
        for text in &texts {
            let key = if text == &latest {
                semantic_cache_key.as_deref().unwrap_or(text)
            } else {
                text
            };
            let cached = locked(&self.analysis_cache).get(key);
            match cached {
                Some(found) => results.set(text, found),
                None => missing.push(text.clone()),
            }
        }
        let latest_missing = missing.contains(&latest);
        let mut unresolved = results
            .0
            .iter()
            .any(|(text, analysis)| unresolved_privacy(analysis, &[text]));
        let older: Vec<String> = missing.iter().filter(|t| **t != latest).cloned().collect();
        let first = async {
            if !latest_missing {
                return None;
            }
            match &semantic_input {
                Some(input) => Some(self.analyzer.analyze_with_intent(&latest, input).await),
                None => Some(self.analyzer.analyze(&latest).await),
            }
        };
        let batch_text = older.join(ANALYSIS_BATCH_SEPARATOR);
        let second = async {
            if older.is_empty() {
                None
            } else {
                Some(self.analyzer.analyze(&batch_text).await)
            }
        };
        let (first, second) = join(first, second).await;
        let mut fresh: Vec<RequestAnalysis> = Vec::new();
        for outcome in [first, second].into_iter().flatten() {
            match outcome {
                Ok(analysis) => fresh.push(analysis),
                Err(GatewayError::ProviderTimeout(_)) => {
                    return Err(GatewayError::ProviderTimeout(
                        "Analysis provider timed out".into(),
                    ));
                }
                Err(error) => {
                    return Err(GatewayError::ProviderRequest {
                        message: format!("Request analysis failed: {error}"),
                        status_code: None,
                    });
                }
            }
        }
        if latest_missing {
            unresolved |= unresolved_privacy(&fresh[0], &[&latest]);
            results.set(&latest, fresh[0].clone());
            self.cache_latest_analysis(&latest, semantic_cache_key.as_deref(), &fresh[0]);
        }
        if !older.is_empty() {
            let batch = fresh.last().cloned().unwrap_or_else(|| fresh[0].clone());
            let older_texts: Vec<_> = older.iter().map(String::as_str).collect();
            let unplaced = unresolved_privacy(&batch, &older_texts);
            unresolved |= unplaced;
            for text in &older {
                let result = share_of_batch(text, &batch);
                results.set(text, result.clone());
                if !unplaced {
                    locked(&self.analysis_cache).put(text, result);
                }
            }
        }
        let source = if missing.is_empty() { "cache" } else { "llm" };

        let latest_result = results
            .get(&latest)
            .cloned()
            .unwrap_or_else(|| rule_analysis(&latest));
        let mut analysis = merge(&latest_result, &results.values());
        let usages: Vec<TokenUsage> = fresh.iter().filter_map(|r| r.usage).collect();
        analysis.usage = if usages.is_empty() {
            None
        } else {
            Some(TokenUsage {
                prompt_tokens: usages.iter().map(|u| u.prompt_tokens).sum(),
                completion_tokens: usages.iter().map(|u| u.completion_tokens).sum(),
                total_tokens: usages.iter().map(|u| u.total_tokens).sum(),
            })
        };
        Ok((analysis, ms(started), source, unresolved))
    }

    fn cache_latest_analysis(
        &self,
        latest: &str,
        semantic_key: Option<&str>,
        analysis: &RequestAnalysis,
    ) {
        let mut cache = locked(&self.analysis_cache);
        cache.put(semantic_key.unwrap_or(latest), analysis.clone());
        if semantic_key.is_some()
            && (!analysis.contains_personal_data || !analysis.personal_data_values.is_empty())
        {
            // The privacy fields apply to the latest text. Only the intent depends on history.
            let mut privacy = analysis.clone();
            privacy.semantic_intent = None;
            privacy.usage = None;
            cache.put(latest, privacy);
        }
    }
}

/// A claim without a locatable value needs deterministic evidence of every reported type.
fn unresolved_privacy(analysis: &RequestAnalysis, texts: &[&str]) -> bool {
    if !analysis.contains_personal_data && analysis.personal_data_types.is_empty() {
        return false;
    }
    if analysis.personal_data_values.iter().any(|value| {
        if value.chars().take(2).count() < 2 {
            return false;
        }
        let mut candidates = texts.iter().filter(|text| text.contains(value)).peekable();
        if candidates.peek().is_none() {
            return false;
        }
        let pattern = value_pattern(value);
        candidates.any(|text| pattern.is_match(text).unwrap_or(false))
    }) {
        return false;
    }
    if analysis.personal_data_types.is_empty() {
        return true;
    }
    let matches: Vec<_> = texts
        .iter()
        .flat_map(|text| find_personal_data(text, &FindOptions::default()))
        .collect();
    analysis
        .personal_data_types
        .iter()
        .any(|kind| !matches.iter().any(|matched| matched.kind == *kind))
}
