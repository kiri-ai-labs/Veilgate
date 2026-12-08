use dioxus::prelude::*;
use serde::Deserialize;
use serde_json::json;

use crate::api::{self, User};
use crate::common::Modal;
use crate::types::Conversation;
use crate::util::{copy_text, window};
use crate::widgets::{Probe, Status};

#[derive(Clone, PartialEq, Deserialize)]
struct Share {
    id: String,
    conversation_id: String,
    visibility: String,
}

#[derive(Deserialize)]
struct ShareList {
    data: Vec<Share>,
}

#[derive(Deserialize)]
struct ChatId {
    id: String,
}

pub fn share_url(id: &str) -> String {
    let location = window().location();
    format!(
        "{}{}?share={}",
        location.origin().unwrap_or_default(),
        location.pathname().unwrap_or_default(),
        api::encode(id)
    )
}

fn parse_names(text: &str) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for name in text
        .split(|c: char| c.is_whitespace() || c == ',')
        .map(str::trim)
        .filter(|n| !n.is_empty())
    {
        if !names.iter().any(|n| n == name) {
            names.push(name.to_string());
        }
    }
    names
}

#[component]
pub fn ShareDialog(
    conversation: Conversation,
    user: User,
    on_close: EventHandler<()>,
    on_shared_chat: EventHandler<String>,
    on_membership_changed: EventHandler<()>,
) -> Element {
    let mut share = use_signal(|| None::<Option<Share>>);
    let mut visibility = use_signal(|| "accounts".to_string());
    let mut link_status = use_signal(|| None::<Status>);
    let mut names = use_signal(String::new);
    let mut chat_status = use_signal(|| None::<Status>);
    let mut working = use_signal(|| false);
    let mut copied = use_signal(|| false);
    let shared = conversation.shared.clone();
    let owner = shared.as_ref().is_some_and(|s| s.role == "owner");
    let conversation_id = conversation.id.clone();

    use_hook({
        let id = conversation_id.clone();
        move || {
            spawn(async move {
                let found = api::load::<ShareList>("/v1/veilgate/shares")
                    .await
                    .ok()
                    .and_then(|l| l.data.into_iter().find(|s| s.conversation_id == id));
                if let Some(f) = &found {
                    visibility.set(f.visibility.clone());
                }
                share.set(Some(found));
            });
        }
    });

    let conv_for_link = conversation.clone();
    let save_link = Callback::new(move |next: Option<String>| {
        let conversation = conv_for_link.clone();
        let next = next.unwrap_or_else(|| visibility.cloned());
        working.set(true);
        link_status.set(None);
        spawn(async move {
            let body = json!({"conversation": conversation, "visibility": next});
            match api::call_json::<Share>("POST", "/v1/veilgate/shares", Some(body)).await {
                Ok(saved) => {
                    let created = share().flatten().is_none();
                    visibility.set(saved.visibility.clone());
                    share.set(Some(Some(saved)));
                    link_status.set(Status::ok(if created {
                        "Link created. It shows the conversation as it is now."
                    } else {
                        "Link updated with the current messages."
                    }));
                }
                Err(e) => link_status.set(Status::err(e)),
            }
            working.set(false);
        });
    });

    let stop_sharing = move |_| {
        let Some(Some(current)) = share() else { return };
        working.set(true);
        spawn(async move {
            match api::call(
                "DELETE",
                &format!("/v1/veilgate/shares/{}", current.id),
                None,
            )
            .await
            {
                Ok(_) => {
                    share.set(Some(None));
                    link_status.set(Status::ok("The link no longer works."));
                }
                Err(e) => link_status.set(Status::err(e)),
            }
            working.set(false);
        });
    };

    let conv_for_chat = conversation.clone();
    let me = user.username.to_lowercase();
    let start_chat = move |_| {
        let members: Vec<String> = parse_names(&names())
            .into_iter()
            .filter(|n| n.to_lowercase() != me)
            .collect();
        if members.is_empty() {
            chat_status.set(Status::err("Enter at least one other username."));
            return;
        }
        let conversation = conv_for_chat.clone();
        working.set(true);
        chat_status.set(None);
        spawn(async move {
            match api::call_json::<ChatId>(
                "POST",
                "/v1/veilgate/shared-chats",
                Some(json!({"conversation": conversation, "members": members})),
            )
            .await
            {
                Ok(chat) => on_shared_chat.call(chat.id),
                Err(e) => chat_status.set(Status::err(e)),
            }
            working.set(false);
        });
    };

    let change_members = {
        let id = conversation_id.clone();
        Callback::new(move |change: serde_json::Value| {
            let id = id.clone();
            working.set(true);
            chat_status.set(None);
            spawn(async move {
                match api::call(
                    "PATCH",
                    &format!("/v1/veilgate/shared-chats/{id}"),
                    Some(change),
                )
                .await
                {
                    Ok(_) => {
                        names.set(String::new());
                        chat_status.set(Status::ok("Members updated."));
                        on_membership_changed.call(());
                    }
                    Err(e) => chat_status.set(Status::err(e)),
                }
                working.set(false);
            });
        })
    };

    let vis = visibility();
    let busy = working();
    let has_turns = !conversation.turns.is_empty();
    let intro = match &shared {
        Some(s) if owner => {
            "Everyone here can read this conversation and keep chatting in it.".to_string()
        }
        Some(s) => format!(
            "Shared by {}. Everyone here can read it and keep chatting in it.",
            s.owner
        ),
        None => String::new(),
    };

    rsx! {
        Modal { on_close: move |_| on_close.call(()),
            section { class: "confirm-modal settings-modal share-modal", role: "dialog", "aria-modal": "true", "aria-labelledby": "share-title",
                div { class: "settings-head",
                    div { span { class: "eyebrow", "SHARE" } h2 { id: "share-title", "{conversation.title}" } }
                    button { class: "icon-button", onclick: move |_| on_close.call(()), "aria-label": "Close", "×" }
                }
                div { class: "settings-section first",
                    h3 { "Share a link" }
                    div { class: "segmented share-visibility", role: "radiogroup", "aria-label": "Who can open the link",
                        button { r#type: "button", role: "radio", class: if vis == "accounts" { "selected" } else { "" },
                            onclick: move |_| { visibility.set("accounts".into()); if share().flatten().is_some() { save_link.call(Some("accounts".into())); } }, "People signed in here" }
                        button { r#type: "button", role: "radio", class: if vis == "public" { "selected" } else { "" },
                            onclick: move |_| { visibility.set("public".into()); if share().flatten().is_some() { save_link.call(Some("public".into())); } }, "Anyone with the link" }
                    }
                    if vis == "public" {
                        small { class: "settings-hint", "Anyone with the link can read it without signing in. Check for personal data first." }
                    }
                    match share() {
                        None => rsx! { p { "Loading…" } },
                        Some(Some(current)) => {
                            let url = share_url(&current.id);
                            let copy_url = url.clone();
                            rsx! {
                                div { class: "callback-row",
                                    code { "{url}" }
                                    button { r#type: "button", class: "text-action", onclick: move |_| { let u = copy_url.clone(); spawn(async move { copied.set(copy_text(&u).await); }); }, if copied() { "Copied" } else { "Copy" } }
                                }
                                div { class: "probe-row",
                                    button { r#type: "button", class: "cancel-button", onclick: move |_| save_link.call(None), disabled: busy, "Update link" }
                                    button { r#type: "button", class: "text-action danger", onclick: stop_sharing, disabled: busy, "Stop sharing" }
                                }
                            }
                        }
                        Some(None) => {
                            rsx! { div { class: "probe-row", button { r#type: "button", class: "send-button", onclick: move |_| save_link.call(None), disabled: busy || !has_turns, "Create link" } } }
                        }
                    }
                    Probe { status: link_status() }
                }
                div { class: "settings-section",
                    h3 { "Chat together" }
                    if let Some(info) = shared.clone() {
                        p { "{intro}" }
                        ul { class: "member-list",
                            for name in info.members.iter() {
                                li { key: "{name}",
                                    span { {format!("{name}{}{}", if *name == info.owner { " · owner" } else { "" }, if name.to_lowercase() == user.username.to_lowercase() { " (you)" } else { "" })} }
                                    if owner && *name != info.owner {
                                        button { r#type: "button", class: "text-action danger", disabled: busy, onclick: { let name = name.clone(); move |_| change_members.call(json!({"remove": [name.clone()]})) }, "Remove" }
                                    }
                                }
                            }
                        }
                        if owner {
                            div { class: "field-row",
                                input { value: "{names}", placeholder: "Add usernames, separated by commas", "aria-label": "Usernames to add", oninput: move |e| names.set(e.value()) }
                                button { r#type: "button", class: "cancel-button", disabled: busy || names().trim().is_empty(), onclick: move |_| change_members.call(json!({"add": parse_names(&names())})), "Add" }
                            }
                        }
                    } else {
                        p { "Invite people by username. They see this conversation in their list and can continue it; each message shows who sent it. Requests are analyzed and billed to whoever sends them." }
                        div { class: "field-row",
                            input { value: "{names}", placeholder: "Usernames, separated by commas", "aria-label": "Usernames to invite", oninput: move |e| names.set(e.value()) }
                            button { r#type: "button", class: "send-button", onclick: start_chat, disabled: busy || names().trim().is_empty(), "Start shared chat" }
                        }
                    }
                    Probe { status: chat_status() }
                }
            }
        }
    }
}
