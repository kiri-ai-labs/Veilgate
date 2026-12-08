use std::collections::HashMap;

use axum::extract::FromRequestParts;
use axum::http::request::Parts;

use crate::error::{ApiError, ApiResult, FieldError};

#[derive(Debug, Default)]
pub struct Params(pub HashMap<String, String>);

impl<S: Send + Sync> FromRequestParts<S> for Params {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        let query = parts.uri.query().unwrap_or("");
        Ok(Self(
            url::form_urlencoded::parse(query.as_bytes())
                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                .collect(),
        ))
    }
}

impl Params {
    pub fn get(&self, name: &str) -> Option<&str> {
        self.0.get(name).map(String::as_str)
    }

    pub fn text(&self, name: &str) -> String {
        self.get(name).unwrap_or("").to_string()
    }

    pub fn int(&self, name: &str, default: i64, min: i64, max: i64) -> ApiResult<i64> {
        let Some(raw) = self.get(name) else {
            return Ok(default);
        };
        let value: i64 = raw.trim().parse().map_err(|_| {
            ApiError::validation(vec![FieldError::new(
                &["query", name],
                "Input should be a valid integer, unable to parse string as an integer",
            )])
        })?;
        if value < min {
            return Err(range_error(
                name,
                format!("Input should be greater than or equal to {min}"),
            ));
        }
        if value > max {
            return Err(range_error(
                name,
                format!("Input should be less than or equal to {max}"),
            ));
        }
        Ok(value)
    }

    pub fn float_opt(&self, name: &str) -> ApiResult<Option<f64>> {
        let Some(raw) = self.get(name) else {
            return Ok(None);
        };
        raw.trim().parse().map(Some).map_err(|_| {
            range_error(
                name,
                "Input should be a valid number, unable to parse string as a number".into(),
            )
        })
    }
}

fn range_error(name: &str, msg: String) -> ApiError {
    ApiError::validation(vec![FieldError::new(&["query", name], msg)])
}
