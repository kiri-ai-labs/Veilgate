use serde_json::Value;

use crate::types::{ChatResult, Redaction};
use crate::util::now_ms;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tone {
    Info,
    Ok,
    Warn,
    Error,
}

impl Tone {
    pub fn class(self) -> &'static str {
        match self {
            Tone::Info => "info",
            Tone::Ok => "ok",
            Tone::Warn => "warn",
            Tone::Error => "error",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct LogLine {
    pub at: f64,
    pub tone: Tone,
    pub tag: String,
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LogStatus {
    Running,
    Done,
    Stopped,
    Failed,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LogEntry {
    pub id: String,
    pub started_at: f64,
    pub prompt: String,
    pub selection: String,
    pub status: LogStatus,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub lines: Vec<LogLine>,
    pub masked: Vec<Redaction>,
}

pub const MAX_LOG_ENTRIES: usize = 50;

pub fn data_label(kind: &str) -> String {
    match kind {
        "email" => "email",
        "taiwan_mobile" => "mobile number",
        "taiwan_landline" => "landline",
        "taiwan_id" => "national ID",
        "taiwan_resident_certificate" => "resident certificate",
        "taiwan_ubn" => "business ID",
        "passport" => "passport",
        "nhi_card" => "NHI card",
        "credit_card" => "credit card",
        "address" => "address",
        "api_key" => "API key",
        "jwt" => "access token",
        "private_key" => "private key",
        "password" => "password",
        "person_name" => "name",
        "other" => "other (found by the analysis model)",
        _ => kind,
    }
    .to_string()
}

fn list(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|a| a.iter().map(text_of).collect())
        .unwrap_or_default()
}

pub fn text_of(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn field(event: &Value, key: &str) -> String {
    event.get(key).map(text_of).unwrap_or_default()
}

fn ms(value: Option<f64>) -> String {
    match value {
        None => "—".into(),
        Some(v) if v >= 1000.0 => format!("{:.2} s", v / 1000.0),
        Some(v) => format!("{} ms", v.round()),
    }
}

fn upper(provider: &str) -> &'static str {
    if provider == "cloud" {
        "CLOUD"
    } else {
        "LOCAL"
    }
}

fn line(tone: Tone, tag: &str, text: String) -> LogLine {
    LogLine {
        at: now_ms(),
        tone,
        tag: tag.into(),
        text,
    }
}

pub fn new_entry(id: String, prompt: &str, selection: &str) -> LogEntry {
    LogEntry {
        id,
        started_at: now_ms(),
        prompt: prompt.into(),
        selection: selection.into(),
        status: LogStatus::Running,
        provider: None,
        model: None,
        lines: vec![line(
            Tone::Info,
            "request",
            format!("{} characters · mode {selection}", prompt.chars().count()),
        )],
        masked: Vec::new(),
    }
}

fn squash(text: &str, max: usize) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(max)
        .collect()
}

pub fn apply_event(mut entry: LogEntry, event: &Value) -> LogEntry {
    let kind = field(event, "type");
    match kind.as_str() {
        "analysis_started" => entry.lines.push(line(
            Tone::Info,
            "analyze",
            "checking this request on the gateway machine".into(),
        )),
        "analysis_completed" => {
            let types: Vec<String> = list(event.get("personal_data_types"))
                .iter()
                .map(|t| data_label(t))
                .collect();
            let source = match field(event, "source").as_str() {
                "llm" => "the local analysis model",
                "rules" => "built-in rules",
                _ => "cache",
            };
            entry.lines.push(line(
                Tone::Info,
                "analyze",
                format!(
                    "difficulty {} · task {} · analysis by {source}",
                    field(event, "complexity"),
                    field(event, "task_type")
                ),
            ));
            let found = event
                .get("contains_personal_data")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            entry.lines.push(if found {
                line(
                    Tone::Warn,
                    "privacy",
                    format!(
                        "personal data found: {}",
                        if types.is_empty() {
                            "unspecified".into()
                        } else {
                            types.join(", ")
                        }
                    ),
                )
            } else {
                line(Tone::Ok, "privacy", "no personal data found".into())
            });
        }
        "guard" => {
            let action = field(event, "action");
            if field(event, "kind") == "injection" {
                entry.lines.push(line(
                    Tone::Warn,
                    "guard",
                    format!(
                        "possible prompt injection ({}) · action {action}",
                        list(event.get("signals")).join(", ")
                    ),
                ));
            } else {
                entry.lines.push(line(
                    Tone::Warn,
                    "guard",
                    format!(
                        "answer contained {} · action {action}",
                        list(event.get("types")).join(", ")
                    ),
                ));
            }
        }
        "routed" => {
            let masked: Vec<Redaction> = event
                .get("redactions")
                .and_then(|r| serde_json::from_value(r.clone()).ok())
                .unwrap_or_default();
            let provider = if field(event, "provider") == "cloud" {
                "cloud"
            } else {
                "local"
            };
            let rule = field(event, "rule");
            entry.lines.push(line(
                Tone::Ok,
                "route",
                format!(
                    "{} → {} ({}){}",
                    upper(provider),
                    field(event, "model"),
                    field(event, "provider_name"),
                    if rule.is_empty() {
                        String::new()
                    } else {
                        format!(" · rule {rule}")
                    }
                ),
            ));
            entry
                .lines
                .push(line(Tone::Info, "why", field(event, "reason")));
            entry.lines.push(if masked.is_empty() {
                line(Tone::Info, "mask", "nothing needed masking".into())
            } else {
                line(
                    Tone::Warn,
                    "mask",
                    format!(
                        "{} value{} replaced before the model saw the text",
                        masked.len(),
                        if masked.len() == 1 { "" } else { "s" }
                    ),
                )
            });
            for item in &masked {
                entry.lines.push(line(
                    Tone::Warn,
                    "mask",
                    format!(
                        "{}  {}  \"{}\"",
                        item.placeholder,
                        data_label(&item.kind),
                        item.value
                    ),
                ));
            }
            entry.provider = Some(provider.into());
            entry.model = Some(field(event, "model"));
            entry.masked = masked;
        }
        "tool_call" => entry.lines.push(line(
            Tone::Info,
            "tool",
            format!(
                "{} ← {}",
                field(event, "name"),
                field(event, "arguments")
                    .chars()
                    .take(200)
                    .collect::<String>()
            ),
        )),
        "tool_result" => {
            let ok = event.get("ok").and_then(Value::as_bool).unwrap_or(false);
            entry.lines.push(line(
                if ok { Tone::Ok } else { Tone::Warn },
                "tool",
                format!(
                    "{} {} in {} ms · {}",
                    field(event, "name"),
                    if ok { "returned" } else { "failed" },
                    field(event, "ms"),
                    squash(&field(event, "content"), 160)
                ),
            ));
        }
        "fallback" => entry.lines.push(line(
            Tone::Warn,
            "fallback",
            format!(
                "{} → {} ({}) · {}",
                upper(&field(event, "from")),
                upper(&field(event, "to")),
                field(event, "to_provider"),
                field(event, "reason")
            ),
        )),
        "generation_started" => {
            entry.lines.push(line(
                Tone::Info,
                "generate",
                format!(
                    "{} ({}) started",
                    field(event, "model"),
                    field(event, "provider_name")
                ),
            ));
            entry.provider = Some(if field(event, "provider") == "cloud" {
                "cloud".into()
            } else {
                "local".into()
            });
            entry.model = Some(field(event, "model"));
        }
        _ => {}
    }
    entry
}

pub fn finish_entry(mut entry: LogEntry, result: &ChatResult) -> LogEntry {
    let usage = result.usage.as_ref().and_then(|u| u.generation.as_ref());
    let perf = result.performance.as_ref();
    let seconds = perf.map_or(0.0, |p| p.generation_ms) / 1000.0;
    let speed = usage
        .filter(|_| seconds > 0.0)
        .map(|u| format!(" · {:.1} tok/s", u.completion_tokens as f64 / seconds))
        .unwrap_or_default();
    entry.lines.push(line(
        Tone::Ok,
        "done",
        format!(
            "answered by {} · analysis {} · generation {} · total {}",
            result.model,
            ms(perf.map(|p| p.analysis_ms)),
            ms(perf.map(|p| p.generation_ms)),
            ms(perf.map(|p| p.total_ms))
        ),
    ));
    if let Some(u) = usage {
        entry.lines.push(line(
            Tone::Info,
            "tokens",
            format!(
                "{} in · {} out{speed}",
                u.prompt_tokens, u.completion_tokens
            ),
        ));
    }
    if let Some(from) = &result.routing.fallback_from {
        entry.lines.push(line(
            Tone::Warn,
            "fallback",
            format!("the first choice ({from}) failed"),
        ));
    }
    if let Some(findings) = result
        .routing
        .output_findings
        .as_ref()
        .filter(|f| !f.is_empty())
    {
        entry.lines.push(line(
            Tone::Warn,
            "guard",
            format!("answer checked: {}", findings.join(", ")),
        ));
    }
    entry.status = LogStatus::Done;
    entry.provider = Some(result.provider().name().into());
    entry.model = Some(result.model.clone());
    entry
}

pub fn fail_entry(mut entry: LogEntry, message: &str, stopped: bool) -> LogEntry {
    entry.status = if stopped {
        LogStatus::Stopped
    } else {
        LogStatus::Failed
    };
    entry.lines.push(line(
        if stopped { Tone::Warn } else { Tone::Error },
        if stopped { "stopped" } else { "error" },
        message.into(),
    ));
    entry
}
