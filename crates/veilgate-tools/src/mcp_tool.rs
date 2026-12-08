use std::collections::HashMap;
use std::future::Future;

use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use rmcp::ServiceExt;
use rmcp::model::CallToolRequestParams;
use rmcp::transport::StreamableHttpClientTransport;
use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
use serde_json::{Map, Value, json};

use crate::ToolError;
use crate::netguard::{ToolSettings, check_url, guarded_client};

pub const MAX_TOOL_NAME: usize = 64;
const MAX_TOOLS: usize = 100;

pub fn tool_name(server: &str, tool: &str) -> String {
    let mut out = String::new();
    let mut in_run = false;
    for c in format!("{server}__{tool}").chars() {
        if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
            out.push(c);
            in_run = false;
        } else if !in_run {
            out.push('_');
            in_run = true;
        }
    }
    out.chars().take(MAX_TOOL_NAME).collect()
}

fn header_pairs(
    headers: &[(String, String)],
) -> Result<(HeaderMap, HashMap<HeaderName, HeaderValue>), ToolError> {
    let mut map = HeaderMap::new();
    let mut custom = HashMap::new();
    for (name, value) in headers {
        let name = HeaderName::from_bytes(name.as_bytes())
            .map_err(|_| ToolError::failed(format!("Invalid header name {name}")))?;
        let value = HeaderValue::from_str(value)
            .map_err(|_| ToolError::failed("Invalid header value".to_string()))?;
        map.insert(name.clone(), value.clone());
        custom.insert(name, value);
    }
    Ok((map, custom))
}

async fn with_session<T, F, Fut>(
    url: &str,
    headers: &[(String, String)],
    settings: &ToolSettings,
    work: F,
) -> Result<T, ToolError>
where
    F: FnOnce(rmcp::service::RunningService<rmcp::RoleClient, ()>) -> Fut,
    Fut: Future<Output = Result<T, ToolError>>,
{
    check_url(url, settings).await?;
    let (map, custom) = header_pairs(headers)?;
    let client = guarded_client(settings, map).map_err(|e| ToolError::failed(e.to_string()))?;
    let config =
        StreamableHttpClientTransportConfig::with_uri(url.to_string()).custom_headers(custom);
    let transport = StreamableHttpClientTransport::with_client(client, config);
    let run = async {
        let service = ().serve(transport).await.map_err(|e| ToolError::failed(e.to_string()))?;
        work(service).await
    };
    match tokio::time::timeout(settings.timeout * 2, run).await {
        Ok(result) => result,
        Err(_) => Err(ToolError::Timeout),
    }
}

pub async fn discover(
    url: &str,
    headers: &[(String, String)],
    settings: &ToolSettings,
) -> Result<Vec<Value>, ToolError> {
    with_session(url, headers, settings, |mut service| async move {
        let listed = service
            .list_all_tools()
            .await
            .map_err(|e| ToolError::failed(e.to_string()));
        let _ = service.close().await;
        let tools = listed?;
        Ok(tools
            .into_iter()
            .take(MAX_TOOLS)
            .map(|tool| {
                let parameters = if tool.input_schema.is_empty() {
                    json!({"type": "object", "properties": {}})
                } else {
                    Value::Object((*tool.input_schema).clone())
                };
                json!({
                    "name": tool.name,
                    "description": tool.description.map(|d| d.to_string()).unwrap_or_default(),
                    "parameters": parameters,
                })
            })
            .collect())
    })
    .await
}

fn result_text(content: &[Value]) -> String {
    content
        .iter()
        .map(|block| match block.get("text").and_then(Value::as_str) {
            Some(text) => text.to_string(),
            None => format!(
                "[{} content]",
                block
                    .get("type")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown")
            ),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub async fn call_mcp_tool(
    url: &str,
    headers: &[(String, String)],
    tool: &str,
    arguments: &Map<String, Value>,
    settings: &ToolSettings,
) -> Result<String, ToolError> {
    let tool = tool.to_string();
    let arguments = arguments.clone();
    with_session(url, headers, settings, |mut service| async move {
        let mut params = CallToolRequestParams::new(tool);
        params.arguments = Some(arguments);
        let called = service
            .call_tool(params)
            .await
            .map_err(|e| ToolError::failed(e.to_string()));
        let _ = service.close().await;
        let result = called?;
        let content: Vec<Value> = result
            .content
            .iter()
            .filter_map(|block| serde_json::to_value(block).ok())
            .collect();
        let text = result_text(&content);
        if result.is_error == Some(true) {
            return Err(ToolError::failed(if text.is_empty() {
                "The tool reported an error".to_string()
            } else {
                text
            }));
        }
        Ok(text)
    })
    .await
}
