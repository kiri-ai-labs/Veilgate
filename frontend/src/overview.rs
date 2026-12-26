//! What the gateway did in the last seven days, and its request log.

use dioxus::prelude::*;

use crate::api;
use crate::common::{RouteMark, Spinner};
use crate::request_log::{LogEntry, LogLine, LogStatus};
use crate::types::{Phase, UsageStats};
use crate::util::{clock, day_back, timezone_offset_minutes};

fn format_amount(value: f64, unit: &str, big_unit: &str) -> String {
    if value.abs() >= 1000.0 {
        format!("{:.2} {big_unit}", value / 1000.0)
    } else {
        format!("{value:.1} {unit}")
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

fn plural(count: u64) -> &'static str {
    if count == 1 {
        ""
    } else {
        "s"
    }
}

/// The top of the chart's axis: 2, 4 or 10 times a power of ten, so its middle
/// is a whole number too.
fn axis_top(max: u64) -> u64 {
    let mut power = 1;
    loop {
        for step in [2, 4, 10] {
            if step * power >= max {
                return step * power;
            }
        }
        power *= 10;
    }
}

fn pricing_notes(stats: &UsageStats) -> Option<Element> {
    let pricing = stats.pricing.as_ref()?;
    if pricing.unknown.is_empty() && pricing.fuzzy.is_empty() && pricing.baseline_unknown.is_empty()
    {
        return None;
    }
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
                p { class: "warn", b { "No price for {unknown_models.join(\", \")}" } ", {unknown_count} request{plural(unknown_count)}" }
            }
            if !pricing.baseline_unknown.is_empty() {
                p { class: "warn", b { "No price to compare with for {baseline_models.join(\", \")}" } ", {baseline_count} request{plural(baseline_count)}" }
            }
            if !pricing.fuzzy.is_empty() {
                p { b { "Priced by similar name:" } " {fuzzy.join(\", \")}" }
            }
        }
    })
}

#[component]
pub fn LogLines(lines: Vec<LogLine>) -> Element {
    rsx! {
        div { class: "log-lines",
            for (index, line) in lines.iter().enumerate() {
                div { key: "{index}", class: "log-line {line.tone.class()}",
                    time { "{clock(line.at)}" }
                    span { class: "log-tag", "{line.tag}" }
                    span { class: "log-text", "{line.text}" }
                }
            }
        }
    }
}

#[component]
fn LogBlock(entry: LogEntry) -> Element {
    let prompt = entry
        .prompt
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let status = match entry.status {
        LogStatus::Running => "Running",
        LogStatus::Done => "Done",
        LogStatus::Stopped => "Stopped",
        LogStatus::Failed => "Failed",
    };
    let model = entry.model.clone().filter(|m| !m.is_empty());
    rsx! {
        details { class: "log-entry", class: if entry.status == LogStatus::Failed { "failed" },
            summary {
                RouteMark { route: entry.provider.clone().unwrap_or_default() }
                span { class: "log-title", "{prompt}" }
                span { class: "log-model", {model.unwrap_or_default()} }
                span { class: "log-status", "{status}" }
                time { "{clock(entry.started_at)}" }
            }
            LogLines { lines: entry.lines.clone() }
        }
    }
}

struct Day {
    label: &'static str,
    date: String,
    local: u64,
    cloud: u64,
}

fn days_of(stats: &UsageStats) -> Vec<Day> {
    (0..7)
        .rev()
        .map(|back| {
            let (date, label) = day_back(back);
            let day = stats.daily.iter().find(|d| d.day == date);
            Day {
                label: if back == 0 { "Today" } else { label },
                date,
                local: day.map_or(0, |d| d.completed_local),
                cloud: day.map_or(0, |d| d.completed_cloud),
            }
        })
        .collect()
}

#[component]
fn WeekChart(stats: UsageStats) -> Element {
    let days = days_of(&stats);
    let top = axis_top(days.iter().map(|d| d.local + d.cloud).max().unwrap_or(0));
    let share = move |count: u64| count as f64 / top as f64 * 100.0;
    rsx! {
        figure { class: "week",
            figcaption {
                h2 { "Requests per day" }
                span { class: "legend",
                    span { i { class: "key local" } "Local" }
                    span { i { class: "key cloud" } "Cloud" }
                }
            }
            div { class: "week-plot", "aria-hidden": "true",
                div { class: "axis", span { "{top}" } span { "{top / 2}" } span { "0" } }
                div { class: "columns",
                    for (index, day) in days.iter().enumerate() {
                        div { key: "{day.date}", class: "column", tabindex: "0", style: "--day:{index}",
                            div { class: "stack",
                                if day.cloud > 0 { i { class: "cloud", style: "height:{share(day.cloud)}%" } }
                                if day.local > 0 { i { class: "local", style: "height:{share(day.local)}%" } }
                            }
                            span { class: "day", "{day.label}" }
                            div { class: "tip", b { "{day.date}" } span { i { class: "key local" } "{day.local} local" } span { i { class: "key cloud" } "{day.cloud} cloud" } }
                        }
                    }
                }
            }
            div { class: "sr-only",
                table {
                thead { tr { th { "Day" } th { "Local" } th { "Cloud" } } }
                tbody { for day in days.iter() { tr { key: "{day.date}", td { "{day.date}" } td { "{day.local}" } td { "{day.cloud}" } } } }
            } }
        }
    }
}

#[component]
fn Figures(
    title: &'static str,
    rows: Vec<(&'static str, String)>,
    #[props(default)] note: String,
) -> Element {
    rsx! {
        section { class: "figures",
            h2 { title: "{note}", "{title}" }
            dl { for (name, value) in rows { div { key: "{name}", dt { "{name}" } dd { "{value}" } } } }
        }
    }
}

fn headline(local: u64, cloud: u64) -> String {
    match (local, cloud) {
        (0, 0) => "No completed requests in the last 7 days".into(),
        (1, 0) => "The only request in the last 7 days ran on your server".into(),
        (0, 1) => "The only request in the last 7 days went to the cloud".into(),
        (all, 0) => format!("All {all} requests in the last 7 days ran on your server"),
        (0, all) => format!("All {all} requests in the last 7 days went to the cloud"),
        _ => format!(
            "{local} of {} requests in the last 7 days ran on your server",
            local + cloud
        ),
    }
}

#[component]
fn Summary(stats: UsageStats) -> Element {
    let green = &stats.sustainability;
    let speed = stats
        .tokens_per_second
        .map_or("Not measured".to_string(), |v| format!("{v:.1} tokens/s"));
    // Count completed requests from the same days as the chart.
    let days = days_of(&stats);
    let local: u64 = days.iter().map(|d| d.local).sum();
    let cloud: u64 = days.iter().map(|d| d.cloud).sum();
    let all = local + cloud;
    let local_share = local as f64 / all.max(1) as f64 * 100.0;
    rsx! {
        section { class: "headline",
            h2 { "{headline(local, cloud)}" }
            if all > 0 {
                div { class: "split", "aria-hidden": "true",
                    if local > 0 { i { class: "local", style: "flex-basis:{local_share}%" } }
                    if cloud > 0 { i { class: "cloud", style: "flex-basis:{100.0 - local_share}%" } }
                }
                p { class: "split-labels",
                    span { RouteMark { route: "local" } "{local} local" }
                    span { RouteMark { route: "cloud" } "{cloud} cloud" }
                }
            }
        }
        WeekChart { stats: stats.clone() }
        div { class: "figure-groups",
            Figures { title: "Personal data", rows: vec![
                ("Requests with personal data", stats.with_personal_data.to_string()),
                ("Details masked", stats.redacted_values.to_string()),
            ] }
            Figures { title: "Cost", rows: vec![
                ("Saved", format_usd(stats.savings_usd)),
                ("Spent", format_usd(stats.cost_usd)),
                ("If all had gone to the cloud", format_usd(stats.baseline_cost_usd)),
            ] }
            Figures { title: "Answers", rows: vec![
                ("Average speed", speed),
                ("Tokens written", stats.completion_tokens.to_string()),
                ("Failed requests", stats.failed.to_string()),
                ("Switched after no response", stats.fallbacks.to_string()),
                ("Rated good / bad", format!("{} / {}", stats.feedback.up, stats.feedback.down)),
            ] }
            Figures { title: "Energy, estimated",
                rows: vec![
                    ("Saved", format_amount(green.energy_saved_wh, "Wh", "kWh")),
                    ("CO₂e avoided", format_amount(green.co2_saved_g, "g", "kg")),
                    ("Tokens kept local", format!("{:.0}", green.local_tokens)),
                ],
                note: format!("Assumes {} Wh per 1,000 cloud tokens, a {} W local device and {} kg CO₂e per kWh.", green.cloud_wh_per_1k_tokens, green.local_device_watts, green.grid_kg_co2_per_kwh),
            }
        }
        {pricing_notes(&stats)}
    }
}

#[component]
pub fn Overview(
    phase: Phase,
    refresh_key: u32,
    log: Vec<LogEntry>,
    on_clear_log: EventHandler<()>,
) -> Element {
    let mut stats = use_resource(use_reactive!(|refresh_key| async move {
        let _ = refresh_key;
        api::load::<UsageStats>(&format!(
            "/v1/veilgate/stats?days=7&tz_offset_minutes={}",
            timezone_offset_minutes()
        ))
        .await
    }));
    let loaded = stats.read().clone();
    rsx! {
        div { class: "overview",
            div { class: "overview-column",
                match loaded {
                    None => rsx! { Spinner { label: "Loading statistics" } },
                    Some(Ok(stats)) => rsx! { Summary { stats } },
                    Some(Err(error)) => rsx! {
                        div { class: "error-box", role: "alert",
                            span { "Could not load the statistics: {error}" }
                            button { r#type: "button", class: "button", onclick: move |_| stats.restart(), "Try again" }
                        }
                    },
                }
                section { class: "request-log",
                    header {
                        h2 { "Request log" }
                        if phase.busy() { Spinner { label: "A request is running" } }
                        if !log.is_empty() { button { r#type: "button", class: "text-action", onclick: move |_| on_clear_log.call(()), "Clear" } }
                    }
                    if log.is_empty() {
                        p { class: "log-empty", "Nothing sent yet" }
                    } else {
                        for entry in log { LogBlock { key: "{entry.id}", entry } }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_headline_counts_completed_requests() {
        assert_eq!(headline(0, 0), "No completed requests in the last 7 days");
        assert_eq!(
            headline(63, 5),
            "63 of 68 requests in the last 7 days ran on your server"
        );
        assert_eq!(
            headline(0, 2),
            "All 2 requests in the last 7 days went to the cloud"
        );
    }

    #[test]
    fn the_axis_ends_on_a_round_even_number() {
        for (max, top) in [
            (0, 2),
            (1, 2),
            (3, 4),
            (5, 10),
            (11, 20),
            (39, 40),
            (41, 100),
        ] {
            assert_eq!(axis_top(max), top);
        }
    }
}
