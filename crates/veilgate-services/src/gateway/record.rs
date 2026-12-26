use serde_json::{Map, Value, json};
use veilgate_core::model::Locality;
use veilgate_store::repo::usage::{UsageRecord, token_cost};

use super::prepared::PreparedChat;
use super::{ChatResponse, GatewayService, SharedRecord, helpers, with_record};
use crate::pricing::Price;

impl GatewayService {
    pub(super) async fn save(&self, record: &UsageRecord) {
        let Some(store) = &self.usage_store else {
            return;
        };
        let saved = async {
            let mut record = record.clone();
            if let Some((cost, estimated)) = store.cloud_charges_for(&record.id).await? {
                record.cost_usd = cost;
                if estimated {
                    record.price_source = Some("estimated".into());
                }
            }
            store.record(&record).await?;
            store
                .append_audit(
                    &format!("request.{}", record.status),
                    Some(&record.id),
                    &Value::Object(helpers::audit_detail(&record)),
                )
                .await
        };
        if let Err(error) = saved.await {
            tracing::error!("Could not record usage: {error}");
        }
    }

    pub(super) fn fill_record(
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
        let baseline = config.defaults.cloud.first();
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
            record.first_text_ms = p.first_text_ms;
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

    pub(super) async fn audit_tool(&self, record: &SharedRecord, data: &Map<String, Value>) {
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
}

pub(super) fn note_route(record: &SharedRecord, prepared: &PreparedChat) {
    with_record(record, |r| {
        r.provider = Some(prepared.locality().as_str().into());
        r.provider_name = Some(prepared.route.provider.name.clone());
        r.model = Some(prepared.public_model().to_string());
        r.rule = prepared.route.rule.clone();
    });
}
