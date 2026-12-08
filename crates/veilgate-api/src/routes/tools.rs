use std::collections::BTreeSet;

use axum::extract::{Path, State};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use regex::Regex;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use veilgate_core::message::ChatMessage;
use veilgate_services::gateway::ChatRequest;
use veilgate_store::repo::api_keys::Principal;
use veilgate_store::repo::tools::ToolItem;
use veilgate_store::{Store, StoreError};
use veilgate_tools::builtin::{builtin_tools, is_builtin};
use veilgate_tools::mcp_tool::{discover, tool_name};
use veilgate_tools::netguard::check_url;
use veilgate_tools::toolset::{DEFAULT_MAX_STEPS, MAX_STEPS, open_headers};
use veilgate_tools::{ToolError, Toolset, build_toolset, http_spec};

use super::prompts::MAX_PROMPT_CHARACTERS;
use crate::error::{ApiError, ApiResult, Checks};
use crate::extract::{Caller, Valid, Validate};
use crate::state::AppState;

const MAX_SCHEMA_BYTES: usize = 8000;
const MAX_HEADERS: usize = 10;
const AGENT_HEADING: &str = "Instructions for the agent {name}:";

fn name_pattern() -> Regex {
    Regex::new(r"^[A-Za-z][A-Za-z0-9_-]{0,39}$").expect("valid pattern")
}

fn default_parameters() -> Value {
    json!({"type": "object", "properties": {}})
}

fn get_method() -> String {
    "GET".into()
}

fn default_steps() -> i64 {
    DEFAULT_MAX_STEPS as i64
}

#[derive(Deserialize, Clone)]
pub struct HttpToolBody {
    name: String,
    #[serde(default)]
    description: String,
    url: String,
    #[serde(default = "get_method")]
    method: String,
    #[serde(default = "default_parameters")]
    parameters: Value,
    #[serde(default)]
    headers: Map<String, Value>,
    #[serde(default)]
    shared: bool,
}

impl Validate for HttpToolBody {
    fn validate(&mut self, checks: &mut Checks) {
        checks.length("description", &self.description, 0, 1000);
        checks.length("url", &self.url, 0, 2000);
        if !["GET", "POST", "PUT", "PATCH", "DELETE"].contains(&self.method.as_str()) {
            checks.fail(
                "method",
                "Input should be 'GET', 'POST', 'PUT', 'PATCH' or 'DELETE'",
            );
        }
        if !self.parameters.is_object() {
            checks.fail("parameters", "Input should be a valid dictionary");
        }
        check_headers(&self.headers, checks);
    }
}

fn check_headers(headers: &Map<String, Value>, checks: &mut Checks) {
    if headers.values().any(|v| !v.is_string() && !v.is_null()) {
        checks.fail("headers", "Input should be a valid string");
    }
}

#[derive(Deserialize)]
pub struct McpServerBody {
    name: String,
    #[serde(default)]
    description: String,
    url: String,
    #[serde(default)]
    headers: Map<String, Value>,
    #[serde(default)]
    shared: bool,
}

impl Validate for McpServerBody {
    fn validate(&mut self, checks: &mut Checks) {
        checks.length("description", &self.description, 0, 1000);
        checks.length("url", &self.url, 0, 2000);
        check_headers(&self.headers, checks);
    }
}

#[derive(Deserialize)]
pub struct AgentBody {
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    system_prompt: String,
    #[serde(default)]
    tools: Vec<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default = "default_steps")]
    max_steps: i64,
    #[serde(default)]
    shared: bool,
}

impl Validate for AgentBody {
    fn validate(&mut self, checks: &mut Checks) {
        checks.length("description", &self.description, 0, 1000);
        checks.length(
            "system_prompt",
            &self.system_prompt,
            0,
            MAX_PROMPT_CHARACTERS,
        );
        if self.tools.len() > 32 {
            checks.fail(
                "tools",
                "List should have at most 32 items after validation",
            );
        }
        if let Some(model) = &self.model {
            checks.length("model", model, 0, 128);
        }
        checks.range("max_steps", self.max_steps as f64, 1.0, MAX_STEPS as f64);
    }
}

#[derive(Deserialize)]
pub struct ToolTestBody {
    #[serde(flatten)]
    tool: HttpToolBody,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    arguments: Map<String, Value>,
}

impl Validate for ToolTestBody {
    fn validate(&mut self, checks: &mut Checks) {
        self.tool.validate(checks);
    }
}

#[derive(Deserialize)]
pub struct RunBody {
    name: String,
    #[serde(default)]
    arguments: Map<String, Value>,
}

impl Validate for RunBody {
    fn validate(&mut self, _: &mut Checks) {}
}

fn bad(detail: impl Into<String>) -> ApiError {
    ApiError::new(400, detail)
}

fn need_store(state: &AppState) -> ApiResult<&Store> {
    state
        .store()
        .ok_or_else(|| ApiError::new(503, "Tools need a database; set USAGE_DB_PATH"))
}

fn checked_name(name: &str, kind: &str) -> ApiResult<String> {
    let name = name.trim();
    if !name_pattern().is_match(name) {
        return Err(bad(
            "The name must start with a letter and use only letters, digits, \
             '_' and '-' (40 characters at most)",
        ));
    }
    if kind != "agent" && is_builtin(name) {
        return Err(bad(format!(
            "'{name}' is a built-in tool; pick another name"
        )));
    }
    if kind == "mcp" && name.contains("__") {
        return Err(bad("A server name cannot contain '__'"));
    }
    Ok(name.to_string())
}

fn can_edit(item: &ToolItem, principal: &Principal) -> bool {
    match &item.owner_id {
        None => principal.is_admin,
        Some(owner) => principal.user_id.as_deref() == Some(owner.as_str()),
    }
}

fn owner_for_new(principal: &Principal, shared: bool) -> ApiResult<Option<String>> {
    if shared {
        if !principal.is_admin {
            return Err(ApiError::new(
                403,
                "Only administrators can share with everyone",
            ));
        }
        return Ok(None);
    }
    if let Some(user_id) = &principal.user_id {
        return Ok(Some(user_id.clone()));
    }
    if principal.is_admin {
        return Ok(None);
    }
    Err(ApiError::new(
        403,
        "Sign in to make tools; an API key cannot own any",
    ))
}

async fn within_limit(state: &AppState, store: &Store, owner: Option<&str>) -> ApiResult<()> {
    let limit = state.settings.tool_items_per_user;
    if store.count_tool_items(owner).await? >= limit as i64 {
        return Err(ApiError::new(
            409,
            format!("You can have {limit} tools, servers and agents; delete one first"),
        ));
    }
    Ok(())
}

fn sealed_headers(
    state: &AppState,
    given: &Map<String, Value>,
    stored: Option<&Value>,
) -> ApiResult<Value> {
    if given.len() > MAX_HEADERS {
        return Err(bad(format!("At most {MAX_HEADERS} headers")));
    }
    let valid = Regex::new(r"^[A-Za-z0-9-]{1,64}$").expect("valid pattern");
    let kept = stored
        .and_then(|config| config.get("headers"))
        .and_then(Value::as_object);
    let mut sealed = Map::new();
    for (name, value) in given {
        let name = name.trim();
        if !valid.is_match(name) {
            return Err(bad(format!("'{name}' is not a valid header name")));
        }
        match value.as_str().filter(|v| !v.is_empty()) {
            Some(text) => {
                sealed.insert(name.to_string(), Value::String(state.secret_box.seal(text)));
            }
            None => match kept.and_then(|k| k.get(name)) {
                Some(previous) => {
                    sealed.insert(name.to_string(), previous.clone());
                }
                None => return Err(bad(format!("The header {name} needs a value"))),
            },
        }
    }
    Ok(Value::Object(sealed))
}

fn checked_schema(schema: &Value) -> ApiResult<Value> {
    let properties_ok = schema.get("properties").is_none_or(Value::is_object);
    if schema.get("type").and_then(Value::as_str) != Some("object") || !properties_ok {
        return Err(bad("parameters must be a JSON schema of type object"));
    }
    if schema.to_string().chars().count() > MAX_SCHEMA_BYTES {
        return Err(bad("parameters are too large"));
    }
    Ok(schema.clone())
}

fn fill_placeholders(url: &str) -> String {
    Regex::new(r"\{\w+\}")
        .expect("valid pattern")
        .replace_all(url, "x")
        .into_owned()
}

async fn checked_url(state: &AppState, url: &str, template: bool) -> ApiResult<String> {
    let url = url.trim();
    let probe = if template {
        fill_placeholders(url)
    } else {
        url.to_string()
    };
    check_url(&probe, &state.tool_settings)
        .await
        .map_err(|e| bad(e.to_string()))?;
    Ok(url.to_string())
}

fn view(item: &ToolItem, principal: &Principal) -> Value {
    let config = &item.config;
    let mut out = json!({
        "id": item.id,
        "kind": item.kind,
        "name": item.name,
        "description": config.get("description").cloned().unwrap_or(json!("")),
        "shared": item.owner_id.is_none(),
        "editable": can_edit(item, principal),
        "updated_at": item.updated_at,
    });
    let header_names = || {
        let mut names: Vec<String> = config
            .get("headers")
            .and_then(Value::as_object)
            .map(|h| h.keys().cloned().collect())
            .unwrap_or_default();
        names.sort();
        names
    };
    match item.kind.as_str() {
        "http" => {
            out["url"] = config["url"].clone();
            out["method"] = config["method"].clone();
            out["parameters"] = config["parameters"].clone();
            out["headers"] = json!(header_names());
        }
        "mcp" => {
            out["url"] = config["url"].clone();
            out["headers"] = json!(header_names());
            out["tools"] = Value::Array(
                config
                    .get("tools")
                    .and_then(Value::as_array)
                    .map(|tools| {
                        tools
                            .iter()
                            .map(|tool| {
                                json!({
                                    "name": tool_name(
                                        &item.name,
                                        tool.get("name").and_then(Value::as_str).unwrap_or(""),
                                    ),
                                    "description": tool.get("description").cloned().unwrap_or(json!("")),
                                    "parameters": match tool.get("parameters") {
                                        Some(p) if !p.is_null() => p.clone(),
                                        _ => json!({}),
                                    },
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default(),
            );
        }
        _ => {
            out["system_prompt"] = config.get("system_prompt").cloned().unwrap_or(json!(""));
            out["tools"] = config.get("tools").cloned().unwrap_or(json!([]));
            out["model"] = config.get("model").cloned().unwrap_or(Value::Null);
            out["max_steps"] = config
                .get("max_steps")
                .cloned()
                .unwrap_or(json!(DEFAULT_MAX_STEPS));
        }
    }
    out
}

fn known_names(items: &[ToolItem]) -> BTreeSet<String> {
    let mut names: BTreeSet<String> = builtin_tools()
        .iter()
        .map(|(name, _, _)| (*name).to_string())
        .collect();
    for item in items {
        match item.kind.as_str() {
            "http" => {
                names.insert(item.name.clone());
            }
            "mcp" => {
                names.insert(item.name.clone());
                for tool in item
                    .config
                    .get("tools")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    names.insert(tool_name(
                        &item.name,
                        tool.get("name").and_then(Value::as_str).unwrap_or(""),
                    ));
                }
            }
            _ => {}
        }
    }
    names
}

async fn item(
    store: &Store,
    item_id: &str,
    kind: &str,
    principal: &Principal,
) -> ApiResult<ToolItem> {
    let found = store.get_tool_item(item_id).await?;
    match found {
        Some(item)
            if item.kind == kind
                && (item.owner_id.is_none()
                    || item.owner_id.as_deref() == principal.user_id.as_deref()) =>
        {
            Ok(item)
        }
        _ => Err(ApiError::not_found("Not found")),
    }
}

async fn editable(
    store: &Store,
    item_id: &str,
    kind: &str,
    principal: &Principal,
) -> ApiResult<ToolItem> {
    let found = item(store, item_id, kind, principal).await?;
    if !can_edit(&found, principal) {
        return Err(ApiError::new(403, "Only its owner can change this"));
    }
    Ok(found)
}

struct Save<'a> {
    kind: &'a str,
    name: String,
    config: Value,
    item_id: Option<&'a str>,
    shared: bool,
    owner_id: Option<String>,
}

async fn save(
    state: &AppState,
    caller: &Caller,
    store: &Store,
    principal: &Principal,
    mut save: Save<'_>,
) -> ApiResult<Json<Value>> {
    if save.item_id.is_none() {
        save.owner_id = owner_for_new(principal, save.shared)?;
        within_limit(state, store, save.owner_id.as_deref()).await?;
    }
    let saved = store
        .save_tool_item(
            save.item_id,
            save.owner_id.as_deref(),
            save.kind,
            &save.name,
            &save.config,
        )
        .await
        .map_err(|error| match error {
            StoreError::DuplicateToolItem { .. } => ApiError::new(409, error.to_string()),
            other => ApiError::from(other),
        })?;
    caller
        .audit(
            state,
            &format!("{}_saved", save.kind),
            json!({"name": save.name, "shared": saved.owner_id.is_none()}),
        )
        .await;
    Ok(Json(view(&saved, principal)))
}

async fn catalog(State(state): State<AppState>, caller: Caller) -> ApiResult<Json<Value>> {
    let principal = caller.authenticate(&state).await?;
    let items = match state.store() {
        Some(store) => {
            store
                .list_tool_items(principal.user_id.as_deref(), None)
                .await?
        }
        None => Vec::new(),
    };
    let views: Vec<Value> = items.iter().map(|i| view(i, &principal)).collect();
    let of_kind =
        |kind: &str| -> Vec<&Value> { views.iter().filter(|v| v["kind"] == kind).collect() };
    Ok(Json(json!({
        "enabled": state.settings.tools_enabled,
        "writable": state.store().is_some()
            && (principal.user_id.is_some() || principal.is_admin),
        "builtin": builtin_tools().iter().map(|(name, description, parameters)| json!({
            "name": name, "description": description, "parameters": parameters,
        })).collect::<Vec<_>>(),
        "tools": of_kind("http"),
        "mcp": of_kind("mcp"),
        "agents": of_kind("agent"),
    })))
}

async fn http_config(
    state: &AppState,
    body: &HttpToolBody,
    stored: Option<&Value>,
) -> ApiResult<Value> {
    Ok(json!({
        "description": body.description.trim(),
        "url": checked_url(state, &body.url, true).await?,
        "method": body.method,
        "parameters": checked_schema(&body.parameters)?,
        "headers": sealed_headers(state, &body.headers, stored)?,
    }))
}

async fn create_tool(
    State(state): State<AppState>,
    caller: Caller,
    Valid(body): Valid<HttpToolBody>,
) -> ApiResult<Json<Value>> {
    let principal = caller.authenticate(&state).await?;
    let store = need_store(&state)?;
    let name = checked_name(&body.name, "http")?;
    let config = http_config(&state, &body, None).await?;
    save(
        &state,
        &caller,
        store,
        &principal,
        Save {
            kind: "http",
            name,
            config,
            item_id: None,
            shared: body.shared,
            owner_id: None,
        },
    )
    .await
}

async fn update_tool(
    State(state): State<AppState>,
    caller: Caller,
    Path(item_id): Path<String>,
    Valid(body): Valid<HttpToolBody>,
) -> ApiResult<Json<Value>> {
    let principal = caller.authenticate(&state).await?;
    let store = need_store(&state)?;
    let existing = editable(store, &item_id, "http", &principal).await?;
    let name = checked_name(&body.name, "http")?;
    let config = http_config(&state, &body, Some(&existing.config)).await?;
    save(
        &state,
        &caller,
        store,
        &principal,
        Save {
            kind: "http",
            name,
            config,
            item_id: Some(&item_id),
            shared: false,
            owner_id: existing.owner_id,
        },
    )
    .await
}

async fn delete_item(
    state: &AppState,
    caller: &Caller,
    item_id: &str,
    kind: &str,
) -> ApiResult<Json<Value>> {
    let principal = caller.authenticate(state).await?;
    let store = need_store(state)?;
    let found = editable(store, item_id, kind, &principal).await?;
    store.delete_tool_item(item_id).await?;
    caller
        .audit(
            state,
            &format!("{kind}_deleted"),
            json!({"name": found.name}),
        )
        .await;
    Ok(Json(json!({"deleted": true})))
}

async fn delete_tool(
    State(state): State<AppState>,
    caller: Caller,
    Path(item_id): Path<String>,
) -> ApiResult<Json<Value>> {
    delete_item(&state, &caller, &item_id, "http").await
}

async fn mcp_config(
    state: &AppState,
    body: &McpServerBody,
    stored: Option<&Value>,
) -> ApiResult<Value> {
    let url = checked_url(state, &body.url, false).await?;
    let headers = sealed_headers(state, &body.headers, stored)?;
    let plain = open_headers(&json!({"headers": headers}), &state.secret_box);
    let tools =
        discover(&url, &plain, &state.tool_settings)
            .await
            .map_err(|error| match error {
                ToolError::Blocked(message) => bad(message),
                other => bad(format!("Could not read tools from the server: {other}")),
            })?;
    Ok(json!({
        "description": body.description.trim(),
        "url": url,
        "headers": headers,
        "tools": tools,
    }))
}

async fn create_mcp_server(
    State(state): State<AppState>,
    caller: Caller,
    Valid(body): Valid<McpServerBody>,
) -> ApiResult<Json<Value>> {
    let principal = caller.authenticate(&state).await?;
    let store = need_store(&state)?;
    let name = checked_name(&body.name, "mcp")?;
    let config = mcp_config(&state, &body, None).await?;
    save(
        &state,
        &caller,
        store,
        &principal,
        Save {
            kind: "mcp",
            name,
            config,
            item_id: None,
            shared: body.shared,
            owner_id: None,
        },
    )
    .await
}

async fn update_mcp_server(
    State(state): State<AppState>,
    caller: Caller,
    Path(item_id): Path<String>,
    Valid(body): Valid<McpServerBody>,
) -> ApiResult<Json<Value>> {
    let principal = caller.authenticate(&state).await?;
    let store = need_store(&state)?;
    let existing = editable(store, &item_id, "mcp", &principal).await?;
    let name = checked_name(&body.name, "mcp")?;
    let config = mcp_config(&state, &body, Some(&existing.config)).await?;
    save(
        &state,
        &caller,
        store,
        &principal,
        Save {
            kind: "mcp",
            name,
            config,
            item_id: Some(&item_id),
            shared: false,
            owner_id: existing.owner_id,
        },
    )
    .await
}

async fn refresh_mcp_server(
    State(state): State<AppState>,
    caller: Caller,
    Path(item_id): Path<String>,
) -> ApiResult<Json<Value>> {
    let principal = caller.authenticate(&state).await?;
    let store = need_store(&state)?;
    let existing = editable(store, &item_id, "mcp", &principal).await?;
    let config = &existing.config;
    let headers: Map<String, Value> = config
        .get("headers")
        .and_then(Value::as_object)
        .map(|h| h.keys().map(|k| (k.clone(), Value::Null)).collect())
        .unwrap_or_default();
    let body = McpServerBody {
        name: existing.name.clone(),
        description: config
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        url: config["url"].as_str().unwrap_or("").to_string(),
        headers,
        shared: false,
    };
    let fresh = mcp_config(&state, &body, Some(config)).await?;
    save(
        &state,
        &caller,
        store,
        &principal,
        Save {
            kind: "mcp",
            name: existing.name.clone(),
            config: fresh,
            item_id: Some(&item_id),
            shared: false,
            owner_id: existing.owner_id.clone(),
        },
    )
    .await
}

async fn delete_mcp_server(
    State(state): State<AppState>,
    caller: Caller,
    Path(item_id): Path<String>,
) -> ApiResult<Json<Value>> {
    delete_item(&state, &caller, &item_id, "mcp").await
}

async fn agent_config(body: &AgentBody, store: &Store, principal: &Principal) -> ApiResult<Value> {
    let items = store
        .list_tool_items(principal.user_id.as_deref(), None)
        .await?;
    let known = known_names(&items);
    let unknown: Vec<&str> = body
        .tools
        .iter()
        .filter(|name| !known.contains(*name))
        .map(String::as_str)
        .collect();
    if !unknown.is_empty() {
        return Err(bad(format!("Unknown tools: {}", unknown.join(", "))));
    }
    let mut tools: Vec<&String> = Vec::new();
    for name in &body.tools {
        if !tools.contains(&name) {
            tools.push(name);
        }
    }
    let model = body.model.as_deref().unwrap_or("").trim();
    Ok(json!({
        "description": body.description.trim(),
        "system_prompt": body.system_prompt.trim(),
        "tools": tools,
        "model": if model.is_empty() { Value::Null } else { json!(model) },
        "max_steps": body.max_steps,
    }))
}

async fn create_agent(
    State(state): State<AppState>,
    caller: Caller,
    Valid(body): Valid<AgentBody>,
) -> ApiResult<Json<Value>> {
    let principal = caller.authenticate(&state).await?;
    let store = need_store(&state)?;
    let name = checked_name(&body.name, "agent")?;
    let config = agent_config(&body, store, &principal).await?;
    save(
        &state,
        &caller,
        store,
        &principal,
        Save {
            kind: "agent",
            name,
            config,
            item_id: None,
            shared: body.shared,
            owner_id: None,
        },
    )
    .await
}

async fn update_agent(
    State(state): State<AppState>,
    caller: Caller,
    Path(item_id): Path<String>,
    Valid(body): Valid<AgentBody>,
) -> ApiResult<Json<Value>> {
    let principal = caller.authenticate(&state).await?;
    let store = need_store(&state)?;
    let existing = editable(store, &item_id, "agent", &principal).await?;
    let name = checked_name(&body.name, "agent")?;
    let config = agent_config(&body, store, &principal).await?;
    save(
        &state,
        &caller,
        store,
        &principal,
        Save {
            kind: "agent",
            name,
            config,
            item_id: Some(&item_id),
            shared: false,
            owner_id: existing.owner_id,
        },
    )
    .await
}

async fn delete_agent(
    State(state): State<AppState>,
    caller: Caller,
    Path(item_id): Path<String>,
) -> ApiResult<Json<Value>> {
    delete_item(&state, &caller, &item_id, "agent").await
}

fn outcome_json(outcome: &veilgate_tools::ToolOutcome) -> Value {
    json!({
        "ok": outcome.ok,
        "result": outcome.text,
        "ms": (outcome.ms * 10.0).round() / 10.0,
    })
}

async fn run_tool(
    State(state): State<AppState>,
    caller: Caller,
    Valid(body): Valid<RunBody>,
) -> ApiResult<Json<Value>> {
    let principal = caller.authenticate(&state).await?;
    let toolset = toolset(
        &state,
        &principal,
        std::slice::from_ref(&body.name),
        DEFAULT_MAX_STEPS,
        None,
        true,
    )
    .await?;
    let arguments = Value::Object(body.arguments.clone()).to_string();
    let outcome = toolset.call(&body.name, &arguments).await;
    Ok(Json(outcome_json(&outcome)))
}

async fn test_tool(
    State(state): State<AppState>,
    caller: Caller,
    Valid(body): Valid<ToolTestBody>,
) -> ApiResult<Json<Value>> {
    let principal = caller.authenticate(&state).await?;
    if !state.settings.tools_enabled {
        return Err(ApiError::new(403, "Tools are turned off on this gateway"));
    }
    if principal.user_id.is_none() && !principal.is_admin {
        return Err(ApiError::new(
            403,
            "Sign in to make tools; an API key cannot own any",
        ));
    }
    let mut stored = None;
    if let (Some(id), Some(store)) = (&body.id, state.store())
        && !id.is_empty()
    {
        stored = Some(item(store, id, "http", &principal).await?.config);
    }
    let config = http_config(&state, &body.tool, stored.as_ref()).await?;
    let name = match body.tool.name.trim() {
        "" => "test".to_string(),
        other => other.to_string(),
    };
    let item = ToolItem {
        id: String::new(),
        owner_id: None,
        kind: "http".into(),
        name,
        config,
        created_at: 0.0,
        updated_at: 0.0,
    };
    let spec = http_spec(&item, &state.secret_box, &state.tool_settings);
    let mut toolset = Toolset::new(state.tool_settings.clone(), DEFAULT_MAX_STEPS, None);
    let spec_name = spec.name.clone();
    toolset.specs.insert(spec_name.clone(), spec);
    let arguments = Value::Object(body.arguments.clone()).to_string();
    let outcome = toolset.call(&spec_name, &arguments).await;
    Ok(Json(outcome_json(&outcome)))
}

async fn toolset(
    state: &AppState,
    principal: &Principal,
    names: &[String],
    max_steps: usize,
    agent_name: Option<String>,
    strict: bool,
) -> ApiResult<Toolset> {
    if !state.settings.tools_enabled {
        return Err(ApiError::new(403, "Tools are turned off on this gateway"));
    }
    let mut items = match state.store() {
        Some(store) => {
            store
                .list_tool_items(principal.user_id.as_deref(), None)
                .await?
        }
        None => Vec::new(),
    };
    items.sort_by_key(|item| item.owner_id.is_none());
    let (toolset, missing) = build_toolset(
        names,
        &items,
        &state.secret_box,
        &state.tool_settings,
        max_steps,
        agent_name,
    );
    if !missing.is_empty() && strict {
        return Err(ApiError::new(
            404,
            format!("Unknown tools: {}", missing.join(", ")),
        ));
    }
    Ok(toolset)
}

pub async fn with_tools(
    state: &AppState,
    mut request: ChatRequest,
    principal: &Principal,
) -> ApiResult<ChatRequest> {
    if request.agent.as_deref().is_none_or(str::is_empty) && request.tools.is_empty() {
        return Ok(request);
    }
    let mut names: Vec<String> = request.tools.clone();
    let mut max_steps = DEFAULT_MAX_STEPS;
    let mut agent_name = None;
    let agent_requested = request.agent.clone().filter(|a| !a.is_empty());
    if let Some(requested) = &agent_requested {
        let Some(store) = state.store() else {
            return Err(ApiError::new(
                503,
                "Agents need a database; set USAGE_DB_PATH",
            ));
        };
        let mut items = store
            .list_tool_items(principal.user_id.as_deref(), Some("agent"))
            .await?;
        items.sort_by_key(|item| item.owner_id.is_none());
        let Some(agent) = items
            .into_iter()
            .find(|item| &item.id == requested || &item.name == requested)
        else {
            return Err(ApiError::not_found(format!(
                "The agent '{requested}' does not exist"
            )));
        };
        let config = &agent.config;
        agent_name = Some(agent.name.clone());
        let mut merged: Vec<String> = Vec::new();
        for name in config
            .get("tools")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .chain(names.iter().cloned())
        {
            if !merged.contains(&name) {
                merged.push(name);
            }
        }
        names = merged;
        max_steps = config
            .get("max_steps")
            .and_then(Value::as_i64)
            .map_or(DEFAULT_MAX_STEPS, |n| n.max(0) as usize);
        let prompt = config
            .get("system_prompt")
            .and_then(Value::as_str)
            .unwrap_or("");
        if !prompt.is_empty() {
            request.messages =
                with_agent_prompt(std::mem::take(&mut request.messages), &agent.name, prompt);
        }
        if let Some(model) = config.get("model").and_then(Value::as_str)
            && !model.is_empty()
            && request.model.is_none()
        {
            request.model = Some(model.to_string());
        }
    }
    let built = toolset(
        state,
        principal,
        &names,
        max_steps,
        agent_name,
        agent_requested.is_none(),
    )
    .await?;
    request.toolset = (!built.is_empty()).then(|| std::sync::Arc::new(built));
    Ok(request)
}

fn with_agent_prompt(mut messages: Vec<ChatMessage>, name: &str, prompt: &str) -> Vec<ChatMessage> {
    let position = messages
        .iter()
        .take_while(|message| message.role == "system")
        .count();
    messages.insert(
        position,
        ChatMessage::text(
            "system",
            &format!("{}\n{prompt}", AGENT_HEADING.replace("{name}", name)),
        ),
    );
    messages
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/veilgate/tools", get(catalog).post(create_tool))
        .route("/v1/veilgate/tools/run", post(run_tool))
        .route("/v1/veilgate/tools/test", post(test_tool))
        .route(
            "/v1/veilgate/tools/{item_id}",
            put(update_tool).delete(delete_tool),
        )
        .route("/v1/veilgate/mcp-servers", post(create_mcp_server))
        .route(
            "/v1/veilgate/mcp-servers/{item_id}",
            put(update_mcp_server).delete(delete_mcp_server),
        )
        .route(
            "/v1/veilgate/mcp-servers/{item_id}/refresh",
            post(refresh_mcp_server),
        )
        .route("/v1/veilgate/agents", post(create_agent))
        .route(
            "/v1/veilgate/agents/{item_id}",
            put(update_agent).delete(delete_agent),
        )
}
