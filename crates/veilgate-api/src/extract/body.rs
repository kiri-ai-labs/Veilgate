use axum::body::to_bytes;
use axum::extract::{FromRequest, Request};
use serde::de::DeserializeOwned;

use crate::error::{ApiError, Checks};

pub trait Validate {
    fn validate(&mut self, checks: &mut Checks);
}

pub struct Valid<T>(pub T);

impl<S: Send + Sync, T: DeserializeOwned + Validate> FromRequest<S> for Valid<T> {
    type Rejection = ApiError;

    async fn from_request(request: Request, _: &S) -> Result<Self, ApiError> {
        let bytes = to_bytes(request.into_body(), 64 * 1024 * 1024)
            .await
            .map_err(|_| ApiError::field(&["body"], "Could not read the request body"))?;
        if bytes.is_empty() {
            return Err(ApiError::field(&["body"], "Field required"));
        }
        let mut value: T = serde_json::from_slice(&bytes).map_err(|e| {
            let message = e.to_string();
            let (loc, msg) = match message.split_once("missing field `") {
                Some((_, rest)) => (
                    vec!["body", rest.split('`').next().unwrap_or("")],
                    "Field required".to_string(),
                ),
                None => (vec!["body"], message),
            };
            ApiError::field(&loc, msg)
        })?;
        let mut checks = Checks::default();
        value.validate(&mut checks);
        checks.finish()?;
        Ok(Self(value))
    }
}
