use dioxus::prelude::*;
use serde::Deserialize;
use serde_json::json;

use crate::api::{self, AuthStatus, User};
use crate::common::{Avatar, Modal};
use crate::cropper::AvatarCropper;
use crate::models_page::ModelsPage;
use crate::pricing_page::PricingPage;
use crate::privacy_page::PrivacyPage;
use crate::theme::{self, Theme};
use crate::tools_page::ToolsPage;
use crate::types::SettingsPage;
use crate::users_page::UsersPage;
use crate::util::{
    click_element, confirm, copy_text, download, format_with, object_url, revoke_object_url,
};
use crate::widgets::{ErrorBox, NumberStepper, Probe, PromptEditor, RedactionSettings, Status};

const AVATAR_SIZE: u32 = 160;

fn usd(value: f64) -> String {
    if value < 1.0 {
        format!("${value:.4}")
    } else {
        format!("${value:.2}")
    }
}

fn short_date(seconds: Option<f64>) -> String {
    seconds.map_or("—".to_string(), |s| {
        format_with(s, "short", Some("short"))
    })
}

#[component]
fn AppearanceSection() -> Element {
    let mut current = use_signal(theme::load);
    rsx! {
        div { class: "settings-section",
            div { class: "section-head",
                h3 { "Appearance" }
                div { class: "segmented", role: "radiogroup", "aria-label": "Theme",
                    for value in [Theme::System, Theme::Light, Theme::Dark] {
                        button { r#type: "button", key: "{value.label()}", role: "radio", class: if current() == value { "selected" } else { "" },
                            onclick: move |_| { theme::apply(value); current.set(value); }, "{value.label()}" }
                    }
                }
            }
        }
    }
}

#[component]
fn SsoAccountSection(user: User, on_user_change: EventHandler<User>) -> Element {
    let mut sso = use_signal(|| None::<crate::api::SsoInfo>);
    let mut state = use_signal(|| None::<Status>);
    let mut working = use_signal(|| false);

    use_hook(move || {
        spawn(async move {
            if let Ok(reply) = api::get_anonymous("/v1/veilgate/auth/status").await {
                if let Ok(status) = reply.json::<AuthStatus>() {
                    sso.set(status.sso);
                }
            }
        });
    });

    if sso().is_none() && !user.sso {
        return rsx! {};
    }
    let google = sso()
        .as_ref()
        .is_some_and(|s| s.provider.as_deref() == Some("google"));
    let provider = if google { "Google" } else { "single sign-on" };

    let link = move |_| {
        working.set(true);
        state.set(None);
        spawn(async move {
            if let Some(error) = api::start_sso_link().await {
                state.set(Status::err(error));
                working.set(false);
            }
        });
    };
    let unlink = move |_| {
        if !confirm(&format!(
            "Unlink {provider}? You will sign in with your username and password."
        )) {
            return;
        }
        working.set(true);
        state.set(None);
        spawn(async move {
            match api::call_json::<User>("DELETE", "/v1/veilgate/auth/me/sso", None).await {
                Ok(next) => {
                    on_user_change.call(next);
                    state.set(Status::ok("Unlinked."));
                }
                Err(e) => state.set(Status::err(e)),
            }
            working.set(false);
        });
    };

    rsx! {
        div { class: "settings-section",
            h3 { "Single sign-on" }
            if user.sso {
                p { {format!("Linked{}. You can sign in with {provider}{}.", user.email.as_ref().map(|e| format!(" to {e}")).unwrap_or_default(), if user.has_password { " or your password" } else { "" })} }
            } else {
                p { "Link your {provider} account to sign in to this account with it. If you already signed in with {provider} once, that created a separate account: an administrator must delete it first." }
            }
            div { class: "probe-row",
                if user.sso {
                    button { r#type: "button", class: "cancel-button", onclick: unlink, disabled: working() || !user.has_password, title: if user.has_password { "" } else { "Set a password first" }, "Unlink" }
                } else if sso().is_some() {
                    button { r#type: "button", class: "cancel-button sso-link-button", onclick: link, disabled: working(), if working() { "Opening…" } else if google { "Link Google account" } else { "Link {provider}" } }
                }
                if user.sso && !user.has_password { span { class: "probe", "Set a password below before unlinking." } }
                Probe { status: state() }
            }
        }
    }
}

#[component]
fn PasswordSection(has_password: bool, on_password_set: EventHandler<()>) -> Element {
    let mut current = use_signal(String::new);
    let mut next = use_signal(String::new);
    let mut confirm_password = use_signal(String::new);
    let mut state = use_signal(|| None::<Status>);
    let mut working = use_signal(|| false);

    let submit = move |e: Event<FormData>| {
        e.prevent_default();
        if next().chars().count() < 8 {
            state.set(Status::err("Use a new password of at least 8 characters."));
            return;
        }
        if next() != confirm_password() {
            state.set(Status::err("The new passwords do not match."));
            return;
        }
        working.set(true);
        state.set(None);
        spawn(async move {
            match api::call(
                "PUT",
                "/v1/veilgate/auth/me/password",
                Some(json!({"current_password": current(), "new_password": next()})),
            )
            .await
            {
                Ok(_) => {
                    current.set(String::new());
                    next.set(String::new());
                    confirm_password.set(String::new());
                    state.set(Status::ok(if has_password { "Password changed. Other browsers signed in to this account were signed out." } else { "Password set. You can now also sign in with your username." }));
                    if !has_password {
                        on_password_set.call(());
                    }
                }
                Err(e) => state.set(Status::err(e)),
            }
            working.set(false);
        });
    };

    rsx! {
        form { class: "settings-section password-form", onsubmit: submit,
            h3 { "Password" }
            if !has_password { p { "You sign in with single sign-on. Set a password to also sign in with your username and password." } }
            if has_password {
                input { r#type: "password", value: "{current}", oninput: move |e| current.set(e.value()), placeholder: "Current password", "aria-label": "Current password", autocomplete: "current-password", required: true }
            }
            input { r#type: "password", value: "{next}", oninput: move |e| next.set(e.value()), placeholder: "New password (8+ characters)", "aria-label": "New password", autocomplete: "new-password", required: true }
            input { r#type: "password", value: "{confirm_password}", oninput: move |e| confirm_password.set(e.value()), placeholder: "Confirm new password", "aria-label": "Confirm new password", autocomplete: "new-password", required: true }
            div { class: "probe-row",
                button { class: "cancel-button", r#type: "submit", disabled: working(), if working() { "Saving…" } else if has_password { "Change password" } else { "Set password" } }
                Probe { status: state() }
            }
        }
    }
}

#[component]
fn AccountPage(
    user: User,
    cropping: Signal<Option<String>>,
    saving: Signal<bool>,
    avatar_error: Signal<String>,
    on_user_change: EventHandler<User>,
    on_sign_out: EventHandler<()>,
    on_account_deleted: EventHandler<()>,
) -> Element {
    let mut deleting = use_signal(|| false);
    let mut delete_password = use_signal(String::new);
    let mut delete_error = use_signal(String::new);
    let mut saving = saving;
    let mut avatar_error = avatar_error;
    let mut cropping = cropping;

    let save_avatar = Callback::new(move |image: Option<String>| {
        saving.set(true);
        avatar_error.set(String::new());
        spawn(async move {
            match api::call_json::<User>(
                "PUT",
                "/v1/veilgate/auth/me/avatar",
                Some(json!({"image": image})),
            )
            .await
            {
                Ok(next) => {
                    on_user_change.call(next);
                    if let Some(url) = cropping.peek().clone() {
                        revoke_object_url(&url);
                    }
                    cropping.set(None);
                }
                Err(e) => avatar_error.set(e),
            }
            saving.set(false);
        });
    });
    let has_password = user.has_password;
    let delete_account = {
        let username = user.username.clone();
        move |e: Event<FormData>| {
            e.prevent_default();
            if delete_password().is_empty() || saving() {
                return;
            }
            let confirmation = if has_password {
                json!({"password": delete_password()})
            } else {
                json!({"username": delete_password()})
            };
            let _ = &username;
            saving.set(true);
            delete_error.set(String::new());
            spawn(async move {
                match api::call("DELETE", "/v1/veilgate/auth/me", Some(confirmation)).await {
                    Ok(_) => on_account_deleted.call(()),
                    Err(e) => delete_error.set(e),
                }
                saving.set(false);
            });
        }
    };

    let role = if user.is_admin {
        "Administrator · manages API keys and sees all usage"
    } else {
        "Member · sees only your own usage"
    };
    let sso_note = if user.sso {
        format!(
            " · single sign-on{}",
            user.email
                .as_ref()
                .map(|e| format!(" ({e})"))
                .unwrap_or_default()
        )
    } else {
        String::new()
    };
    let has_avatar = user.avatar.as_ref().is_some_and(|a| !a.is_empty());
    let delete_note = format!("Permanently deletes your account, your sign-in sessions and your usage records, plus the conversations saved in this browser. This cannot be undone.{}", if user.is_admin { " If you are the last administrator, the oldest remaining account becomes administrator." } else { "" });
    let confirm_placeholder = if has_password {
        "Enter your password to confirm".to_string()
    } else {
        format!("Type {} to confirm", user.username)
    };

    rsx! {
        div { class: "settings-section first",
            h3 { "Profile" }
            div { class: "profile-row",
                button { r#type: "button", class: "avatar-picker", onclick: move |_| click_element("avatar-file"), disabled: saving(), "aria-label": "Change profile picture", title: "Change profile picture",
                    Avatar { user: user.clone(), class: "large" }
                    span { class: "avatar-edit", "aria-hidden": "true", svg { view_box: "0 0 24 24", dangerous_inner_html: "<path d=\"M4 8.5h3l1.6-2.5h6.8L17 8.5h3V18H4z\"/><circle cx=\"12\" cy=\"13\" r=\"3.2\"/>" } }
                }
                span { class: "account-copy",
                    b { "{user.username}" }
                    small { "{role}{sso_note}" }
                    span { class: "profile-actions",
                        button { r#type: "button", class: "cancel-button", onclick: move |_| click_element("avatar-file"), disabled: saving(), if saving() { "Saving…" } else if has_avatar { "Change picture" } else { "Upload picture" } }
                        if has_avatar { button { r#type: "button", class: "text-action", onclick: move |_| save_avatar.call(None), disabled: saving(), "Remove" } }
                    }
                }
                input {
                    id: "avatar-file",
                    r#type: "file",
                    accept: "image/png,image/jpeg,image/webp,image/gif",
                    hidden: true,
                    onchange: move |e| {
                        let Some(file) = e.files().into_iter().next() else { return };
                        avatar_error.set(String::new());
                        spawn(async move {
                            let mime = file.content_type().unwrap_or_else(|| "image/png".into());
                            if let Ok(bytes) = file.read_bytes().await {
                                if let Some(url) = object_url(&bytes, &mime) {
                                    cropping.set(Some(url));
                                }
                            }
                        });
                    },
                }
            }
            small { class: "settings-hint", "After choosing a picture you can move and zoom it to fit the circle." }
            if cropping().is_none() { ErrorBox { message: avatar_error() } }
        }
        AppearanceSection {}
        PromptEditor { title: "Custom instructions", path: "/v1/veilgate/auth/me/instructions", max_length: 4000, placeholder: "e.g. I am a nurse in Taipei. Answer in Traditional Chinese and keep it short." }
        RedactionSettings { title: "Personal data to redact", path: "/v1/veilgate/privacy/redaction" }
        SsoAccountSection { user: user.clone(), on_user_change }
        PasswordSection { has_password: user.has_password, on_password_set: { let user = user.clone(); move |_| on_user_change.call(User { has_password: true, ..user.clone() }) } }
        div { class: "settings-section",
            h3 { "Session" }
            div { class: "settings-line",
                p { "Signed in on this browser. Signing out keeps your saved conversations here." }
                button { class: "cancel-button", r#type: "button", onclick: move |_| on_sign_out.call(()), "Sign out" }
            }
        }
        div { class: "settings-section danger-zone",
            h3 { "Delete account" }
            p { "{delete_note}" }
            if deleting() {
                form { class: "settings-row", onsubmit: delete_account,
                    input { r#type: if has_password { "password" } else { "text" }, value: "{delete_password}", placeholder: "{confirm_placeholder}", autocomplete: "off", spellcheck: "false", autofocus: true,
                        "aria-label": if has_password { "Password" } else { "Username" }, oninput: move |e| { delete_password.set(e.value()); delete_error.set(String::new()); } }
                    button { class: "danger-button", r#type: "submit", disabled: saving() || delete_password().is_empty(), "Delete permanently" }
                    button { class: "cancel-button", r#type: "button", onclick: move |_| { deleting.set(false); delete_password.set(String::new()); delete_error.set(String::new()); }, "Cancel" }
                }
            } else {
                button { class: "danger-outline-button", r#type: "button", onclick: move |_| deleting.set(true), "Delete my account…" }
            }
            ErrorBox { message: delete_error() }
        }
    }
}

#[derive(Clone, PartialEq, Deserialize)]
struct ApiKey {
    id: String,
    name: String,
    prefix: String,
    #[serde(default)]
    revoked_at: Option<f64>,
    #[serde(default)]
    last_used_at: Option<f64>,
    #[serde(default)]
    allow_cloud: bool,
    #[serde(default)]
    monthly_budget_usd: Option<f64>,
    #[serde(default)]
    rate_limit_per_minute: Option<u64>,
    #[serde(default)]
    month_cost_usd: f64,
    #[serde(default)]
    month_requests: u64,
    #[serde(default)]
    redact_off: Vec<String>,
}

#[derive(Deserialize)]
struct KeyList {
    data: Vec<ApiKey>,
}

#[derive(Deserialize)]
struct Created {
    name: String,
    key: String,
}

#[derive(Deserialize)]
struct Kinds {
    types: Vec<String>,
}

#[component]
fn ApiKeysPage() -> Element {
    let mut keys = use_signal(|| None::<Vec<ApiKey>>);
    let mut keys_error = use_signal(String::new);
    let mut name = use_signal(String::new);
    let mut allow_cloud = use_signal(|| true);
    let mut budget = use_signal(String::new);
    let mut rate_limit = use_signal(String::new);
    let mut created = use_signal(|| None::<(String, String)>);
    let mut copied = use_signal(|| false);
    let mut working = use_signal(|| false);
    let mut redaction_key = use_signal(|| None::<String>);
    let mut redaction_types = use_signal(Vec::<String>::new);

    let load = Callback::new(move |()| {
        spawn(async move {
            match api::load::<KeyList>("/v1/veilgate/keys").await {
                Ok(list) => {
                    keys.set(Some(list.data));
                    keys_error.set(String::new());
                }
                Err(e) => {
                    keys.set(None);
                    keys_error.set(e);
                }
            }
        });
    });
    use_hook(move || {
        load.call(());
        spawn(async move {
            if let Ok(kinds) = api::load::<Kinds>("/v1/veilgate/redaction-types").await {
                redaction_types.set(kinds.types);
            }
        });
    });

    let create = move |e: Event<FormData>| {
        e.prevent_default();
        if name().trim().is_empty() || working() {
            return;
        }
        working.set(true);
        spawn(async move {
            let body = json!({
                "name": name().trim(), "allow_cloud": allow_cloud(),
                "monthly_budget_usd": budget().parse::<f64>().ok(),
                "rate_limit_per_minute": rate_limit().parse::<u64>().ok(),
            });
            match api::call_json::<Created>("POST", "/v1/veilgate/keys", Some(body)).await {
                Ok(c) => {
                    created.set(Some((c.name, c.key)));
                    copied.set(false);
                    name.set(String::new());
                    allow_cloud.set(true);
                    budget.set(String::new());
                    rate_limit.set(String::new());
                    load.call(());
                }
                Err(e) => keys_error.set(e),
            }
            working.set(false);
        });
    };
    let revoke = move |key: ApiKey| {
        if !confirm(&format!(
            "Revoke \"{}\"? Apps using this key will lose access immediately.",
            key.name
        )) {
            return;
        }
        spawn(async move {
            if let Err(e) = api::call(
                "DELETE",
                &format!("/v1/veilgate/keys/{}", api::encode(&key.id)),
                None,
            )
            .await
            {
                keys_error.set(e);
            }
            load.call(());
        });
    };
    let export_audit = move |_| {
        spawn(async move {
            match api::call("GET", "/v1/veilgate/audit?format=csv", None).await {
                Ok(reply) => download("veilgate-audit.csv", &reply.text, "text/csv"),
                Err(e) => keys_error.set(e),
            }
        });
    };

    rsx! {
        div { class: "settings-section first",
            h3 { "Create a key" }
            if let Some((key_name, key)) = created() {
                div { class: "created-key", role: "status",
                    b { "The key for \"{key_name}\" is shown only once:" }
                    code { "{key}" }
                    button { class: "cancel-button", r#type: "button", onclick: move |_| { let key = key.clone(); spawn(async move { copied.set(copy_text(&key).await); }); }, if copied() { "Copied" } else { "Copy" } }
                }
            }
            ErrorBox { message: keys_error() }
            if keys().is_some() {
                form { class: "key-form", onsubmit: create,
                    input { value: "{name}", placeholder: "Name, e.g. Marketing team", "aria-label": "Key name", maxlength: "80", required: true, oninput: move |e| name.set(e.value()) }
                    NumberStepper { value: budget(), on_change: move |v| budget.set(v), min: 0.0, decimals: 2, placeholder: "Budget USD/mo", label: "Monthly cloud budget" }
                    NumberStepper { value: rate_limit(), on_change: move |v| rate_limit.set(v), min: 1.0, decimals: 0, whole: true, placeholder: "Max req/min", label: "Requests per minute limit" }
                    label { class: "key-check", input { r#type: "checkbox", checked: allow_cloud(), onchange: move |e| allow_cloud.set(e.checked()) } " Allow cloud models" }
                    button { class: "send-button", r#type: "submit", disabled: working() || name().trim().is_empty(), "Create key" }
                }
                small { class: "settings-hint", "Leave budget or rate limit empty for no limit. Budget arrows step $0.10 below $10 and $1 from $10 up." }
            }
        }
        if let Some(list) = keys() {
            div { class: "settings-section",
                h3 { "Keys" }
                if list.is_empty() {
                    p { class: "key-empty", "No API keys yet." }
                } else {
                    ul { class: "key-list",
                        for key in list {
                            {
                                let revoked = key.revoked_at.is_some();
                                let last = if revoked { format!("Revoked {}", short_date(key.revoked_at)) } else { format!("Last used {}", short_date(key.last_used_at)) };
                                let redaction_label = if key.redact_off.is_empty() { "Redaction".to_string() } else { format!("Redaction ({} off)", key.redact_off.len()) };
                                let key_id = key.id.clone();
                                rsx! {
                                    li { key: "{key.id}", class: if revoked { "revoked" } else { "" },
                                        div { class: "key-main", b { "{key.name}" } small { code { "{key.prefix}…" } {format!(" · {}{}{}", if key.allow_cloud { "Cloud allowed" } else { "Local only" }, key.monthly_budget_usd.map(|b| format!(" · budget {}", usd(b))).unwrap_or_default(), key.rate_limit_per_minute.map(|r| format!(" · {r}/min")).unwrap_or_default())} } }
                                        div { class: "key-usage", b { "{key.month_requests} req · {usd(key.month_cost_usd)}" } small { "{last}" } }
                                        if !revoked {
                                            button { class: "text-action", onclick: { let id = key_id.clone(); move |_| redaction_key.set(if redaction_key() == Some(id.clone()) { None } else { Some(id.clone()) }) }, "{redaction_label}" }
                                            button { class: "text-action", onclick: { let key = key.clone(); move |_| revoke(key.clone()) }, "Revoke" }
                                        }
                                        if redaction_key() == Some(key_id.clone()) {
                                            div { class: "key-redaction",
                                                RedactionSettings {
                                                    title: "Personal data to redact for this key",
                                                    path: format!("/v1/veilgate/keys/{}/redaction", api::encode(&key_id)),
                                                    initial_off: key.redact_off.clone(),
                                                    types: redaction_types(),
                                                    on_saved: move |off: Vec<String>| {
                                                        if let Some(list) = keys.write().as_mut() {
                                                            if let Some(item) = list.iter_mut().find(|k| k.id == key_id) { item.redact_off = off; }
                                                        }
                                                    },
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                a { class: "audit-link", href: "#", onclick: move |e| { e.prevent_default(); export_audit(()); }, "Export audit log (CSV)" }
            }
        }
    }
}

#[component]
pub fn SettingsDialog(
    user: Option<User>,
    page: SettingsPage,
    on_page_change: EventHandler<SettingsPage>,
    on_user_change: EventHandler<User>,
    on_sign_out: EventHandler<()>,
    on_account_deleted: EventHandler<()>,
    on_close: EventHandler<()>,
    on_models_saved: EventHandler<()>,
) -> Element {
    let cropping = use_signal(|| None::<String>);
    let saving = use_signal(|| false);
    let avatar_error = use_signal(String::new);
    let can_manage = user.as_ref().is_none_or(|u| u.is_admin);

    let mut pages: Vec<SettingsPage> = Vec::new();
    if user.is_some() {
        pages.push(SettingsPage::Account);
    }
    pages.push(SettingsPage::Tools);
    if can_manage {
        if user.is_some() {
            pages.push(SettingsPage::Users);
        }
        pages.extend([
            SettingsPage::Models,
            SettingsPage::Privacy,
            SettingsPage::Keys,
        ]);
    }
    let current = if pages.contains(&page) {
        page
    } else {
        pages[0]
    };
    let title = current.label();

    rsx! {
        Modal { on_close: move |_| on_close.call(()),
            section { class: "confirm-modal settings-modal", role: "dialog", "aria-modal": "true", "aria-labelledby": "settings-title",
                div { class: "settings-head",
                    div { span { class: "eyebrow", "SETTINGS" } h2 { id: "settings-title", "{title}" } }
                    button { class: "icon-button", onclick: move |_| on_close.call(()), "aria-label": "Close settings", "×" }
                }
                if pages.len() > 1 {
                    div { class: "settings-tabs", role: "tablist", "aria-label": "Settings pages",
                        for item in pages.iter().copied() {
                            button { r#type: "button", key: "{item.label()}", role: "tab", class: if current == item { "selected" } else { "" }, onclick: move |_| on_page_change.call(item), "{item.label()}" }
                        }
                    }
                }
                match (current, user.clone()) {
                    (SettingsPage::Account, Some(account)) => rsx! { AccountPage { user: account, cropping, saving, avatar_error, on_user_change, on_sign_out, on_account_deleted } },
                    (SettingsPage::Tools, _) => rsx! { ToolsPage { can_share: can_manage } },
                    (SettingsPage::Users, _) => rsx! { UsersPage { current_user_id: user.as_ref().map(|u| u.id.clone()) } },
                    (SettingsPage::Models, _) => rsx! {
                        PromptEditor { first: true, title: "System prompt", path: "/v1/veilgate/system-prompt", max_length: 8000, placeholder: "e.g. You are the assistant of Acme Clinic. Answer in Traditional Chinese and never give a diagnosis." }
                        ModelsPage { on_saved: move |_| on_models_saved.call(()) }
                        PricingPage {}
                    },
                    (SettingsPage::Privacy, _) => rsx! { PrivacyPage {} },
                    (SettingsPage::Keys, _) => rsx! { ApiKeysPage {} },
                    _ => rsx! {},
                }
            }
        }
        if let Some(url) = cropping() {
            AvatarCropper {
                source: url.clone(),
                output_size: AVATAR_SIZE,
                saving: saving(),
                save_error: avatar_error(),
                on_cancel: {
                    let mut cropping = cropping;
                    let mut avatar_error = avatar_error;
                    move |_| { revoke_object_url(&url); cropping.set(None); avatar_error.set(String::new()); }
                },
                on_save: {
                    let mut saving = saving;
                    let mut avatar_error = avatar_error;
                    let mut cropping = cropping;
                    move |image: String| {
                        saving.set(true);
                        avatar_error.set(String::new());
                        spawn(async move {
                            match api::call_json::<User>("PUT", "/v1/veilgate/auth/me/avatar", Some(json!({"image": image}))).await {
                                Ok(next) => {
                                    on_user_change.call(next);
                                    if let Some(u) = cropping.peek().clone() { revoke_object_url(&u); }
                                    cropping.set(None);
                                }
                                Err(e) => avatar_error.set(e),
                            }
                            saving.set(false);
                        });
                    }
                },
            }
        }
    }
}
