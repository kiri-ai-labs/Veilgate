use std::net::IpAddr;

use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use regex::Regex;
use serde::Deserialize;
use serde_json::{Value, json};
use veilgate_services::auth::SESSION_PREFIX;
use veilgate_services::oidc::{CALLBACK_PATH, OidcSettings, username_from};
use veilgate_store::repo::users::UserView;
use veilgate_store::{Store, StoreError};

use super::prompts::session_user;
use crate::error::{ApiError, ApiResult, Checks, FieldError};
use crate::extract::{Caller, Params, Valid, Validate};
use crate::state::AppState;

const AUTH_ATTEMPTS_PER_MINUTE: u64 = 10;
const AVATAR_MAX_BYTES: usize = 200_000;

fn require_store(state: &AppState) -> ApiResult<&Store> {
    state
        .store()
        .ok_or_else(|| ApiError::new(503, "Accounts need a database; set USAGE_DB_PATH"))
}

fn limit_attempts(state: &AppState, caller: &Caller) -> ApiResult<()> {
    if !state.limiter.hit(
        &format!("auth:{}", caller.client),
        AUTH_ATTEMPTS_PER_MINUTE,
        60.0,
    ) {
        return Err(ApiError::new(
            429,
            "Too many attempts; try again in a minute",
        ));
    }
    Ok(())
}

async fn signed_in(state: &AppState, store: &Store, user: UserView) -> ApiResult<Json<Value>> {
    let ttl = state.settings.session_ttl_days * 86400.0;
    let (token, expires_at) = store.create_session(&user.id, ttl).await?;
    Ok(Json(
        json!({"token": token, "expires_at": expires_at, "user": user}),
    ))
}

fn is_local_host(host: &str) -> bool {
    if host == "localhost" || host.ends_with(".localhost") || host.ends_with(".local") {
        return true;
    }
    match host.trim_matches(['[', ']']).parse::<IpAddr>() {
        Ok(IpAddr::V4(a)) => a.is_private() || a.is_loopback() || a.is_link_local(),
        Ok(IpAddr::V6(a)) => {
            a.is_loopback()
                || (a.segments()[0] & 0xfe00) == 0xfc00
                || (a.segments()[0] & 0xffc0) == 0xfe80
        }
        Err(_) => false,
    }
}

fn public_scheme(caller: &Caller, host: &str) -> &'static str {
    let forwarded = caller
        .header("x-forwarded-proto")
        .split(',')
        .next()
        .unwrap_or("")
        .trim();
    let scheme = match forwarded {
        "https" => "https",
        _ => "http",
    };
    if scheme == "http" && !is_local_host(host) {
        "https"
    } else {
        scheme
    }
}

pub fn callback_url(caller: &Caller, settings: &OidcSettings) -> String {
    if !settings.redirect_uri.is_empty() {
        return settings.redirect_uri.clone();
    }
    let netloc = match caller.header("host") {
        "" => "testserver",
        host => host,
    };
    let host = match netloc.rsplit_once(':') {
        Some((name, port)) if port.chars().all(|c| c.is_ascii_digit()) => name,
        _ => netloc,
    };
    format!(
        "{}://{netloc}{}{CALLBACK_PATH}",
        public_scheme(caller, host),
        caller.api_prefix
    )
}

fn dashboard_url(redirect_uri: &str) -> String {
    let base = redirect_uri
        .strip_suffix(CALLBACK_PATH)
        .unwrap_or(redirect_uri);
    let base = base.strip_suffix("/api").unwrap_or(base);
    format!("{base}/")
}

fn redirect(location: &str) -> Response {
    (
        StatusCode::FOUND,
        [(header::LOCATION, location.to_string())],
    )
        .into_response()
}

fn quote(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'_' | b'.' | b'-' | b'~' | b'/' => {
                out.push(byte as char)
            }
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

fn urlencode(pairs: &[(&str, &str)]) -> String {
    url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(pairs)
        .finish()
}

fn sso_failed(redirect_uri: &str, message: &str) -> Response {
    tracing::info!("Single sign-on failed: {message}");
    redirect(&format!(
        "{}#sso_error={}",
        dashboard_url(redirect_uri),
        quote(message)
    ))
}

#[derive(Deserialize)]
pub struct Credentials {
    username: String,
    password: String,
}

impl Validate for Credentials {
    fn validate(&mut self, checks: &mut Checks) {
        checks.length("username", &self.username, 3, 32);
        let pattern = Regex::new(r"^[A-Za-z0-9_.-]{3,32}$").expect("valid pattern");
        if !pattern.is_match(&self.username) {
            checks.errors_push(FieldError::new(
                &["body", "username"],
                "Value error, Use 3-32 letters, digits, dots, dashes or underscores",
            ));
        }
        checks.length("password", &self.password, 8, 128);
    }
}

#[derive(Deserialize)]
pub struct AvatarUpdate {
    #[serde(default)]
    image: Option<String>,
}

impl Validate for AvatarUpdate {
    fn validate(&mut self, checks: &mut Checks) {
        let Some(value) = &self.image else {
            return;
        };
        checks.length("image", value, 0, 300_000);
        if let Err(message) = check_image(value) {
            checks.errors_push(FieldError::new(
                &["body", "image"],
                format!("Value error, {message}"),
            ));
        }
    }
}

fn check_image(value: &str) -> Result<(), &'static str> {
    let (header, payload) = value.split_once(',').unwrap_or((value, ""));
    let mime = header
        .strip_prefix("data:")
        .unwrap_or(header)
        .strip_suffix(";base64")
        .unwrap_or_else(|| header.strip_prefix("data:").unwrap_or(header));
    if !header.starts_with("data:") || !header.ends_with(";base64") {
        return Err("Send the image as a base64 data URL");
    }
    let magic: &[u8] = match mime {
        "image/png" => b"\x89PNG\r\n\x1a\n",
        "image/jpeg" => b"\xff\xd8\xff",
        "image/webp" => b"RIFF",
        _ => return Err("Use a PNG, JPEG or WebP image"),
    };
    let data = STANDARD
        .decode(payload)
        .map_err(|_| "The image data is not valid base64")?;
    if data.len() > AVATAR_MAX_BYTES {
        return Err("The image is too large");
    }
    if !data.starts_with(magic) || (mime == "image/webp" && data.get(8..12) != Some(b"WEBP")) {
        return Err("The file is not a valid image");
    }
    Ok(())
}

#[derive(Deserialize)]
pub struct DeletionConfirmation {
    #[serde(default)]
    password: String,
    #[serde(default)]
    username: String,
}

impl Validate for DeletionConfirmation {
    fn validate(&mut self, checks: &mut Checks) {
        checks.length("password", &self.password, 0, 128);
        checks.length("username", &self.username, 0, 32);
    }
}

#[derive(Deserialize)]
pub struct PasswordChange {
    #[serde(default)]
    current_password: String,
    new_password: String,
}

impl Validate for PasswordChange {
    fn validate(&mut self, checks: &mut Checks) {
        checks.length("current_password", &self.current_password, 0, 128);
        checks.length("new_password", &self.new_password, 8, 128);
    }
}

#[derive(Deserialize)]
pub struct LinkCompletion {
    code: String,
}

impl Validate for LinkCompletion {
    fn validate(&mut self, checks: &mut Checks) {
        checks.length("code", &self.code, 1, 100);
    }
}

async fn auth_status(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let Some(store) = state.store() else {
        return Ok(Json(json!({
            "accounts_enabled": false,
            "has_users": false,
            "registration_open": false,
            "sso": Value::Null,
        })));
    };
    let has_users = store.has_users().await?;
    let sso = state.oidc_settings().await;
    Ok(Json(json!({
        "accounts_enabled": true,
        "has_users": has_users,
        "registration_open": state.registration_allowed().await || !has_users,
        "sso": if sso.ready() {
            json!({"label": sso.button_label, "provider": sso.provider()})
        } else {
            Value::Null
        },
    })))
}

async fn oidc_start(
    State(state): State<AppState>,
    caller: Caller,
    params: Params,
) -> ApiResult<Response> {
    require_store(&state)?;
    limit_attempts(&state, &caller)?;
    let settings = state.oidc_settings().await;
    let redirect_uri = callback_url(&caller, &settings);
    if !settings.ready() {
        return Ok(sso_failed(&redirect_uri, "Single sign-on is not set up"));
    }
    let browser = params.text("browser");
    let valid_browser = Regex::new(r"^[A-Za-z0-9_-]{16,64}$").expect("valid pattern");
    if !valid_browser.is_match(&browser) {
        return Ok(sso_failed(
            &redirect_uri,
            "Start signing in from the sign-in page",
        ));
    }
    let link = params.text("link");
    let mut link_user = String::new();
    if !link.is_empty() {
        link_user = state.oidc.redeem_link_ticket(&link).unwrap_or_default();
        if link_user.is_empty() {
            return Ok(sso_failed(
                &redirect_uri,
                "The link request expired; try again",
            ));
        }
    }
    match state
        .oidc
        .authorization_url(&settings, &redirect_uri, &browser, &link_user)
        .await
    {
        Ok(target) => Ok(redirect(&target)),
        Err(error) => Ok(sso_failed(&redirect_uri, &error.to_string())),
    }
}

async fn oidc_callback(
    State(state): State<AppState>,
    caller: Caller,
    params: Params,
) -> ApiResult<Response> {
    let store = require_store(&state)?;
    let settings = state.oidc_settings().await;
    let code = params.text("code");
    let oauth_state = params.text("state");
    let error = params.text("error");
    let redirect_uri = state
        .oidc
        .take_redirect_uri(&oauth_state)
        .unwrap_or_else(|| callback_url(&caller, &settings));
    let browser = state.oidc.browser_for(&oauth_state);
    let link_user = state.oidc.link_user_for(&oauth_state);
    if !error.is_empty() {
        let description = params.text("error_description");
        let message = if description.is_empty() {
            error
        } else {
            description
        };
        return Ok(sso_failed(&redirect_uri, &message));
    }
    if !settings.ready() {
        return Ok(sso_failed(&redirect_uri, "Single sign-on is not set up"));
    }
    if !link_user.is_empty() {
        let identity = match state.oidc.finish(&settings, &code, &oauth_state).await {
            Ok(identity) => identity,
            Err(error) => return Ok(sso_failed(&redirect_uri, &error.to_string())),
        };
        let result = state.oidc.store_link_result(&link_user, identity);
        let fragment = urlencode(&[("sso_link", &result), ("browser", &browser)]);
        return Ok(redirect(&format!(
            "{}#{fragment}",
            dashboard_url(&redirect_uri)
        )));
    }
    let identity = match state.oidc.finish(&settings, &code, &oauth_state).await {
        Ok(identity) => identity,
        Err(error) => return Ok(sso_failed(&redirect_uri, &error.to_string())),
    };
    let user = match store
        .sso_user(
            &identity.subject,
            identity.email.as_deref(),
            &username_from(&identity.name_hint),
            settings.auto_create,
        )
        .await
    {
        Ok(user) => user,
        Err(StoreError::AccountDisabled(_)) => {
            return Ok(sso_failed(
                &redirect_uri,
                "This account is disabled; ask an administrator",
            ));
        }
        Err(other) => return Err(other.into()),
    };
    let Some(user) = user else {
        return Ok(sso_failed(
            &redirect_uri,
            "No account here is linked to your sign-in; ask an administrator",
        ));
    };
    if user.last_login_at == Some(user.created_at) {
        store
            .append_audit(
                "account_created",
                None,
                &json!({
                    "actor": user.id,
                    "user_id": user.id,
                    "is_admin": user.is_admin,
                    "sso": true,
                }),
            )
            .await?;
    }
    let ttl = state.settings.session_ttl_days * 86400.0;
    let (token, _) = store.create_session(&user.id, ttl).await?;
    let fragment = urlencode(&[("sso", &token), ("browser", &browser)]);
    Ok(redirect(&format!(
        "{}#{fragment}",
        dashboard_url(&redirect_uri)
    )))
}

async fn oidc_link_ticket(State(state): State<AppState>, caller: Caller) -> ApiResult<Json<Value>> {
    let (_, user) = session_user(&state, &caller).await?;
    if !state.oidc_settings().await.ready() {
        return Err(ApiError::new(409, "Single sign-on is not set up"));
    }
    Ok(Json(
        json!({"ticket": state.oidc.issue_link_ticket(&user.id)}),
    ))
}

async fn oidc_link_complete(
    State(state): State<AppState>,
    caller: Caller,
    Valid(body): Valid<LinkCompletion>,
) -> ApiResult<Json<Value>> {
    let (store, user) = session_user(&state, &caller).await?;
    let Some(identity) = state.oidc.redeem_link_result(&body.code, &user.id) else {
        return Err(ApiError::new(400, "The link request expired; try again"));
    };
    let updated = match store
        .link_sso(&user.id, &identity.subject, identity.email.as_deref())
        .await
    {
        Ok(updated) => updated,
        Err(StoreError::IdentityTaken(name)) => {
            return Err(ApiError::new(
                409,
                format!(
                    "This sign-in already belongs to the account '{name}'. Delete that \
                     account (or unlink it there) first."
                ),
            ));
        }
        Err(other) => return Err(other.into()),
    };
    caller
        .audit(&state, "sso_linked", json!({"user_id": user.id}))
        .await;
    Ok(Json(json!(updated)))
}

async fn unlink_sso(State(state): State<AppState>, caller: Caller) -> ApiResult<Json<Value>> {
    let (store, user) = session_user(&state, &caller).await?;
    if !user.has_password {
        return Err(ApiError::new(
            409,
            "Set a password first, or you could no longer sign in",
        ));
    }
    let updated = store.unlink_sso(&user.id).await?;
    caller
        .audit(&state, "sso_unlinked", json!({"user_id": user.id}))
        .await;
    Ok(Json(json!(updated)))
}

async fn register(
    State(state): State<AppState>,
    caller: Caller,
    Valid(body): Valid<Credentials>,
) -> ApiResult<(StatusCode, Json<Value>)> {
    let store = require_store(&state)?;
    limit_attempts(&state, &caller)?;
    if !state.registration_allowed().await && store.has_users().await? {
        return Err(ApiError::new(403, "Sign-up is closed"));
    }
    let user = match store.create_user(&body.username, &body.password).await {
        Ok(user) => user,
        Err(StoreError::UsernameTaken(_)) => {
            return Err(ApiError::new(409, "That username is taken"));
        }
        Err(other) => return Err(other.into()),
    };
    store
        .append_audit(
            "account_created",
            None,
            &json!({"actor": user.id, "user_id": user.id, "is_admin": user.is_admin}),
        )
        .await?;
    Ok((StatusCode::CREATED, signed_in(&state, store, user).await?))
}

async fn login(
    State(state): State<AppState>,
    caller: Caller,
    Valid(body): Valid<Credentials>,
) -> ApiResult<Json<Value>> {
    let store = require_store(&state)?;
    limit_attempts(&state, &caller)?;
    let user = match store.verify_login(&body.username, &body.password).await {
        Ok(user) => user,
        Err(StoreError::AccountDisabled(_)) => {
            return Err(ApiError::new(
                403,
                "This account is disabled; ask an administrator",
            ));
        }
        Err(other) => return Err(other.into()),
    };
    match user {
        Some(user) => signed_in(&state, store, user).await,
        None => Err(ApiError::new(401, "Wrong username or password")),
    }
}

async fn logout(State(state): State<AppState>, caller: Caller) -> ApiResult<StatusCode> {
    if let Some(store) = state.store()
        && caller.presented.starts_with(SESSION_PREFIX)
    {
        store.delete_session(&caller.presented).await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn current_user(State(state): State<AppState>, caller: Caller) -> ApiResult<Json<Value>> {
    let (_, user) = session_user(&state, &caller).await?;
    Ok(Json(json!(user)))
}

async fn update_avatar(
    State(state): State<AppState>,
    caller: Caller,
    Valid(body): Valid<AvatarUpdate>,
) -> ApiResult<Json<Value>> {
    let (store, user) = session_user(&state, &caller).await?;
    match store.set_avatar(&user.id, body.image.as_deref()).await? {
        Some(updated) => Ok(Json(json!(updated))),
        None => Err(ApiError::new(401, "Not signed in")),
    }
}

async fn change_password(
    State(state): State<AppState>,
    caller: Caller,
    Valid(body): Valid<PasswordChange>,
) -> ApiResult<StatusCode> {
    require_store(&state)?;
    limit_attempts(&state, &caller)?;
    let (store, user) = session_user(&state, &caller).await?;
    if user.has_password
        && store
            .verify_login(&user.username, &body.current_password)
            .await?
            .is_none()
    {
        return Err(ApiError::new(403, "The current password is wrong"));
    }
    store
        .change_password(&user.id, &body.new_password, Some(&caller.presented))
        .await?;
    caller
        .audit(&state, "password_changed", json!({"user_id": user.id}))
        .await;
    Ok(StatusCode::NO_CONTENT)
}

async fn delete_account(
    State(state): State<AppState>,
    caller: Caller,
    Valid(body): Valid<DeletionConfirmation>,
) -> ApiResult<StatusCode> {
    require_store(&state)?;
    limit_attempts(&state, &caller)?;
    let (store, user) = session_user(&state, &caller).await?;
    if !user.has_password {
        if body.username.to_lowercase() != user.username.to_lowercase() {
            return Err(ApiError::new(403, "Type your username to confirm"));
        }
    } else if store
        .verify_login(&user.username, &body.password)
        .await?
        .is_none()
    {
        return Err(ApiError::new(403, "Wrong password"));
    }
    caller
        .audit(&state, "account_deleted", json!({"user_id": user.id}))
        .await;
    store.delete_user(&user.id).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/veilgate/auth/status", get(auth_status))
        .route("/v1/veilgate/auth/oidc/start", get(oidc_start))
        .route("/v1/veilgate/auth/oidc/callback", get(oidc_callback))
        .route("/v1/veilgate/auth/oidc/link", post(oidc_link_ticket))
        .route(
            "/v1/veilgate/auth/oidc/link/complete",
            post(oidc_link_complete),
        )
        .route("/v1/veilgate/auth/me/sso", delete(unlink_sso))
        .route("/v1/veilgate/auth/register", post(register))
        .route("/v1/veilgate/auth/login", post(login))
        .route("/v1/veilgate/auth/logout", post(logout))
        .route(
            "/v1/veilgate/auth/me",
            get(current_user).delete(delete_account),
        )
        .route("/v1/veilgate/auth/me/avatar", put(update_avatar))
        .route("/v1/veilgate/auth/me/password", put(change_password))
}
