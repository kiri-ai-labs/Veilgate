use dioxus::prelude::*;

use crate::common::Modal;
use crate::types::ToolOption;

const THINKING: [(&str, &str); 5] = [
    ("default", "Default"),
    ("off", "Off"),
    ("low", "Low"),
    ("medium", "Medium"),
    ("high", "High"),
];
const PROVIDERS: [(&str, &str, &str, &str); 3] = [
    (
        "auto",
        "Auto",
        "⇄",
        "Pick the model from the local analysis",
    ),
    ("local", "Local", "⌂", "Always use the local model"),
    (
        "cloud",
        "Cloud",
        "✳",
        "Always use the cloud model (personal data is still redacted first)",
    ),
];
const TOOL_GROUPS: [(&str, &str); 3] = [
    ("builtin", "Built in"),
    ("tool", "Your tools"),
    ("mcp", "MCP servers"),
];

#[component]
fn ToolsMenu(
    options: Vec<ToolOption>,
    enabled: Vec<String>,
    on_change: EventHandler<Vec<String>>,
    on_open_settings: EventHandler<()>,
    disabled: bool,
) -> Element {
    let mut open = use_signal(|| false);
    let count = enabled.len();
    rsx! {
        div { class: "tools-menu",
            if open() {
                div { style: "position:fixed;inset:0;z-index:30", onmousedown: move |_| open.set(false) }
            }
            button {
                r#type: "button",
                class: if count > 0 { "tools-button on" } else { "tools-button" },
                onclick: move |_| open.set(!open()),
                disabled,
                title: "Let the model use tools in your messages",
                "＋ Tools"
                if count > 0 { span { class: "tools-count", "{count}" } }
            }
            if open() {
                div { class: "tools-popover", role: "menu", style: "z-index:31",
                    small { class: "tools-popover-note", "Switch on what the model may use. It decides when to call a tool." }
                    for (group, label) in TOOL_GROUPS {
                        {
                            let items: Vec<ToolOption> = options.iter().filter(|o| o.group == group).cloned().collect();
                            rsx! {
                                if !items.is_empty() {
                                    div { key: "{group}", class: "tools-group",
                                        span { class: "tools-group-title", "{label}" }
                                        for option in items {
                                            label { key: "{option.name}", title: "{option.description}",
                                                input {
                                                    r#type: "checkbox",
                                                    checked: enabled.contains(&option.name),
                                                    onchange: {
                                                        let enabled = enabled.clone();
                                                        let name = option.name.clone();
                                                        move |e: Event<FormData>| {
                                                            let mut next: Vec<String> = enabled.iter().filter(|n| **n != name).cloned().collect();
                                                            if e.checked() { next.push(name.clone()); }
                                                            on_change.call(next);
                                                        }
                                                    },
                                                }
                                                b { "{option.name}" }
                                                small { "{option.description}" }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    button { r#type: "button", class: "tools-settings", onclick: move |_| { open.set(false); on_open_settings.call(()); }, "⚙ Settings: add your own tools, MCP servers and agents" }
                }
            }
        }
    }
}

#[component]
pub fn PromptPanel(
    prompt: String,
    busy: bool,
    error: String,
    provider_selection: String,
    cloud_available: bool,
    on_prompt_change: EventHandler<String>,
    on_provider_change: EventHandler<String>,
    on_submit: EventHandler<()>,
    on_stop: EventHandler<()>,
    on_clear: EventHandler<()>,
    prompt_set: bool,
    on_open_prompt: Option<EventHandler<()>>,
    thinking: String,
    on_thinking_change: EventHandler<String>,
    agents: Vec<(String, String)>,
    agent: String,
    on_agent_change: EventHandler<String>,
    tool_options: Option<Vec<ToolOption>>,
    enabled_tools: Vec<String>,
    on_tools_change: EventHandler<Vec<String>>,
    on_open_tools: EventHandler<()>,
) -> Element {
    let chars = prompt.chars().count();
    let agent_value = if agents.iter().any(|(id, _)| *id == agent) {
        agent.clone()
    } else {
        String::new()
    };
    rsx! {
        article { class: "panel prompt-panel",
            div { class: "composer-topline",
                span { class: "eyebrow", "YOUR MESSAGE" }
                span { class: "char-count", "{chars} " i { "/ 32,000" } }
                div { class: "provider-switch", role: "radiogroup", "aria-label": "Model selection",
                    for (value, label, glyph, hint) in PROVIDERS {
                        {
                            let unavailable = value == "cloud" && !cloud_available;
                            let selected = provider_selection == value;
                            rsx! {
                                button {
                                    key: "{value}",
                                    r#type: "button",
                                    role: "radio",
                                    "aria-checked": "{selected}",
                                    class: if selected { "provider-option {value} selected" } else { "provider-option {value}" },
                                    title: if unavailable { "No cloud model is configured" } else { hint },
                                    disabled: busy || unavailable,
                                    onclick: move |_| on_provider_change.call(value.to_string()),
                                    i { "aria-hidden": "true", "{glyph}" }
                                    "{label}"
                                }
                            }
                        }
                    }
                }
            }
            label { class: "sr-only", r#for: "request-prompt", "Your message" }
            textarea {
                id: "request-prompt",
                rows: "3",
                value: "{prompt}",
                maxlength: "32000",
                disabled: busy,
                placeholder: "Type a message… (Enter to send, Shift + Enter for a new line)",
                oninput: move |e| on_prompt_change.call(e.value()),
                onkeydown: move |e| {
                    if e.key() == Key::Enter && !e.modifiers().shift() && !e.is_composing() {
                        e.prevent_default();
                        on_submit.call(());
                    }
                },
            }
            div { class: "prompt-footer",
                div { class: "footer-switches",
                    label { class: "thinking-switch", title: "How much the model thinks before it answers. Default leaves it to the model's own setting.",
                        span { "Thinking" }
                        select { value: "{thinking}", disabled: busy, "aria-label": "Thinking", onchange: move |e| on_thinking_change.call(e.value()),
                            for (value, label) in THINKING {
                                option { key: "{value}", value, selected: thinking == value, "{label}" }
                            }
                        }
                    }
                    if let Some(options) = tool_options {
                        ToolsMenu { options, enabled: enabled_tools, on_change: move |names| on_tools_change.call(names), on_open_settings: move |_| on_open_tools.call(()), disabled: busy }
                    }
                    if !agents.is_empty() {
                        label { class: "thinking-switch agent-switch", title: "Answer as one of your agents, which can use tools.",
                            span { "Agent" }
                            select { value: "{agent_value}", disabled: busy, "aria-label": "Agent", onchange: move |e| on_agent_change.call(e.value()),
                                option { value: "", selected: agent_value.is_empty(), "None" }
                                for (id, name) in agents.iter() {
                                    option { key: "{id}", value: "{id}", selected: *id == agent_value, "{name}" }
                                }
                            }
                        }
                    }
                }
                div { class: "prompt-actions",
                    if let Some(open) = on_open_prompt {
                        button { r#type: "button", class: if prompt_set { "conversation-prompt-button set" } else { "conversation-prompt-button" }, onclick: move |_| open.call(()), disabled: busy, title: "Prompt for this conversation",
                            "✎ " if prompt_set { "Prompt set" } else { "Prompt" }
                        }
                    }
                    if !prompt.is_empty() {
                        button { class: "clear-draft", onclick: move |_| on_clear.call(()), disabled: busy, "Clear draft" }
                    }
                    if busy {
                        button { class: "send-button stop-button", onclick: move |_| on_stop.call(()), title: "Stop generating", i { class: "spinner" } " Stop" }
                    } else {
                        button { class: "send-button", onclick: move |_| on_submit.call(()), disabled: prompt.trim().is_empty(), "Send " span { "↗" } }
                    }
                }
            }
            if !error.is_empty() {
                div { class: "error-box", role: "alert", b { "Request not completed" } span { "{error}" } }
            }
        }
    }
}

#[component]
pub fn ConversationPromptDialog(
    prompt: String,
    on_save: EventHandler<String>,
    on_close: EventHandler<()>,
) -> Element {
    let mut text = use_signal(move || prompt.clone());
    rsx! {
        Modal { on_close: move |_| on_close.call(()),
            section { class: "confirm-modal conversation-prompt-modal", role: "dialog", "aria-modal": "true", "aria-labelledby": "conversation-prompt-title",
                h2 { id: "conversation-prompt-title", "Prompt for this conversation" }
                p { "Added after the system prompt and your custom instructions, for this conversation only." }
                textarea {
                    value: "{text}",
                    rows: "5",
                    maxlength: "4000",
                    autofocus: true,
                    "aria-label": "Conversation prompt",
                    placeholder: "e.g. You are a senior software engineer. Answer with TypeScript examples.",
                    oninput: move |e| text.set(e.value()),
                }
                div { class: "modal-actions",
                    button { r#type: "button", class: "cancel-button", onclick: move |_| on_close.call(()), "Cancel" }
                    button { r#type: "button", class: "send-button", onclick: move |_| on_save.call(text().trim().to_string()), "Save" }
                }
            }
        }
    }
}
