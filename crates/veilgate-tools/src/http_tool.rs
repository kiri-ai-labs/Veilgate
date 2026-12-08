use reqwest::Method;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, USER_AGENT};
use serde_json::{Map, Value};
use url::Url;

use crate::ToolError;
use crate::netguard::{ToolSettings, blocked_in, check_url, guarded_client};

pub const METHODS: [&str; 5] = ["GET", "POST", "PUT", "PATCH", "DELETE"];
pub const MAX_REDIRECTS: usize = 3;

pub fn value_text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

const SAFE: &[u8] = b"_.-~";

pub fn quote(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || SAFE.contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn quote_plus(text: &str) -> String {
    quote(text).replace("%20", "+")
}

pub fn filled_url(
    template: &str,
    arguments: &Map<String, Value>,
) -> Result<(String, Map<String, Value>), String> {
    let mut rest = arguments.clone();
    let mut out = String::new();
    let chars: Vec<char> = template.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '{'
            && let Some(close) = chars[i + 1..].iter().position(|c| *c == '}')
        {
            let name: String = chars[i + 1..i + 1 + close].iter().collect();
            if !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_') {
                let value = rest
                    .shift_remove(&name)
                    .ok_or_else(|| format!("The argument '{name}' is missing"))?;
                out.push_str(&quote(&value_text(&value)));
                i += close + 2;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    Ok((out, rest))
}

pub fn describe(error: &reqwest::Error) -> String {
    let mut message = error.to_string();
    let mut source = std::error::Error::source(error);
    while let Some(inner) = source {
        message = inner.to_string();
        source = inner.source();
    }
    message
}

fn with_query(url: &str, params: &Map<String, Value>) -> Result<String, String> {
    let mut parsed = Url::parse(url).map_err(|e| e.to_string())?;
    let mut merged: Vec<(String, Vec<String>)> = Vec::new();
    for (key, value) in parsed.query_pairs() {
        match merged.iter_mut().find(|(k, _)| *k == key) {
            Some((_, values)) => values.push(value.to_string()),
            None => merged.push((key.to_string(), vec![value.to_string()])),
        }
    }
    for (key, value) in params {
        let text = match value {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        };
        match merged.iter_mut().find(|(k, _)| k == key) {
            Some((_, values)) => *values = vec![text],
            None => merged.push((key.clone(), vec![text])),
        }
    }
    let query = merged
        .iter()
        .flat_map(|(k, values)| {
            values
                .iter()
                .map(move |v| format!("{}={}", quote_plus(k), quote_plus(v)))
        })
        .collect::<Vec<_>>()
        .join("&");
    parsed.set_query(Some(&query));
    Ok(parsed.to_string())
}

pub async fn call_http_tool(
    config: &Value,
    headers: &[(String, String)],
    arguments: &Map<String, Value>,
    settings: &ToolSettings,
) -> Result<String, ToolError> {
    let method_name = config
        .get("method")
        .map(value_text)
        .unwrap_or_else(|| "GET".into())
        .to_uppercase();
    let template = config.get("url").map(value_text).unwrap_or_default();
    let (mut url, rest) = filled_url(&template, arguments).map_err(ToolError::Failed)?;
    let mut method = Method::from_bytes(method_name.as_bytes())
        .map_err(|_| ToolError::failed(format!("Unsupported method {method_name}")))?;
    let mut with_body = !matches!(method_name.as_str(), "GET" | "DELETE");
    let mut params = !with_body;
    let mut header_map = HeaderMap::new();
    header_map.insert(
        USER_AGENT,
        HeaderValue::from_static("VeilgateGateway-Tool/1.0"),
    );
    for (name, value) in headers {
        let name = HeaderName::from_bytes(name.as_bytes())
            .map_err(|_| ToolError::failed(format!("Invalid header name {name}")))?;
        let value = HeaderValue::from_str(value)
            .map_err(|_| ToolError::failed("Invalid header value".to_string()))?;
        header_map.insert(name, value);
    }
    let client =
        guarded_client(settings, header_map).map_err(|e| ToolError::failed(e.to_string()))?;
    for _ in 0..=MAX_REDIRECTS {
        check_url(&url, settings).await?;
        let target = if params && !rest.is_empty() {
            with_query(&url, &rest).map_err(ToolError::Failed)?
        } else {
            url.clone()
        };
        let mut request = client.request(method.clone(), &target);
        if with_body {
            request = request.json(&rest);
        }
        let response = request.send().await.map_err(|e| match blocked_in(&e) {
            Some(blocked) => ToolError::from(blocked),
            None if e.is_timeout() => ToolError::failed("timed out"),
            None => ToolError::failed(describe(&e)),
        })?;
        let status = response.status();
        if status.is_redirection()
            && let Some(location) = response
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
        {
            url = Url::parse(&url)
                .and_then(|base| base.join(location))
                .map(|u| u.to_string())
                .map_err(|e| ToolError::failed(e.to_string()))?;
            if matches!(status.as_u16(), 301..=303) {
                method = Method::GET;
                with_body = false;
                params = false;
            }
            continue;
        }
        let body = response.text().await.map_err(|e| match blocked_in(&e) {
            Some(blocked) => ToolError::from(blocked),
            None => ToolError::failed(describe(&e)),
        })?;
        if status.as_u16() >= 400 {
            let shown: String = body.chars().take(500).collect();
            return Err(ToolError::failed(format!(
                "HTTP {}: {shown}",
                status.as_u16()
            )));
        }
        return Ok(body);
    }
    Err(ToolError::failed("Too many redirects"))
}
