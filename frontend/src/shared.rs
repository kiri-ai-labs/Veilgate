use dioxus::prelude::*;
use serde::Deserialize;

use crate::api;
use crate::common::{Brand, Footer, Spinner};
use crate::markdown::Markdown;
use crate::types::{ChatResult, Conversation, ConversationTurn, SharedFrom};
use crate::util::{format_date, now_ms, random_hex, session_set};

pub const IMPORT_STORAGE: &str = "veilgate-import-conversation";

#[derive(Clone, PartialEq, Deserialize)]
struct SharedTurn {
    id: String,
    user: String,
    #[serde(default)]
    author: Option<String>,
    #[serde(default)]
    answer: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    provider: Option<String>,
    #[serde(default)]
    stopped: bool,
}

#[derive(Clone, PartialEq, Deserialize)]
struct Shared {
    title: String,
    turns: Vec<SharedTurn>,
    owner: String,
    visibility: String,
    updated_at: f64,
    #[serde(default)]
    is_owner: bool,
}

fn as_conversation(shared: &Shared, share_id: &str) -> Conversation {
    Conversation {
        id: random_hex(16),
        title: shared.title.clone(),
        updated_at: now_ms(),
        shared_from: Some(SharedFrom {
            id: share_id.to_string(),
            owner: shared.owner.clone(),
        }),
        turns: shared
            .turns
            .iter()
            .map(|turn| ConversationTurn {
                id: random_hex(16),
                user: turn.user.clone(),
                result: turn
                    .answer
                    .as_ref()
                    .filter(|a| !a.is_empty())
                    .map(|answer| ChatResult {
                        content: answer.clone(),
                        model: turn.model.clone().unwrap_or_default(),
                        provider: turn.provider.clone().unwrap_or_else(|| "local".into()),
                        stopped: Some(turn.stopped),
                        ..Default::default()
                    }),
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    }
}

fn eyebrow(data: &Shared) -> String {
    let public = if data.visibility == "public" {
        " · PUBLIC LINK"
    } else {
        ""
    };
    format!("SHARED CONVERSATION{public}")
}

fn meta(data: &Shared) -> String {
    let you = if data.is_owner {
        " (you): people who open this link get their own copy to continue"
    } else {
        ""
    };
    format!(
        "Shared by {}{you} · {}",
        data.owner,
        format_date(data.updated_at)
    )
}

fn answer_label(turn: &SharedTurn) -> String {
    let place = if turn.model.as_deref().is_some_and(|m| !m.is_empty()) {
        if turn.provider.as_deref() == Some("cloud") {
            " · Cloud"
        } else {
            " · Local"
        }
    } else {
        ""
    };
    format!(
        "Kiri{place}{}",
        if turn.stopped { " · stopped" } else { "" }
    )
}

#[component]
pub fn SharedView(
    id: String,
    signed_in: bool,
    on_sign_in: EventHandler<()>,
    on_open_app: EventHandler<()>,
) -> Element {
    let share_id = id.clone();
    let mut shared = use_signal(|| None::<Shared>);
    let mut failure = use_signal(|| None::<(String, bool)>);

    use_hook({
        let id = id.clone();
        move || {
            spawn(async move {
                match api::get(&format!("/v1/veilgate/shares/{}", api::encode(&id))).await {
                    Ok(reply) if reply.ok() => match reply.json::<Shared>() {
                        Ok(data) => {
                            if signed_in && !data.is_owner {
                                session_set(
                                    IMPORT_STORAGE,
                                    &serde_json::to_string(&as_conversation(&data, &id))
                                        .unwrap_or_default(),
                                );
                                on_open_app.call(());
                                return;
                            }
                            shared.set(Some(data));
                        }
                        Err(e) => failure.set(Some((e, false))),
                    },
                    Ok(reply) => {
                        failure.set(Some((reply.error(), reply.status == 401 && !signed_in)))
                    }
                    Err(e) => failure.set(Some((e, false))),
                }
            });
        }
    });

    let continue_copy = move |_| {
        if let Some(data) = shared() {
            session_set(
                IMPORT_STORAGE,
                &serde_json::to_string(&as_conversation(&data, &share_id)).unwrap_or_default(),
            );
            on_open_app.call(());
        }
    };

    rsx! {
        main { class: "shared-page",
            header { class: "shared-header",
                a { class: "brand", href: "/", onclick: move |e| { e.prevent_default(); on_open_app.call(()); }, Brand {} }
                if shared().is_some() && signed_in {
                    button { class: "send-button", onclick: continue_copy, "Continue this conversation" }
                }
                if !signed_in {
                    button { class: "send-button", onclick: move |_| on_sign_in.call(()), "Sign in to continue" }
                }
            }
            article { class: "shared-card",
                if let Some((message, sign_in)) = failure() {
                    div { class: "shared-empty",
                        b { "{message}" }
                        if sign_in {
                            button { class: "send-button", onclick: move |_| on_sign_in.call(()), "Sign in to open it" }
                        }
                    }
                } else if let Some(data) = shared() {
                    span { class: "eyebrow", {eyebrow(&data)} }
                    h1 { "{data.title}" }
                    p { class: "shared-meta", {meta(&data)} }
                    if !signed_in {
                        p { class: "shared-meta", "Sign in to continue this conversation as your own; {data.owner} will not see what you add." }
                    }
                    div { class: "shared-thread",
                        for turn in data.turns.iter() {
                            section { key: "{turn.id}", class: "shared-turn",
                                div { class: "shared-question", b { "{turn.author.clone().unwrap_or_else(|| data.owner.clone())}" } p { "{turn.user}" } }
                                if let Some(answer) = turn.answer.clone().filter(|a| !a.is_empty()) {
                                    div { class: "shared-answer",
                                        b { {answer_label(turn)} }
                                        div { class: "markdown-wrap", Markdown { text: answer } }
                                    }
                                }
                            }
                        }
                    }
                } else {
                    div { class: "shared-empty", Spinner { dark: true } }
                }
            }
            Footer {}
        }
    }
}
