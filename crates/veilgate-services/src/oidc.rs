use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use indexmap::IndexMap;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use veilgate_core::id::random_base64url;
use veilgate_store::SecretBox;
use veilgate_tools::http_tool::value_text;

pub const OIDC_SETTING: &str = "oidc";
pub const GOOGLE_ISSUER: &str = "https://accounts.google.com";
pub const CALLBACK_PATH: &str = "/v1/veilgate/auth/oidc/callback";
pub const PENDING_TTL_SECONDS: f64 = 600.0;
pub const LINK_TTL_SECONDS: f64 = 300.0;
const MAX_PENDING: usize = 1000;
const DISCOVERY_TTL_SECONDS: f64 = 3600.0;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct OidcError(pub String);

fn fail<T>(message: impl Into<String>) -> Result<T, OidcError> {
    Err(OidcError(message.into()))
}

fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

fn default_label() -> String {
    "Sign in with SSO".into()
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OidcSettings {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub issuer: String,
    #[serde(default)]
    pub client_id: String,
    #[serde(default)]
    pub client_secret: String,
    #[serde(default = "default_label")]
    pub button_label: String,
    #[serde(default = "default_true")]
    pub auto_create: bool,
    #[serde(default)]
    pub allowed_domains: Vec<String>,
    #[serde(default)]
    pub redirect_uri: String,
}

impl Default for OidcSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            issuer: String::new(),
            client_id: String::new(),
            client_secret: String::new(),
            button_label: default_label(),
            auto_create: true,
            allowed_domains: Vec::new(),
            redirect_uri: String::new(),
        }
    }
}

fn check_url(value: &str) -> Result<String, String> {
    let value = value.trim().trim_end_matches('/').to_string();
    if !value.is_empty() {
        let pattern = Regex::new(r"^https?://[^\s/]+").expect("valid regex");
        if !pattern.is_match(&value) {
            return Err("Use a full http(s):// URL".into());
        }
    }
    Ok(value)
}

impl OidcSettings {
    pub fn from_value(data: &Value) -> Result<Self, String> {
        let mut settings: Self = serde_json::from_value(data.clone()).map_err(|e| e.to_string())?;
        let limits = [
            ("issuer", settings.issuer.chars().count(), 300),
            ("client_id", settings.client_id.chars().count(), 300),
            (
                "client_secret",
                settings.client_secret.chars().count(),
                2000,
            ),
            ("button_label", settings.button_label.chars().count(), 40),
            ("redirect_uri", settings.redirect_uri.chars().count(), 500),
            ("allowed_domains", settings.allowed_domains.len(), 50),
        ];
        for (field, length, max) in limits {
            if length > max {
                return Err(format!("{field}: too long (at most {max})"));
            }
        }
        settings.issuer = check_url(&settings.issuer)?;
        settings.redirect_uri = check_url(&settings.redirect_uri)?;
        settings.allowed_domains = settings
            .allowed_domains
            .iter()
            .map(|d| d.trim().to_lowercase().trim_start_matches('@').to_string())
            .filter(|d| !d.is_empty())
            .collect();
        Ok(settings)
    }

    pub fn provider(&self) -> &'static str {
        if self.issuer == GOOGLE_ISSUER {
            "google"
        } else {
            "oidc"
        }
    }

    pub fn ready(&self) -> bool {
        self.enabled && !self.issuer.is_empty() && !self.client_id.is_empty()
    }

    pub fn dump(&self) -> Map<String, Value> {
        match serde_json::to_value(self) {
            Ok(Value::Object(map)) => map,
            _ => Map::new(),
        }
    }

    pub fn sealed(&self, sealer: &SecretBox) -> Value {
        let mut map = self.dump();
        map.insert(
            "client_secret".into(),
            json!(sealer.seal(&self.client_secret)),
        );
        Value::Object(map)
    }

    pub fn unsealed(data: &Value, sealer: &SecretBox) -> Result<Self, String> {
        let mut settings = Self::from_value(data)?;
        settings.client_secret = sealer.open(&settings.client_secret);
        Ok(settings)
    }

    pub fn public_view(&self) -> Value {
        let mut map = self.dump();
        map.insert("client_secret".into(), json!(""));
        map.insert(
            "client_secret_set".into(),
            json!(!self.client_secret.is_empty()),
        );
        Value::Object(map)
    }
}

#[derive(Debug, Clone)]
struct Pending {
    verifier: String,
    nonce: String,
    redirect_uri: String,
    expires_at: f64,
    browser: String,
    link_user: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub subject: String,
    pub email: Option<String>,
    pub name_hint: String,
}

fn claims_of(id_token: &str) -> Result<Map<String, Value>, OidcError> {
    let unreadable = || OidcError("The provider returned an unreadable ID token".into());
    let payload = id_token.split('.').nth(1).ok_or_else(unreadable)?;
    let cleaned: String = payload
        .trim_end_matches('=')
        .chars()
        .map(|c| match c {
            '+' => '-',
            '/' => '_',
            other => other,
        })
        .collect();
    let bytes = URL_SAFE_NO_PAD.decode(cleaned).map_err(|_| unreadable())?;
    match serde_json::from_slice::<Value>(&bytes) {
        Ok(Value::Object(map)) => Ok(map),
        _ => Err(unreadable()),
    }
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

#[derive(Default)]
struct State {
    pending: IndexMap<String, Pending>,
    discovery: HashMap<String, (f64, Value)>,
    link_tickets: HashMap<String, (String, f64)>,
    link_results: HashMap<String, (String, Identity, f64)>,
}

pub struct OidcClient {
    http: reqwest::Client,
    state: Mutex<State>,
}

impl Default for OidcClient {
    fn default() -> Self {
        Self::new()
    }
}

impl OidcClient {
    pub fn new() -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .unwrap_or_default();
        Self::with_client(http)
    }

    pub fn with_client(http: reqwest::Client) -> Self {
        Self {
            http,
            state: Mutex::new(State::default()),
        }
    }

    pub async fn discover(&self, issuer: &str, fresh: bool) -> Result<Value, OidcError> {
        if !fresh
            && let Some((expires, document)) = locked(&self.state).discovery.get(issuer)
            && *expires > now()
        {
            return Ok(document.clone());
        }
        let url = format!(
            "{}/.well-known/openid-configuration",
            issuer.trim_end_matches('/')
        );
        let cannot = || OidcError(format!("Cannot read the provider's configuration at {url}"));
        let response = self.http.get(&url).send().await.map_err(|_| cannot())?;
        let response = response.error_for_status().map_err(|_| cannot())?;
        let document: Value = response.json().await.map_err(|_| cannot())?;
        let text = |key: &str| document.get(key).filter(|v| truthy(v)).cloned();
        if !document.is_object() || text("authorization_endpoint").is_none() {
            return fail("The issuer URL does not point to an OpenID provider");
        }
        let named = document.get("issuer").map(value_text).unwrap_or_default();
        if named.trim_end_matches('/') != issuer.trim_end_matches('/') {
            let shown = document
                .get("issuer")
                .map_or("None".to_string(), |v| match v {
                    Value::String(s) => format!("'{s}'"),
                    other => value_text(other),
                });
            return fail(format!("The provider calls itself {shown}, not '{issuer}'"));
        }
        if text("token_endpoint").is_none() {
            return fail("The provider has no token endpoint");
        }
        locked(&self.state).discovery.insert(
            issuer.to_string(),
            (now() + DISCOVERY_TTL_SECONDS, document.clone()),
        );
        Ok(document)
    }

    pub async fn authorization_url(
        &self,
        settings: &OidcSettings,
        redirect_uri: &str,
        browser: &str,
        link_user: &str,
    ) -> Result<String, OidcError> {
        let document = self.discover(&settings.issuer, false).await?;
        let moment = now();
        let (state_value, nonce, verifier) = (
            random_base64url(32),
            random_base64url(32),
            random_base64url(32),
        );
        {
            let mut state = locked(&self.state);
            state.pending.retain(|_, p| p.expires_at > moment);
            while state.pending.len() >= MAX_PENDING {
                state.pending.shift_remove_index(0);
            }
            state.pending.insert(
                state_value.clone(),
                Pending {
                    verifier: verifier.clone(),
                    nonce: nonce.clone(),
                    redirect_uri: redirect_uri.to_string(),
                    expires_at: moment + PENDING_TTL_SECONDS,
                    browser: browser.to_string(),
                    link_user: link_user.to_string(),
                },
            );
        }
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        let mut query = url::form_urlencoded::Serializer::new(String::new());
        for (key, value) in [
            ("response_type", "code"),
            ("client_id", settings.client_id.as_str()),
            ("redirect_uri", redirect_uri),
            ("scope", "openid email profile"),
            ("state", state_value.as_str()),
            ("nonce", nonce.as_str()),
            ("code_challenge", challenge.as_str()),
            ("code_challenge_method", "S256"),
        ] {
            query.append_pair(key, value);
        }
        let endpoint = document["authorization_endpoint"].as_str().unwrap_or("");
        let joiner = if endpoint.contains('?') { '&' } else { '?' };
        Ok(format!("{endpoint}{joiner}{}", query.finish()))
    }

    pub fn take_redirect_uri(&self, state: &str) -> Option<String> {
        locked(&self.state)
            .pending
            .get(state)
            .map(|p| p.redirect_uri.clone())
    }

    pub fn browser_for(&self, state: &str) -> String {
        locked(&self.state)
            .pending
            .get(state)
            .map(|p| p.browser.clone())
            .unwrap_or_default()
    }

    pub fn link_user_for(&self, state: &str) -> String {
        locked(&self.state)
            .pending
            .get(state)
            .map(|p| p.link_user.clone())
            .unwrap_or_default()
    }

    pub fn issue_link_ticket(&self, user_id: &str) -> String {
        let moment = now();
        let mut state = locked(&self.state);
        state.link_tickets.retain(|_, v| v.1 > moment);
        let ticket = random_base64url(24);
        state.link_tickets.insert(
            ticket.clone(),
            (user_id.to_string(), moment + LINK_TTL_SECONDS),
        );
        ticket
    }

    pub fn redeem_link_ticket(&self, ticket: &str) -> Option<String> {
        let (user_id, expires_at) = locked(&self.state).link_tickets.remove(ticket)?;
        (expires_at > now()).then_some(user_id)
    }

    pub fn store_link_result(&self, user_id: &str, identity: Identity) -> String {
        let moment = now();
        let mut state = locked(&self.state);
        state.link_results.retain(|_, v| v.2 > moment);
        let code = random_base64url(24);
        state.link_results.insert(
            code.clone(),
            (user_id.to_string(), identity, moment + LINK_TTL_SECONDS),
        );
        code
    }

    pub fn redeem_link_result(&self, code: &str, user_id: &str) -> Option<Identity> {
        let mut state = locked(&self.state);
        let valid = state
            .link_results
            .get(code)
            .is_some_and(|(owner, _, expires)| *expires > now() && owner == user_id);
        if !valid {
            return None;
        }
        state
            .link_results
            .remove(code)
            .map(|(_, identity, _)| identity)
    }

    pub async fn finish(
        &self,
        settings: &OidcSettings,
        code: &str,
        state: &str,
    ) -> Result<Identity, OidcError> {
        let pending = locked(&self.state).pending.shift_remove(state);
        let Some(pending) = pending.filter(|p| p.expires_at > now()) else {
            return fail("This sign-in link expired; try again");
        };
        let document = self.discover(&settings.issuer, false).await?;
        let mut form: Vec<(&str, &str)> = vec![
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", &pending.redirect_uri),
            ("client_id", &settings.client_id),
            ("code_verifier", &pending.verifier),
        ];
        if !settings.client_secret.is_empty() {
            form.push(("client_secret", &settings.client_secret));
        }
        let unreachable = || OidcError("Cannot reach the provider to finish signing in".into());
        let response = self
            .http
            .post(document["token_endpoint"].as_str().unwrap_or(""))
            .header("Accept", "application/json")
            .form(&form)
            .send()
            .await
            .map_err(|_| unreachable())?;
        let status = response.status().as_u16();
        let tokens: Value = response.json().await.map_err(|_| unreachable())?;
        let Some(tokens) = tokens.as_object().filter(|_| status == 200) else {
            let reason = tokens.as_object().and_then(|t| {
                ["error_description", "error"]
                    .iter()
                    .filter_map(|k| t.get(*k))
                    .find(|v| truthy(v))
                    .map(value_text)
            });
            return fail(format!(
                "The provider refused the sign-in{}",
                reason.map(|r| format!(": {r}")).unwrap_or_default()
            ));
        };
        let Some(id_token) = tokens.get("id_token").and_then(Value::as_str) else {
            return fail("The provider did not return an ID token");
        };
        let claims = claims_of(id_token)?;
        let audiences: Vec<Value> = match claims.get("aud") {
            Some(Value::Array(list)) => list.clone(),
            Some(other) => vec![other.clone()],
            None => vec![Value::Null],
        };
        let mut issuer = claims
            .get("iss")
            .map(value_text)
            .unwrap_or_default()
            .trim_end_matches('/')
            .to_string();
        if settings.provider() == "google" && issuer == "accounts.google.com" {
            issuer = GOOGLE_ISSUER.to_string();
        }
        if issuer != settings.issuer.trim_end_matches('/') {
            return fail("The ID token comes from a different issuer");
        }
        if !audiences
            .iter()
            .any(|a| a.as_str() == Some(settings.client_id.as_str()))
        {
            return fail("The ID token was issued for a different application");
        }
        if claims.get("nonce").and_then(Value::as_str) != Some(pending.nonce.as_str()) {
            return fail("The ID token does not belong to this sign-in");
        }
        match claims.get("exp").and_then(Value::as_f64) {
            Some(exp) if exp >= now() - 60.0 => {}
            _ => return fail("The ID token has expired"),
        }
        if !claims.get("sub").is_some_and(truthy) {
            return fail("The ID token does not identify the person");
        }
        let mut email = claims
            .get("email")
            .and_then(Value::as_str)
            .map(str::to_string);
        if email.is_some() && claims.get("email_verified") == Some(&Value::Bool(false)) {
            email = None;
        }
        if !email.as_deref().is_some_and(|e| e.contains('@')) {
            email = None;
        }
        if !settings.allowed_domains.is_empty() {
            let domain = email
                .as_deref()
                .and_then(|e| e.rsplit_once('@'))
                .map(|(_, d)| d.to_lowercase());
            if !domain.is_some_and(|d| settings.allowed_domains.contains(&d)) {
                return fail("Your account's email domain is not allowed to sign in here");
            }
        }
        let candidates = [
            claims
                .get("preferred_username")
                .cloned()
                .unwrap_or(Value::Null),
            email
                .as_deref()
                .map(|e| json!(e.split('@').next().unwrap_or("")))
                .unwrap_or(Value::Null),
            claims.get("name").cloned().unwrap_or(Value::Null),
        ];
        let hint = candidates
            .iter()
            .find(|v| truthy(v))
            .map(value_text)
            .unwrap_or_else(|| "user".into());
        let subject = format!("{}|{}", settings.issuer, value_text(&claims["sub"]));
        Ok(Identity {
            subject,
            email,
            name_hint: hint,
        })
    }
}

pub fn username_from(hint: &str) -> String {
    let local = hint.split('@').next().unwrap_or("");
    let pattern = Regex::new(r"[^A-Za-z0-9_.-]+").expect("valid regex");
    let replaced = pattern.replace_all(local, "-");
    let trimmed = replaced.trim_matches(|c| c == '.' || c == '-' || c == '_');
    let name: String = trimmed.chars().take(28).collect();
    if name.chars().count() >= 3 {
        return name;
    }
    let fallback: String = format!("user-{name}")
        .trim_end_matches('-')
        .chars()
        .take(28)
        .collect();
    if fallback.is_empty() {
        "user".into()
    } else {
        fallback
    }
}
