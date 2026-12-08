use dioxus::prelude::*;
use serde::Deserialize;
use serde_json::json;

use crate::api::{self, User};
use crate::common::Avatar;
use crate::util::{confirm, copy_text, format_with};
use crate::widgets::{ErrorBox, NumberStepper, Probe, Status};

const GOOGLE_ISSUER: &str = "https://accounts.google.com";

#[derive(Clone, PartialEq, Deserialize)]
struct Account {
    #[serde(flatten)]
    user: User,
    #[serde(default)]
    last_login_at: Option<f64>,
    #[serde(default)]
    disabled: bool,
    #[serde(default)]
    monthly_budget_usd: Option<f64>,
    #[serde(default)]
    month_requests: u64,
    #[serde(default)]
    month_cost_usd: f64,
    #[serde(default)]
    month_cloud: u64,
}

#[derive(Deserialize)]
struct Accounts {
    data: Vec<Account>,
}

#[derive(Deserialize)]
struct Settings {
    allow_registration: bool,
}

#[derive(Deserialize)]
struct Password {
    password: String,
}

fn usd(value: f64) -> String {
    if value < 1.0 {
        format!("${value:.4}")
    } else {
        format!("${value:.2}")
    }
}

fn day(seconds: Option<f64>) -> String {
    seconds.map_or("Never".to_string(), |s| format_with(s, "medium", None))
}

#[component]
pub fn UsersPage(current_user_id: Option<String>) -> Element {
    let mut accounts = use_signal(|| None::<Vec<Account>>);
    let mut allow_sign_up = use_signal(|| None::<bool>);
    let mut error = use_signal(String::new);
    let mut budgets = use_signal(std::collections::HashMap::<String, String>::new);
    let mut reset_for = use_signal(|| None::<(String, String, bool)>);
    let mut working = use_signal(String::new);

    let load = Callback::new(move |()| {
        spawn(async move {
            match api::load::<Accounts>("/v1/veilgate/users").await {
                Ok(list) => {
                    budgets.set(
                        list.data
                            .iter()
                            .map(|a| {
                                (
                                    a.user.id.clone(),
                                    a.monthly_budget_usd
                                        .map(|b| b.to_string())
                                        .unwrap_or_default(),
                                )
                            })
                            .collect(),
                    );
                    accounts.set(Some(list.data));
                    if let Ok(s) = api::load::<Settings>("/v1/veilgate/settings").await {
                        allow_sign_up.set(Some(s.allow_registration));
                    }
                }
                Err(e) => error.set(e),
            }
        });
    });
    use_hook(move || load.call(()));

    let act = Callback::new(
        move |(id, method, path, body, after): (
            String,
            &'static str,
            String,
            Option<serde_json::Value>,
            Option<Callback<String>>,
        )| {
            working.set(id);
            error.set(String::new());
            spawn(async move {
                match api::call(method, &path, body).await {
                    Ok(reply) => match after {
                        Some(next) => next.call(reply.text),
                        None => load.call(()),
                    },
                    Err(e) => error.set(e),
                }
                working.set(String::new());
            });
        },
    );

    let mut toggle_sign_up = move |allow: bool| {
        allow_sign_up.set(Some(allow));
        working.set("settings".into());
        spawn(async move {
            if let Err(e) = api::call(
                "PUT",
                "/v1/veilgate/settings",
                Some(json!({"allow_registration": allow})),
            )
            .await
            {
                error.set(e);
                allow_sign_up.set(Some(!allow));
            }
            working.set(String::new());
        });
    };

    rsx! {
        div { class: "settings-section first",
            div { class: "section-head",
                h3 { "Sign-up" }
                if let Some(allow) = allow_sign_up() {
                    label { class: "switch",
                        input { r#type: "checkbox", checked: allow, disabled: working() == "settings", onchange: move |e| toggle_sign_up(e.checked()) }
                        span { "aria-hidden": "true" }
                        if allow { "Open" } else { "Closed" }
                    }
                }
            }
            p { "When closed, only existing accounts can sign in. Close it once everyone who needs an account has one." }
        }
        SsoSection {}
        div { class: "settings-section",
            h3 { "Accounts" }
            p { "Sorted by this month’s cloud cost. A budget keeps that person on the local model once their cloud spend this month reaches it." }
            if let Some((name, password, copied)) = reset_for() {
                div { class: "created-key", role: "status",
                    b { "New password for {name}, shown only once:" }
                    code { "{password}" }
                    span { class: "profile-actions",
                        button { class: "cancel-button", r#type: "button", onclick: { let name = name.clone(); let password = password.clone(); move |_| { let (name, password) = (name.clone(), password.clone()); spawn(async move { let ok = copy_text(&password).await; reset_for.set(Some((name, password, ok))); }); } }, if copied { "Copied" } else { "Copy" } }
                        button { class: "text-action", r#type: "button", onclick: move |_| reset_for.set(None), "Done" }
                    }
                }
            }
            ErrorBox { message: error() }
            match accounts() {
                None => rsx! { p { class: "key-empty", "Loading…" } },
                Some(list) => rsx! {
                    ul { class: "user-list",
                        for account in list {
                            {
                                let id = account.user.id.clone();
                                let name = account.user.username.clone();
                                let is_self = current_user_id.as_deref() == Some(id.as_str());
                                let budget = budgets().get(&id).cloned().unwrap_or_default();
                                let saved_budget = account.monthly_budget_usd.map(|b| b.to_string()).unwrap_or_default();
                                let busy = working() == id;
                                let admin = account.user.is_admin;
                                let disabled = account.disabled;
                                let subtitle = format!("{}{}{} · last sign-in {}", if admin { "Administrator" } else { "Member" }, if account.user.sso { " · SSO" } else { "" }, if disabled { " · disabled" } else { "" }, day(account.last_login_at));
                                let patch_id = id.clone();
                                let patch = move |body: serde_json::Value| act.call((patch_id.clone(), "PATCH", format!("/v1/veilgate/users/{patch_id}"), Some(body), None));
                                rsx! {
                                    li { key: "{id}", class: if disabled { "disabled" } else { "" },
                                        div { class: "user-main",
                                            Avatar { user: account.user.clone(), class: "small" }
                                            span { class: "user-name", b { {if is_self { format!("{name} (you)") } else { name.clone() }} } small { "{subtitle}" } }
                                            span { class: "user-usage", b { "{usd(account.month_cost_usd)}" } small { "{account.month_requests} req · {account.month_cloud} cloud" } }
                                        }
                                        div { class: "user-controls",
                                            span { class: "user-budget",
                                                NumberStepper { value: budget.clone(), on_change: { let id = id.clone(); move |v: String| { budgets.write().insert(id.clone(), v); } }, min: 0.0, decimals: 2, placeholder: "No budget", label: format!("Monthly budget for {name}") }
                                                if budget != saved_budget {
                                                    button { class: "cancel-button", r#type: "button", disabled: busy, onclick: { let patch = patch.clone(); let budget = budget.clone(); move |_| patch(json!({"monthly_budget_usd": budget.parse::<f64>().ok()})) }, "Save" }
                                                }
                                            }
                                            if !is_self {
                                                span { class: "user-actions",
                                                    button { class: "text-action", disabled: busy, onclick: { let patch = patch.clone(); move |_| patch(json!({"is_admin": !admin})) }, if admin { "Remove admin" } else { "Make admin" } }
                                                    button { class: "text-action", disabled: busy, onclick: { let patch = patch.clone(); move |_| patch(json!({"disabled": !disabled})) }, if disabled { "Enable" } else { "Disable" } }
                                                    button { class: "text-action", disabled: busy, onclick: {
                                                        let (id, name) = (id.clone(), name.clone());
                                                        move |_| {
                                                            if !confirm(&format!("Reset {name}'s password? They will be signed out everywhere.")) { return; }
                                                            let name = name.clone();
                                                            let show = Callback::new(move |text: String| {
                                                                if let Ok(p) = serde_json::from_str::<Password>(&text) { reset_for.set(Some((name.clone(), p.password, false))); }
                                                            });
                                                            act.call((id.clone(), "POST", format!("/v1/veilgate/users/{id}/reset-password"), None, Some(show)));
                                                        }
                                                    }, "Reset password" }
                                                    button { class: "text-action danger", disabled: busy, onclick: {
                                                        let (id, name) = (id.clone(), name.clone());
                                                        move |_| {
                                                            if !confirm(&format!("Delete {name}? Their sessions, usage records and feedback are removed. This cannot be undone.")) { return; }
                                                            act.call((id.clone(), "DELETE", format!("/v1/veilgate/users/{id}"), None, None));
                                                        }
                                                    }, "Delete" }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                },
            }
        }
    }
}

#[derive(Clone, PartialEq, Deserialize, Default)]
struct Sso {
    #[serde(default)]
    enabled: bool,
    #[serde(default)]
    issuer: String,
    #[serde(default)]
    client_id: String,
    #[serde(default)]
    client_secret_set: bool,
    #[serde(default)]
    button_label: String,
    #[serde(default)]
    auto_create: bool,
    #[serde(default)]
    allowed_domains: Vec<String>,
    #[serde(default)]
    redirect_uri: String,
    #[serde(default)]
    callback_url: String,
}

#[derive(Clone, PartialEq, Default)]
struct SsoForm {
    enabled: bool,
    issuer: String,
    client_id: String,
    button_label: String,
    auto_create: bool,
    redirect_uri: String,
    client_secret: String,
    clear_secret: bool,
    domains: String,
}

fn to_form(sso: &Sso) -> SsoForm {
    SsoForm {
        enabled: sso.enabled,
        issuer: sso.issuer.clone(),
        client_id: sso.client_id.clone(),
        button_label: sso.button_label.clone(),
        auto_create: sso.auto_create,
        redirect_uri: sso.redirect_uri.clone(),
        client_secret: String::new(),
        clear_secret: false,
        domains: sso.allowed_domains.join(", "),
    }
}

#[component]
fn SsoSection() -> Element {
    let mut saved = use_signal(|| None::<Sso>);
    let mut form = use_signal(SsoForm::default);
    let mut error = use_signal(String::new);
    let mut status = use_signal(|| None::<Status>);
    let mut working = use_signal(|| false);
    let mut copied = use_signal(|| false);

    use_hook(move || {
        spawn(async move {
            match api::load::<Sso>("/v1/veilgate/sso").await {
                Ok(sso) => {
                    form.set(to_form(&sso));
                    saved.set(Some(sso));
                }
                Err(e) => error.set(e),
            }
        });
    });

    if !error().is_empty() {
        return rsx! { div { class: "settings-section", h3 { "Single sign-on" } ErrorBox { message: error() } } };
    }
    let Some(current) = saved() else {
        return rsx! {};
    };
    let f = form();
    let google = f.issuer.trim().trim_end_matches('/') == GOOGLE_ISSUER;

    let body = move || {
        let f = form.peek().clone();
        let mut body = json!({
            "enabled": f.enabled, "issuer": f.issuer.trim(), "client_id": f.client_id.trim(),
            "button_label": if f.button_label.trim().is_empty() { "Sign in with SSO" } else { f.button_label.trim() },
            "auto_create": f.auto_create, "redirect_uri": f.redirect_uri.trim(),
            "allowed_domains": f.domains.split(|c: char| c.is_whitespace() || c == ',').filter(|d| !d.is_empty()).collect::<Vec<_>>(),
            "clear_client_secret": f.clear_secret,
        });
        if !f.client_secret.is_empty() {
            body["client_secret"] = json!(f.client_secret);
        }
        body
    };
    let save = move |_| {
        working.set(true);
        status.set(None);
        spawn(async move {
            match api::call_json::<Sso>("PUT", "/v1/veilgate/sso", Some(body())).await {
                Ok(sso) => {
                    status.set(Status::ok(if sso.enabled {
                        "Saved. The sign-in screen shows the single sign-on button."
                    } else {
                        "Saved."
                    }));
                    form.set(to_form(&sso));
                    saved.set(Some(sso));
                }
                Err(e) => status.set(Status::err(e)),
            }
            working.set(false);
        });
    };
    let test = move |_| {
        working.set(true);
        status.set(None);
        spawn(async move {
            match api::call_json::<serde_json::Value>("POST", "/v1/veilgate/sso/test", Some(body()))
                .await
            {
                Ok(r) => status.set(Some(Status {
                    ok: r["ok"].as_bool().unwrap_or(false),
                    message: r["message"].as_str().unwrap_or("").to_string(),
                })),
                Err(e) => status.set(Status::err(e)),
            }
            working.set(false);
        });
    };
    let mut choose = move |want_google: bool| {
        if want_google == google {
            return;
        }
        let mut f = form.write();
        if want_google {
            f.issuer = GOOGLE_ISSUER.into();
            f.button_label = "Sign in with Google".into();
        } else {
            f.issuer = String::new();
            f.button_label = "Sign in with SSO".into();
        }
        status.set(None);
    };
    let secret_placeholder = if f.clear_secret {
        "Secret will be removed"
    } else if current.client_secret_set {
        "Saved. Type to replace"
    } else {
        "From your provider (optional for public clients)"
    };
    let callback = current.callback_url.clone();

    rsx! {
        div { class: "settings-section sso-section",
            div { class: "section-head",
                h3 { "Single sign-on" }
                label { class: "switch",
                    input { r#type: "checkbox", checked: f.enabled, onchange: move |e| { form.write().enabled = e.checked(); status.set(None); } }
                    span { "aria-hidden": "true" }
                    if f.enabled { "On" } else { "Off" }
                }
            }
            div { class: "segmented sso-provider", role: "radiogroup", "aria-label": "Sign-in provider",
                button { r#type: "button", role: "radio", class: if google { "selected" } else { "" }, onclick: move |_| choose(true), "Google" }
                button { r#type: "button", role: "radio", class: if !google { "selected" } else { "" }, onclick: move |_| choose(false), "Other OpenID provider" }
            }
            if google {
                ol { class: "sso-steps",
                    li { "Open " a { href: "https://console.cloud.google.com/apis/credentials", target: "_blank", rel: "noreferrer", "Google Cloud Console → APIs & Services → Credentials" } ". If asked, set up the OAuth consent screen first (" i { "Internal" } " limits sign-in to your Google Workspace)." }
                    li { b { "Create credentials → OAuth client ID" } ", application type " b { "Web application" } "." }
                    li { "Under " b { "Authorized redirect URIs" } ", add the callback URL below. Google needs an " code { "https://" } " address (or " code { "localhost" } ")." }
                    li { "Copy the " b { "Client ID" } " and " b { "Client secret" } " here, turn single sign-on on and save." }
                }
            } else {
                p { "Let people sign in with an OpenID Connect provider such as Microsoft Entra ID, Okta, Keycloak or Authentik. Register the callback URL below with the provider, then copy its issuer URL and client credentials here." }
            }
            div { class: "callback-row",
                span { "Callback URL" }
                code { "{current.callback_url}" }
                button { r#type: "button", class: "text-action", onclick: move |_| { let url = callback.clone(); spawn(async move { copied.set(copy_text(&url).await); }); }, if copied() { "Copied" } else { "Copy" } }
            }
            div { class: "model-fields",
                if !google {
                    label { "Issuer URL" input { value: "{f.issuer}", placeholder: "https://login.microsoftonline.com/<tenant-id>/v2.0", spellcheck: "false", oninput: move |e| { form.write().issuer = e.value(); status.set(None); } } }
                }
                label { "Client ID" input { value: "{f.client_id}", spellcheck: "false", oninput: move |e| { form.write().client_id = e.value(); status.set(None); } } }
                label { "Client secret"
                    span { class: "field-row",
                        input { r#type: "password", value: "{f.client_secret}", placeholder: "{secret_placeholder}", autocomplete: "off", oninput: move |e| { let mut w = form.write(); w.client_secret = e.value(); w.clear_secret = false; } }
                        if current.client_secret_set && !f.clear_secret && f.client_secret.is_empty() {
                            button { r#type: "button", class: "text-action", onclick: move |_| form.write().clear_secret = true, "Remove" }
                        }
                    }
                }
                label { "Button label" input { value: "{f.button_label}", maxlength: "40", placeholder: if google { "Sign in with Google" } else { "Sign in with SSO" }, oninput: move |e| { form.write().button_label = e.value(); status.set(None); } } }
                label { "Allowed email domains " small { "Comma-separated; leave empty to allow anyone the provider signs in" }
                    input { value: "{f.domains}", placeholder: if google { "your-company.com (empty: any Google account)" } else { "example.com" }, spellcheck: "false", oninput: move |e| { form.write().domains = e.value(); status.set(None); } }
                }
                label { class: "check-row", input { r#type: "checkbox", checked: f.auto_create, onchange: move |e| { form.write().auto_create = e.checked(); status.set(None); } } " Create an account the first time someone signs in" }
                details { class: "advanced",
                    summary { "Advanced" }
                    label { "Callback URL override " small { "Only when the gateway sits behind a proxy that changes its address" }
                        input { value: "{f.redirect_uri}", placeholder: "{current.callback_url}", spellcheck: "false", oninput: move |e| { form.write().redirect_uri = e.value(); status.set(None); } }
                    }
                }
            }
            div { class: "probe-row",
                button { r#type: "button", class: "cancel-button", onclick: test, disabled: working() || f.issuer.trim().is_empty(), "Check provider" }
                button { r#type: "button", class: "send-button", onclick: save, disabled: working(), if working() { "Saving…" } else { "Save single sign-on" } }
                Probe { status: status() }
            }
        }
    }
}
