use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use veilgate_core::error::GatewayError;
use veilgate_services::auth::AuthError;
use veilgate_store::StoreError;

#[derive(Debug, Clone)]
pub struct ApiError {
    pub status: StatusCode,
    pub detail: Value,
}

pub type ApiResult<T> = Result<T, ApiError>;

impl ApiError {
    pub fn new(status: u16, detail: impl Into<String>) -> Self {
        Self {
            status: StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
            detail: Value::String(detail.into()),
        }
    }

    pub fn unprocessable(detail: impl Into<String>) -> Self {
        Self::new(422, detail)
    }

    pub fn not_found(detail: impl Into<String>) -> Self {
        Self::new(404, detail)
    }

    pub fn field(loc: &[&str], msg: impl Into<String>) -> Self {
        Self::validation(vec![FieldError::new(loc, msg)])
    }

    pub fn validation(errors: Vec<FieldError>) -> Self {
        Self {
            status: StatusCode::UNPROCESSABLE_ENTITY,
            detail: Value::Array(errors.into_iter().map(FieldError::into_json).collect()),
        }
    }

    pub fn internal() -> Self {
        Self::new(500, "Internal Server Error")
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.status, Json(json!({"detail": self.detail}))).into_response()
    }
}

impl From<AuthError> for ApiError {
    fn from(error: AuthError) -> Self {
        Self::new(error.status, error.detail)
    }
}

impl From<StoreError> for ApiError {
    fn from(error: StoreError) -> Self {
        tracing::error!("Database error: {error}");
        Self::internal()
    }
}

impl From<GatewayError> for ApiError {
    fn from(error: GatewayError) -> Self {
        let (status, detail) = http_error_for(&error);
        Self::new(status, detail)
    }
}

#[derive(Debug, Clone)]
pub struct FieldError {
    pub loc: Vec<String>,
    pub msg: String,
}

impl FieldError {
    pub fn new(loc: &[&str], msg: impl Into<String>) -> Self {
        Self {
            loc: loc.iter().map(|s| (*s).to_string()).collect(),
            msg: msg.into(),
        }
    }

    fn into_json(self) -> Value {
        json!({"type": "value_error", "loc": self.loc, "msg": self.msg})
    }
}

#[derive(Debug, Default)]
pub struct Checks {
    errors: Vec<FieldError>,
}

impl Checks {
    pub fn fail(&mut self, field: &str, msg: impl Into<String>) {
        self.errors.push(FieldError::new(&["body", field], msg));
    }

    pub fn errors_push(&mut self, error: FieldError) {
        self.errors.push(error);
    }

    pub fn length(&mut self, field: &str, value: &str, min: usize, max: usize) {
        let n = value.chars().count();
        if n < min {
            self.fail(
                field,
                format!("String should have at least {min} characters"),
            );
        } else if n > max {
            self.fail(
                field,
                format!("String should have at most {max} characters"),
            );
        }
    }

    pub fn range(&mut self, field: &str, value: f64, min: f64, max: f64) {
        if value < min {
            self.fail(
                field,
                format!("Input should be greater than or equal to {min}"),
            );
        } else if value > max {
            self.fail(
                field,
                format!("Input should be less than or equal to {max}"),
            );
        }
    }

    pub fn finish(self) -> ApiResult<()> {
        if self.errors.is_empty() {
            Ok(())
        } else {
            Err(ApiError::validation(self.errors))
        }
    }
}

pub fn http_error_for(error: &GatewayError) -> (u16, String) {
    use GatewayError::*;
    match error {
        PolicyViolation(m) => (400, m.clone()),
        ModelNotFound(m) => (404, m.clone()),
        RequestTooLarge(m) => (413, m.clone()),
        InvalidChatRequest(m) | PrivacyRedaction(m) => (422, m.clone()),
        Configuration(m) | ProviderUnavailable(m) => (503, m.clone()),
        ProviderTimeout(_) => (504, "Model provider timed out".into()),
        ProviderRequest { status_code, .. } | ProviderOutage { status_code, .. } => (
            502,
            match status_code {
                Some(status) => format!("Model provider request failed (HTTP {status})"),
                None => "Model provider request failed".into(),
            },
        ),
        Unexpected(m) => {
            tracing::error!("Unhandled chat completion error: {m}");
            (502, "Model provider request failed".into())
        }
    }
}
