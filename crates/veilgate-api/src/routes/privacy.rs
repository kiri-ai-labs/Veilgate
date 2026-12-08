use axum::extract::State;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};
use veilgate_privacy::pii::{CustomFinder, FindOptions, find_personal_data, redaction_types};
use veilgate_privacy::redaction::RedactionVault;
use veilgate_privacy::rules::custom::{PrivacySettings, rules_finder};

use super::prompts::session_user;
use crate::error::{ApiError, ApiResult, Checks, FieldError};
use crate::extract::{Caller, Valid, Validate};
use crate::state::{AppState, PRIVACY_SETTING};

#[derive(Deserialize)]
pub struct RedactionChoice {
    #[serde(default)]
    pub off: Vec<String>,
}

impl Validate for RedactionChoice {
    fn validate(&mut self, checks: &mut Checks) {
        if self.off.len() > 64 {
            checks.fail("off", "List should have at most 64 items after validation");
        }
    }
}

pub fn redaction_catalog() -> Vec<String> {
    let mut types = redaction_types();
    types.push("other".into());
    types
}

pub fn checked_choice(body: &RedactionChoice) -> ApiResult<Vec<String>> {
    let catalog = redaction_catalog();
    let mut unknown: Vec<&String> = body.off.iter().filter(|t| !catalog.contains(t)).collect();
    unknown.sort();
    unknown.dedup();
    if !unknown.is_empty() {
        let names: Vec<&str> = unknown.iter().map(|s| s.as_str()).collect();
        return Err(ApiError::unprocessable(format!(
            "Unknown data type: {}",
            names.join(", ")
        )));
    }
    let mut off = body.off.clone();
    off.sort();
    off.dedup();
    Ok(off)
}

fn redaction_view(off: &[String]) -> Value {
    json!({"types": redaction_catalog(), "off": off})
}

impl Validate for PrivacySettings {
    fn validate(&mut self, checks: &mut Checks) {
        match std::mem::take(self).validated() {
            Ok(valid) => *self = valid,
            Err(message) => checks.errors_push(FieldError::new(
                &["body", "rules"],
                format!("Value error, {message}"),
            )),
        }
    }
}

fn view(privacy: &PrivacySettings) -> Value {
    serde_json::to_value(privacy).unwrap_or(Value::Null)
}

async fn get_redaction(State(state): State<AppState>, caller: Caller) -> ApiResult<Json<Value>> {
    let (_, user) = session_user(&state, &caller).await?;
    Ok(Json(redaction_view(&user.redact_off)))
}

async fn save_redaction(
    State(state): State<AppState>,
    caller: Caller,
    Valid(body): Valid<RedactionChoice>,
) -> ApiResult<Json<Value>> {
    let (store, user) = session_user(&state, &caller).await?;
    let off = checked_choice(&body)?;
    store.set_redact_off(Some(&user.id), None, &off).await?;
    Ok(Json(redaction_view(&off)))
}

async fn get_privacy(State(state): State<AppState>, caller: Caller) -> ApiResult<Json<Value>> {
    caller.check_admin(&state).await?;
    Ok(Json(view(&state.current_privacy().await)))
}

async fn save_privacy(
    State(state): State<AppState>,
    caller: Caller,
    Valid(body): Valid<PrivacySettings>,
) -> ApiResult<Json<Value>> {
    caller.check_admin(&state).await?;
    let Some(store) = state.store() else {
        return Err(ApiError::new(
            503,
            "Saving needs a database; set USAGE_DB_PATH",
        ));
    };
    store.save_setting(PRIVACY_SETTING, &view(&body)).await?;
    state.models_changed();
    let _ = state.gateway().await;
    caller
        .audit(
            &state,
            "privacy_updated",
            json!({"rules": body.rules.iter().map(|rule| json!({
                "name": rule.name,
                "kind": rule.kind,
                "keep_local": rule.keep_local,
            })).collect::<Vec<_>>()}),
        )
        .await;
    Ok(Json(view(&body)))
}

#[derive(Deserialize)]
pub struct PrivacyTest {
    text: String,
    settings: PrivacySettings,
}

impl Validate for PrivacyTest {
    fn validate(&mut self, checks: &mut Checks) {
        checks.length("text", &self.text, 1, 5000);
        self.settings.validate(checks);
    }
}

async fn test_privacy(
    State(state): State<AppState>,
    caller: Caller,
    Valid(body): Valid<PrivacyTest>,
) -> ApiResult<Json<Value>> {
    caller.check_admin(&state).await?;
    let rules = &body.settings.rules;
    let finder = if rules.is_empty() {
        None
    } else {
        Some(rules_finder(rules).map_err(ApiError::unprocessable)?)
    };
    let custom = CustomFinder::Only(finder);
    let matches = find_personal_data(
        &body.text,
        &FindOptions {
            custom: custom.clone(),
            entities: true,
        },
    );
    let mut vault = RedactionVault::new(&[], custom, &[]);
    vault.reserve([body.text.as_str()]);
    let redacted = vault.redact(&body.text, false);
    let keep_local: std::collections::HashSet<String> =
        body.settings.never_cloud_types().into_iter().collect();
    let mut keeps: Vec<String> = matches
        .iter()
        .map(|m| m.kind.clone())
        .filter(|kind| keep_local.contains(kind))
        .collect();
    keeps.sort();
    keeps.dedup();
    Ok(Json(json!({
        "redacted": redacted,
        "matches": matches.iter().map(|m| json!({
            "type": m.kind, "label": m.label, "value": m.value,
        })).collect::<Vec<_>>(),
        "keeps_local": keeps,
    })))
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v1/veilgate/privacy/redaction",
            get(get_redaction).put(save_redaction),
        )
        .route("/v1/veilgate/privacy", get(get_privacy).put(save_privacy))
        .route("/v1/veilgate/privacy/test", post(test_privacy))
}
