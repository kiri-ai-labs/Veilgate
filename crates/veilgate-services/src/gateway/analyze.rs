use std::time::Instant;

use futures_util::future::join;
use veilgate_config::settings::AnalysisMode;
use veilgate_core::error::GatewayError;
use veilgate_core::usage::TokenUsage;
use veilgate_privacy::complexity::assess_complexity;
use veilgate_privacy::rules::rule_analysis;
use veilgate_privacy::schemas::RequestAnalysis;

use super::helpers::{
    ANALYSIS_BATCH_SEPARATOR, analysis_texts, dedup, merge, share_of_batch, user_texts,
};
use super::{ChatRequest, GatewayService, locked};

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
        let started = Instant::now();
        let ms = |started: Instant| started.elapsed().as_secs_f64() * 1000.0;
        let mode = self.settings.analysis_mode;
        let user = user_texts(&request.messages);
        let message = user.last().cloned().unwrap_or_default();
        let previous = if user.len() > 1 {
            Some(user[user.len() - 2].clone())
        } else {
            None
        };
        let assessment = assess_complexity(&message, previous.as_deref());
        let mut latest = message.clone();
        if assessment.follow_up
            && !assessment.certain
            && let Some(previous) = &previous
        {
            latest = format!("{previous}\n\n{message}");
        }
        let trusted = request.trusted_messages.min(request.messages.len());
        let mut texts: Vec<String> = analysis_texts(&request.messages[trusted..])
            .into_iter()
            .filter(|text| *text != message || latest == message)
            .collect();
        texts.push(latest.clone());
        let texts = dedup(texts);

        let all_rules: Vec<RequestAnalysis> = texts.iter().map(|t| rule_analysis(t)).collect();
        let mut quick = merge(&rule_analysis(&latest), &all_rules);
        quick.complexity = assessment.complexity;
        quick.reason = assessment.reason.clone();
        if mode == AnalysisMode::Rules
            || (mode == AnalysisMode::Hybrid
                && assessment.certain
                && self.route(request, &quick)?.locality() == veilgate_core::model::Locality::Local)
        {
            return Ok((quick, ms(started), "rules"));
        }

        let mut results = Results::default();
        let mut missing: Vec<String> = Vec::new();
        for text in &texts {
            let cached = locked(&self.analysis_cache).get(text);
            match cached {
                Some(found) => results.set(text, found),
                None => missing.push(text.clone()),
            }
        }
        let latest_missing = missing.contains(&latest);
        let older: Vec<String> = missing.iter().filter(|t| **t != latest).cloned().collect();
        let first = async {
            if latest_missing {
                Some(self.analyzer.analyze(&latest).await)
            } else {
                None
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
            results.set(&latest, fresh[0].clone());
            locked(&self.analysis_cache).put(&latest, fresh[0].clone());
            if latest != message {
                let share = share_of_batch(&message, &fresh[0]);
                if !(fresh[0].contains_personal_data && fresh[0].personal_data_values.is_empty()) {
                    locked(&self.analysis_cache).put(&message, share);
                }
            }
        }
        if !older.is_empty() {
            let batch = fresh.last().cloned().unwrap_or_else(|| fresh[0].clone());
            let unplaced = batch.contains_personal_data && batch.personal_data_values.is_empty();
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
            .unwrap_or_else(|| quick.clone());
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
        if assessment.certain {
            analysis.complexity = assessment.complexity;
            analysis.reason = assessment.reason.clone();
        }
        Ok((analysis, ms(started), source))
    }
}
