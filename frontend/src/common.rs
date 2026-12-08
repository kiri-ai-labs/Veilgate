use dioxus::prelude::*;

use crate::api::User;

pub const LOGO: &str = r#"<defs><clipPath id="vg-clip"><rect x="4" y="9" width="26" height="30" rx="13"/></clipPath></defs><rect class="logo-local" x="4" y="9" width="26" height="30" rx="13"/><rect class="logo-cloud" x="18" y="9" width="26" height="30" rx="13"/><rect class="logo-core" x="18" y="9" width="26" height="30" rx="13" clip-path="url(#vg-clip)"/>"#;

#[component]
pub fn LogoMark() -> Element {
    rsx! { svg { class: "logo-mark", view_box: "0 0 48 48", "aria-hidden": "true", dangerous_inner_html: LOGO } }
}

#[component]
pub fn Brand() -> Element {
    rsx! {
        span { class: "brand-mark", LogoMark {} }
        span { "veilgate" span { class: "brand-dot", "." } small { "AI GATEWAY" } }
    }
}

#[component]
pub fn Footer(#[props(default)] class: String) -> Element {
    rsx! { footer { class: "site-footer {class}", "Copyright © 2026 Baihu Veilgate AI Gateway. Released under the MIT License." } }
}

#[component]
pub fn Avatar(user: User, #[props(default)] class: String) -> Element {
    rsx! {
        span { class: "avatar {class}", aria_hidden: "true",
            if let Some(src) = user.avatar.clone().filter(|a| !a.is_empty()) {
                img { src: "{src}", alt: "" }
            } else {
                {user.username.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default()}
            }
        }
    }
}

#[component]
pub fn Spinner(
    #[props(default)] dark: bool,
    #[props(default = "Loading".to_string())] label: String,
) -> Element {
    rsx! { span { class: if dark { "spinner dark" } else { "spinner" }, aria_label: "{label}" } }
}

#[component]
pub fn Icon(d: &'static str) -> Element {
    rsx! { svg { view_box: "0 0 24 24", "aria-hidden": "true", dangerous_inner_html: "<path d=\"{d}\"/>" } }
}

#[component]
pub fn Modal(on_close: EventHandler<()>, children: Element) -> Element {
    rsx! {
        div {
            class: "modal-backdrop",
            role: "presentation",
            onmousedown: move |_| on_close.call(()),
            div { onmousedown: move |e| e.stop_propagation(), style: "display:contents", {children} }
        }
    }
}
