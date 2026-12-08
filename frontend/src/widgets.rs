use dioxus::prelude::*;
use serde::Deserialize;
use serde_json::json;

use crate::api;
use crate::request_log::data_label;

#[derive(Clone, PartialEq)]
pub struct Status {
    pub ok: bool,
    pub message: String,
}

impl Status {
    pub fn ok(message: impl Into<String>) -> Option<Self> {
        Some(Self {
            ok: true,
            message: message.into(),
        })
    }

    pub fn err(message: impl Into<String>) -> Option<Self> {
        Some(Self {
            ok: false,
            message: message.into(),
        })
    }
}

#[component]
pub fn Probe(status: Option<Status>) -> Element {
    rsx! {
        if let Some(s) = status {
            span { class: if s.ok { "probe ok" } else { "probe error" }, role: "status", "{s.message}" }
        }
    }
}

#[component]
pub fn ErrorBox(message: String) -> Element {
    rsx! { if !message.is_empty() { div { class: "error-box", role: "alert", span { "{message}" } } } }
}

#[derive(Deserialize)]
struct PromptBody {
    text: String,
    #[serde(default)]
    default: Option<String>,
}

#[component]
pub fn PromptEditor(
    title: String,
    #[props(default)] description: String,
    path: String,
    max_length: usize,
    placeholder: String,
    #[props(default)] first: bool,
) -> Element {
    let mut saved = use_signal(|| None::<String>);
    let mut fallback = use_signal(String::new);
    let mut text = use_signal(String::new);
    let mut state = use_signal(|| None::<Status>);
    let mut working = use_signal(|| false);

    let load_path = path.clone();
    use_hook(move || {
        spawn(async move {
            match api::load::<PromptBody>(&load_path).await {
                Ok(body) => {
                    saved.set(Some(body.text.clone()));
                    text.set(body.text);
                    fallback.set(body.default.unwrap_or_default());
                }
                Err(e) => state.set(Status::err(e)),
            }
        });
    });

    let save_path = path.clone();
    let save = move |e: Event<FormData>| {
        e.prevent_default();
        let path = save_path.clone();
        working.set(true);
        state.set(None);
        spawn(async move {
            match api::call_json::<PromptBody>("PUT", &path, Some(json!({"text": text()}))).await {
                Ok(body) => {
                    let message = if body.text.is_empty() {
                        "Removed."
                    } else {
                        "Saved. New messages use it."
                    };
                    saved.set(Some(body.text.clone()));
                    text.set(body.text);
                    state.set(Status::ok(message));
                }
                Err(e) => state.set(Status::err(e)),
            }
            working.set(false);
        });
    };

    let count = text().chars().count();
    let unchanged = saved().as_deref() == Some(text().trim());
    rsx! {
        form { class: if first { "settings-section prompt-editor first" } else { "settings-section prompt-editor" }, onsubmit: save,
            h3 { "{title}" }
            if !description.is_empty() { p { "{description}" } }
            textarea {
                value: "{text}",
                rows: "5",
                maxlength: "{max_length}",
                placeholder: "{placeholder}",
                "aria-label": "{title}",
                disabled: saved().is_none(),
                oninput: move |e| { text.set(e.value()); state.set(None); },
            }
            div { class: "probe-row",
                button { class: "cancel-button", r#type: "submit", disabled: working() || saved().is_none() || unchanged, if working() { "Saving…" } else { "Save" } }
                if !fallback().is_empty() && text() != fallback() {
                    button { class: "text-action", r#type: "button", onclick: move |_| { text.set(fallback()); state.set(None); }, "Restore default" }
                }
                span { class: "char-count", "{count} / {max_length}" }
                Probe { status: state() }
            }
        }
    }
}

fn step(current: f64, direction: i32, whole: bool) -> f64 {
    let small = if direction == 1 {
        current < 10.0
    } else {
        current <= 10.0
    };
    if whole || !small {
        1.0
    } else {
        0.1
    }
}

#[component]
pub fn NumberStepper(
    value: String,
    on_change: EventHandler<String>,
    min: f64,
    decimals: usize,
    placeholder: String,
    label: String,
    #[props(default)] whole: bool,
) -> Element {
    let nudged = |direction: i32| {
        let next = match value.parse::<f64>().ok() {
            None => min.max(step(0.0, 1, whole)),
            Some(v) => min.max(v + f64::from(direction) * step(v, direction, whole)),
        };
        let factor = 10f64.powi(decimals as i32);
        format!("{}", (next * factor).round() / factor)
    };
    let (up, down) = (nudged(1), nudged(-1));
    let (up_key, down_key) = (up.clone(), down.clone());
    let lower = label.to_lowercase();
    let at_min = value.is_empty() || value.parse::<f64>().is_ok_and(|v| v <= min);
    rsx! {
        span { class: "stepper",
            input {
                value: "{value}",
                inputmode: if decimals > 0 { "decimal" } else { "numeric" },
                placeholder: "{placeholder}",
                "aria-label": "{label}",
                oninput: move |e| {
                    let cleaned: String = e.value().chars().filter(|c| c.is_ascii_digit() || (decimals > 0 && *c == '.')).collect();
                    on_change.call(cleaned);
                },
                onkeydown: move |e| {
                    if e.key() == Key::ArrowUp { e.prevent_default(); on_change.call(up_key.clone()); }
                    if e.key() == Key::ArrowDown { e.prevent_default(); on_change.call(down_key.clone()); }
                },
            }
            span { class: "stepper-arrows",
                button { r#type: "button", tabindex: "-1", onclick: move |_| on_change.call(up.clone()), "aria-label": "Increase {lower}", svg { view_box: "0 0 12 12", "aria-hidden": "true", dangerous_inner_html: "<path d=\"m3 7.5 3-3 3 3\"/>" } }
                button { r#type: "button", tabindex: "-1", onclick: move |_| on_change.call(down.clone()), disabled: at_min, "aria-label": "Decrease {lower}", svg { view_box: "0 0 12 12", "aria-hidden": "true", dangerous_inner_html: "<path d=\"m3 4.5 3 3 3-3\"/>" } }
            }
        }
    }
}

fn example(kind: &str) -> &'static str {
    match kind {
        "email" => "name@example.com",
        "taiwan_mobile" => "0912-345-678",
        "taiwan_landline" => "02-1234-5678",
        "taiwan_id" => "A123456789",
        "taiwan_resident_certificate" => "resident certificate number",
        "taiwan_ubn" => "business number (統編)",
        "passport" => "passport number",
        "nhi_card" => "NHI card number",
        "credit_card" => "4111 1111 1111 1111",
        "address" => "台北市信義區松仁路 100 號",
        "api_key" => "sk-…, AKIA…, ghp_…",
        "jwt" => "eyJ… access tokens",
        "private_key" => "PEM private keys",
        "password" => "password=…",
        "person_name" => "Alex Chen, 王小明",
        "other" => "anything else the local analysis model points out",
        _ => "",
    }
}

#[derive(Deserialize)]
struct RedactionBody {
    #[serde(default)]
    types: Vec<String>,
    #[serde(default)]
    off: Option<Vec<String>>,
}

#[component]
pub fn RedactionSettings(
    title: String,
    #[props(default)] description: String,
    path: String,
    #[props(default)] first: bool,
    #[props(default)] on_saved: Option<EventHandler<Vec<String>>>,
    #[props(default)] initial_off: Option<Vec<String>>,
    #[props(default)] types: Option<Vec<String>>,
) -> Element {
    let mut kinds = use_signal(move || types.clone());
    let mut off = use_signal(move || initial_off.clone());
    let mut saved = use_signal(Vec::<String>::new);
    let mut state = use_signal(|| None::<Status>);
    let mut working = use_signal(|| false);

    let load_path = path.clone();
    use_hook(move || {
        if kinds.peek().is_some() && off.peek().is_some() {
            saved.set(off.peek().clone().unwrap_or_default());
            return;
        }
        spawn(async move {
            match api::load::<RedactionBody>(&load_path).await {
                Ok(body) => {
                    kinds.set(Some(body.types));
                    if off.peek().is_none() {
                        let list = body.off.unwrap_or_default();
                        saved.set(list.clone());
                        off.set(Some(list));
                    }
                }
                Err(e) => state.set(Status::err(e)),
            }
        });
    });

    let current = off().unwrap_or_default();
    let changed = {
        let (mut a, mut b) = (current.clone(), saved());
        a.sort();
        b.sort();
        a != b
    };
    let save_path = path.clone();
    let save = move |_| {
        let path = save_path.clone();
        working.set(true);
        state.set(None);
        spawn(async move {
            match api::call(
                "PUT",
                &path,
                Some(json!({"off": off().unwrap_or_default()})),
            )
            .await
            .and_then(|r| r.json::<RedactionBody>())
            {
                Ok(body) => {
                    let list = body.off.unwrap_or_default();
                    off.set(Some(list.clone()));
                    saved.set(list.clone());
                    state.set(Status::ok(if list.is_empty() {
                        "Saved. Everything is redacted."
                    } else {
                        "Saved. New requests keep the unchecked types as written."
                    }));
                    if let Some(handler) = on_saved {
                        handler.call(list);
                    }
                }
                Err(e) => state.set(Status::err(e)),
            }
            working.set(false);
        });
    };

    rsx! {
        div { class: if first { "settings-section redaction-settings first" } else { "settings-section redaction-settings" },
            h3 { "{title}" }
            if !description.is_empty() { p { "{description}" } }
            if let (Some(list), Some(_)) = (kinds(), off()) {
                div { class: "redaction-grid",
                    for kind in list {
                        label { key: "{kind}", class: if current.contains(&kind) { "off" } else { "" },
                            input {
                                r#type: "checkbox",
                                checked: !current.contains(&kind),
                                onchange: {
                                    let kind = kind.clone();
                                    move |_| {
                                        let mut next = off().unwrap_or_default();
                                        if let Some(pos) = next.iter().position(|k| *k == kind) { next.remove(pos); } else { next.push(kind.clone()); }
                                        off.set(Some(next));
                                        state.set(None);
                                    }
                                },
                            }
                            span { b { {data_label(&kind)} } small { "{example(&kind)}" } }
                        }
                    }
                }
            }
            div { class: "probe-row",
                button { class: "cancel-button", r#type: "button", onclick: save, disabled: working() || !changed, if working() { "Saving…" } else { "Save" } }
                if kinds().is_some() && off().is_some() {
                    button { class: "text-action", r#type: "button", onclick: move |_| { off.set(Some(Vec::new())); state.set(None); }, disabled: current.is_empty(), "Redact everything" }
                }
                Probe { status: state() }
            }
        }
    }
}
