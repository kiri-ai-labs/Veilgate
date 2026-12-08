use dioxus::prelude::*;

use crate::api::User;
use crate::common::Avatar;
use crate::markdown::Markdown;
use crate::types::{ConversationMemory, ConversationTurn, SharedInfo, ToolCall};
use crate::util::{copy_text, scroll_to_bottom, sleep};

pub fn markdown_blocks(text: &str) -> Vec<String> {
    let lines: Vec<&str> = text.split('\n').collect();
    let mut blocks = Vec::new();
    let mut current: Vec<&str> = Vec::new();
    let mut fence = String::new();
    let mut math = false;
    for (index, line) in lines.iter().enumerate() {
        let trimmed = line.trim_start();
        let indent = line.len() - trimmed.len();
        let opener = if indent <= 3 {
            let first = trimmed.chars().next().filter(|c| *c == '`' || *c == '~');
            first
                .map(|c| trimmed.chars().take_while(|x| *x == c).collect::<String>())
                .filter(|s| s.len() >= 3)
        } else {
            None
        };
        if !fence.is_empty() {
            if let Some(o) = &opener {
                if o.starts_with(fence.chars().next().unwrap_or('`')) && o.len() >= fence.len() {
                    fence.clear();
                }
            }
        } else if let Some(o) = opener {
            fence = o;
        } else if line.trim() == "$$" {
            math = !math;
        } else if !math && line.trim().is_empty() && !current.is_empty() {
            if let Some(next) = lines.get(index + 1) {
                if !next.starts_with(char::is_whitespace) {
                    blocks.push(current.join("\n"));
                    current.clear();
                    continue;
                }
            }
        }
        current.push(line);
    }
    blocks.push(current.join("\n"));
    blocks
}

fn policy_rule(rule: &str) -> Option<&'static str> {
    Some(match rule {
        "privacy.never_cloud" => "Privacy policy: kept local",
        "privacy.unredactable" => "Cannot redact safely: kept local",
        "key.local_only" => "Key restriction: local only",
        "key.budget" => "Budget used up: switched to local",
        "user.budget" => "Your budget is used up: switched to local",
        "guard.injection" => "Possible injection: kept local",
        _ => return None,
    })
}

#[component]
fn CopyButton(text: String) -> Element {
    let mut copied = use_signal(|| false);
    rsx! {
        button {
            class: "message-action",
            title: "Copy",
            onclick: move |_| {
                let text = text.clone();
                spawn(async move {
                    if copy_text(&text).await {
                        copied.set(true);
                        sleep(1500).await;
                        copied.set(false);
                    }
                });
            },
            if copied() { "Copied" } else { "Copy" }
        }
    }
}

#[component]
fn ThinkingBlock(text: String, #[props(default)] live: bool) -> Element {
    rsx! {
        details { class: if live { "thinking-block live" } else { "thinking-block" },
            summary { if live { "Thinking…" } else { "Thought process" } }
            div { class: "thinking-text", "{text}" }
        }
    }
}

fn pretty(text: &str) -> String {
    serde_json::from_str::<serde_json::Value>(text)
        .map(|v| v.to_string())
        .unwrap_or_else(|_| text.to_string())
}

#[component]
fn ToolCalls(calls: Vec<ToolCall>, #[props(default)] live: bool) -> Element {
    let mut names: Vec<&str> = Vec::new();
    for call in &calls {
        if !names.contains(&call.name.as_str()) {
            names.push(&call.name);
        }
    }
    let title = if live {
        format!("Using tools…: {}", names.join(", "))
    } else {
        format!(
            "Used {} tool{}: {}",
            calls.len(),
            if calls.len() == 1 { "" } else { "s" },
            names.join(", ")
        )
    };
    rsx! {
        details { class: if live { "tool-calls live" } else { "tool-calls" }, open: live,
            summary { "{title}" }
            for call in calls.iter() {
                div { key: "{call.id}", class: if call.ok == Some(false) { "tool-call failed" } else { "tool-call" },
                    b { "{call.name}" }
                    " "
                    code { {pretty(&call.arguments)} }
                    if let Some(content) = &call.content {
                        pre { if content.is_empty() { "(empty)" } else { "{content}" } }
                    } else {
                        small { "running…" }
                    }
                }
            }
        }
    }
}

#[component]
pub fn ResponsePanel(
    user: Option<User>,
    turns: Vec<ConversationTurn>,
    memory: Option<ConversationMemory>,
    busy: bool,
    memory_busy: bool,
    streaming_text: String,
    streaming_thinking: String,
    streaming_tools: Vec<ToolCall>,
    on_feedback: EventHandler<(String, i8)>,
    on_delete_turn: EventHandler<String>,
    on_regenerate: EventHandler<String>,
    on_edit: EventHandler<(String, String)>,
    on_export: EventHandler<&'static str>,
    setup: Option<&'static str>,
    on_open_models: EventHandler<()>,
    shared: Option<SharedInfo>,
    on_share: Option<EventHandler<()>>,
) -> Element {
    let mut editing = use_signal(|| None::<(String, String)>);
    let mut memory_open = use_signal(|| false);
    let mut export_open = use_signal(|| false);
    let mut follow = use_signal(|| true);

    let turn_count = turns.len();
    let last_content_len = turns
        .last()
        .and_then(|t| t.result.as_ref())
        .map_or(0, |r| r.content.len());
    use_effect(use_reactive!(|turn_count| {
        follow.set(true);
        let _ = turn_count;
    }));
    use_effect(use_reactive!(|(turn_count, last_content_len)| {
        let _ = (turn_count, last_content_len);
        if *follow.peek() {
            scroll_to_bottom("conversation-thread");
        }
    }));
    let stream_len = streaming_text.len() + streaming_thinking.len();
    use_effect(use_reactive!(|stream_len| {
        let _ = stream_len;
        if *follow.peek() {
            scroll_to_bottom("conversation-thread");
        }
    }));

    let has_turns = !turns.is_empty();
    let username = user.as_ref().map(|u| u.username.to_lowercase());
    let shared_chat = shared.is_some();
    let other_author = |turn: &ConversationTurn| -> Option<String> {
        if !shared_chat {
            return None;
        }
        turn.author
            .clone()
            .filter(|a| Some(a.to_lowercase()) != username)
    };
    let members_title = shared
        .as_ref()
        .map(|s| format!("Shared chat: {}", s.members.join(", ")))
        .unwrap_or_default();
    let members = shared.as_ref().map_or(0, |s| s.members.len());
    let memory_text = memory.as_ref().map(|m| m.text.clone()).unwrap_or_default();

    rsx! {
        article { class: "panel response-panel",
            div { class: "panel-heading",
                div {
                    span { class: "eyebrow", "02 / CONVERSATION" }
                    h2 { span { class: "channel-hash", "#" } " Conversation" }
                    p { "Context is kept, so you can keep asking follow-ups." }
                }
                span { class: "panel-tools",
                    if shared_chat {
                        button { class: "shared-badge", title: "{members_title}", onclick: move |_| if let Some(share) = on_share { share.call(()) }, "👥 {members}" }
                    }
                    if has_turns && !shared_chat {
                        if let Some(share) = on_share {
                            button { class: "text-action share-button", onclick: move |_| share.call(()), "Share" }
                        }
                    }
                    if has_turns {
                        details { class: "export-menu", open: export_open(),
                            summary { onclick: move |e| { e.prevent_default(); export_open.set(!export_open()); }, "Export" }
                            div { role: "menu",
                                button { role: "menuitem", onclick: move |_| { on_export.call("markdown"); export_open.set(false); }, "Markdown (.md)" }
                                button { role: "menuitem", onclick: move |_| { on_export.call("json"); export_open.set(false); }, "JSON (.json)" }
                            }
                        }
                    }
                    span { class: "conversation-live", i {} " Live" }
                }
            }
            if has_turns {
                div {
                    id: "conversation-thread",
                    class: "conversation-thread",
                    onscroll: move |e| {
                        let data = e.data();
                        follow.set(data.scroll_height() as f64 - data.scroll_top() - data.client_height() as f64 <= 80.0);
                    },
                    for (index, turn) in turns.iter().enumerate() {
                        {
                            let turn_id = turn.id.clone();
                            let is_last = index + 1 == turn_count;
                            let covered = memory.as_ref().map_or(usize::MAX, |m| m.covered_turns);
                            let remembered = memory.is_some() && index < covered;
                            let result = turn.result.clone();
                            let author = other_author(turn);
                            let is_editing = editing().as_ref().is_some_and(|(id, _)| *id == turn_id);
                            let edit_text = editing().map(|(_, t)| t).unwrap_or_default();
                            let token_rate = result.as_ref().and_then(|r| {
                                let tokens = r.usage.as_ref()?.generation.as_ref()?.completion_tokens;
                                let ms = r.performance.as_ref()?.generation_ms;
                                (ms > 0.0).then(|| (format!("{:.1}", tokens as f64 / (ms / 1000.0)), tokens))
                            });
                            rsx! {
                                section { key: "{turn.id}", class: if remembered { "turn remembered" } else { "turn" },
                                    if memory.is_some() && index == covered {
                                        div { class: "memory-marker",
                                            span { "↑ Earlier messages are kept as memory" }
                                            button { class: "text-action", onclick: move |_| memory_open.set(!memory_open()), if memory_open() { "Hide memory" } else { "Show memory" } }
                                            if memory_open() {
                                                div { class: "memory-text", Markdown { text: memory_text.clone() } }
                                            }
                                        }
                                    }
                                    article { class: "chat-message user-message",
                                        if let Some(name) = author.clone() {
                                            span { class: "message-avatar user-avatar", {name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default()} }
                                        } else if let Some(u) = user.clone() {
                                            Avatar { user: u, class: "message-avatar user-avatar" }
                                        } else {
                                            span { class: "message-avatar user-avatar", "You" }
                                        }
                                        div { class: "message-body",
                                            div { class: "message-author",
                                                b { class: if author.is_some() { "turn-author" } else { "" }, {author.clone().unwrap_or_else(|| "You".into())} }
                                                if !is_editing {
                                                    span { class: "message-actions",
                                                        CopyButton { text: turn.user.clone() }
                                                        button { class: "message-action", disabled: busy, title: "Edit and send again",
                                                            onclick: { let id = turn_id.clone(); let text = turn.user.clone(); move |_| editing.set(Some((id.clone(), text.clone()))) }, "Edit" }
                                                        button { class: "turn-delete", disabled: busy, "aria-label": "Delete this message", title: "Delete this exchange",
                                                            onclick: { let id = turn_id.clone(); move |_| on_delete_turn.call(id.clone()) }, "Delete" }
                                                    }
                                                }
                                            }
                                            if is_editing {
                                                form { class: "edit-form",
                                                    onsubmit: { let id = turn_id.clone(); move |e: Event<FormData>| {
                                                        e.prevent_default();
                                                        if let Some((_, text)) = editing() {
                                                            if !text.trim().is_empty() {
                                                                on_edit.call((id.clone(), text));
                                                                editing.set(None);
                                                            }
                                                        }
                                                    } },
                                                    textarea {
                                                        value: "{edit_text}",
                                                        rows: "{(edit_text.split('\\n').count() + 1).min(8)}",
                                                        maxlength: "32000",
                                                        autofocus: true,
                                                        oninput: { let id = turn_id.clone(); move |e| editing.set(Some((id.clone(), e.value()))) },
                                                        onkeydown: move |e| if e.key() == Key::Escape { e.stop_propagation(); editing.set(None); },
                                                    }
                                                    small { "Sending replaces this message and everything after it." }
                                                    span {
                                                        button { r#type: "button", class: "cancel-button", onclick: move |_| editing.set(None), "Cancel" }
                                                        button { r#type: "submit", class: "send-button", disabled: busy || edit_text.trim().is_empty(), "Send" }
                                                    }
                                                }
                                            } else {
                                                p { "{turn.user}" }
                                            }
                                        }
                                    }
                                    if let Some(result) = result {
                                        article { class: "chat-message assistant-message",
                                            img { class: "message-avatar assistant-avatar", src: "/kiri-avatar.webp", alt: "", "aria-hidden": "true" }
                                            div { class: "message-body",
                                                div { class: "message-author",
                                                    b { "Kiri" }
                                                    span { class: "message-actions",
                                                        CopyButton { text: result.content.clone() }
                                                        if is_last {
                                                            button { class: "message-action", disabled: busy, title: "Answer again", onclick: { let id = turn_id.clone(); move |_| on_regenerate.call(id.clone()) }, "Regenerate" }
                                                        }
                                                        if result.id.is_some() {
                                                            span { class: "feedback", role: "group", "aria-label": "Rate this answer",
                                                                button { class: if turn.feedback == Some(1) { "selected" } else { "" }, title: "Helpful", onclick: { let id = turn_id.clone(); move |_| on_feedback.call((id.clone(), 1)) }, "👍" }
                                                                button { class: if turn.feedback == Some(-1) { "selected" } else { "" }, title: "Not helpful", onclick: { let id = turn_id.clone(); move |_| on_feedback.call((id.clone(), -1)) }, "👎" }
                                                            }
                                                        }
                                                    }
                                                }
                                                if let Some(tools) = result.tools.clone().filter(|t| !t.is_empty()) {
                                                    ToolCalls { calls: tools }
                                                }
                                                if let Some(reasoning) = result.reasoning.clone().filter(|r| !r.is_empty()) {
                                                    ThinkingBlock { text: reasoning }
                                                }
                                                div { class: "markdown-wrap", Markdown { text: result.content.clone() } }
                                                div { class: "result-foot",
                                                    if result.stopped == Some(true) {
                                                        span { class: "fallback-note", "Stopped" }
                                                    } else {
                                                        span { "Task: {result.routing.task_type}" }
                                                        span { "Complexity: {result.routing.complexity}" }
                                                    }
                                                    if let Some((rate, tokens)) = token_rate {
                                                        span { class: "token-stat", "{rate} tok/s · {tokens} tokens" }
                                                    }
                                                    if let Some(findings) = result.routing.output_findings.as_ref().filter(|f| !f.is_empty()) {
                                                        span { class: "fallback-note", "Redacted {findings.len()} personal data item(s) you did not provide" }
                                                    }
                                                    if let Some(from) = &result.routing.fallback_from {
                                                        span { class: "fallback-note", if from == "cloud" { "Cloud did not respond; answered locally" } else { "Local model did not respond; answered by cloud" } }
                                                    }
                                                    if let Some(rule) = &result.routing.rule {
                                                        span { class: if policy_rule(rule).is_some() { "policy-note" } else { "" }, {policy_rule(rule).map(String::from).unwrap_or_else(|| format!("Rule: {rule}"))} }
                                                    }
                                                    span { class: if result.provider == "cloud" { "provider-model cloud" } else { "provider-model" }, if result.provider == "cloud" { "Cloud" } else { "Local" } }
                                                }
                                            }
                                        }
                                    } else {
                                        {
                                            let live = busy && is_last;
                                            let streaming = live && !streaming_text.is_empty();
                                            rsx! {
                                                article { class: if streaming { "chat-message assistant-message" } else { "chat-message assistant-message pending-message" },
                                                    img { class: "message-avatar assistant-avatar", src: "/kiri-avatar.webp", alt: "", "aria-hidden": "true" }
                                                    div { class: "message-body",
                                                        div { class: "message-author", b { "Kiri" } }
                                                        if live && !streaming_tools.is_empty() { ToolCalls { calls: streaming_tools.clone(), live: true } }
                                                        if live && !streaming_thinking.is_empty() { ThinkingBlock { text: streaming_thinking.clone(), live: true } }
                                                        if streaming {
                                                            div { class: "markdown-wrap streaming",
                                                                for (i, block) in markdown_blocks(&streaming_text).into_iter().enumerate() {
                                                                    Markdown { key: "{i}", text: block }
                                                                }
                                                            }
                                                        } else {
                                                            p {
                                                                if live { if memory_busy { "Saving older messages to memory…" } else { "Analyzing and generating a response…" } } else { "No response received for this message" }
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            } else if let Some(kind) = setup {
                div { class: "response-empty setup-guide",
                    span { class: "empty-glyph", "⚙" }
                    b { if kind == "admin" { "Set up a model to start chatting" } else { "Almost ready" } }
                    p {
                        if kind == "admin" {
                            "Point the gateway at your local model server (Ollama, LM Studio, vLLM…), and optionally a cloud model. It takes a minute."
                        } else {
                            "An administrator needs to set up a model before conversations can start."
                        }
                    }
                    if kind == "admin" {
                        button { class: "send-button", onclick: move |_| on_open_models.call(()), "Open Models" }
                    }
                }
            } else {
                div { class: "response-empty",
                    span { class: "empty-glyph", "✳" }
                    b { if busy { "The model is working on your request" } else { "Start a new conversation" } }
                    p { if busy { "Once the request is analyzed, the gateway shows where it was routed." } else { "Ask follow-up questions; the gateway sends the conversation context to the model." } }
                }
            }
        }
    }
}
