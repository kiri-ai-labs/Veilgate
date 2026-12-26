use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};
use veilgate_services::sustainability;
use veilgate_store::Store;
use veilgate_store::repo::usage::Scope;

use crate::error::{ApiError, ApiResult, Checks};
use crate::extract::{Caller, Params, Valid, Validate};
use crate::state::AppState;

pub fn require_store(state: &AppState) -> ApiResult<&Store> {
    state
        .store()
        .ok_or_else(|| ApiError::not_found("Usage tracking is disabled"))
}

async fn usage_stats(
    State(state): State<AppState>,
    caller: Caller,
    params: Params,
) -> ApiResult<Json<Value>> {
    let days = params.int("days", 7, 1, 366)?;
    let tz = params.int("tz_offset_minutes", 0, -840, 840)?;
    let principal = caller.authenticate(&state).await?;
    let (api_key_id, user_id) = principal.usage_scope();
    let mut stats = require_store(&state)?
        .stats(
            days,
            tz,
            Scope {
                api_key_id,
                user_id,
            },
        )
        .await?;
    let number = |v: Option<Value>| v.and_then(|v| v.as_f64()).unwrap_or(0.0);
    let tokens = number(stats.remove("local_completion_tokens"));
    let ms = number(stats.remove("local_generation_ms"));
    stats.insert(
        "sustainability".into(),
        sustainability::estimate(&state.settings, tokens, ms),
    );
    Ok(Json(Value::Object(stats)))
}

async fn recent_requests(
    State(state): State<AppState>,
    caller: Caller,
    params: Params,
) -> ApiResult<Response> {
    let limit = params.int("limit", 50, 1, 200)?;
    let before = params.float_opt("before")?;
    let format = params.get("format").unwrap_or("json");
    if !matches!(format, "json" | "csv") {
        return Err(ApiError::field(
            &["query", "format"],
            "Input should be 'json' or 'csv'",
        ));
    }
    let principal = caller.authenticate(&state).await?;
    let (api_key_id, user_id) = principal.usage_scope();
    let items = require_store(&state)?
        .recent(
            limit,
            before,
            Scope {
                api_key_id,
                user_id,
            },
        )
        .await?;
    if format == "json" {
        return Ok(Json(json!({"data": items})).into_response());
    }

    const COLUMNS: &[&str] = &[
        "id",
        "status",
        "provider",
        "model",
        "prompt_tokens",
        "completion_tokens",
        "cost_usd",
        "price_source",
        "baseline_cost_usd",
        "baseline_model",
        "baseline_source",
    ];
    let mut csv = format!("{},comparable\r\n", COLUMNS.join(","));
    for item in items {
        let known = |key: &str| {
            item.get(key)
                .and_then(Value::as_str)
                .is_some_and(|source| !matches!(source, "" | "unknown" | "none" | "estimated"))
        };
        // Usage storage represents absent usage as zero. Exclude all-zero rows.
        let used_tokens = ["prompt_tokens", "completion_tokens"].iter().any(|key| {
            item.get(*key)
                .and_then(Value::as_u64)
                .is_some_and(|tokens| tokens > 0)
        });
        let comparable = item.get("status").and_then(Value::as_str) == Some("ok")
            && used_tokens
            && known("price_source")
            && known("baseline_source");
        for column in COLUMNS {
            if let Some(value) = item.get(*column) {
                if let Some(text) = value.as_str() {
                    if text.trim_start().starts_with(['=', '+', '-', '@'])
                        || text.starts_with(['\t', '\r', '\n'])
                    {
                        csv.push_str(&csv_field(&format!("'{text}")));
                    } else {
                        csv.push_str(&csv_field(text));
                    }
                } else if value.is_number() {
                    csv.push_str(&value.to_string());
                }
            }
            csv.push(',');
        }
        csv.push_str(if comparable { "true\r\n" } else { "false\r\n" });
    }
    Ok((
        [
            (header::CONTENT_TYPE, "text/csv; charset=utf-8"),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=\"veilgate-costs.csv\"",
            ),
        ],
        csv,
    )
        .into_response())
}

#[derive(Deserialize)]
pub struct FeedbackRequest {
    request_id: String,
    rating: i64,
}

impl Validate for FeedbackRequest {
    fn validate(&mut self, checks: &mut Checks) {
        checks.length("request_id", &self.request_id, 1, 64);
        if self.rating != -1 && self.rating != 1 {
            checks.fail("rating", "Input should be -1 or 1");
        }
    }
}

async fn submit_feedback(
    State(state): State<AppState>,
    caller: Caller,
    Valid(body): Valid<FeedbackRequest>,
) -> ApiResult<StatusCode> {
    let principal = caller.authenticate(&state).await?;
    let (api_key_id, user_id) = principal.usage_scope();
    if !require_store(&state)?
        .set_feedback(
            &body.request_id,
            body.rating,
            Scope {
                api_key_id,
                user_id,
            },
        )
        .await?
    {
        return Err(ApiError::not_found("Unknown request id"));
    }
    if let Ok(gateway) = state.gateway().await {
        gateway.learn().await;
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn audit_log(
    State(state): State<AppState>,
    caller: Caller,
    params: Params,
) -> ApiResult<Response> {
    let since = params.float_opt("since")?;
    let limit = params.int("limit", 1000, 1, 10_000)?;
    let format = params.get("format").unwrap_or("json").to_string();
    if format != "json" && format != "csv" {
        return Err(ApiError::field(
            &["query", "format"],
            "Input should be 'json' or 'csv'",
        ));
    }
    caller.check_admin(&state).await?;
    let entries = require_store(&state)?.audit_entries(since, limit).await?;
    if format == "json" {
        return Ok(Json(json!({"data": entries})).into_response());
    }
    let mut out = String::from("seq,created_at,request_id,event,detail,prev_hash,hash\r\n");
    for entry in &entries {
        let fields = [
            entry.seq.to_string(),
            entry.created_at.to_string(),
            entry.request_id.clone().unwrap_or_default(),
            entry.event.clone(),
            entry.detail.to_string(),
            entry.prev_hash.clone(),
            entry.hash.clone(),
        ];
        out.push_str(
            &fields
                .iter()
                .map(|f| csv_field(f))
                .collect::<Vec<_>>()
                .join(","),
        );
        out.push_str("\r\n");
    }
    Ok((
        [
            (header::CONTENT_TYPE, "text/csv; charset=utf-8"),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=\"veilgate-audit.csv\"",
            ),
        ],
        out,
    )
        .into_response())
}

fn csv_field(value: &str) -> String {
    if value.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}

async fn verify_audit_log(State(state): State<AppState>, caller: Caller) -> ApiResult<Json<Value>> {
    caller.check_admin(&state).await?;
    let result = require_store(&state)?.verify_audit().await?;
    Ok(Json(serde_json::to_value(result).unwrap_or(Value::Null)))
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/veilgate/stats", get(usage_stats))
        .route("/v1/veilgate/requests", get(recent_requests))
        .route("/v1/veilgate/feedback", post(submit_feedback))
        .route("/v1/veilgate/audit", get(audit_log))
        .route("/v1/veilgate/audit/verify", get(verify_audit_log))
}
