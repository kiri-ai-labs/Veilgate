use serde::{de::DeserializeOwned, Deserialize, Serialize};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{AbortSignal, Headers, Request, RequestInit, Response};

use crate::util::{
    local_get, local_remove, local_set, random_hex, session_get, session_remove, session_set,
    window,
};

const SESSION_STORAGE: &str = "veilgate-session";
const SSO_BROWSER_STORAGE: &str = "veilgate-sso-browser";
pub const API_URL: &str = "/api";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct User {
    pub id: String,
    pub username: String,
    #[serde(default)]
    pub is_admin: bool,
    #[serde(default)]
    pub avatar: Option<String>,
    #[serde(default)]
    pub sso: bool,
    #[serde(default)]
    pub has_password: bool,
    #[serde(default)]
    pub email: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Session {
    pub token: String,
    pub user: User,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Default)]
pub struct SsoInfo {
    pub label: String,
    #[serde(default)]
    pub provider: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Default)]
pub struct AuthStatus {
    #[serde(default)]
    pub accounts_enabled: bool,
    #[serde(default)]
    pub has_users: bool,
    #[serde(default)]
    pub registration_open: bool,
    #[serde(default)]
    pub sso: Option<SsoInfo>,
}

pub struct Reply {
    pub status: u16,
    pub text: String,
}

impl Reply {
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }

    pub fn json<T: DeserializeOwned>(&self) -> Result<T, String> {
        serde_json::from_str(&self.text).map_err(|e| e.to_string())
    }

    pub fn error(&self) -> String {
        let body: serde_json::Value = serde_json::from_str(&self.text).unwrap_or_default();
        if let Some(detail) = body.get("detail") {
            if let Some(text) = detail.as_str() {
                return text.to_string();
            }
            if let Some(msg) = detail
                .get(0)
                .and_then(|d| d.get("msg"))
                .and_then(|m| m.as_str())
            {
                return msg.trim_start_matches("Value error, ").to_string();
            }
        }
        if let Some(msg) = body.pointer("/error/message").and_then(|m| m.as_str()) {
            return msg.to_string();
        }
        format!("Request failed (HTTP {})", self.status)
    }
}

fn header_safe(token: &str) -> bool {
    token.bytes().all(|b| (0x21..=0x7e).contains(&b))
}

pub fn load_session() -> Option<Session> {
    let session: Session = serde_json::from_str(&local_get(SESSION_STORAGE)?).ok()?;
    (header_safe(&session.token) && !session.user.id.is_empty()).then_some(session)
}

pub fn save_session(session: Option<&Session>) {
    match session {
        Some(s) => local_set(
            SESSION_STORAGE,
            &serde_json::to_string(s).unwrap_or_default(),
        ),
        None => local_remove(SESSION_STORAGE),
    }
}

pub fn token() -> Option<String> {
    load_session().map(|s| s.token)
}

pub fn signed_out_event() {
    if let Ok(event) = web_sys::Event::new("veilgate:signed-out") {
        let _ = window().dispatch_event(&event);
    }
}

pub fn build_request(
    method: &str,
    path: &str,
    body: Option<&str>,
    token: Option<&str>,
    signal: Option<&AbortSignal>,
) -> Result<(Request, bool), String> {
    let headers = Headers::new().map_err(js_error)?;
    let _ = headers.set("Accept", "application/json");
    if body.is_some() {
        let _ = headers.set("Content-Type", "application/json");
    }
    let sent = token.is_some_and(|t| !t.is_empty() && header_safe(t));
    if sent {
        let _ = headers.set(
            "Authorization",
            &format!("Bearer {}", token.unwrap_or_default()),
        );
    }
    let init = RequestInit::new();
    init.set_method(method);
    init.set_headers(&headers);
    if let Some(body) = body {
        init.set_body(&JsValue::from_str(body));
    }
    if let Some(signal) = signal {
        init.set_signal(Some(signal));
    }
    let request =
        Request::new_with_str_and_init(&format!("{API_URL}{path}"), &init).map_err(js_error)?;
    Ok((request, sent))
}

pub fn js_error(value: JsValue) -> String {
    value
        .as_string()
        .or_else(|| {
            js_sys::Reflect::get(&value, &"message".into())
                .ok()
                .and_then(|m| m.as_string())
        })
        .unwrap_or_else(|| "Request failed".into())
}

pub async fn fetch_raw(
    method: &str,
    path: &str,
    body: Option<String>,
    token: Option<String>,
    signal: Option<&AbortSignal>,
) -> Result<Response, String> {
    let (request, sent) = build_request(method, path, body.as_deref(), token.as_deref(), signal)?;
    let response: Response = JsFuture::from(window().fetch_with_request(&request))
        .await
        .map_err(|_| "Cannot reach the gateway.".to_string())?
        .unchecked_into();
    if response.status() == 401 && sent {
        signed_out_event();
    }
    Ok(response)
}

pub async fn reply_of(response: &Response) -> Reply {
    let text = match response.text() {
        Ok(promise) => JsFuture::from(promise)
            .await
            .ok()
            .and_then(|v| v.as_string())
            .unwrap_or_default(),
        Err(_) => String::new(),
    };
    Reply {
        status: response.status(),
        text,
    }
}

pub async fn send(
    method: &str,
    path: &str,
    body: Option<String>,
    token: Option<String>,
) -> Result<Reply, String> {
    let response = fetch_raw(method, path, body, token, None).await?;
    Ok(reply_of(&response).await)
}

pub async fn get(path: &str) -> Result<Reply, String> {
    send("GET", path, None, token()).await
}

pub async fn get_as(path: &str, token: &str) -> Result<Reply, String> {
    send("GET", path, None, Some(token.to_string())).await
}

pub async fn get_anonymous(path: &str) -> Result<Reply, String> {
    send("GET", path, None, None).await
}

pub async fn post<B: Serialize>(path: &str, body: &B) -> Result<Reply, String> {
    send(
        "POST",
        path,
        Some(serde_json::to_string(body).unwrap_or_default()),
        token(),
    )
    .await
}

pub async fn post_empty(path: &str) -> Result<Reply, String> {
    send("POST", path, None, token()).await
}

pub async fn load<T: DeserializeOwned>(path: &str) -> Result<T, String> {
    let reply = get(path).await?;
    if reply.ok() {
        reply.json()
    } else {
        Err(reply.error())
    }
}

pub fn start_sso(link_ticket: Option<&str>) {
    let value = random_hex(16);
    session_set(SSO_BROWSER_STORAGE, &value);
    let link = link_ticket
        .map(|t| format!("&link={}", js_sys::encode_uri_component(t)))
        .unwrap_or_default();
    let _ = window().location().assign(&format!(
        "{API_URL}/v1/veilgate/auth/oidc/start?browser={value}{link}"
    ));
}

pub async fn start_sso_link() -> Option<String> {
    let reply = match post_empty("/v1/veilgate/auth/oidc/link").await {
        Ok(r) => r,
        Err(e) => return Some(e),
    };
    if !reply.ok() {
        return Some(reply.error());
    }
    let body: serde_json::Value = reply.json().unwrap_or_default();
    start_sso(body.get("ticket").and_then(|t| t.as_str()));
    None
}

pub fn take_sso_browser() -> Option<String> {
    let value = session_get(SSO_BROWSER_STORAGE);
    session_remove(SSO_BROWSER_STORAGE);
    value
}

pub fn encode(value: &str) -> String {
    js_sys::encode_uri_component(value)
        .as_string()
        .unwrap_or_default()
}

pub async fn call(
    method: &str,
    path: &str,
    body: Option<serde_json::Value>,
) -> Result<Reply, String> {
    let reply = send(method, path, body.map(|b| b.to_string()), token()).await?;
    if reply.ok() {
        Ok(reply)
    } else {
        Err(reply.error())
    }
}

pub async fn call_json<T: DeserializeOwned>(
    method: &str,
    path: &str,
    body: Option<serde_json::Value>,
) -> Result<T, String> {
    call(method, path, body).await?.json()
}
