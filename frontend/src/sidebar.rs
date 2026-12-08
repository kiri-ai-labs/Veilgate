use dioxus::prelude::*;

use crate::api::User;
use crate::common::{Avatar, Brand, Icon, Spinner};
use crate::store::Store;
use crate::types::{SettingsPage, SyncStatus};

fn sync_label(status: &SyncStatus) -> &'static str {
    match status {
        SyncStatus::Local => "history on this device",
        SyncStatus::Loading => "loading history…",
        SyncStatus::Synced => "synced across devices",
        SyncStatus::Saving => "saving…",
        SyncStatus::Error => "not saved, retrying",
    }
}

const GEAR: &str = "M12 15.2a3.2 3.2 0 1 0 0-6.4 3.2 3.2 0 0 0 0 6.4ZM19.4 13.5a7.6 7.6 0 0 0 0-3l2-1.6-2-3.4-2.4 1a7.6 7.6 0 0 0-2.6-1.5L14 2.5h-4l-.4 2.5A7.6 7.6 0 0 0 7 6.5l-2.4-1-2 3.4 2 1.6a7.6 7.6 0 0 0 0 3l-2 1.6 2 3.4 2.4-1a7.6 7.6 0 0 0 2.6 1.5l.4 2.5h4l.4-2.5a7.6 7.6 0 0 0 2.6-1.5l2.4 1 2-3.4Z";

#[component]
pub fn Sidebar(
    active_id: Option<String>,
    busy: bool,
    user: Option<User>,
    on_new: EventHandler<()>,
    on_select: EventHandler<String>,
    on_delete: EventHandler<String>,
    on_clear_all: EventHandler<()>,
    on_close: EventHandler<()>,
    on_open_settings: EventHandler<SettingsPage>,
) -> Element {
    let mut store = use_context::<Store>();
    let mut query = use_signal(String::new);
    let mut renaming = use_signal(|| None::<(String, String)>);

    let conversations = (store.conversations)();
    let status = (store.status)();
    let needle = query().trim().to_lowercase();
    let shown: Vec<_> = conversations
        .iter()
        .filter(|c| {
            needle.is_empty()
                || c.title.to_lowercase().contains(&needle)
                || c.turns.iter().any(|t| {
                    t.user.to_lowercase().contains(&needle)
                        || t.result
                            .as_ref()
                            .is_some_and(|r| r.content.to_lowercase().contains(&needle))
                })
        })
        .cloned()
        .collect();

    let mut finish_rename = move || {
        if let Some((id, title)) = renaming() {
            let title = title.trim().to_string();
            if !title.is_empty() {
                if let Some(item) = store.conversations.write().iter_mut().find(|c| c.id == id) {
                    item.title = title;
                }
            }
        }
        renaming.set(None);
    };

    rsx! {
        aside { class: "sidebar",
            a { class: "brand", href: "#", "aria-label": "Veilgate home", Brand {} }
            button { class: "icon-button drawer-close", onclick: move |_| on_close.call(()), "aria-label": "Close conversation history", "×" }
            div { class: "history-label",
                span { "Recent" }
                span { class: "history-count", "{conversations.len()}" }
                if !conversations.is_empty() {
                    button { class: "text-action", onclick: move |_| on_clear_all.call(()), disabled: busy, "Clear" }
                }
            }
            if !conversations.is_empty() {
                label { class: "history-search",
                    span { class: "sr-only", "Search conversations" }
                    svg { view_box: "0 0 24 24", "aria-hidden": "true", dangerous_inner_html: "<circle cx=\"11\" cy=\"11\" r=\"6\"/><path d=\"m20 20-4.5-4.5\"/>" }
                    input {
                        value: "{query}",
                        placeholder: "Search conversations",
                        oninput: move |e| query.set(e.value()),
                        onkeydown: move |e| if e.key() == Key::Escape { e.stop_propagation(); query.set(String::new()); },
                    }
                }
            }
            nav { class: "history-list", "aria-label": "Conversation history",
                if status == SyncStatus::Loading && conversations.is_empty() {
                    div { class: "history-empty", Spinner { dark: true } small { "Loading your conversations…" } }
                }
                if !needle.is_empty() && shown.is_empty() {
                    div { class: "history-empty", b { "No matches" } small { "Nothing in your conversations matches “{query}”." } }
                }
                if !conversations.is_empty() {
                    for conversation in shown {
                        {
                            let id = conversation.id.clone();
                            let messages: usize = conversation.turns.iter().map(|t| if t.result.is_some() { 2 } else { 1 }).sum();
                            let is_renaming = renaming().as_ref().is_some_and(|(rid, _)| *rid == id);
                            let rename_value = renaming().map(|(_, t)| t).unwrap_or_default();
                            let shared_title = conversation.shared.as_ref().map(|s| format!("Shared with {}", s.members.join(", ")));
                            rsx! {
                                div { key: "{conversation.id}", class: if Some(&conversation.id) == active_id.as_ref() { "history-item active" } else { "history-item" },
                                    if is_renaming {
                                        form { class: "history-rename", onsubmit: move |e| { e.prevent_default(); finish_rename(); },
                                            input {
                                                value: "{rename_value}",
                                                maxlength: "80",
                                                autofocus: true,
                                                "aria-label": "Conversation title",
                                                oninput: { let id = id.clone(); move |e| renaming.set(Some((id.clone(), e.value()))) },
                                                onblur: move |_| finish_rename(),
                                                onkeydown: move |e| if e.key() == Key::Escape { e.stop_propagation(); renaming.set(None); },
                                            }
                                        }
                                    } else {
                                        button {
                                            class: "history-select",
                                            title: "{conversation.title}",
                                            disabled: busy,
                                            onclick: { let id = id.clone(); move |_| on_select.call(id.clone()) },
                                            ondoubleclick: { let id = id.clone(); let title = conversation.title.clone(); move |_| renaming.set(Some((id.clone(), title.clone()))) },
                                            span { class: if conversation.shared.is_some() { "history-icon shared" } else { "history-icon" }, title: shared_title, if conversation.shared.is_some() { "👥" } else { "▤" } }
                                            span { class: "history-copy", b { "{conversation.title}" } small { {format!("{messages} {}", if messages == 1 { "message" } else { "messages" })} } }
                                        }
                                    }
                                    button {
                                        class: "icon-button history-rename-button",
                                        "aria-label": "Rename conversation: {conversation.title}",
                                        title: "Rename",
                                        disabled: busy,
                                        onclick: { let id = id.clone(); let title = conversation.title.clone(); move |_| renaming.set(Some((id.clone(), title.clone()))) },
                                        "✎"
                                    }
                                    button {
                                        class: "icon-button history-delete",
                                        "aria-label": "Delete conversation: {conversation.title}",
                                        title: "Delete conversation",
                                        disabled: busy,
                                        onclick: { let id = id.clone(); move |_| on_delete.call(id.clone()) },
                                        "×"
                                    }
                                }
                            }
                        }
                    }
                } else if status != SyncStatus::Loading {
                    div { class: "history-empty", span { "✳" } b { "No conversations yet" } small { "Your conversations will appear here." } }
                }
            }
            div { class: "sidebar-bottom",
                button { class: "new-chat", onclick: move |_| on_new.call(()), disabled: busy, span { "+" } " New conversation " kbd { "⌘ K" } }
                div { class: "sidebar-footer",
                    if let Some(user) = user.clone() {
                        button { class: "account-button", onclick: move |_| on_open_settings.call(SettingsPage::Account), title: "Account settings",
                            Avatar { user: user.clone(), class: "small" }
                            span {
                                b { "{user.username}" }
                                small { class: if status == SyncStatus::Error { "sync-error" } else { "" }, title: "{(store.sync_error)()}",
                                    {format!("{} · {}", if user.is_admin { "Administrator" } else { "Member" }, sync_label(&status))}
                                }
                            }
                        }
                    } else {
                        span { class: "account-button static", span { class: "sidebar-status-dot" } span { b { "Local privacy" } small { "History stays on this device" } } }
                    }
                    if user.as_ref().is_none_or(|u| u.is_admin) {
                        button {
                            class: "icon-button settings-button",
                            "aria-label": "Gateway settings",
                            title: "Gateway settings: users, models, privacy and API keys",
                            onclick: { let signed_in = user.is_some(); move |_| on_open_settings.call(if signed_in { SettingsPage::Users } else { SettingsPage::Models }) },
                            Icon { d: GEAR }
                        }
                    }
                }
            }
        }
    }
}
