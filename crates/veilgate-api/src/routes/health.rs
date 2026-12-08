use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{Value, json};
use veilgate_core::model::Locality;

use crate::error::{ApiError, ApiResult};
use crate::extract::Caller;
use crate::state::AppState;

async fn health() -> Json<Value> {
    Json(json!({"status": "ok"}))
}

async fn readiness(State(state): State<AppState>) -> Response {
    let gateway = match state.gateway().await {
        Ok(gateway) => gateway,
        Err(_) => {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({
                    "status": "not_ready",
                    "reason": "The configuration in .env is invalid; see the server logs",
                })),
            )
                .into_response();
        }
    };
    match gateway.readiness_problem().await {
        Some(problem) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"status": "not_ready", "reason": problem})),
        )
            .into_response(),
        None => Json(json!({"status": "ready"})).into_response(),
    }
}

async fn gateway_config(State(state): State<AppState>, caller: Caller) -> ApiResult<Json<Value>> {
    let gateway = state.gateway().await.map_err(|_| ApiError::internal())?;
    caller.authenticate(&state).await?;
    let engine = gateway.engine();
    let local = engine.default_route(Locality::Local);
    let cloud = engine.default_route(Locality::Cloud);
    let config = engine.config();
    Ok(Json(json!({
        "configured": gateway.configured(),
        "local_model": local.map(|r| r.model.public_id().to_string()).unwrap_or_default(),
        "cloud_model": cloud.as_ref().map(|r| r.model.public_id().to_string()).unwrap_or_default(),
        "cloud_enabled": cloud.is_some(),
        "redact_local": true,
        "restore_redacted": true,
        "providers": config.providers.iter().map(|provider| json!({
            "name": provider.name,
            "locality": provider.locality.as_str(),
            "available": engine.is_available(&provider.name),
            "models": provider.models.iter().map(|m| m.public_id()).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        "rules": config.rules.iter().map(|rule| rule.name.clone()).collect::<Vec<_>>(),
        "never_cloud": config.privacy.never_cloud,
    })))
}

async fn provider_status(State(state): State<AppState>, caller: Caller) -> ApiResult<Json<Value>> {
    let gateway = state.gateway().await.map_err(|_| ApiError::internal())?;
    caller.authenticate(&state).await?;
    let mut out = serde_json::Map::new();
    for (name, status) in gateway.provider_status() {
        out.insert(name, Value::String(status));
    }
    Ok(Json(Value::Object(out)))
}

async fn whoami(State(state): State<AppState>, caller: Caller) -> ApiResult<Json<Value>> {
    let principal = caller.authenticate(&state).await?;
    let spend = match (state.store(), &principal.api_key_id) {
        (Some(store), Some(key_id)) => Some(store.month_spend(key_id).await?),
        _ => None,
    };
    Ok(Json(json!({
        "api_key_id": principal.api_key_id,
        "allow_cloud": principal.allow_cloud,
        "monthly_budget_usd": principal.monthly_budget_usd,
        "month_cost_usd": spend,
        "rate_limit_per_minute": principal.rate_limit_per_minute,
    })))
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/health", get(health))
        .route("/ready", get(readiness))
        .route("/v1/veilgate/config", get(gateway_config))
        .route("/v1/veilgate/providers", get(provider_status))
        .route("/v1/veilgate/whoami", get(whoami))
}
