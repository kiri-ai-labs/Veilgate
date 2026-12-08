use std::collections::HashMap;

use dioxus::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::api;
use crate::request_log::text_of;
use crate::util::random_hex;
use crate::widgets::{ErrorBox, NumberStepper, Probe, Status};

#[derive(Clone, Default, PartialEq)]
struct Draft {
    base_url: String,
    model: String,
    alias: String,
    api_key: Option<String>,
    has_key: bool,
    key_hint: String,
    input_cost: String,
    output_cost: String,
    analysis_model: String,
    embedding_model: String,
    think_level: String,
}

#[derive(Clone, PartialEq)]
struct Extra {
    id: String,
    name: String,
    locality: String,
    draft: Draft,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Default)]
struct Condition {
    #[serde(default)]
    complexity: Vec<String>,
    #[serde(default)]
    task_type: Vec<String>,
    #[serde(default)]
    contains_personal_data: Option<bool>,
    #[serde(default)]
    min_chars: Option<u64>,
    #[serde(default)]
    max_chars: Option<u64>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Default)]
struct Rule {
    #[serde(default)]
    name: String,
    #[serde(default)]
    when: Condition,
    #[serde(default)]
    target: String,
}

#[derive(Clone, PartialEq, Default)]
struct Form {
    loaded: bool,
    source: String,
    local: Draft,
    cloud: Draft,
    extras: Vec<Extra>,
    rules: Vec<Rule>,
    order: Vec<String>,
    open: Vec<String>,
    cloud_enabled: bool,
    analysis_mode: String,
    cloud_from: String,
}

#[derive(Clone, PartialEq, Default)]
struct ProbeState {
    working: bool,
    ok: Option<bool>,
    message: String,
}

const COMPLEXITY: [&str; 3] = ["simple", "moderate", "complex"];
const TASK_TYPES: [&str; 6] = [
    "general",
    "coding",
    "reasoning",
    "summarization",
    "translation",
    "other",
];

fn str_of(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

fn cost_text(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_f64)
        .filter(|v| *v != 0.0)
        .map(|v| v.to_string())
        .unwrap_or_default()
}

fn to_draft(saved: &Value) -> Draft {
    Draft {
        base_url: str_of(saved, "base_url"),
        model: str_of(saved, "model"),
        alias: str_of(saved, "alias"),
        api_key: None,
        has_key: saved
            .get("has_api_key")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        key_hint: str_of(saved, "api_key_hint"),
        input_cost: cost_text(saved, "input_cost_per_million"),
        output_cost: cost_text(saved, "output_cost_per_million"),
        analysis_model: str_of(saved, "analysis_model"),
        embedding_model: str_of(saved, "embedding_model"),
        think_level: saved
            .pointer("/reasoning/level")
            .and_then(Value::as_str)
            .unwrap_or("default")
            .to_string(),
    }
}

fn apply(form: &mut Form, response: &Value) {
    let config = &response["config"];
    form.loaded = true;
    form.source = str_of(response, "source");
    form.local = to_draft(&config["local"]);
    form.cloud = to_draft(&config["cloud"]);
    form.extras = config["extra"]
        .as_array()
        .map(|list| {
            list.iter()
                .map(|e| Extra {
                    id: str_of(e, "id"),
                    name: str_of(e, "name"),
                    locality: str_of(e, "locality"),
                    draft: to_draft(e),
                })
                .collect()
        })
        .unwrap_or_default();
    form.rules = serde_json::from_value(config["rules"].clone()).unwrap_or_default();
    form.order = config["order"]
        .as_array()
        .map(|a| a.iter().map(text_of).collect())
        .unwrap_or_default();
    form.cloud_enabled = config["cloud_enabled"].as_bool().unwrap_or(false);
    form.analysis_mode = config["analysis_mode"]
        .as_str()
        .unwrap_or("hybrid")
        .to_string();
    form.cloud_from = config["cloud_from"]
        .as_str()
        .unwrap_or("moderate")
        .to_string();
}

fn toggled(list: &[String], value: &str) -> Vec<String> {
    if list.iter().any(|v| v == value) {
        list.iter().filter(|v| *v != value).cloned().collect()
    } else {
        list.iter().cloned().chain([value.to_string()]).collect()
    }
}

fn connection(draft: &Draft, kind: &str) -> Value {
    let mut out = json!({
        "base_url": draft.base_url.trim(),
        "model": draft.model.trim(),
        "alias": draft.alias.trim(),
        "reasoning": {"level": draft.think_level},
    });
    if let Some(key) = &draft.api_key {
        out["api_key"] = json!(key);
    }
    if kind == "local" {
        out["analysis_model"] = json!(draft.analysis_model.trim());
        out["embedding_model"] = json!(draft.embedding_model.trim());
    } else {
        out["input_cost_per_million"] = json!(draft.input_cost.parse::<f64>().unwrap_or(0.0));
        out["output_cost_per_million"] = json!(draft.output_cost.parse::<f64>().unwrap_or(0.0));
    }
    out
}

#[component]
fn Fold(title: String, #[props(default)] hint: String, children: Element) -> Element {
    rsx! {
        details { class: "settings-section fold",
            summary { h3 { "{title}" } if !hint.is_empty() { small { "{hint}" } } }
            {children}
        }
    }
}

#[component]
fn ConnectionFields(
    id: String,
    locality: String,
    is_main: bool,
    draft: Draft,
    on_change: EventHandler<Draft>,
    models: Vec<String>,
    probe: ProbeState,
    on_probe: EventHandler<&'static str>,
) -> Element {
    let is_cloud = locality == "cloud";
    let list_id = format!("{}-models", id.replace(':', "-"));
    let key_placeholder = if draft.api_key.as_deref() == Some("") {
        "Key will be removed".to_string()
    } else if draft.has_key {
        format!("Saved ({}). Type to replace", draft.key_hint)
    } else if is_cloud {
        "Paste your API key".to_string()
    } else {
        "Optional".to_string()
    };
    let d = draft.clone();
    let set = Callback::new(move |change: Box<dyn Fn(&mut Draft)>| {
        let mut next = draft.clone();
        change(&mut next);
        on_change.call(next);
    });
    let can_list = !probe.working && !d.base_url.is_empty();
    let can_test = !probe.working && !d.model.is_empty() && !d.base_url.is_empty();
    let model_placeholder = if d.model.is_empty() {
        "e.g. House model".to_string()
    } else {
        d.model.clone()
    };
    let analysis_placeholder = if d.model.is_empty() {
        "e.g. qwen3:1.7b".to_string()
    } else {
        d.model.clone()
    };
    rsx! {
        div { class: "model-fields",
            label { "Base URL"
                input { value: "{d.base_url}", oninput: move |e| { let v = e.value(); set.call(Box::new(move |x| x.base_url = v.clone())) }, placeholder: if is_cloud { "https://api.example.com/v1" } else { "http://localhost:11434/v1" }, spellcheck: "false" }
            }
            label { "API key"
                span { class: "field-row",
                    input { r#type: "password", value: "{d.api_key.clone().unwrap_or_default()}", oninput: move |e| { let v = e.value(); set.call(Box::new(move |x| x.api_key = Some(v.clone()))) }, placeholder: "{key_placeholder}", autocomplete: "off" }
                    if d.has_key && d.api_key.as_deref() != Some("") {
                        button { r#type: "button", class: "text-action", onclick: move |_| set.call(Box::new(|x| x.api_key = Some(String::new()))), "Remove" }
                    }
                }
            }
            label { "Model"
                span { class: "field-row",
                    input { value: "{d.model}", list: "{list_id}", oninput: move |e| { let v = e.value(); set.call(Box::new(move |x| x.model = v.clone())) }, placeholder: "Type or load the model name", spellcheck: "false" }
                    button { r#type: "button", class: "cancel-button", onclick: move |_| on_probe.call("list"), disabled: !can_list, "Load models" }
                }
                datalist { id: "{list_id}", for model in models.iter() { option { key: "{model}", value: "{model}" } } }
            }
            label { "Alias " small { "Shown instead of the model name (optional)" }
                input { value: "{d.alias}", oninput: move |e| { let v = e.value(); set.call(Box::new(move |x| x.alias = v.clone())) }, placeholder: "{model_placeholder}" }
            }
            if is_main && !is_cloud {
                label { "Analysis model " small { "A smaller model here makes routing faster (optional; the model above is used otherwise)" }
                    input { value: "{d.analysis_model}", list: "{list_id}", oninput: move |e| { let v = e.value(); set.call(Box::new(move |x| x.analysis_model = v.clone())) }, placeholder: "{analysis_placeholder}", spellcheck: "false" }
                }
                label { "Embedding model " small { "Serves /v1/embeddings, always on this machine (optional)" }
                    input { value: "{d.embedding_model}", list: "{list_id}", oninput: move |e| { let v = e.value(); set.call(Box::new(move |x| x.embedding_model = v.clone())) }, placeholder: "e.g. nomic-embed-text", spellcheck: "false" }
                }
            }
            label { "Thinking " small { "For models that think before they answer (Qwen3, DeepSeek-R1, GPT-5 …). Default leaves it to the model." }
                select { value: "{d.think_level}", onchange: move |e| { let v = e.value(); set.call(Box::new(move |x| x.think_level = v.clone())) },
                    for (value, label) in [("default", "Default"), ("off", "Off"), ("low", "Low"), ("medium", "Medium"), ("high", "High")] {
                        option { key: "{value}", value, selected: d.think_level == value, "{label}" }
                    }
                }
            }
            if is_cloud {
                div { class: "cost-row",
                    label { "Input $ / 1M tokens"
                        NumberStepper { value: d.input_cost.clone(), on_change: move |v: String| set.call(Box::new(move |x| x.input_cost = v.clone())), min: 0.0, decimals: 2, placeholder: "0", label: "Input price" }
                    }
                    label { "Output $ / 1M tokens"
                        NumberStepper { value: d.output_cost.clone(), on_change: move |v: String| set.call(Box::new(move |x| x.output_cost = v.clone())), min: 0.0, decimals: 2, placeholder: "0", label: "Output price" }
                    }
                }
            }
            div { class: "probe-row",
                button { r#type: "button", class: "cancel-button", onclick: move |_| on_probe.call("test"), disabled: !can_test, if probe.working { "Testing…" } else { "Test connection" } }
                if probe.ok == Some(true) { span { class: "probe ok", "✓ {probe.message}" } }
                if probe.ok == Some(false) { span { class: "probe error", "{probe.message}" } }
            }
        }
    }
}

#[component]
fn RuleEditor(
    rule: Rule,
    targets: Vec<(String, String)>,
    on_change: EventHandler<Rule>,
    on_move: EventHandler<i32>,
    on_remove: EventHandler<()>,
    first: bool,
    last: bool,
) -> Element {
    let r = rule.clone();
    let personal = match rule.when.contains_personal_data {
        None => "any",
        Some(true) => "yes",
        Some(false) => "no",
    };
    let update = Callback::new(move |change: Box<dyn Fn(&mut Rule)>| {
        let mut next = r.clone();
        change(&mut next);
        on_change.call(next);
    });
    let number = |value: String| value.parse::<u64>().ok();
    rsx! {
        div { class: "rule-card",
            div { class: "rule-head",
                input { value: "{rule.name}", oninput: move |e| { let v = e.value(); update.call(Box::new(move |x| x.name = v.clone())) }, placeholder: "Rule name, e.g. Code to the code model", "aria-label": "Rule name", maxlength: "60" }
                button { r#type: "button", class: "icon-button", onclick: move |_| on_move.call(-1), disabled: first, "aria-label": "Move up", title: "Move up", "↑" }
                button { r#type: "button", class: "icon-button", onclick: move |_| on_move.call(1), disabled: last, "aria-label": "Move down", title: "Move down", "↓" }
                button { r#type: "button", class: "text-action danger", onclick: move |_| on_remove.call(()), "Remove" }
            }
            div { class: "rule-row", span { "Difficulty" }
                div { class: "chips",
                    for value in COMPLEXITY {
                        button { r#type: "button", key: "{value}", class: if rule.when.complexity.iter().any(|v| v == value) { "selected" } else { "" }, onclick: move |_| update.call(Box::new(move |x| x.when.complexity = toggled(&x.when.complexity, value))), "{value}" }
                    }
                }
            }
            div { class: "rule-row", span { "Task" }
                div { class: "chips",
                    for value in TASK_TYPES {
                        button { r#type: "button", key: "{value}", class: if rule.when.task_type.iter().any(|v| v == value) { "selected" } else { "" }, onclick: move |_| update.call(Box::new(move |x| x.when.task_type = toggled(&x.when.task_type, value))), "{value}" }
                    }
                }
            }
            div { class: "rule-row", span { "Personal data" }
                select { value: "{personal}", "aria-label": "Personal data",
                    onchange: move |e| { let v = e.value(); update.call(Box::new(move |x| x.when.contains_personal_data = match v.as_str() { "yes" => Some(true), "no" => Some(false), _ => None })) },
                    option { value: "any", selected: personal == "any", "Any" }
                    option { value: "yes", selected: personal == "yes", "Contains personal data" }
                    option { value: "no", selected: personal == "no", "No personal data" }
                }
            }
            div { class: "rule-row", span { "Length" }
                span { class: "field-row",
                    input { r#type: "number", min: "0", value: "{rule.when.min_chars.map(|v| v.to_string()).unwrap_or_default()}", placeholder: "Min characters", "aria-label": "Minimum characters", oninput: move |e| { let v = number(e.value()); update.call(Box::new(move |x| x.when.min_chars = v)) } }
                    input { r#type: "number", min: "0", value: "{rule.when.max_chars.map(|v| v.to_string()).unwrap_or_default()}", placeholder: "Max characters", "aria-label": "Maximum characters", oninput: move |e| { let v = number(e.value()); update.call(Box::new(move |x| x.when.max_chars = v)) } }
                }
            }
            div { class: "rule-row", span { "Send to" }
                select { value: "{rule.target}", "aria-label": "Send to", onchange: move |e| { let v = e.value(); update.call(Box::new(move |x| x.target = v.clone())) },
                    for (id, label) in targets.iter() { option { key: "{id}", value: "{id}", selected: *id == rule.target, "{label}" } }
                }
            }
        }
    }
}

#[component]
pub fn ModelsPage(on_saved: EventHandler<()>) -> Element {
    let mut form = use_signal(Form::default);
    let mut load_error = use_signal(String::new);
    let mut models = use_signal(HashMap::<String, Vec<String>>::new);
    let mut probes = use_signal(HashMap::<String, ProbeState>::new);
    let mut saving = use_signal(|| false);
    let mut save_state = use_signal(|| None::<Status>);

    use_hook(move || {
        spawn(async move {
            match api::load::<Value>("/v1/veilgate/models").await {
                Ok(response) => apply(&mut form.write(), &response),
                Err(e) => load_error.set(e),
            }
        });
    });

    if !load_error().is_empty() {
        return rsx! { div { class: "settings-section first", ErrorBox { message: load_error() } } };
    }
    let current = form();
    if !current.loaded {
        return rsx! { div { class: "settings-section first", p { "Loading…" } } };
    }
    let read_only = current.source == "routing_file";
    let mut ids: Vec<String> = vec!["local".into(), "cloud".into()];
    ids.extend(current.extras.iter().map(|e| e.id.clone()));
    let mut ordered: Vec<String> = current
        .order
        .iter()
        .filter(|n| ids.contains(n))
        .cloned()
        .collect();
    ordered.extend(ids.iter().filter(|n| !current.order.contains(n)).cloned());
    let targets: Vec<(String, String)> = [
        ("local".to_string(), "Local model".to_string()),
        ("cloud".to_string(), "Cloud model".to_string()),
    ]
    .into_iter()
    .chain(current.extras.iter().map(|e| {
        (
            e.id.clone(),
            if e.name.is_empty() {
                "Unnamed model".to_string()
            } else {
                e.name.clone()
            },
        )
    }))
    .collect();

    let mut probe_for = move |target: String, kind: &'static str| {
        let draft = {
            let f = form.peek();
            if target == "local" {
                f.local.clone()
            } else if target == "cloud" {
                f.cloud.clone()
            } else {
                f.extras
                    .iter()
                    .find(|e| format!("extra:{}", e.id) == target)
                    .map(|e| e.draft.clone())
                    .unwrap_or_default()
            }
        };
        probes.write().insert(
            target.clone(),
            ProbeState {
                working: true,
                ..Default::default()
            },
        );
        spawn(async move {
            let mut body =
                json!({"target": target, "base_url": draft.base_url, "model": draft.model});
            if let Some(key) = draft.api_key.as_ref().filter(|k| !k.is_empty()) {
                body["api_key"] = json!(key);
            }
            let result =
                api::call_json::<Value>("POST", &format!("/v1/veilgate/models/{kind}"), Some(body))
                    .await;
            let state = match result {
                Err(e) => ProbeState {
                    working: false,
                    ok: Some(false),
                    message: e,
                },
                Ok(body) if kind == "list" => {
                    let list: Vec<String> = body["models"]
                        .as_array()
                        .map(|a| a.iter().map(text_of).collect())
                        .unwrap_or_default();
                    let state = match body.get("error").and_then(Value::as_str) {
                        Some(err) => ProbeState {
                            working: false,
                            ok: Some(false),
                            message: format!("Could not list models: {err}"),
                        },
                        None => ProbeState {
                            working: false,
                            ok: Some(true),
                            message: format!(
                                "{} models found; pick one in the Model field",
                                list.len()
                            ),
                        },
                    };
                    models.write().insert(target.clone(), list);
                    state
                }
                Ok(body) if body["ok"].as_bool() == Some(true) => ProbeState {
                    working: false,
                    ok: Some(true),
                    message: format!("Connected ({} ms)", text_of(&body["latency_ms"])),
                },
                Ok(body) => ProbeState {
                    working: false,
                    ok: Some(false),
                    message: body
                        .get("error")
                        .and_then(Value::as_str)
                        .unwrap_or("Failed")
                        .to_string(),
                },
            };
            probes.write().insert(target, state);
        });
    };
    let probe_for =
        Callback::new(move |(target, kind): (String, &'static str)| probe_for(target, kind));

    let ordered_save = ordered.clone();
    let save = move |_| {
        let f = form.peek().clone();
        let ordered = ordered_save.clone();
        saving.set(true);
        save_state.set(None);
        spawn(async move {
            let extras: Vec<Value> = f
                .extras
                .iter()
                .map(|e| {
                    let mut item = connection(&e.draft, "extra");
                    item["id"] = json!(e.id);
                    item["name"] = json!(if e.name.trim().is_empty() {
                        "Model"
                    } else {
                        e.name.trim()
                    });
                    item["locality"] = json!(e.locality);
                    item
                })
                .collect();
            let rules: Vec<Rule> = f
                .rules
                .iter()
                .map(|r| Rule {
                    name: if r.name.trim().is_empty() {
                        "Rule".into()
                    } else {
                        r.name.trim().to_string()
                    },
                    ..r.clone()
                })
                .collect();
            let body = json!({
                "local": connection(&f.local, "local"), "cloud": connection(&f.cloud, "cloud"),
                "cloud_enabled": f.cloud_enabled, "analysis_mode": f.analysis_mode, "cloud_from": f.cloud_from,
                "extra": extras, "rules": rules, "order": ordered,
            });
            match api::call_json::<Value>("PUT", "/v1/veilgate/models", Some(body)).await {
                Ok(response) => {
                    apply(&mut form.write(), &response);
                    save_state.set(Status::ok("Saved. New requests use these models."));
                    on_saved.call(());
                }
                Err(e) => save_state.set(Status::err(e)),
            }
            saving.set(false);
        });
    };

    let note = if current.source == "env" {
        Some(if current.local.model.is_empty() {
            "No models are set up yet. Enter the local model server’s base URL and model, then save.".to_string()
        } else {
            "These values come from .env. Once you save here, these settings are used and the model settings in .env are ignored.".to_string()
        })
    } else {
        None
    };
    let rules_hint = if current.rules.len() == 1 {
        "1 rule".to_string()
    } else {
        format!("{} rules", current.rules.len())
    };
    let rule_count = current.rules.len();

    rsx! {
        fieldset { class: "models-page", disabled: read_only,
            if let Some(note) = note { p { class: "models-note", "{note}" } }
            if read_only { p { class: "models-note", "Models come from the ROUTING_CONFIG file, so they can only be changed there." } }
            div { class: "settings-section first",
                h3 { "Models" }
                div { class: "rule-list",
                    for id in ordered.clone() {
                        {
                            let extra = current.extras.iter().find(|e| e.id == id).cloned();
                            let locality = if id == "cloud" { "cloud".to_string() } else { extra.as_ref().map_or("local".to_string(), |e| e.locality.clone()) };
                            let draft = if id == "local" { current.local.clone() } else if id == "cloud" { current.cloud.clone() } else { extra.as_ref().map(|e| e.draft.clone()).unwrap_or_default() };
                            let title = match &extra {
                                Some(e) if !e.name.is_empty() => e.name.clone(),
                                Some(_) => "Unnamed model".to_string(),
                                None if id == "local" => "Local model".to_string(),
                                None => "Cloud model".to_string(),
                            };
                            let expanded = read_only || current.open.contains(&id);
                            let position = ordered.iter().position(|n| *n == id).unwrap_or(0);
                            let probe_key = if extra.is_some() { format!("extra:{id}") } else { id.clone() };
                            let subtitle = if !draft.alias.is_empty() { draft.alias.clone() } else if !draft.model.is_empty() { draft.model.clone() } else { "Not set up".to_string() };
                            let move_id = id.clone();
                            let toggle_id = id.clone();
                            let move_order = ordered.clone();
                            let move_order_down = ordered.clone();
                            let move_id_down = id.clone();
                            rsx! {
                                div { key: "{id}", class: "rule-card model-card",
                                    div { class: "model-head",
                                        button { r#type: "button", class: "icon-button", disabled: position == 0, "aria-label": "Move {title} up", title: "Move up",
                                            onclick: move |_| { let mut next = move_order.clone(); next.swap(position, position - 1); let _ = &move_id; form.write().order = next; }, "↑" }
                                        button { r#type: "button", class: "icon-button", disabled: position + 1 >= ordered.len(), "aria-label": "Move {title} down", title: "Move down",
                                            onclick: move |_| { let mut next = move_order_down.clone(); next.swap(position, position + 1); let _ = &move_id_down; form.write().order = next; }, "↓" }
                                        button { r#type: "button", class: "model-toggle", "aria-expanded": "{expanded}", onclick: move |_| { let open = toggled(&form.peek().open, &toggle_id); form.write().open = open; },
                                            b { "{title}" }
                                            span { class: "model-badge {locality}", if locality == "local" { "Local" } else { "Cloud" } }
                                            small { "{subtitle}" }
                                            span { class: "chevron", "aria-hidden": "true", if expanded { "▾" } else { "▸" } }
                                        }
                                        if id == "cloud" {
                                            label { class: "switch",
                                                input { r#type: "checkbox", checked: current.cloud_enabled, onchange: move |e| form.write().cloud_enabled = e.checked() }
                                                span { "aria-hidden": "true" }
                                                if current.cloud_enabled { "On" } else { "Off" }
                                            }
                                        }
                                    }
                                    if expanded {
                                        if let Some(extra) = extra.clone() {
                                            div { class: "rule-head",
                                                input { value: "{extra.name}", placeholder: "Name, e.g. Code model", "aria-label": "Model name", maxlength: "60",
                                                    oninput: { let id = extra.id.clone(); move |e| { let v = e.value(); if let Some(x) = form.write().extras.iter_mut().find(|x| x.id == id) { x.name = v; } } } }
                                                div { class: "segmented", role: "radiogroup", "aria-label": "Where it runs",
                                                    for value in ["local", "cloud"] {
                                                        button { r#type: "button", key: "{value}", role: "radio", class: if extra.locality == value { "selected" } else { "" },
                                                            onclick: { let id = extra.id.clone(); move |_| { if let Some(x) = form.write().extras.iter_mut().find(|x| x.id == id) { x.locality = value.to_string(); } } },
                                                            if value == "local" { "Local" } else { "Cloud" } }
                                                    }
                                                }
                                                button { r#type: "button", class: "text-action danger",
                                                    onclick: { let id = extra.id.clone(); move |_| { let mut f = form.write(); f.extras.retain(|x| x.id != id); f.rules.retain(|r| r.target != id); } }, "Remove" }
                                            }
                                        }
                                        ConnectionFields {
                                            id: probe_key.clone(),
                                            locality: locality.clone(),
                                            is_main: extra.is_none(),
                                            draft: draft.clone(),
                                            on_change: {
                                                let id = id.clone();
                                                move |next: Draft| {
                                                    let mut f = form.write();
                                                    if id == "local" { f.local = next; } else if id == "cloud" { f.cloud = next; } else if let Some(x) = f.extras.iter_mut().find(|x| x.id == id) { x.draft = next; }
                                                }
                                            },
                                            models: models().get(&probe_key).cloned().unwrap_or_default(),
                                            probe: probes().get(&probe_key).cloned().unwrap_or_default(),
                                            on_probe: { let key = probe_key.clone(); move |kind| probe_for.call((key.clone(), kind)) },
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                button { r#type: "button", class: "cancel-button add-rule", onclick: move |_| {
                    let id = format!("m{}", random_hex(4));
                    let mut f = form.write();
                    f.extras.push(Extra { id: id.clone(), name: String::new(), locality: "cloud".into(), draft: Draft { think_level: "default".into(), ..Default::default() } });
                    let mut order = ordered.clone();
                    order.push(id.clone());
                    f.order = order;
                    f.open.push(id);
                }, "+ Add a model" }
            }
            Fold { title: "Routing rules", hint: rules_hint,
                div { class: "rule-list",
                    for (index, rule) in current.rules.iter().enumerate() {
                        RuleEditor {
                            key: "{index}",
                            rule: rule.clone(),
                            targets: targets.clone(),
                            first: index == 0,
                            last: index + 1 == rule_count,
                            on_change: move |next| form.write().rules[index] = next,
                            on_move: move |step: i32| {
                                let mut f = form.write();
                                let to = index as i32 + step;
                                if to >= 0 && (to as usize) < f.rules.len() { f.rules.swap(index, to as usize); }
                            },
                            on_remove: move |_| { form.write().rules.remove(index); },
                        }
                    }
                }
                button { r#type: "button", class: "cancel-button add-rule", onclick: move |_| form.write().rules.push(Rule { target: "local".into(), ..Default::default() }), "+ Add a rule" }
            }
            Fold { title: "Difficulty check", hint: if current.analysis_mode == "hybrid" { "Fast" } else { "Thorough" },
                div { class: "mode-options", role: "radiogroup", "aria-label": "How requests are judged",
                    label { class: if current.analysis_mode == "hybrid" { "selected" } else { "" },
                        input { r#type: "radio", name: "analysis-mode", checked: current.analysis_mode == "hybrid", onchange: move |_| form.write().analysis_mode = "hybrid".into() }
                        span { b { "Fast" } small { "Rules settle clear cases on their own, such as small talk, definitions, short rewrites or explicit design and debugging work. The local model judges everything else, so a word like “design” alone never decides." } }
                    }
                    label { class: if current.analysis_mode == "llm" { "selected" } else { "" },
                        input { r#type: "radio", name: "analysis-mode", checked: current.analysis_mode == "llm", onchange: move |_| form.write().analysis_mode = "llm".into() }
                        span { b { "Thorough" } small { "The local model judges every request’s difficulty and task first. Catches short hard questions and makes task-based rules reliable, at the cost of one extra local call each time." } }
                    }
                }
            }
            Fold { title: "What goes to the cloud", hint: if current.cloud_from == "moderate" { "Moderate and complex" } else { "Complex only" },
                div { class: "mode-options", role: "radiogroup", "aria-label": "Which requests go to the cloud",
                    label { class: if current.cloud_from == "moderate" { "selected" } else { "" },
                        input { r#type: "radio", name: "cloud-from", checked: current.cloud_from == "moderate", onchange: move |_| form.write().cloud_from = "moderate".into() }
                        span { b { "Moderate and complex" } small { "Explanations and multi-step tasks. Better answers, more cloud use." } }
                    }
                    label { class: if current.cloud_from == "complex" { "selected" } else { "" },
                        input { r#type: "radio", name: "cloud-from", checked: current.cloud_from == "complex", onchange: move |_| form.write().cloud_from = "complex".into() }
                        span { b { "Complex only" } small { "Design, proofs, debugging. Cheaper, suits a capable local model." } }
                    }
                }
            }
            if !read_only {
                div { class: "models-save",
                    Probe { status: save_state() }
                    button { r#type: "button", class: "send-button", onclick: save, disabled: saving(), if saving() { "Saving…" } else { "Save models" } }
                }
            }
        }
    }
}
