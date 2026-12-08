use std::sync::Arc;

use serde_json::{Map, Value};
use veilgate_config::settings::Settings;
use veilgate_store::Store;
use veilgate_store::repo::api_keys::Principal;

use crate::ratelimit::RateLimiter;

pub const SESSION_PREFIX: &str = "ugs_";
const FAILED_KEYS_PER_MINUTE: u64 = 20;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{detail}")]
pub struct AuthError {
    pub status: u16,
    pub detail: String,
}

fn refuse<T>(status: u16, detail: &str) -> Result<T, AuthError> {
    Err(AuthError {
        status,
        detail: detail.into(),
    })
}

pub fn presented_api_key(x_api_key: Option<&str>, authorization: Option<&str>) -> String {
    if let Some(key) = x_api_key.filter(|k| !k.is_empty()) {
        return key.to_string();
    }
    let header = authorization.unwrap_or("");
    let (scheme, _, token) = match header.split_once(' ') {
        Some((scheme, token)) => (scheme, " ", token),
        None => (header, "", ""),
    };
    if scheme.eq_ignore_ascii_case("bearer") {
        token.trim().to_string()
    } else {
        String::new()
    }
}

pub fn constant_time_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let mut diff = a.len() ^ b.len();
    for i in 0..a.len().max(b.len()) {
        diff |= usize::from(a.get(i).copied().unwrap_or(0) ^ b.get(i).copied().unwrap_or(0));
    }
    diff == 0
}

#[derive(Clone)]
pub struct Access {
    gateway_api_key: String,
    admin_api_key: String,
    rate_limit_requests: u64,
    rate_limit_window_seconds: f64,
    limiter: Arc<dyn RateLimiter>,
}

impl Access {
    pub fn new(settings: &Settings, limiter: Arc<dyn RateLimiter>) -> Self {
        Self {
            gateway_api_key: settings.gateway_api_key.clone(),
            admin_api_key: settings.admin_api_key.clone(),
            rate_limit_requests: settings.rate_limit_requests,
            rate_limit_window_seconds: settings.rate_limit_window_seconds as f64,
            limiter,
        }
    }

    pub fn limiter(&self) -> &Arc<dyn RateLimiter> {
        &self.limiter
    }

    fn master() -> Principal {
        Principal {
            api_key_id: None,
            allow_cloud: true,
            is_admin: true,
            ..Principal::default()
        }
    }

    pub async fn identify(&self, presented: &str, store: Option<&Store>) -> Option<Principal> {
        if presented.is_empty() {
            return None;
        }
        if [&self.gateway_api_key, &self.admin_api_key]
            .iter()
            .any(|configured| !configured.is_empty() && constant_time_eq(presented, configured))
        {
            return Some(Self::master());
        }
        let store = store?;
        if presented.starts_with(SESSION_PREFIX) {
            let user = store.find_session(presented).await.ok().flatten()?;
            return Some(Principal::from_user(&user));
        }
        let key = store.find_key(presented).await.ok().flatten()?;
        Some(Principal::from_key(&key))
    }

    pub async fn is_managed(&self, store: Option<&Store>) -> bool {
        if !self.gateway_api_key.is_empty() || !self.admin_api_key.is_empty() {
            return true;
        }
        match store {
            Some(store) => {
                store.has_keys().await.unwrap_or(false) || store.has_users().await.unwrap_or(false)
            }
            None => false,
        }
    }

    pub async fn authenticate(
        &self,
        presented: &str,
        client: &str,
        store: Option<&Store>,
    ) -> Result<Principal, AuthError> {
        let principal = match self.identify(presented, store).await {
            Some(principal) => principal,
            None => {
                if self.is_managed(store).await {
                    if !presented.is_empty()
                        && !self.limiter.hit(
                            &format!("bad-key:{client}"),
                            FAILED_KEYS_PER_MINUTE,
                            60.0,
                        )
                    {
                        return refuse(429, "Too many invalid keys; wait a minute");
                    }
                    return refuse(401, "Sign in or provide a valid API key");
                }
                Self::master()
            }
        };
        let (limit, window) = match principal.rate_limit_per_minute {
            Some(limit) => (limit.max(0) as u64, 60.0),
            None => (self.rate_limit_requests, self.rate_limit_window_seconds),
        };
        let bucket = if let Some(id) = &principal.api_key_id {
            format!("key:{id}")
        } else if let Some(id) = &principal.user_id {
            format!("user:{id}")
        } else {
            format!("ip:{client}")
        };
        if !self.limiter.hit(&bucket, limit, window) {
            return refuse(429, "Rate limit exceeded");
        }
        Ok(principal)
    }

    pub async fn check_admin_access(
        &self,
        presented: &str,
        store: Option<&Store>,
    ) -> Result<(), AuthError> {
        if presented.starts_with(SESSION_PREFIX)
            && let Some(store) = store
        {
            return match store.find_session(presented).await.ok().flatten() {
                None => refuse(401, "Session expired; sign in again"),
                Some(user) if !user.is_admin => refuse(403, "Administrators only"),
                Some(_) => Ok(()),
            };
        }
        let expected = if self.admin_api_key.is_empty() {
            &self.gateway_api_key
        } else {
            &self.admin_api_key
        };
        if !expected.is_empty() {
            if !constant_time_eq(presented, expected) {
                return refuse(401, "Invalid admin API key");
            }
            return Ok(());
        }
        if let Some(store) = store
            && (store.has_keys().await.unwrap_or(false) || store.has_users().await.unwrap_or(false))
        {
            return refuse(
                403,
                "Sign in as an administrator, or set ADMIN_API_KEY (or GATEWAY_API_KEY), to manage the gateway",
            );
        }
        Ok(())
    }

    pub async fn audit_admin(
        &self,
        presented: &str,
        store: Option<&Store>,
        event: &str,
        detail: Map<String, Value>,
    ) {
        let Some(store) = store else {
            return;
        };
        let actor = match self.identify(presented, Some(store)).await {
            Some(principal) => principal
                .user_id
                .or(principal.api_key_id)
                .unwrap_or_else(|| "admin_key".into()),
            None => "anonymous".into(),
        };
        let mut full = Map::new();
        full.insert("actor".into(), Value::String(actor));
        full.extend(detail);
        if let Err(error) = store.append_audit(event, None, &Value::Object(full)).await {
            tracing::error!("Could not audit {event}: {error}");
        }
    }
}
