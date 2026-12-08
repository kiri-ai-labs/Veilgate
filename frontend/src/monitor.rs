use dioxus::prelude::*;

use crate::api;
use crate::request_log::{LogEntry, LogStatus};
use crate::types::{Conversation, Phase, UsageStats};
use crate::util::{clock, day_back, timezone_offset_minutes};

fn phase_label(phase: Phase) -> &'static str {
    match phase {
        Phase::Idle => "Waiting",
        Phase::Sending => "Sending",
        Phase::Analyzing => "Analyzing locally",
        Phase::Analyzed => "Analyzed",
        Phase::Routing => "Routing",
        Phase::Generating => "Generating",
        Phase::Complete => "Completed",
        Phase::Failed => "Failed",
    }
}

fn format_usd(value: f64) -> String {
    if value >= 1.0 {
        format!("${value:.2}")
    } else if value >= 0.0001 {
        format!("${value:.4}")
    } else if value > 0.0 {
        "<$0.0001".into()
    } else {
        "$0".into()
    }
}

fn status_label(status: LogStatus) -> &'static str {
    match status {
        LogStatus::Running => "running",
        LogStatus::Done => "done",
        LogStatus::Stopped => "stopped",
        LogStatus::Failed => "failed",
    }
}

fn status_class(status: LogStatus) -> &'static str {
    status_label(status)
}

#[component]
fn LogBlock(entry: LogEntry, number: usize, open: bool) -> Element {
    let snippet: String = entry
        .prompt
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let short: String = snippet.chars().take(60).collect();
    let ellipsis = if snippet.chars().count() > 60 {
        "…"
    } else {
        ""
    };
    let provider = entry.provider.clone();
    let provider_class = provider.clone().unwrap_or_else(|| "pending".into());
    let provider_text = match provider.as_deref() {
        Some("cloud") => "CLOUD",
        Some(_) => "LOCAL",
        None => "···",
    };
    let model = entry
        .model
        .clone()
        .filter(|m| !m.is_empty())
        .unwrap_or_else(|| "routing…".into());
    rsx! {
        details { class: "log-entry {status_class(entry.status)}", open,
            summary {
                span { class: "terminal-provider {provider_class}", "{provider_text}" }
                span { class: "log-title", b { "#{number} {model}" } small { "{short}{ellipsis}" } }
                span { class: "log-meta", "{clock(entry.started_at)} · {status_label(entry.status)}" }
            }
            div { class: "log-lines",
                for (index, line) in entry.lines.iter().enumerate() {
                    div { key: "{index}", class: "log-line {line.tone.class()}",
                        time { "{clock(line.at)}" }
                        span { class: "log-tag", "{line.tag}" }
                        span { class: "log-text", "{line.text}" }
                    }
                }
            }
        }
    }
}

fn pricing_notes(stats: &UsageStats) -> Option<Element> {
    let pricing = stats.pricing.as_ref()?;
    if pricing.unknown.is_empty() && pricing.fuzzy.is_empty() && pricing.baseline_unknown.is_empty()
    {
        return None;
    }
    let plural = |n: u64| if n == 1 { "" } else { "s" };
    let unknown_count: u64 = pricing.unknown.iter().map(|i| i.requests).sum();
    let baseline_count: u64 = pricing.baseline_unknown.iter().map(|i| i.requests).sum();
    let unknown_models: Vec<&str> = pricing.unknown.iter().map(|i| i.model.as_str()).collect();
    let baseline_models: Vec<&str> = pricing
        .baseline_unknown
        .iter()
        .map(|i| i.model.as_str())
        .collect();
    let fuzzy: Vec<String> = pricing
        .fuzzy
        .iter()
        .map(|i| format!("{} → {}", i.model, i.matched))
        .collect();
    Some(rsx! {
        section { class: "pricing-notes", "aria-label": "About the cost figures",
            if !pricing.unknown.is_empty() {
                p { class: "warn", b { "No price for {unknown_models.join(\", \")}." } " {unknown_count} request{plural(unknown_count)} counted as no saving. Add the price under Settings → Models → Model prices." }
            }
            if !pricing.baseline_unknown.is_empty() {
                p { class: "warn", b { "The comparison model {baseline_models.join(\", \")} has no price," } " so savings read as $0 for {baseline_count} request{plural(baseline_count)}." }
            }
            if !pricing.fuzzy.is_empty() {
                p { b { "Priced by similar name:" } " {fuzzy.join(\", \")}. Check these under Model prices." }
            }
        }
    })
}

#[component]
pub fn MonitorPanel(
    conversations: Vec<Conversation>,
    phase: Phase,
    refresh_key: u32,
    log: Vec<LogEntry>,
    on_clear_log: EventHandler<()>,
) -> Element {
    let stats = use_resource(use_reactive!(|refresh_key| async move {
        let _ = refresh_key;
        api::load::<UsageStats>(&format!(
            "/v1/veilgate/stats?days=7&tz_offset_minutes={}",
            timezone_offset_minutes()
        ))
        .await
        .ok()
    }));
    let stats: Option<UsageStats> = stats.read().clone().flatten();

    let results: Vec<_> = conversations
        .iter()
        .flat_map(|c| c.turns.iter().filter_map(|t| t.result.as_ref()))
        .collect();
    let completed = stats.as_ref().map_or(results.len() as u64, |s| s.completed);
    let local = stats.as_ref().map_or_else(
        || results.iter().filter(|r| r.provider == "local").count() as u64,
        |s| s.local,
    );
    let cloud = stats.as_ref().map_or_else(
        || results.iter().filter(|r| r.provider == "cloud").count() as u64,
        |s| s.cloud,
    );
    let tokens = stats.as_ref().map_or_else(
        || {
            results
                .iter()
                .map(|r| {
                    r.usage
                        .as_ref()
                        .and_then(|u| u.generation.as_ref())
                        .map_or(0, |g| g.completion_tokens)
                })
                .sum()
        },
        |s| s.completion_tokens,
    );
    let seconds: f64 = results
        .iter()
        .map(|r| r.performance.as_ref().map_or(0.0, |p| p.generation_ms) / 1000.0)
        .sum();
    let speed = match &stats {
        Some(s) => s
            .tokens_per_second
            .map(|v| format!("{v:.1}"))
            .unwrap_or_else(|| "—".into()),
        None if seconds > 0.0 => format!("{:.1}", tokens as f64 / seconds),
        None => "—".into(),
    };
    let days: Vec<(String, u64)> = (0..7)
        .rev()
        .map(|back| {
            let (key, label) = day_back(back);
            let count = match &stats {
                Some(s) => s
                    .daily
                    .iter()
                    .find(|d| d.day == key)
                    .map_or(0, |d| d.requests),
                None => conversations
                    .iter()
                    .filter(|c| day_back_key(c.updated_at) == key)
                    .map(|c| c.turns.len() as u64)
                    .sum(),
            };
            (label.to_string(), count)
        })
        .collect();
    let total: u64 = days.iter().map(|d| d.1).sum();
    let max_day = days.iter().map(|d| d.1).max().unwrap_or(0).max(1);
    let busy = phase.busy();
    let notes = stats.as_ref().and_then(pricing_notes);
    let savings = stats
        .as_ref()
        .map_or("—".to_string(), |s| format_usd(s.savings_usd));
    let savings_caption = stats
        .as_ref()
        .map_or("Needs gateway usage data".to_string(), |s| {
            format!(
                "Spent {} · all-cloud {}",
                format_usd(s.cost_usd),
                format_usd(s.baseline_cost_usd)
            )
        });
    let completed_caption = stats
        .as_ref()
        .map_or("Exchanges on this device".to_string(), |s| {
            format!("Last 7 days · failed: {}", s.failed)
        });
    let log_len = log.len();

    rsx! {
        section { class: "monitor-stats", "aria-label": "Request statistics",
            article { class: "metric-card",
                div { class: "metric-card-heading", span { "Completed requests" } i { class: "metric-mark", "aria-hidden": "true", "↗" } }
                b { class: "metric-card-value", "{completed}" }
                small { class: "metric-card-caption", "{completed_caption}" }
            }
            article { class: "metric-card",
                div { class: "metric-card-heading", span { "Routing split" } i { class: "metric-mark local-mark", "aria-hidden": "true", "⌂" } }
                div { class: "metric-card-split", span { b { "{local}" } small { "local" } } i { "/" } span { b { "{cloud}" } small { "cloud" } } }
                small { class: "metric-card-caption", "By the model that answered" }
            }
            article { class: "metric-card",
                div { class: "metric-card-heading", span { "Avg. generation speed" } i { class: "metric-mark speed-mark", "aria-hidden": "true", "⌁" } }
                b { class: "metric-card-value", "{speed}" em { if speed == "—" { "" } else { " tok/s" } } }
                small { class: "metric-card-caption", "{tokens} tokens generated" }
            }
            article { class: "metric-card savings-card",
                div { class: "metric-card-heading", span { "Cost saved" } i { class: "metric-mark savings-mark", "aria-hidden": "true", "$" } }
                b { class: "metric-card-value", "{savings}" }
                small { class: "metric-card-caption", "{savings_caption}" }
            }
        }
        if let Some(notes) = notes { {notes} }
        section { class: "panel activity-panel",
            div { class: "monitor-panel-heading",
                div { span { class: "eyebrow", "ACTIVITY / 7 DAYS" } h2 { "Request activity" } }
                span { class: "activity-total", "{total} total" }
            }
            div { class: "activity-chart", role: "img", "aria-label": "{total} requests in the last 7 days",
                for (index, (label, count)) in days.iter().enumerate() {
                    div { key: "{index}", class: "activity-day",
                        div { class: "activity-bar-track", i { style: bar_style(*count, max_day) } }
                        small { "{label}" }
                    }
                }
            }
        }
        section { class: "panel terminal-panel",
            div { class: "monitor-panel-heading",
                div { span { class: "eyebrow", "LOCAL TELEMETRY" } h2 { i { class: if busy { "terminal-status active" } else { "terminal-status" } } "Request log" } }
                div { class: "terminal-tools",
                    span { class: "terminal-live", "{phase_label(phase)}" }
                    if log_len > 0 { button { r#type: "button", class: "text-action", onclick: move |_| on_clear_log.call(()), "Clear" } }
                }
            }
            div { class: "terminal-body",
                div { class: "terminal-line system-line", span { "›" } " gateway " i { "·" } " {phase_label(phase)} " i { "·" } " kept in this tab only; cleared when the page is refreshed" }
                if log.is_empty() {
                    div { class: "terminal-empty", "No requests yet. Send a message to see how it is checked, why it was routed, and what was masked." }
                } else {
                    for (index, entry) in log.iter().enumerate() {
                        LogBlock { key: "{entry.id}", entry: entry.clone(), number: log_len - index, open: index == 0 }
                    }
                }
                div { class: "terminal-cursor", span { "›" } i {} }
            }
        }
    }
}

fn day_back_key(updated_at_ms: f64) -> String {
    let date = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(updated_at_ms));
    format!(
        "{:04}-{:02}-{:02}",
        date.get_full_year(),
        date.get_month() + 1,
        date.get_date()
    )
}

fn bar_style(count: u64, max: u64) -> String {
    let floor = if count > 0 { 12.0 } else { 4.0 };
    format!("height:{}%", (count as f64 / max as f64 * 100.0).max(floor))
}
