use serde_json::Value;
use veilgate_core::error::GatewayError;
use veilgate_core::id::new_uuid;
use veilgate_core::model::Locality;
use veilgate_core::usage::TokenUsage;
use veilgate_providers::ChatRequest as ProviderRequest;
use veilgate_store::Store;
use veilgate_store::repo::api_keys::Principal;
use veilgate_store::repo::usage::{Scope, token_cost};

use super::{GatewayService, PreparedChat};
use crate::pricing::Price;

const DEFAULT_BUDGETED_MAX_COMPLETION_TOKENS: u64 = 4096;

pub(super) struct CloudCharge<'a> {
    store: &'a Store,
    id: String,
    price: Price,
}

impl CloudCharge<'_> {
    pub(super) async fn settle(self, usage: Option<TokenUsage>) {
        let Some(usage) = usage.filter(|usage| {
            usage.total_tokens > 0
                && usage.total_tokens == usage.prompt_tokens.saturating_add(usage.completion_tokens)
        }) else {
            return;
        };
        let actual = token_cost(
            usage.prompt_tokens,
            usage.completion_tokens,
            self.price.input,
            self.price.output,
        );
        if actual.is_finite()
            && let Err(error) = self.store.settle_cloud_charge(&self.id, actual).await
        {
            tracing::error!("Could not settle cloud charge: {error}");
        }
    }
}

impl GatewayService {
    pub(super) async fn reserve_cloud_charge(
        &self,
        prepared: &PreparedChat,
        principal: &Principal,
        request_id: &str,
        request: &mut ProviderRequest,
    ) -> Result<Option<CloudCharge<'_>>, GatewayError> {
        let budget = principal.monthly_budget_usd;
        let site_budget = self.settings.site_monthly_budget_usd;
        if prepared.locality() != Locality::Cloud || (budget.is_none() && site_budget.is_none()) {
            return Ok(None);
        }
        let unavailable = || {
            GatewayError::PolicyViolation(
                "Cloud generation requires a verifiable budget and model price.".into(),
            )
        };
        let store = self.usage_store.as_ref().ok_or_else(unavailable)?;
        if budget.is_some_and(|budget| {
            !budget.is_finite()
                || budget < 0.0
                || (principal.api_key_id.is_none() && principal.user_id.is_none())
        }) || site_budget.is_some_and(|budget| !budget.is_finite() || budget < 0.0)
        {
            return Err(unavailable());
        }
        let model = &prepared.route.model;
        let price = self
            .prices
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .resolve(
                &[&model.id, model.alias.as_deref().unwrap_or("")],
                false,
                model.input_cost_per_million,
                model.output_cost_per_million,
            );
        if !price.known()
            || price.method.as_deref() == Some("fuzzy")
            || !price.input.is_finite()
            || !price.output.is_finite()
            || price.input <= 0.0
            || price.output <= 0.0
        {
            return Err(unavailable());
        }
        if request.options.contains_key("extra_body")
            || request
                .messages
                .iter()
                .any(|message| !message.content.is_null() && !message.content.is_string())
        {
            return Err(GatewayError::PolicyViolation(
                "Cloud budget cannot be estimated for this request format.".into(),
            ));
        }

        let max_tokens_key = if request.options.contains_key("max_completion_tokens") {
            "max_completion_tokens"
        } else {
            "max_tokens"
        };
        let max_tokens = request
            .options
            .get(max_tokens_key)
            .and_then(Value::as_u64)
            .unwrap_or(DEFAULT_BUDGETED_MAX_COMPLETION_TOKENS);
        request
            .options
            .insert(max_tokens_key.into(), Value::from(max_tokens));
        let choices = request
            .options
            .get("n")
            .and_then(Value::as_u64)
            .unwrap_or(1)
            .max(1);
        let completion_tokens = max_tokens.saturating_mul(choices);
        // Count serialized UTF-8 bytes and allow headroom for provider-side prompt framing.
        let prompt_tokens = serde_json::to_vec(&(&request.messages, &request.options))
            .map_err(|_| unavailable())?
            .len() as u64
            + 32;
        let estimate = token_cost(prompt_tokens, completion_tokens, price.input, price.output);
        if !estimate.is_finite() {
            return Err(unavailable());
        }
        let id = new_uuid();
        let accepted = store
            .reserve_cloud_charge(
                &id,
                request_id,
                Scope {
                    api_key_id: principal.api_key_id.as_deref(),
                    user_id: principal.user_id.as_deref(),
                },
                estimate,
                budget,
                site_budget,
            )
            .await
            .map_err(|error| {
                tracing::error!("Could not reserve cloud budget: {error}");
                unavailable()
            })?;
        if !accepted {
            return Err(GatewayError::PolicyViolation(
                "Monthly cloud budget cannot cover this generation.".into(),
            ));
        }
        request.single_attempt = true;
        Ok(Some(CloudCharge { store, id, price }))
    }
}
