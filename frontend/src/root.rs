use dioxus::prelude::*;
use wasm_bindgen::{closure::Closure, JsCast};

use crate::api::{self, AuthStatus, Session, User};
use crate::app::{App, Notice};
use crate::auth::AuthScreen;
use crate::common::Spinner;
use crate::shared::SharedView;
use crate::util::window;

#[derive(Clone)]
struct SsoResult {
    token: Option<String>,
    link_code: Option<String>,
    error: Option<String>,
}

fn read_fragment(name: &str) -> Option<String> {
    let location = window().location();
    let hash = location.hash().unwrap_or_default();
    let params = web_sys::UrlSearchParams::new_with_str(hash.trim_start_matches('#')).ok()?;
    let value = params.get(name)?;
    params.delete(name);
    let rest = params.to_string().as_string().unwrap_or_default();
    let search = location.search().unwrap_or_default();
    let path = location.pathname().unwrap_or_default();
    let target = format!(
        "{path}{search}{}",
        if rest.is_empty() {
            String::new()
        } else {
            format!("#{rest}")
        }
    );
    if let Ok(history) = window().history() {
        let _ = history.replace_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some(&target));
    }
    Some(value)
}

fn read_sso_result() -> SsoResult {
    let token = read_fragment("sso");
    let link_code = read_fragment("sso_link");
    let browser = read_fragment("browser");
    let error = read_fragment("sso_error");
    let expected = api::take_sso_browser();
    if (token.is_some() || link_code.is_some()) && (expected.is_none() || browser != expected) {
        return SsoResult {
            token: None,
            link_code: None,
            error: Some("This sign-in was not started in this browser tab. Try again here.".into()),
        };
    }
    SsoResult {
        token,
        link_code,
        error,
    }
}

fn share_param() -> Option<String> {
    let search = window().location().search().unwrap_or_default();
    web_sys::UrlSearchParams::new_with_str(&search)
        .ok()?
        .get("share")
}

#[component]
pub fn Root() -> Element {
    let mut status = use_signal(|| None::<AuthStatus>);
    let mut status_error = use_signal(|| false);
    let mut session = use_signal(api::load_session);
    let sso = use_hook(read_sso_result);
    let sso_token = sso.token.clone();
    let mut sso_error = use_signal({
        let error = sso.error.clone();
        move || error.clone()
    });
    let mut share_id = use_signal(share_param);
    let mut share_sign_in = use_signal(|| false);
    let mut notice = use_signal({
        let error = sso.error.clone();
        let has_session = session.peek().is_some();
        move || {
            if has_session {
                error.clone().map(|message| Notice { ok: false, message })
            } else {
                None
            }
        }
    });

    let update_session = Callback::new(move |next: Option<Session>| {
        api::save_session(next.as_ref());
        session.set(next.clone());
        if next.is_some() {
            if let Some(s) = status.write().as_mut() {
                s.has_users = true;
            }
        }
    });

    let load_status = Callback::new(move |()| {
        status_error.set(false);
        spawn(async move {
            match api::get_anonymous("/v1/veilgate/auth/status").await {
                Ok(reply) if reply.ok() => match reply.json::<AuthStatus>() {
                    Ok(s) => status.set(Some(s)),
                    Err(_) => status_error.set(true),
                },
                _ => status_error.set(true),
            }
        });
    });

    use_hook(move || {
        load_status.call(());
        let signed_out = Closure::<dyn FnMut()>::new(move || {
            update_session.call(None);
            load_status.call(());
        });
        let _ = window().add_event_listener_with_callback(
            "veilgate:signed-out",
            signed_out.as_ref().unchecked_ref(),
        );
        signed_out.forget();
    });

    use_hook({
        let link_code = sso.link_code.clone();
        move || {
            let (Some(code), Some(current)) = (link_code, session.peek().clone()) else {
                return;
            };
            spawn(async move {
                let result = api::send(
                    "POST",
                    "/v1/veilgate/auth/oidc/link/complete",
                    Some(serde_json::json!({"code": code}).to_string()),
                    Some(current.token.clone()),
                )
                .await;
                match result {
                    Ok(reply) if reply.ok() => match reply.json::<User>() {
                        Ok(user) => {
                            update_session.call(Some(Session { user, ..current }));
                            notice.set(Some(Notice {
                                ok: true,
                                message: "Single sign-on is linked. You can now sign in with it."
                                    .into(),
                            }));
                        }
                        Err(e) => notice.set(Some(Notice {
                            ok: false,
                            message: e,
                        })),
                    },
                    Ok(reply) => notice.set(Some(Notice {
                        ok: false,
                        message: reply.error(),
                    })),
                    Err(e) => notice.set(Some(Notice {
                        ok: false,
                        message: e,
                    })),
                }
            });
        }
    });

    use_hook({
        let token = sso_token.clone();
        move || {
            let Some(token) = token else { return };
            spawn(async move {
                match api::get_as("/v1/veilgate/auth/me", &token).await {
                    Ok(reply) if reply.ok() => match reply.json::<User>() {
                        Ok(user) => update_session.call(Some(Session { token, user })),
                        Err(_) => {
                            sso_error.set(Some("Single sign-on did not finish; try again.".into()))
                        }
                    },
                    Ok(_) => {
                        sso_error.set(Some("Single sign-on did not finish; try again.".into()))
                    }
                    Err(e) => sso_error.set(Some(e)),
                }
            });
        }
    });

    let token = session().map(|s| s.token);
    use_effect(use_reactive!(|token| {
        let Some(token) = token else { return };
        spawn(async move {
            if let Ok(reply) = api::get_as("/v1/veilgate/auth/me", &token).await {
                if reply.ok() {
                    if let (Ok(user), Some(current)) =
                        (reply.json::<User>(), session.peek().clone())
                    {
                        if current.token == token && current.user != user {
                            update_session.call(Some(Session { user, ..current }));
                        }
                    }
                }
            }
        });
    }));

    let sign_out = move |()| {
        let token = session.peek().as_ref().map(|s| s.token.clone());
        update_session.call(None);
        spawn(async move {
            if let Some(token) = token {
                let _ = api::send("POST", "/v1/veilgate/auth/logout", None, Some(token)).await;
            }
            load_status.call(());
        });
    };

    let Some(current_status) = status() else {
        return rsx! {
            main { class: "auth-page",
                section { class: "auth-card auth-loading",
                    if status_error() {
                        b { "Cannot reach the gateway." }
                        p { "Check that the API is running, then try again." }
                        button { class: "send-button", onclick: move |_| load_status.call(()), "Try again" }
                    } else {
                        Spinner { dark: true }
                    }
                }
            }
        };
    };

    if let Some(id) = share_id() {
        let open_app = move |()| {
            if let Ok(history) = window().history() {
                let path = window().location().pathname().unwrap_or_default();
                let _ =
                    history.replace_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some(&path));
            }
            share_id.set(None);
            share_sign_in.set(false);
        };
        let share_key = "share";
        if share_sign_in() && current_status.accounts_enabled && session().is_none() {
            return rsx! {
                AuthScreen { key: "{share_key}", status: current_status, on_signed_in: move |next| { update_session.call(Some(next)); share_sign_in.set(false); } }
            };
        }
        let key = session().map_or("signed-out".to_string(), |s| s.token);
        return rsx! {
            SharedView { key: "{key}", id, signed_in: session().is_some(), on_sign_in: move |_| share_sign_in.set(true), on_open_app: open_app }
        };
    }

    if current_status.accounts_enabled && session().is_none() {
        if sso_token.is_some() && sso_error().is_none() {
            return rsx! { main { class: "auth-page", section { class: "auth-card auth-loading", Spinner { dark: true, label: "Signing in" } } } };
        }
        let key = current_status.has_users.to_string();
        return rsx! {
            AuthScreen { key: "{key}", status: current_status, on_signed_in: move |next| update_session.call(Some(next)), initial_error: sso_error().unwrap_or_default() }
        };
    }

    let user = session().map(|s| s.user);
    let key = user.as_ref().map_or("open".to_string(), |u| u.id.clone());
    rsx! {
        App {
            key: "{key}",
            user: user.clone(),
            on_sign_out: sign_out,
            notice: notice(),
            on_dismiss_notice: move |_| notice.set(None),
            on_user_change: move |next: User| {
                if let Some(current) = session.peek().clone() {
                    update_session.call(Some(Session { user: next, ..current }));
                }
            },
            on_account_deleted: move |_| {
                update_session.call(None);
                load_status.call(());
            },
        }
    }
}
