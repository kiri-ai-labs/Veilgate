use std::time::{Duration, Instant};

use axum::extract::State;
use axum::routing::{get, post};
use axum::{Json, Router};
use regex::Regex;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use veilgate_core::message::ChatMessage;
use veilgate_core::model::Locality;
use veilgate_providers::{
    ChatRequest as ProviderRequest, ClientConfig, OpenAiCompatibleProvider, Provider,
};
use veilgate_store::repo::model_config::{StoredModels, public_view, sealed};

use crate::error::{ApiError, ApiResult, Checks};
use crate::extract::{Caller, Valid, Validate};
use crate::state::{AppState, MODELS_SETTING};

const PROBE_TIMEOUT: f64 = 30.0;

fn check_url(value: &str, field: &str, checks: &mut Checks) {
    let value = value.trim();
    if !value.is_empty() && !value.starts_with("http://") && !value.starts_with("https://") {
        checks.fail(
            field,
            "Value error, The base URL must start with http:// or https://",
        );
    }
}

fn text_field(map: &Map<String, Value>, name: &str, max: usize, path: &str, checks: &mut Checks) {
    match map.get(name) {
        None => {}
        Some(Value::String(s)) => checks.length(&format!("{path}{name}"), s, 0, max),
        Some(Value::Null) if name == "api_key" => {}
        Some(_) => checks.fail(&format!("{path}{name}"), "Input should be a valid string"),
    }
}

fn number_field(map: &Map<String, Value>, name: &str, path: &str, checks: &mut Checks) {
    match map.get(name) {
        None => {}
        Some(Value::Number(n)) => checks.range(
            &format!("{path}{name}"),
            n.as_f64().unwrap_or(f64::NAN),
            0.0,
            10_000.0,
        ),
        Some(_) => checks.fail(&format!("{path}{name}"), "Input should be a valid number"),
    }
}

fn check_connection(value: Option<&Value>, path: &str, extras: bool, checks: &mut Checks) {
    let map = match value {
        None => return,
        Some(Value::Object(map)) => map,
        Some(_) => {
            checks.fail(path, "Input should be a valid dictionary or object");
            return;
        }
    };
    let prefix = format!("{path}.");
    text_field(map, "base_url", 500, &prefix, checks);
    if let Some(Value::String(url)) = map.get("base_url") {
        check_url(url, &format!("{prefix}base_url"), checks);
    }
    for (name, max) in [("api_key", 500), ("model", 200), ("alias", 100)] {
        text_field(map, name, max, &prefix, checks);
    }
    if path == "local" {
        text_field(map, "analysis_model", 200, &prefix, checks);
        text_field(map, "embedding_model", 200, &prefix, checks);
    } else {
        number_field(map, "input_cost_per_million", &prefix, checks);
        number_field(map, "output_cost_per_million", &prefix, checks);
    }
    if extras {
        let id_ok = map.get("id").and_then(Value::as_str).is_some_and(|id| {
            Regex::new(r"^[a-z0-9][a-z0-9-]{0,31}$")
                .expect("pattern")
                .is_match(id)
        });
        if !id_ok {
            checks.fail(
                &format!("{prefix}id"),
                "String should match pattern '^[a-z0-9][a-z0-9-]{0,31}$'",
            );
        }
        match map.get("name").and_then(Value::as_str) {
            Some(name) => checks.length(&format!("{prefix}name"), name, 1, 60),
            None => checks.fail(&format!("{prefix}name"), "Field required"),
        }
        if let Some(locality) = map.get("locality")
            && !matches!(locality.as_str(), Some("local" | "cloud"))
        {
            checks.fail(
                &format!("{prefix}locality"),
                "Input should be 'local' or 'cloud'",
            );
        }
    }
}

#[derive(Deserialize)]
#[serde(transparent)]
pub struct ModelsUpdate(Map<String, Value>);

impl Validate for ModelsUpdate {
    fn validate(&mut self, checks: &mut Checks) {
        let map = &self.0;
        check_connection(map.get("local"), "local", false, checks);
        check_connection(map.get("cloud"), "cloud", false, checks);
        if map.get("cloud_enabled").is_some_and(|v| !v.is_boolean()) {
            checks.fail("cloud_enabled", "Input should be a valid boolean");
        }
        if map.get("show_thinking").is_some_and(|v| !v.is_boolean()) {
            checks.fail("show_thinking", "Input should be a valid boolean");
        }
        if map
            .get("analysis_mode")
            .is_some_and(|v| !matches!(v.as_str(), Some("hybrid" | "llm")))
        {
            checks.fail("analysis_mode", "Input should be 'hybrid' or 'llm'");
        }
        if map
            .get("cloud_from")
            .is_some_and(|v| !matches!(v.as_str(), Some("moderate" | "complex")))
        {
            checks.fail("cloud_from", "Input should be 'moderate' or 'complex'");
        }
        match map.get("extra") {
            None => {}
            Some(Value::Array(items)) => {
                if items.len() > 20 {
                    checks.fail(
                        "extra",
                        "List should have at most 20 items after validation",
                    );
                }
                for item in items {
                    check_connection(Some(item), "extra", true, checks);
                }
            }
            Some(_) => checks.fail("extra", "Input should be a valid list"),
        }
        for (name, max) in [("rules", 50), ("order", 50)] {
            match map.get(name) {
                None => {}
                Some(Value::Array(items)) if items.len() <= max => {}
                Some(Value::Array(_)) => checks.fail(
                    name,
                    format!("List should have at most {max} items after validation"),
                ),
                Some(_) => checks.fail(name, "Input should be a valid list"),
            }
        }
    }
}

fn require_store(state: &AppState) -> ApiResult<&veilgate_store::Store> {
    state
        .store()
        .ok_or_else(|| ApiError::new(503, "Saving models needs a database; set USAGE_DB_PATH"))
}

async fn get_models(State(state): State<AppState>, caller: Caller) -> ApiResult<Json<Value>> {
    caller.check_admin(&state).await?;
    let (models, source) = state.current_models().await;
    Ok(Json(json!({
        "source": if state.settings.routing_config.is_empty() { source } else { "routing_file" },
        "config": public_view(&models),
    })))
}

fn merged_connection(saved: Value, update: Option<&Value>) -> Value {
    let mut base = match saved {
        Value::Object(map) => map,
        _ => Map::new(),
    };
    let Some(Value::Object(update)) = update else {
        return Value::Object(base);
    };
    for (key, value) in update {
        match key.as_str() {
            "api_key" => {
                if let Value::String(text) = value {
                    base.insert("api_key".into(), json!(text.trim()));
                }
            }
            "reasoning" => {
                base.insert("reasoning".into(), value.clone());
            }
            "base_url"
            | "model"
            | "alias"
            | "analysis_model"
            | "embedding_model"
            | "input_cost_per_million"
            | "output_cost_per_million" => {
                let value = match value {
                    Value::String(text) => json!(text.trim()),
                    other => other.clone(),
                };
                base.insert(key.clone(), value);
            }
            _ => {}
        }
    }
    Value::Object(base)
}

async fn save_models(
    State(state): State<AppState>,
    caller: Caller,
    Valid(body): Valid<ModelsUpdate>,
) -> ApiResult<Json<Value>> {
    caller.check_admin(&state).await?;
    let store = require_store(&state)?;
    if !state.settings.routing_config.is_empty() {
        return Err(ApiError::new(
            409,
            "Models come from the ROUTING_CONFIG file; edit that file instead",
        ));
    }
    let (saved, _) = state.current_models().await;
    let map = &body.0;

    let saved_json = serde_json::to_value(&saved).unwrap_or(Value::Null);
    let local = merged_connection(saved_json["local"].clone(), map.get("local"));
    let cloud = merged_connection(saved_json["cloud"].clone(), map.get("cloud"));

    let mut extra = Vec::new();
    for update in map
        .get("extra")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let id = update.get("id").and_then(Value::as_str).unwrap_or("");
        let previous_key = saved
            .extra
            .iter()
            .find(|m| m.id == id)
            .map(|m| m.cloud.base.api_key.clone())
            .unwrap_or_default();
        let mut entry = merged_connection(json!({}), Some(update));
        for key in ["id", "name", "locality"] {
            if let Some(value) = update.get(key) {
                let value = match value {
                    Value::String(text) => json!(text.trim()),
                    other => other.clone(),
                };
                entry[key] = value;
            }
        }
        let key = match update.get("api_key") {
            Some(Value::String(text)) => text.trim().to_string(),
            _ => previous_key,
        };
        entry["api_key"] = json!(key);
        extra.push(entry);
    }

    let candidate = json!({
        "local": local,
        "cloud_enabled": map.get("cloud_enabled").cloned().unwrap_or(json!(false)),
        "cloud": cloud,
        "analysis_mode": map.get("analysis_mode").cloned().unwrap_or(json!("hybrid")),
        "cloud_from": map.get("cloud_from").cloned().unwrap_or(json!("moderate")),
        "show_thinking": map.get("show_thinking").cloned().unwrap_or(json!(true)),
        "extra": extra,
        "rules": map.get("rules").cloned().unwrap_or(json!([])),
        "order": map.get("order").cloned().unwrap_or(json!([])),
    });
    let models = StoredModels::from_value(candidate).map_err(|message| {
        ApiError::unprocessable(
            message
                .strip_prefix("Value error, ")
                .unwrap_or(&message)
                .to_string(),
        )
    })?;
    for model in &models.extra {
        if !model.usable() {
            let needs_key =
                model.locality == veilgate_store::repo::model_config::ExtraLocality::Cloud;
            return Err(ApiError::unprocessable(format!(
                "'{}' needs a base URL and a model{}",
                model.name,
                if needs_key { " and an API key" } else { "" }
            )));
        }
    }
    if models.cloud_enabled && models.active_cloud().is_none() {
        return Err(ApiError::unprocessable(
            "The cloud needs a base URL, an API key and a model before it can be on",
        ));
    }

    store
        .save_setting(MODELS_SETTING, &sealed(&models, &state.secret_box))
        .await?;
    state.models_changed();
    caller
        .audit(
            &state,
            "models_updated",
            json!({
                "local_base_url": models.local.base.base_url,
                "local_model": models.local.base.model,
                "cloud_enabled": models.cloud_enabled,
                "cloud_base_url": models.cloud.base.base_url,
                "cloud_model": models.cloud.base.model,
                "analysis_mode": models.analysis_mode,
                "cloud_from": models.cloud_from,
                "show_thinking": models.show_thinking,
                "thinking": {
                    "local": models.local.base.reasoning,
                    "cloud": models.cloud.base.reasoning,
                },
                "extra": models.extra.iter().map(|m| json!({
                    "name": m.name,
                    "locality": m.locality,
                    "model": m.cloud.base.model,
                })).collect::<Vec<_>>(),
                "rules": models.rules.iter().map(|r| json!({
                    "name": r.name, "target": r.target,
                })).collect::<Vec<_>>(),
            }),
        )
        .await;
    Ok(Json(
        json!({"source": "database", "config": public_view(&models)}),
    ))
}

#[derive(Deserialize)]
pub struct Probe {
    target: String,
    #[serde(default)]
    base_url: String,
    #[serde(default)]
    api_key: Option<String>,
    #[serde(default)]
    model: String,
}

impl Validate for Probe {
    fn validate(&mut self, checks: &mut Checks) {
        let pattern =
            Regex::new(r"^(local|cloud|extra:[a-z0-9][a-z0-9-]{0,31})$").expect("pattern");
        if !pattern.is_match(&self.target) {
            checks.fail("target", "String should match the target pattern");
        }
        checks.length("base_url", &self.base_url, 0, 500);
        check_url(&self.base_url, "base_url", checks);
        self.base_url = self.base_url.trim().to_string();
        if let Some(key) = &self.api_key {
            checks.length("api_key", key, 0, 500);
        }
        checks.length("model", &self.model, 0, 200);
    }
}

fn same_url(a: &str, b: &str) -> bool {
    !a.is_empty()
        && !b.is_empty()
        && a.trim().trim_end_matches('/') == b.trim().trim_end_matches('/')
}

async fn probe_connection(state: &AppState, probe: &Probe) -> ApiResult<(String, String)> {
    let (saved, _) = state.current_models().await;
    let (saved_url, saved_key, fallback) = if probe.target == "local" {
        (
            saved.local.base.base_url.clone(),
            saved.local.base.api_key.clone(),
            "local",
        )
    } else if probe.target == "cloud" {
        (
            saved.cloud.base.base_url.clone(),
            saved.cloud.base.api_key.clone(),
            "",
        )
    } else {
        let id = probe.target.trim_start_matches("extra:");
        match saved.extra.iter().find(|m| m.id == id) {
            Some(m) => (
                m.cloud.base.base_url.clone(),
                m.cloud.base.api_key.clone(),
                if m.locality == veilgate_store::repo::model_config::ExtraLocality::Local {
                    "local"
                } else {
                    ""
                },
            ),
            None => (String::new(), String::new(), ""),
        }
    };
    let key = if same_url(&probe.base_url, &saved_url) {
        match &probe.api_key {
            Some(key) => key.trim().to_string(),
            None => saved_key.clone(),
        }
    } else {
        probe.api_key.clone().unwrap_or_default().trim().to_string()
    };
    if key.is_empty() && fallback.is_empty() {
        let detail = if !saved_key.is_empty() && !same_url(&probe.base_url, &saved_url) {
            "The saved key is only sent to the saved base URL; enter the key to try this address"
        } else {
            "Enter the API key first"
        };
        return Err(ApiError::unprocessable(detail));
    }
    if probe.base_url.is_empty() {
        return Err(ApiError::unprocessable("Enter the base URL first"));
    }
    Ok((
        probe.base_url.clone(),
        if key.is_empty() {
            fallback.to_string()
        } else {
            key
        },
    ))
}

fn short(message: &str) -> String {
    let message = message.trim();
    if message.chars().count() <= 300 {
        message.to_string()
    } else {
        format!("{}…", message.chars().take(300).collect::<String>())
    }
}

async fn test_connection(
    State(state): State<AppState>,
    caller: Caller,
    Valid(probe): Valid<Probe>,
) -> ApiResult<Json<Value>> {
    caller.check_admin(&state).await?;
    if probe.model.is_empty() {
        return Err(ApiError::unprocessable("Choose a model first"));
    }
    let (base_url, key) = probe_connection(&state, &probe).await?;
    let mut config = ClientConfig::new(key, Some(base_url));
    config.timeout = PROBE_TIMEOUT;
    config.max_retries = 0;
    let provider = match OpenAiCompatibleProvider::new(&config, "probe", Locality::Local) {
        Ok(provider) => provider,
        Err(error) => {
            return Ok(Json(
                json!({"ok": false, "error": short(&error.to_string())}),
            ));
        }
    };
    let mut request = ProviderRequest::new(
        probe.model.clone(),
        vec![ChatMessage::text("user", "Reply with OK.")],
    );
    request.options.insert("max_tokens".into(), json!(16));
    let started = Instant::now();
    match provider.complete(request).await {
        Ok(_) => Ok(Json(json!({
            "ok": true,
            "latency_ms": (started.elapsed().as_secs_f64() * 1000.0).round() as i64,
        }))),
        Err(error) => Ok(Json(
            json!({"ok": false, "error": short(&error.to_string())}),
        )),
    }
}

async fn list_models(
    State(state): State<AppState>,
    caller: Caller,
    Valid(probe): Valid<Probe>,
) -> ApiResult<Json<Value>> {
    caller.check_admin(&state).await?;
    let (base_url, key) = probe_connection(&state, &probe).await?;
    match fetch_models(&base_url, &key).await {
        Ok(ids) => Ok(Json(json!({
            "models": ids.iter().map(|id| id.strip_prefix("models/").unwrap_or(id)).collect::<Vec<_>>(),
        }))),
        Err(message) => Ok(Json(json!({"models": [], "error": short(&message)}))),
    }
}

async fn fetch_models(base_url: &str, key: &str) -> Result<Vec<String>, String> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs_f64(PROBE_TIMEOUT))
        .build()
        .map_err(|e| e.to_string())?;
    let url = format!("{}/models", base_url.trim_end_matches('/'));
    let response = client.get(url).bearer_auth(key).send().await.map_err(|e| {
        if e.is_timeout() {
            "Request timed out.".to_string()
        } else {
            "Connection error.".to_string()
        }
    })?;
    let status = response.status();
    let text = response.text().await.unwrap_or_default();
    if !status.is_success() {
        let body = serde_json::from_str::<Value>(text.trim())
            .map_or_else(|_| text.trim().to_string(), |v| v.to_string());
        return Err(format!("Error code: {} - {body}", status.as_u16()));
    }
    let data: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    let mut ids: Vec<String> = data
        .get("data")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|m| m.get("id").and_then(Value::as_str))
        .map(str::to_string)
        .collect();
    ids.sort();
    ids.dedup();
    Ok(ids)
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/veilgate/models", get(get_models).put(save_models))
        .route("/v1/veilgate/models/test", post(test_connection))
        .route("/v1/veilgate/models/list", post(list_models))
}
