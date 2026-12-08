use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Instant;

use indexmap::IndexMap;
use serde_json::{Map, Value, json};
use veilgate_store::SecretBox;
use veilgate_store::repo::tools::ToolItem;

use crate::ToolError;
use crate::builtin::{builtin_tools, is_builtin, run_builtin};
use crate::http_tool::call_http_tool;
use crate::mcp_tool::{call_mcp_tool, tool_name};
use crate::netguard::ToolSettings;

pub const DEFAULT_MAX_STEPS: usize = 6;
pub const MAX_STEPS: usize = 12;

type RunFuture = Pin<Box<dyn Future<Output = Result<String, ToolError>> + Send>>;
type RunFn = Arc<dyn Fn(Map<String, Value>) -> RunFuture + Send + Sync>;

#[derive(Clone)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub parameters: Value,
    pub run: RunFn,
    pub source: &'static str,
}

impl std::fmt::Debug for ToolSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ToolSpec")
            .field("name", &self.name)
            .field("source", &self.source)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolOutcome {
    pub ok: bool,
    pub text: String,
    pub ms: f64,
}

#[derive(Debug, Clone)]
pub struct Toolset {
    pub specs: IndexMap<String, ToolSpec>,
    pub max_steps: usize,
    pub agent_name: Option<String>,
    settings: Arc<ToolSettings>,
}

fn empty_schema() -> Value {
    json!({"type": "object", "properties": {}})
}

impl Toolset {
    pub fn new(settings: Arc<ToolSettings>, max_steps: usize, agent_name: Option<String>) -> Self {
        Self {
            specs: IndexMap::new(),
            max_steps,
            agent_name,
            settings,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.specs.is_empty()
    }

    pub fn schemas(&self) -> Vec<Value> {
        self.specs
            .values()
            .map(|spec| {
                let parameters = match &spec.parameters {
                    Value::Null => empty_schema(),
                    Value::Object(map) if map.is_empty() => empty_schema(),
                    other => other.clone(),
                };
                json!({
                    "type": "function",
                    "function": {
                        "name": spec.name,
                        "description": spec.description.chars().take(1000).collect::<String>(),
                        "parameters": parameters,
                    },
                })
            })
            .collect()
    }

    pub async fn call(&self, name: &str, raw_arguments: &str) -> ToolOutcome {
        let started = Instant::now();
        let max = self.settings.max_result_chars;
        let outcome = |ok: bool, text: String| {
            let text = if text.chars().count() > max {
                format!(
                    "{}\n… (shortened)",
                    text.chars().take(max).collect::<String>()
                )
            } else {
                text
            };
            ToolOutcome {
                ok,
                text,
                ms: started.elapsed().as_secs_f64() * 1000.0,
            }
        };
        let Some(spec) = self.specs.get(name) else {
            return outcome(false, format!("There is no tool named {name}."));
        };
        let raw = if raw_arguments.is_empty() {
            "{}"
        } else {
            raw_arguments
        };
        let arguments = match serde_json::from_str::<Value>(raw) {
            Ok(Value::Object(map)) => map,
            Ok(_) => {
                return outcome(
                    false,
                    "The arguments were not valid: The arguments must be a JSON object".into(),
                );
            }
            Err(error) => {
                return outcome(false, format!("The arguments were not valid: {error}"));
            }
        };
        let run = (spec.run)(arguments);
        match tokio::time::timeout(self.settings.timeout * 2, run).await {
            Ok(Ok(text)) => outcome(true, text),
            Ok(Err(ToolError::Blocked(message))) => outcome(false, format!("Blocked: {message}")),
            Ok(Err(ToolError::Timeout)) | Err(_) => {
                outcome(false, "The tool took too long.".into())
            }
            Ok(Err(ToolError::Failed(message))) => {
                tracing::info!("Tool {name} failed: {message}");
                outcome(false, format!("The tool failed: {message}"))
            }
        }
    }
}

pub fn open_headers(config: &Value, sealer: &SecretBox) -> Vec<(String, String)> {
    config
        .get("headers")
        .and_then(Value::as_object)
        .map(|headers| {
            headers
                .iter()
                .map(|(name, value)| {
                    let text = value
                        .as_str()
                        .map(str::to_string)
                        .unwrap_or_else(|| crate::http_tool::value_text(value));
                    (name.clone(), sealer.open(&text))
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn http_spec(item: &ToolItem, sealer: &SecretBox, settings: &Arc<ToolSettings>) -> ToolSpec {
    let config = item.config.clone();
    let headers = open_headers(&config, sealer);
    let settings = settings.clone();
    let run_config = config.clone();
    ToolSpec {
        name: item.name.clone(),
        description: config
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        parameters: non_empty(config.get("parameters")),
        run: Arc::new(move |arguments| {
            let (config, headers, settings) =
                (run_config.clone(), headers.clone(), settings.clone());
            Box::pin(async move { call_http_tool(&config, &headers, &arguments, &settings).await })
        }),
        source: "http",
    }
}

fn non_empty(value: Option<&Value>) -> Value {
    match value {
        Some(Value::Object(map)) if !map.is_empty() => Value::Object(map.clone()),
        _ => empty_schema(),
    }
}

fn mcp_specs(item: &ToolItem, sealer: &SecretBox, settings: &Arc<ToolSettings>) -> Vec<ToolSpec> {
    let config = &item.config;
    let headers = open_headers(config, sealer);
    let url = config
        .get("url")
        .map(crate::http_tool::value_text)
        .unwrap_or_default();
    config
        .get("tools")
        .and_then(Value::as_array)
        .map(|tools| {
            tools
                .iter()
                .map(|tool| {
                    let remote = tool
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let (url, headers, settings, name) = (
                        url.clone(),
                        headers.clone(),
                        settings.clone(),
                        remote.clone(),
                    );
                    ToolSpec {
                        name: tool_name(&item.name, &remote),
                        description: tool
                            .get("description")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                        parameters: non_empty(tool.get("parameters")),
                        run: Arc::new(move |arguments| {
                            let (url, headers, settings, name) =
                                (url.clone(), headers.clone(), settings.clone(), name.clone());
                            Box::pin(async move {
                                call_mcp_tool(&url, &headers, &name, &arguments, &settings).await
                            })
                        }),
                        source: "mcp",
                    }
                })
                .collect()
        })
        .unwrap_or_default()
}

fn builtin_spec(name: &str, settings: &Arc<ToolSettings>) -> ToolSpec {
    let (_, description, parameters) = builtin_tools()
        .into_iter()
        .find(|(n, _, _)| *n == name)
        .unwrap_or((" ", "", empty_schema()));
    let settings = settings.clone();
    let tool = name.to_string();
    ToolSpec {
        name: name.to_string(),
        description: description.to_string(),
        parameters,
        run: Arc::new(move |arguments| {
            let (settings, tool) = (settings.clone(), tool.clone());
            Box::pin(async move { run_builtin(&tool, &arguments, &settings).await })
        }),
        source: "builtin",
    }
}

pub fn build_toolset(
    names: &[String],
    items: &[ToolItem],
    sealer: &SecretBox,
    settings: &Arc<ToolSettings>,
    max_steps: usize,
    agent_name: Option<String>,
) -> (Toolset, Vec<String>) {
    if !settings.enabled {
        return (
            Toolset::new(settings.clone(), max_steps, agent_name),
            names.to_vec(),
        );
    }
    let mut http: HashMap<&str, &ToolItem> = HashMap::new();
    let mut servers: IndexMap<&str, &ToolItem> = IndexMap::new();
    for item in items {
        match item.kind.as_str() {
            "http" => {
                http.entry(item.name.as_str()).or_insert(item);
            }
            "mcp" => {
                servers.entry(item.name.as_str()).or_insert(item);
            }
            _ => {}
        }
    }
    let mut all_mcp: HashMap<String, ToolSpec> = HashMap::new();
    for item in servers.values() {
        for spec in mcp_specs(item, sealer, settings) {
            all_mcp.insert(spec.name.clone(), spec);
        }
    }
    let mut toolset = Toolset::new(settings.clone(), max_steps.clamp(1, MAX_STEPS), agent_name);
    let mut missing = Vec::new();
    for name in names {
        if is_builtin(name) {
            toolset
                .specs
                .insert(name.clone(), builtin_spec(name, settings));
        } else if let Some(item) = http.get(name.as_str()) {
            toolset
                .specs
                .insert(name.clone(), http_spec(item, sealer, settings));
        } else if let Some(item) = servers.get(name.as_str()) {
            for spec in mcp_specs(item, sealer, settings) {
                toolset.specs.insert(spec.name.clone(), spec);
            }
        } else if let Some(spec) = all_mcp.get(name) {
            toolset.specs.insert(name.clone(), spec.clone());
        } else {
            missing.push(name.clone());
        }
    }
    (toolset, missing)
}
