use dioxus::prelude::*;

use crate::request_log::data_label;
use crate::types::{Phase, PiiState, Provider};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ModelsStatus {
    Loading,
    Loaded,
    Error,
}

fn pii_summary(pii: &PiiState) -> String {
    let types: Vec<String> = pii.types.iter().map(|t| data_label(t)).collect();
    let types = if types.is_empty() {
        "identified data".to_string()
    } else {
        types.join(", ")
    };
    if pii.redacted > 0 {
        format!(
            "{types} · {} redacted, restored locally in the reply",
            pii.redacted
        )
    } else {
        format!("{types} · handled by the privacy policy")
    }
}

#[component]
fn ProcessCard(
    glyph: &'static str,
    label: String,
    title: String,
    #[props(default)] class: String,
) -> Element {
    rsx! {
        div { class: "flow-v4-card {class}",
            span { class: "flow-v4-icon", "aria-hidden": "true", "{glyph}" }
            span { class: "flow-v4-copy", small { "{label}" } b { title: "{title}", "{title}" } }
        }
    }
}

#[component]
fn FlowBranch(provider: Option<Provider>, animated: bool) -> Element {
    let selected = provider
        .map(|p| format!("selected {}", p.name()))
        .unwrap_or_default();
    let chosen = |side: Provider| if provider == Some(side) { "chosen" } else { "" };
    rsx! {
        div { class: "flow-v4-branch {selected}", "aria-hidden": "true",
            i { class: "flow-v4-branch-stem" }
            i { class: "flow-v4-branch-route local {chosen(Provider::Local)}" }
            i { class: "flow-v4-branch-route cloud {chosen(Provider::Cloud)}" }
            i { class: "flow-v4-tip local {chosen(Provider::Local)}" }
            i { class: "flow-v4-tip cloud {chosen(Provider::Cloud)}" }
            if let Some(p) = provider.filter(|_| animated) {
                i { class: "flow-v4-branch-dot {p.name()}" }
            }
        }
    }
}

fn source_label(source: &str) -> &'static str {
    match source {
        "llm" => "LOCAL MODEL",
        "rules" => "FAST RULES",
        _ => "CACHED",
    }
}

#[component]
pub fn RequestFlow(
    phase: Phase,
    provider: Option<Provider>,
    provider_selection: String,
    model: String,
    local_model: String,
    cloud_model: String,
    models_status: ModelsStatus,
    pii: Option<PiiState>,
    analysis_source: Option<String>,
    fallback_from: Option<Provider>,
    injection_signals: Vec<String>,
) -> Element {
    let busy = phase.busy();
    let analyzed = matches!(
        phase,
        Phase::Analyzed | Phase::Routing | Phase::Generating | Phase::Complete
    );
    let routing = matches!(phase, Phase::Routing | Phase::Generating);
    let placeholder = match models_status {
        ModelsStatus::Loading => "Loading model settings…",
        ModelsStatus::Error => "Could not load model settings",
        ModelsStatus::Loaded => "Not configured",
    };
    let name_for = |side: Provider, configured: &str| {
        if provider == Some(side) && !model.is_empty() {
            model.clone()
        } else if !configured.is_empty() {
            configured.to_string()
        } else {
            placeholder.to_string()
        }
    };
    let local_name = name_for(Provider::Local, &local_model);
    let cloud_name = name_for(Provider::Cloud, &cloud_model);
    let selection_label = match provider_selection.as_str() {
        "local" => "Local only",
        "cloud" => "Cloud only",
        _ => "Auto routing",
    };
    let status_text = if busy {
        "Working"
    } else {
        match phase {
            Phase::Complete => "Completed",
            Phase::Failed => "Failed",
            _ => "Waiting",
        }
    };
    let step1 = if busy || phase == Phase::Complete {
        "done"
    } else {
        ""
    };
    let link = if matches!(phase, Phase::Sending | Phase::Analyzing) {
        "active"
    } else if analyzed {
        "done"
    } else {
        ""
    };
    let analysis_class = if phase == Phase::Analyzing {
        "analysis working"
    } else if analyzed {
        "analysis done"
    } else {
        "analysis"
    };
    let analysis_label = format!(
        "STEP 02 · {}",
        analysis_source
            .as_deref()
            .map_or("LOCAL CHECK", source_label)
    );
    let side_class = |side: Provider, configured: &str| {
        let mut class = side.name().to_string();
        if provider == Some(side) {
            class.push_str(" chosen");
        }
        if phase == Phase::Generating && provider == Some(side) {
            class.push_str(" working");
        }
        if models_status == ModelsStatus::Error
            && configured.is_empty()
            && !(provider == Some(side) && !model.is_empty())
        {
            class.push_str(" config-error");
        }
        class
    };
    let privacy_class = match &pii {
        Some(p) if p.found => "privacy-result found",
        Some(_) => "privacy-result clear",
        None => "privacy-result",
    };
    let fallback_title = if fallback_from == Some(Provider::Cloud) {
        "The cloud did not respond; the local model answered"
    } else {
        "The local model did not respond; the cloud answered"
    };

    rsx! {
        section { class: "flow-card flow-v4", "aria-label": "Request routing flow",
            div { class: "flow-heading",
                div { span { class: "eyebrow", "LIVE ROUTING" } h2 { "Request routing" } }
                div { class: "flow-heading-status",
                    span { class: "route-mode {provider_selection}", "{selection_label}" }
                    if !injection_signals.is_empty() {
                        span { class: "route-mode injection", title: "Possible prompt injection: {injection_signals.join(\", \")}", "Possible injection" }
                    }
                    if fallback_from.is_some() {
                        span { class: "route-mode fallback", title: fallback_title, "Fallback used" }
                    }
                    span { class: if busy { "live-status active" } else { "live-status" }, i {} "{status_text}" }
                }
            }
            div { class: "flow-v4-scroll",
                div { class: "flow-v4-steps",
                    ProcessCard { glyph: "↗", label: "STEP 01 · INPUT", title: "User request", class: step1 }
                    div { class: "flow-v4-link {link}", "aria-hidden": "true", i {} }
                    ProcessCard { glyph: "⌕", label: analysis_label, title: "Local analysis and privacy check", class: analysis_class }
                    FlowBranch { provider, animated: routing }
                    div { class: "flow-v4-targets",
                        ProcessCard { glyph: "⌂", label: "STEP 03A · LOCAL", title: local_name, class: side_class(Provider::Local, &local_model) }
                        ProcessCard { glyph: "✳", label: "STEP 03B · CLOUD", title: cloud_name, class: side_class(Provider::Cloud, &cloud_model) }
                    }
                }
            }
            div { class: "{privacy_class}",
                span { class: "privacy-symbol", if pii.as_ref().is_some_and(|p| p.found) { "!" } else { "⌑" } }
                span {
                    b { if let Some(p) = &pii { if p.found { "Personal data detected" } else { "No personal data detected" } } else { "Privacy check" } }
                    if let Some(p) = &pii {
                        small { if p.found { {pii_summary(p)} } else { "Checked on this machine" } }
                    }
                }
                span { class: "privacy-lock", "LOCAL CHECK" }
            }
        }
    }
}
