use axum::Json;
use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use bytes::Bytes;
use futures_util::StreamExt;
use serde_json::{Value, json};
use veilgate_services::gateway::ChatRequest;
use veilgate_services::memory::{MemoryError, MemoryRequest};

use super::prompts::with_prompts;
use super::tools::with_tools;
use crate::error::{ApiError, ApiResult, Checks, FieldError, http_error_for};
use crate::extract::{Caller, Valid, Validate};
use crate::state::AppState;

impl Validate for MemoryRequest {
    fn validate(&mut self, checks: &mut Checks) {
        match MemoryRequest::validate(self) {
            Ok(()) => {}
            Err(MemoryError::Invalid(message)) => {
                checks.errors_push(FieldError::new(&["body"], message));
            }
            Err(MemoryError::TooLarge) => {}
        }
    }
}

async fn update_memory(
    State(state): State<AppState>,
    caller: Caller,
    Valid(body): Valid<MemoryRequest>,
) -> ApiResult<Json<Value>> {
    let gateway = state.gateway().await.map_err(|_| ApiError::internal())?;
    caller.authenticate(&state).await?;
    if body.validate() == Err(MemoryError::TooLarge) {
        return Err(ApiError::new(413, "Too much text to summarize at once"));
    }
    let memory = gateway
        .summarize_memory(&body.previous, &body.pairs())
        .await
        .map_err(ApiError::from)?;
    Ok(Json(json!({"memory": memory})))
}

async fn create_chat(
    State(state): State<AppState>,
    caller: Caller,
    Valid(request): Valid<ChatRequest>,
) -> ApiResult<Json<Value>> {
    let gateway = state.gateway().await.map_err(|_| ApiError::internal())?;
    let principal = caller.authenticate(&state).await?;
    let request = with_prompts(&state, request, &principal).await;
    let request = with_tools(&state, request, &principal).await?;
    let response = gateway
        .chat(request, None, Some(principal))
        .await
        .map_err(ApiError::from)?;
    Ok(Json(serde_json::to_value(response).unwrap_or(Value::Null)))
}

async fn create_chat_stream(
    State(state): State<AppState>,
    caller: Caller,
    Valid(request): Valid<ChatRequest>,
) -> ApiResult<Response> {
    let gateway = state.gateway().await.map_err(|_| ApiError::internal())?;
    let principal = caller.authenticate(&state).await?;
    let request = with_prompts(&state, request, &principal).await;
    let request = with_tools(&state, request, &principal).await?;
    let mut events = gateway.events(request, true, None, Some(principal));
    let body = async_stream::stream! {
        while let Some(event) = events.next().await {
            match event {
                Ok(event) => yield Ok::<_, std::convert::Infallible>(Bytes::from(
                    format!("{}\n", event.to_json()),
                )),
                Err(error) => {
                    tracing::error!("Streaming chat completion failed: {error}");
                    let (_, detail) = http_error_for(&error);
                    yield Ok(Bytes::from(format!(
                        "{}\n",
                        json!({"type": "error", "detail": detail})
                    )));
                    break;
                }
            }
        }
    };
    Ok((
        [
            (header::CONTENT_TYPE, "application/x-ndjson"),
            (header::CACHE_CONTROL, "no-cache"),
            (header::HeaderName::from_static("x-accel-buffering"), "no"),
        ],
        Body::from_stream(body),
    )
        .into_response())
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/veilgate/memory", post(update_memory))
        .route("/v1/veilgate/chat", post(create_chat))
        .route("/v1/veilgate/chat/stream", post(create_chat_stream))
}
