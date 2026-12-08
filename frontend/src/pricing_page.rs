use dioxus::prelude::*;
use serde::Deserialize;
use serde_json::json;

use crate::api;
use crate::util::{confirm, download};
use crate::widgets::{ErrorBox, Probe, Status};

#[derive(Clone, PartialEq, Deserialize)]
struct Entry {
    id: String,
    provider: String,
    input: f64,
    output: f64,
    status: String,
    #[serde(default)]
    verified: bool,
    #[serde(default)]
    note: Option<String>,
}

#[derive(Clone, PartialEq, Deserialize)]
struct CustomPrice {
    id: String,
    input: f64,
    output: f64,
    #[serde(default)]
    note: Option<String>,
}

#[derive(Clone, PartialEq, Deserialize)]
struct Used {
    model: String,
    #[serde(default)]
    price_source: Option<String>,
    #[serde(default)]
    price_match: Option<String>,
    #[serde(default)]
    requests: u64,
}

#[derive(Clone, PartialEq, Deserialize)]
struct Pricing {
    updated: String,
    note: String,
    unit: String,
    catalog: Vec<Entry>,
    custom: Vec<CustomPrice>,
    used: Vec<Used>,
}

#[derive(Clone, PartialEq, Deserialize)]
struct Match {
    name: String,
    source: String,
    #[serde(default)]
    matched: Option<String>,
    #[serde(default)]
    method: Option<String>,
    #[serde(default)]
    confidence: f64,
    #[serde(default)]
    input: f64,
    #[serde(default)]
    output: f64,
    #[serde(default)]
    status: Option<String>,
}

#[derive(Clone, PartialEq, Default)]
struct Row {
    id: String,
    input: String,
    output: String,
    note: String,
}

fn money(value: f64) -> String {
    if value >= 1.0 {
        format!("${value:.2}")
    } else {
        format!("${:.*}", if value < 0.1 { 3 } else { 2 }, value)
    }
}

fn source_label(key: &str) -> String {
    match key {
        "configured" => "Price set on the model",
        "custom" => "Your price",
        "custom-fuzzy" => "Your price (similar name)",
        "catalog" => "Built-in list",
        "catalog-fuzzy" => "Built-in list (similar name)",
        "unknown" => "No price",
        "local" => "Local",
        other => other,
    }
    .to_string()
}

fn rows_of(entries: &[CustomPrice]) -> Vec<Row> {
    entries
        .iter()
        .map(|e| Row {
            id: e.id.clone(),
            input: e.input.to_string(),
            output: e.output.to_string(),
            note: e.note.clone().unwrap_or_default(),
        })
        .collect()
}

fn payload(rows: &[Row]) -> Vec<serde_json::Value> {
    rows.iter()
        .filter(|r| !r.id.trim().is_empty())
        .map(|r| json!({"id": r.id.trim(), "input": r.input.parse::<f64>().unwrap_or(0.0), "output": r.output.parse::<f64>().unwrap_or(0.0), "note": r.note.trim()}))
        .collect()
}

#[component]
pub fn PricingPage() -> Element {
    let mut data = use_signal(|| None::<Pricing>);
    let mut custom = use_signal(Vec::<Row>::new);
    let mut error = use_signal(String::new);
    let mut saved = use_signal(|| None::<Status>);
    let mut saving = use_signal(|| false);
    let mut filter = use_signal(String::new);
    let mut vendor = use_signal(String::new);
    let mut check_name = use_signal(String::new);
    let mut matched = use_signal(|| None::<Match>);
    let mut open = use_signal(|| false);

    let load = Callback::new(move |()| {
        spawn(async move {
            match api::load::<Pricing>("/v1/veilgate/pricing").await {
                Ok(body) => {
                    custom.set(rows_of(&body.custom));
                    data.set(Some(body));
                    error.set(String::new());
                }
                Err(e) => error.set(e),
            }
        });
    });
    use_hook(move || load.call(()));

    let check = Callback::new(move |name: String| {
        if name.trim().is_empty() {
            return;
        }
        check_name.set(name.clone());
        spawn(async move {
            matched.set(
                api::load::<Match>(&format!(
                    "/v1/veilgate/pricing/match?name={}",
                    api::encode(name.trim())
                ))
                .await
                .ok(),
            );
        });
    });

    if !error().is_empty() {
        return rsx! { div { class: "settings-section", ErrorBox { message: error() } } };
    }
    let Some(current) = data() else {
        return rsx! { div { class: "settings-section", p { "Loading prices…" } } };
    };

    let mut vendors: Vec<String> = Vec::new();
    for entry in &current.catalog {
        if !vendors.contains(&entry.provider) {
            vendors.push(entry.provider.clone());
        }
    }
    let needle = filter().to_lowercase();
    let shown: Vec<&Entry> = current
        .catalog
        .iter()
        .filter(|e| {
            (vendor().is_empty() || e.provider == vendor())
                && (needle.is_empty() || e.id.to_lowercase().contains(&needle))
        })
        .collect();
    let unknown_used: Vec<&Used> = current
        .used
        .iter()
        .filter(|u| u.price_source.as_deref() == Some("unknown"))
        .collect();
    let rows = custom();
    let changed = rows_of(&current.custom)
        != rows
            .iter()
            .filter(|r| !r.id.trim().is_empty())
            .cloned()
            .collect::<Vec<_>>();
    let unknown_names: Vec<&str> = unknown_used.iter().map(|u| u.model.as_str()).collect();

    let save = move |_| {
        saving.set(true);
        saved.set(None);
        spawn(async move {
            match api::call(
                "PUT",
                "/v1/veilgate/pricing",
                Some(json!({"custom": payload(&custom())})),
            )
            .await
            {
                Ok(_) => {
                    saved.set(Status::ok("Saved. New requests use these prices."));
                    load.call(());
                }
                Err(e) => saved.set(Status::err(e)),
            }
            saving.set(false);
        });
    };
    let download_json = {
        let current = current.clone();
        move |_| {
            let merged = json!({"updated": current.updated, "unit": current.unit, "custom": payload(&custom()), "models": current.catalog.iter().map(|e| json!({"id": e.id, "provider": e.provider, "input": e.input, "output": e.output, "status": e.status, "verified": e.verified})).collect::<Vec<_>>()});
            download(
                "veilgate-model-prices.json",
                &serde_json::to_string_pretty(&merged).unwrap_or_default(),
                "application/json",
            );
        }
    };
    let _ = confirm;

    rsx! {
        div { class: "settings-section pricing-page",
            h3 { "Model prices" }
            if !unknown_used.is_empty() {
                div { class: "pricing-warning", role: "status",
                    b { "No price for {unknown_names.join(\", \")}" }
                    span { "These models answered requests, but no price is known, so they count as no saving." }
                    span {
                        for item in unknown_used.iter() {
                            button { key: "{item.model}", r#type: "button", class: "text-action",
                                onclick: { let model = item.model.clone(); move |_| { let mut rows = custom.write(); if !rows.iter().any(|r| r.id == model) { rows.push(Row { id: model.clone(), ..Default::default() }); } } },
                                "Add a price for {item.model}" }
                        }
                    }
                }
            }
            div { class: "pricing-check",
                input { value: "{check_name}", placeholder: "Check a model name, e.g. vertex_ai/claude-haiku-5-5@20260101", "aria-label": "Model name to check",
                    oninput: move |e| check_name.set(e.value()), onkeydown: move |e| if e.key() == Key::Enter { check.call(check_name()) } }
                button { r#type: "button", class: "cancel-button", onclick: move |_| check.call(check_name()), disabled: check_name().trim().is_empty(), "Check" }
            }
            if let Some(m) = matched() {
                div { class: if m.source == "unknown" { "preview-box pricing-result unknown" } else { "preview-box pricing-result" },
                    if m.source == "unknown" {
                        small { "No price found for " code { "{m.name}" } ". Add one below." }
                    } else {
                        code { {m.matched.clone().unwrap_or_default()} }
                        " "
                        span { class: "price-pill", "{money(m.input)} in · {money(m.output)} out" }
                        small { {format!("{} · {} match · {}% sure{}",
                            source_label(&if m.method.as_deref() == Some("fuzzy") { format!("{}-fuzzy", m.source) } else { m.source.clone() }),
                            m.method.clone().unwrap_or_default(), (m.confidence * 100.0).round(),
                            m.status.as_ref().filter(|s| *s != "current").map(|s| format!(" · {s}")).unwrap_or_default())} }
                    }
                }
            }
            if !current.used.is_empty() {
                h4 { "Cloud models used in the last 30 days" }
                ul { class: "key-list",
                    for item in current.used.iter() {
                        li { key: "{item.model}-{item.price_source.clone().unwrap_or_default()}",
                            div { class: "key-main", b { "{item.model}" }
                                small { {format!("{}{}", source_label(item.price_source.as_deref().unwrap_or("unknown")),
                                    item.price_match.as_ref().filter(|m| **m != item.model).map(|m| format!(" · matched {m}")).unwrap_or_default())} } }
                            div { class: "key-usage", b { "{item.requests} req" } }
                        }
                    }
                }
            }
            h4 { "Your prices" }
            p { class: "settings-hint", "Add a model that is missing, or correct a built-in price. Kept separately from the built-in list and applied first." }
            div { class: "pricing-rows",
                for (index, row) in rows.iter().enumerate() {
                    div { key: "{index}", class: "pricing-row",
                        input { value: "{row.id}", placeholder: "Model name", "aria-label": "Model name", maxlength: "120", oninput: move |e| custom.write()[index].id = e.value() }
                        input { value: "{row.input}", inputmode: "decimal", placeholder: "Input $/1M", "aria-label": "Input price", oninput: move |e| custom.write()[index].input = e.value() }
                        input { value: "{row.output}", inputmode: "decimal", placeholder: "Output $/1M", "aria-label": "Output price", oninput: move |e| custom.write()[index].output = e.value() }
                        input { value: "{row.note}", placeholder: "Note (optional)", "aria-label": "Note", maxlength: "200", oninput: move |e| custom.write()[index].note = e.value() }
                        button { r#type: "button", class: "text-action danger", onclick: move |_| { custom.write().remove(index); }, "Remove" }
                    }
                }
            }
            div { class: "probe-row",
                button { r#type: "button", class: "cancel-button", onclick: move |_| custom.write().push(Row::default()), "+ Add a price" }
                button { r#type: "button", class: "send-button", onclick: save, disabled: saving() || !changed, if saving() { "Saving…" } else { "Save prices" } }
                button { r#type: "button", class: "text-action", onclick: download_json, "Download JSON" }
                Probe { status: saved() }
            }
            h4 { button { r#type: "button", class: "text-action pricing-toggle", onclick: move |_| open.set(!open()), "aria-expanded": "{open()}",
                {format!("{} Built-in list ({} models, updated {})", if open() { "▾" } else { "▸" }, current.catalog.len(), current.updated)} } }
            if open() {
                p { class: "settings-hint", "{current.note}" }
                div { class: "pricing-filter",
                    input { value: "{filter}", placeholder: "Search models", "aria-label": "Search models", oninput: move |e| filter.set(e.value()) }
                    select { value: "{vendor}", "aria-label": "Vendor", onchange: move |e| vendor.set(e.value()),
                        option { value: "", "All vendors" }
                        for name in vendors.iter() { option { key: "{name}", value: "{name}", "{name}" } }
                    }
                }
                div { class: "price-table-wrap",
                    table { class: "price-table",
                        thead { tr { th { "Model" } th { "Vendor" } th { "Input" } th { "Output" } th { "Status" } } }
                        tbody {
                            for entry in shown {
                                tr { key: "{entry.id}", class: if entry.status != "current" { "dim" } else { "" },
                                    td { code { "{entry.id}" } if let Some(note) = &entry.note { small { "{note}" } } }
                                    td { "{entry.provider}" }
                                    td { "{money(entry.input)}" }
                                    td { "{money(entry.output)}" }
                                    td { {format!("{}{}", entry.status, if entry.verified { " · official" } else { " · reported" })} }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
