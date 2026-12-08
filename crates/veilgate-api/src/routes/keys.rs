use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{delete, get, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};

use super::privacy::{RedactionChoice, checked_choice, redaction_catalog};
use super::usage::require_store;
use crate::error::{ApiError, ApiResult, Checks};
use crate::extract::{Caller, Valid, Validate};
use crate::state::AppState;

#[derive(Deserialize)]
pub struct KeyRequest {
    name: String,
    #[serde(default = "yes")]
    allow_cloud: bool,
    #[serde(default)]
    monthly_budget_usd: Option<f64>,
    #[serde(default)]
    rate_limit_per_minute: Option<i64>,
}

fn yes() -> bool {
    true
}

impl Validate for KeyRequest {
    fn validate(&mut self, checks: &mut Checks) {
        checks.length("name", &self.name, 1, 80);
        if self.monthly_budget_usd.is_some_and(|v| v < 0.0) {
            checks.fail(
                "monthly_budget_usd",
                "Input should be greater than or equal to 0",
            );
        }
        if let Some(limit) = self.rate_limit_per_minute {
            checks.range("rate_limit_per_minute", limit as f64, 1.0, 100_000.0);
        }
    }
}

async fn create_api_key(
    State(state): State<AppState>,
    caller: Caller,
    Valid(body): Valid<KeyRequest>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    caller.check_admin(&state).await?;
    let (view, secret) = require_store(&state)?
        .create_key(
            &body.name,
            body.allow_cloud,
            body.monthly_budget_usd,
            body.rate_limit_per_minute,
        )
        .await?;
    caller
        .audit(
            &state,
            "api_key_created",
            json!({
                "key_id": view.id,
                "allow_cloud": view.allow_cloud,
                "monthly_budget_usd": view.monthly_budget_usd,
                "rate_limit_per_minute": view.rate_limit_per_minute,
            }),
        )
        .await;
    let mut out = serde_json::to_value(&view).unwrap_or(Value::Null);
    out["key"] = Value::String(secret);
    Ok((StatusCode::CREATED, Json(out)))
}

async fn list_api_keys(State(state): State<AppState>, caller: Caller) -> ApiResult<Json<Value>> {
    caller.check_admin(&state).await?;
    let keys = require_store(&state)?.list_keys().await?;
    Ok(Json(json!({"data": keys})))
}

async fn redaction_type_list(
    State(state): State<AppState>,
    caller: Caller,
) -> ApiResult<Json<Value>> {
    caller.check_admin(&state).await?;
    require_store(&state)?;
    Ok(Json(json!({"types": redaction_catalog()})))
}

async fn set_key_redaction(
    State(state): State<AppState>,
    caller: Caller,
    Path(key_id): Path<String>,
    Valid(body): Valid<RedactionChoice>,
) -> ApiResult<Json<Value>> {
    caller.check_admin(&state).await?;
    let off = checked_choice(&body)?;
    if !require_store(&state)?
        .set_redact_off(None, Some(&key_id), &off)
        .await?
    {
        return Err(ApiError::not_found("Unknown key"));
    }
    caller
        .audit(
            &state,
            "api_key_redaction",
            json!({"key_id": key_id, "off": off}),
        )
        .await;
    Ok(Json(json!({"types": redaction_catalog(), "off": off})))
}

async fn revoke_api_key(
    State(state): State<AppState>,
    caller: Caller,
    Path(key_id): Path<String>,
) -> ApiResult<StatusCode> {
    caller.check_admin(&state).await?;
    if !require_store(&state)?.revoke_key(&key_id).await? {
        return Err(ApiError::not_found("Unknown or already revoked key"));
    }
    caller
        .audit(&state, "api_key_revoked", json!({"key_id": key_id}))
        .await;
    Ok(StatusCode::NO_CONTENT)
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/veilgate/keys", get(list_api_keys).post(create_api_key))
        .route("/v1/veilgate/redaction-types", get(redaction_type_list))
        .route(
            "/v1/veilgate/keys/{key_id}/redaction",
            put(set_key_redaction),
        )
        .route("/v1/veilgate/keys/{key_id}", delete(revoke_api_key))
}
