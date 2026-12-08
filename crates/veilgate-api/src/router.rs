use axum::extract::Request;
use axum::http::{StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use serde_json::json;

use crate::middleware::{mark_api_prefix, security_headers};
use crate::routes;
use crate::state::AppState;
use crate::static_files;

async fn json_405(request: Request, next: Next) -> Response {
    let response = next.run(request).await;
    if response.status() == StatusCode::METHOD_NOT_ALLOWED
        && response.headers().get(header::CONTENT_TYPE).is_none()
    {
        let allow = response.headers().get(header::ALLOW).cloned();
        let mut out = (
            StatusCode::METHOD_NOT_ALLOWED,
            Json(json!({"detail": "Method Not Allowed"})),
        )
            .into_response();
        if let Some(allow) = allow {
            out.headers_mut().insert(header::ALLOW, allow);
        }
        return out;
    }
    response
}

pub fn build(state: AppState) -> Router {
    let api = routes::all();
    Router::new()
        .merge(api.clone())
        .nest("/api", api.layer(middleware::from_fn(mark_api_prefix)))
        .fallback(static_files::serve)
        .layer(middleware::from_fn(json_405))
        .layer(middleware::from_fn(security_headers))
        .with_state(state)
}
