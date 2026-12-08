use std::convert::Infallible;

use axum::extract::FromRequestParts;
use axum::http::HeaderMap;
use axum::http::request::Parts;
use serde_json::{Map, Value};
use veilgate_services::auth::presented_api_key;
use veilgate_store::repo::api_keys::Principal;

use super::client_ip::client_ip;
use crate::error::ApiResult;
use crate::state::AppState;

#[derive(Debug, Clone)]
pub struct Caller {
    pub headers: HeaderMap,
    pub presented: String,
    pub client: String,
    pub api_prefix: String,
}

impl<S: Send + Sync> FromRequestParts<S> for Caller {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Infallible> {
        let header = |name: &str| parts.headers.get(name).and_then(|v| v.to_str().ok());
        Ok(Self {
            presented: presented_api_key(header("x-api-key"), header("authorization")),
            client: client_ip(parts),
            api_prefix: parts
                .extensions
                .get::<crate::middleware::ApiPrefix>()
                .map(|p| p.0.to_string())
                .unwrap_or_default(),
            headers: parts.headers.clone(),
        })
    }
}

impl Caller {
    pub async fn authenticate(&self, state: &AppState) -> ApiResult<Principal> {
        Ok(state
            .access
            .authenticate(&self.presented, &self.client, state.store())
            .await?)
    }

    pub async fn check_admin(&self, state: &AppState) -> ApiResult<()> {
        Ok(state
            .access
            .check_admin_access(&self.presented, state.store())
            .await?)
    }

    pub async fn identify(&self, state: &AppState) -> Option<Principal> {
        state.access.identify(&self.presented, state.store()).await
    }

    pub async fn audit(&self, state: &AppState, event: &str, detail: Value) {
        let Value::Object(detail) = detail else {
            return;
        };
        self.audit_map(state, event, detail).await;
    }

    pub async fn audit_map(&self, state: &AppState, event: &str, detail: Map<String, Value>) {
        state
            .access
            .audit_admin(&self.presented, state.store(), event, detail)
            .await;
    }

    pub fn header(&self, name: &str) -> &str {
        self.headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
    }
}
