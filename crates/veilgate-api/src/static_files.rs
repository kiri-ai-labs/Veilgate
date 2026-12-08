use std::path::{Component, Path, PathBuf};

use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderValue, Method, Request, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::json;

use crate::middleware::API_PREFIX;
use crate::state::AppState;

pub fn static_dir(configured: &str) -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if configured.is_empty() {
        candidates.push(PathBuf::from("frontend/dist"));
        if let Ok(exe) = std::env::current_exe() {
            for ancestor in exe.ancestors().skip(1).take(4) {
                candidates.push(ancestor.join("frontend").join("dist"));
            }
        }
    } else {
        candidates.push(PathBuf::from(configured));
    }
    candidates
        .into_iter()
        .find(|path| path.join("index.html").is_file())
}

fn not_found() -> Response {
    (
        StatusCode::NOT_FOUND,
        axum::Json(json!({"detail": "Not Found"})),
    )
        .into_response()
}

fn file_response(path: &Path, status: StatusCode) -> Response {
    match std::fs::read(path) {
        Ok(bytes) => {
            let mime = mime_guess::from_path(path).first_or_octet_stream();
            let mut response = Response::new(Body::from(bytes));
            *response.status_mut() = status;
            if let Ok(value) = HeaderValue::from_str(mime.as_ref()) {
                response.headers_mut().insert(header::CONTENT_TYPE, value);
            }
            response
        }
        Err(_) => not_found(),
    }
}

fn lookup(root: &Path, request_path: &str) -> Option<PathBuf> {
    let relative = Path::new(request_path.trim_start_matches('/'));
    if relative
        .components()
        .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
    {
        return None;
    }
    Some(root.join(relative))
}

pub async fn serve(State(state): State<AppState>, request: Request<Body>) -> Response {
    let Some(root) = static_dir(&state.settings.static_dir) else {
        return not_found();
    };
    if request.method() != Method::GET && request.method() != Method::HEAD {
        return (StatusCode::METHOD_NOT_ALLOWED, "Method Not Allowed").into_response();
    }
    let raw = request.uri().path();
    let path = match raw.strip_prefix(API_PREFIX) {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => {
            if rest.is_empty() {
                "/"
            } else {
                rest
            }
        }
        _ => raw,
    };
    let decoded = percent_decode(path);
    if let Some(full) = lookup(&root, &decoded) {
        if full.is_file() {
            return file_response(&full, StatusCode::OK);
        }
        if full.is_dir() && full.join("index.html").is_file() {
            if !path.ends_with('/') {
                let location = format!("{raw}/");
                return (
                    StatusCode::TEMPORARY_REDIRECT,
                    [(header::LOCATION, location)],
                )
                    .into_response();
            }
            return file_response(&full.join("index.html"), StatusCode::OK);
        }
    }
    let missing = root.join("404.html");
    if missing.is_file() {
        return file_response(&missing, StatusCode::NOT_FOUND);
    }
    not_found()
}

fn percent_decode(text: &str) -> String {
    url::form_urlencoded::parse(text.replace('+', "%2B").as_bytes())
        .next()
        .map(|(key, value)| {
            if value.is_empty() {
                key.into_owned()
            } else {
                format!("{key}={value}")
            }
        })
        .unwrap_or_default()
}
