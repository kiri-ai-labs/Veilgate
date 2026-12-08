use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use rand::RngCore;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use veilgate_services::oidc::{OIDC_SETTING, OidcError, OidcSettings};
use veilgate_store::repo::users::UserChanges;
use veilgate_store::{Store, StoreError};

use super::auth::callback_url;
use crate::error::{ApiError, ApiResult, Checks};
use crate::extract::{Caller, Valid, Validate};
use crate::state::{AppState, GATEWAY_SETTING};

fn require_store(state: &AppState) -> ApiResult<&Store> {
    state
        .store()
        .ok_or_else(|| ApiError::new(503, "Accounts need a database; set USAGE_DB_PATH"))
}

async fn admin<'a>(state: &'a AppState, caller: &Caller) -> ApiResult<&'a Store> {
    caller.check_admin(state).await?;
    require_store(state)
}

async fn not_self(state: &AppState, caller: &Caller, user_id: &str) -> ApiResult<()> {
    if let Some(principal) = caller.identify(state).await
        && principal.user_id.as_deref() == Some(user_id)
    {
        return Err(ApiError::new(
            400,
            "Use the Account page to change your own account",
        ));
    }
    Ok(())
}

async fn list_users(State(state): State<AppState>, caller: Caller) -> ApiResult<Json<Value>> {
    let store = admin(&state, &caller).await?;
    Ok(Json(json!({"data": store.list_users().await?})))
}

#[derive(Deserialize)]
#[serde(transparent)]
pub struct UserUpdate(Map<String, Value>);

impl Validate for UserUpdate {
    fn validate(&mut self, checks: &mut Checks) {
        for field in ["is_admin", "disabled"] {
            if self
                .0
                .get(field)
                .is_some_and(|v| !v.is_boolean() && !v.is_null())
            {
                checks.fail(field, "Input should be a valid boolean");
            }
        }
        match self.0.get("monthly_budget_usd") {
            None | Some(Value::Null) => {}
            Some(Value::Number(n)) => {
                checks.range(
                    "monthly_budget_usd",
                    n.as_f64().unwrap_or(f64::NAN),
                    0.0,
                    1_000_000.0,
                );
            }
            Some(_) => checks.fail("monthly_budget_usd", "Input should be a valid number"),
        }
    }
}

async fn update_user(
    State(state): State<AppState>,
    caller: Caller,
    Path(user_id): Path<String>,
    Valid(body): Valid<UserUpdate>,
) -> ApiResult<Json<Value>> {
    let store = admin(&state, &caller).await?;
    let mut changes = UserChanges::default();
    let mut audit = Map::new();
    audit.insert("user_id".into(), json!(user_id));
    if let Some(value) = body.0.get("is_admin") {
        changes.is_admin = value.as_bool();
        audit.insert("is_admin".into(), value.clone());
    }
    if let Some(value) = body.0.get("disabled") {
        changes.disabled = value.as_bool();
        audit.insert("disabled".into(), value.clone());
    }
    if let Some(value) = body.0.get("monthly_budget_usd") {
        changes.monthly_budget_usd = Some(value.as_f64());
        audit.insert("monthly_budget_usd".into(), value.clone());
    }
    if changes.is_admin.is_some() || changes.disabled.is_some() {
        not_self(&state, &caller, &user_id).await?;
    }
    let user = match store.update_user(&user_id, &changes).await {
        Ok(user) => user,
        Err(StoreError::UnknownUser(_)) => return Err(ApiError::not_found("Unknown account")),
        Err(StoreError::LastAdministrator(_)) => {
            return Err(ApiError::new(
                409,
                "The gateway needs at least one active administrator",
            ));
        }
        Err(other) => return Err(other.into()),
    };
    caller.audit_map(&state, "account_updated", audit).await;
    Ok(Json(json!(user)))
}

async fn reset_password(
    State(state): State<AppState>,
    caller: Caller,
    Path(user_id): Path<String>,
) -> ApiResult<Json<Value>> {
    let store = admin(&state, &caller).await?;
    not_self(&state, &caller, &user_id).await?;
    if store.get_user(&user_id).await?.is_none() {
        return Err(ApiError::not_found("Unknown account"));
    }
    let mut bytes = [0u8; 12];
    rand::rng().fill_bytes(&mut bytes);
    let password = base64::Engine::encode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, bytes);
    store.change_password(&user_id, &password, None).await?;
    caller
        .audit(&state, "password_reset", json!({"user_id": user_id}))
        .await;
    Ok(Json(json!({"password": password})))
}

async fn delete_user(
    State(state): State<AppState>,
    caller: Caller,
    Path(user_id): Path<String>,
) -> ApiResult<StatusCode> {
    let store = admin(&state, &caller).await?;
    not_self(&state, &caller, &user_id).await?;
    if !store.delete_user(&user_id).await? {
        return Err(ApiError::not_found("Unknown account"));
    }
    caller
        .audit(&state, "account_deleted", json!({"user_id": user_id}))
        .await;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct GatewaySettings {
    allow_registration: bool,
}

impl Validate for GatewaySettings {
    fn validate(&mut self, _: &mut Checks) {}
}

async fn get_gateway_settings(
    State(state): State<AppState>,
    caller: Caller,
) -> ApiResult<Json<Value>> {
    admin(&state, &caller).await?;
    Ok(Json(
        json!({"allow_registration": state.registration_allowed().await}),
    ))
}

async fn save_gateway_settings(
    State(state): State<AppState>,
    caller: Caller,
    Valid(body): Valid<GatewaySettings>,
) -> ApiResult<Json<Value>> {
    let store = admin(&state, &caller).await?;
    let mut saved = crate::state::object(state.load_setting(GATEWAY_SETTING).await);
    saved.insert("allow_registration".into(), json!(body.allow_registration));
    store
        .save_setting(GATEWAY_SETTING, &Value::Object(saved))
        .await?;
    caller
        .audit(
            &state,
            "settings_updated",
            json!({"allow_registration": body.allow_registration}),
        )
        .await;
    Ok(Json(json!({"allow_registration": body.allow_registration})))
}

fn sso_view(caller: &Caller, settings: &OidcSettings) -> Value {
    let mut view = settings.public_view();
    view["callback_url"] = json!(callback_url(caller, settings));
    view["provider"] = json!(settings.provider());
    view
}

async fn get_sso(State(state): State<AppState>, caller: Caller) -> ApiResult<Json<Value>> {
    admin(&state, &caller).await?;
    Ok(Json(sso_view(&caller, &state.oidc_settings().await)))
}

#[derive(Deserialize)]
#[serde(transparent)]
pub struct SsoUpdate(Map<String, Value>);

impl Validate for SsoUpdate {
    fn validate(&mut self, checks: &mut Checks) {
        for field in ["enabled", "auto_create", "clear_client_secret"] {
            if self
                .0
                .get(field)
                .is_some_and(|v| !v.is_boolean() && !v.is_null())
            {
                checks.fail(field, "Input should be a valid boolean");
            }
        }
        for field in [
            "issuer",
            "client_id",
            "client_secret",
            "button_label",
            "redirect_uri",
        ] {
            if self
                .0
                .get(field)
                .is_some_and(|v| !v.is_string() && !v.is_null())
            {
                checks.fail(field, "Input should be a valid string");
            }
        }
    }
}

const SSO_FIELDS: [&str; 8] = [
    "enabled",
    "issuer",
    "client_id",
    "client_secret",
    "button_label",
    "auto_create",
    "allowed_domains",
    "redirect_uri",
];

async fn merged(
    state: &AppState,
    body: &SsoUpdate,
    enabled: Option<bool>,
) -> ApiResult<OidcSettings> {
    let current = state.oidc_settings().await;
    let mut data = current.dump();
    let mut changes: Map<String, Value> = body
        .0
        .iter()
        .filter(|(key, _)| SSO_FIELDS.contains(&key.as_str()))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    if let Some(enabled) = enabled {
        changes.insert("enabled".into(), json!(enabled));
    }
    let given_secret = changes
        .get("client_secret")
        .is_some_and(crate::state::truthy);
    if !given_secret {
        let clear = body
            .0
            .get("clear_client_secret")
            .is_some_and(crate::state::truthy);
        let secret = if clear {
            String::new()
        } else {
            current.client_secret.clone()
        };
        changes.insert("client_secret".into(), json!(secret));
    }
    data.extend(changes);
    let settings =
        OidcSettings::from_value(&Value::Object(data)).map_err(ApiError::unprocessable)?;
    if settings.enabled && (settings.issuer.is_empty() || settings.client_id.is_empty()) {
        return Err(ApiError::unprocessable(
            "Single sign-on needs an issuer URL and a client ID",
        ));
    }
    Ok(settings)
}

async fn save_sso(
    State(state): State<AppState>,
    caller: Caller,
    Valid(body): Valid<SsoUpdate>,
) -> ApiResult<Json<Value>> {
    let store = admin(&state, &caller).await?;
    let settings = merged(&state, &body, None).await?;
    store
        .save_setting(OIDC_SETTING, &settings.sealed(&state.secret_box))
        .await?;
    caller
        .audit(
            &state,
            "sso_updated",
            json!({
                "enabled": settings.enabled,
                "issuer": settings.issuer,
                "auto_create": settings.auto_create,
            }),
        )
        .await;
    Ok(Json(sso_view(&caller, &settings)))
}

async fn test_sso(
    State(state): State<AppState>,
    caller: Caller,
    Valid(body): Valid<SsoUpdate>,
) -> ApiResult<Json<Value>> {
    admin(&state, &caller).await?;
    let settings = merged(&state, &body, Some(false)).await?;
    if settings.issuer.is_empty() {
        return Err(ApiError::unprocessable("Enter the issuer URL"));
    }
    match state.oidc.discover(&settings.issuer, true).await {
        Ok(document) => Ok(Json(json!({
            "ok": true,
            "message": "Found the provider",
            "authorization_endpoint": document["authorization_endpoint"],
        }))),
        Err(OidcError(message)) => Ok(Json(json!({"ok": false, "message": message}))),
    }
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/veilgate/users", get(list_users))
        .route(
            "/v1/veilgate/users/{user_id}",
            axum::routing::patch(update_user).delete(delete_user),
        )
        .route(
            "/v1/veilgate/users/{user_id}/reset-password",
            post(reset_password),
        )
        .route(
            "/v1/veilgate/settings",
            get(get_gateway_settings).put(save_gateway_settings),
        )
        .route("/v1/veilgate/sso", get(get_sso).put(save_sso))
        .route("/v1/veilgate/sso/test", post(test_sso))
}
