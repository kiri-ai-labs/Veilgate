use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Idle,
    Sending,
    Analyzing,
    Analyzed,
    Routing,
    Generating,
    Complete,
    Failed,
}

impl Phase {
    pub fn busy(self) -> bool {
        !matches!(self, Phase::Idle | Phase::Complete | Phase::Failed)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provider {
    Local,
    Cloud,
}

impl Provider {
    pub fn from_name(name: &str) -> Self {
        if name == "cloud" {
            Provider::Cloud
        } else {
            Provider::Local
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Provider::Local => "local",
            Provider::Cloud => "cloud",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Provider::Local => "Local",
            Provider::Cloud => "Cloud",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ok: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct Redaction {
    pub placeholder: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub value: String,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct PrivacyView {
    pub upstream_text: String,
    pub provider: String,
    pub prompt: String,
    pub reply: String,
    pub masked: Vec<Redaction>,
}

/// A model that was asked and did not answer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct FailedModel {
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub model: String,
}

impl FailedModel {
    pub fn side(&self) -> Provider {
        Provider::from_name(&self.provider)
    }

    /// Answers from before there were several models only say which side.
    pub fn name(&self) -> &str {
        if self.model.is_empty() {
            self.side().label()
        } else {
            &self.model
        }
    }
}

/// `flash could not answer`, `flash and pro could not answer`.
pub fn no_response(failed: &[FailedModel]) -> Option<String> {
    let names: Vec<&str> = failed.iter().map(FailedModel::name).collect();
    let (last, others) = names.split_last()?;
    Some(if others.is_empty() {
        format!("{last} could not answer")
    } else {
        format!("{} and {last} could not answer", others.join(", "))
    })
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct Routing {
    #[serde(default)]
    pub contains_personal_data: bool,
    #[serde(default)]
    pub personal_data_types: Vec<String>,
    #[serde(default)]
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redacted_values: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub analysis_source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_from: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed_models: Vec<FailedModel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub injection_signals: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_findings: Option<Vec<String>>,
    #[serde(default, skip_serializing)]
    pub redactions: Option<Vec<Redaction>>,
}

impl Routing {
    pub fn failed(&self) -> Vec<FailedModel> {
        match &self.fallback_from {
            Some(side) if self.failed_models.is_empty() => vec![FailedModel {
                provider: side.clone(),
                model: String::new(),
            }],
            _ => self.failed_models.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct Generation {
    #[serde(default)]
    pub prompt_tokens: u64,
    #[serde(default)]
    pub completion_tokens: u64,
    #[serde(default)]
    pub total_tokens: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct Usage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation: Option<Generation>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct Performance {
    #[serde(default)]
    pub analysis_ms: f64,
    #[serde(default)]
    pub generation_ms: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_text_ms: Option<f64>,
    #[serde(default)]
    pub total_ms: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct ChatResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default)]
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<String>,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub routing: Routing,
    #[serde(default, skip_serializing)]
    pub upstream_preview: Option<String>,
    #[serde(default, skip_serializing)]
    pub upstream_preview_omitted: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<Usage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub performance: Option<Performance>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<Vec<ToolCall>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped: Option<bool>,
}

impl ChatResult {
    pub fn provider(&self) -> Provider {
        Provider::from_name(&self.provider)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct ConversationTurn {
    pub id: String,
    pub user: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<ChatResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feedback: Option<i8>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ConversationMemory {
    pub text: String,
    pub covered_turns: usize,
    pub updated_at: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct SharedInfo {
    pub owner: String,
    #[serde(default)]
    pub members: Vec<String>,
    #[serde(default)]
    pub role: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct SharedFrom {
    pub id: String,
    pub owner: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Conversation {
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub updated_at: f64,
    #[serde(default)]
    pub turns: Vec<ConversationTurn>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<ConversationMemory>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared: Option<SharedInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared_from: Option<SharedFrom>,
}

impl Conversation {
    pub fn latest_result(&self) -> Option<&ChatResult> {
        self.turns.iter().rev().find_map(|t| t.result.as_ref())
    }

    /// The conversation without some of its exchanges. The memory stands for
    /// the first `covered_turns` of them, so deleting any of those drops it:
    /// it would keep the deleted text and hide exchanges it never covered. It
    /// is made again from what is left when the conversation next needs it.
    pub fn without_turns(&self, removed: &[String]) -> Self {
        let gone = |turn: &ConversationTurn| removed.contains(&turn.id);
        let covered = self.memory.as_ref().map_or(0, |m| m.covered_turns);
        let stale = self.turns.iter().take(covered).any(gone);
        Self {
            turns: self.turns.iter().filter(|t| !gone(t)).cloned().collect(),
            memory: self.memory.clone().filter(|_| !stale),
            ..self.clone()
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SyncStatus {
    Local,
    Loading,
    Synced,
    Saving,
    Error,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Default)]
pub struct DailyUsage {
    pub day: String,
    #[serde(default)]
    pub completed_local: u64,
    #[serde(default)]
    pub completed_cloud: u64,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Default)]
pub struct UnknownPrice {
    pub model: String,
    #[serde(default)]
    pub requests: u64,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Default)]
pub struct FuzzyPrice {
    pub model: String,
    pub matched: String,
    #[serde(default)]
    pub requests: u64,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Default)]
pub struct PricingNotes {
    #[serde(default)]
    pub unknown: Vec<UnknownPrice>,
    #[serde(default)]
    pub fuzzy: Vec<FuzzyPrice>,
    #[serde(default)]
    pub baseline_unknown: Vec<UnknownPrice>,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Default)]
pub struct FeedbackStats {
    #[serde(default)]
    pub up: u64,
    #[serde(default)]
    pub down: u64,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Default)]
pub struct Sustainability {
    #[serde(default)]
    pub local_tokens: f64,
    #[serde(default)]
    pub energy_saved_wh: f64,
    #[serde(default)]
    pub co2_saved_g: f64,
    #[serde(default)]
    pub cloud_wh_per_1k_tokens: f64,
    #[serde(default)]
    pub local_device_watts: f64,
    #[serde(default)]
    pub grid_kg_co2_per_kwh: f64,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Default)]
pub struct UsageStats {
    #[serde(default)]
    pub requests: u64,
    #[serde(default)]
    pub completed: u64,
    #[serde(default)]
    pub failed: u64,
    #[serde(default)]
    pub local: u64,
    #[serde(default)]
    pub cloud: u64,
    #[serde(default)]
    pub prompt_tokens: u64,
    #[serde(default)]
    pub completion_tokens: u64,
    #[serde(default)]
    pub tokens_per_second: Option<f64>,
    #[serde(default)]
    pub cost_usd: f64,
    #[serde(default)]
    pub baseline_cost_usd: f64,
    #[serde(default)]
    pub savings_usd: f64,
    #[serde(default)]
    pub with_personal_data: u64,
    #[serde(default)]
    pub redacted_values: u64,
    #[serde(default)]
    pub fallbacks: u64,
    #[serde(default)]
    pub pricing: Option<PricingNotes>,
    #[serde(default)]
    pub daily: Vec<DailyUsage>,
    #[serde(default)]
    pub feedback: FeedbackStats,
    #[serde(default)]
    pub sustainability: Sustainability,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToolOption {
    pub name: String,
    pub group: &'static str,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PiiState {
    pub found: bool,
    pub types: Vec<String>,
    pub redacted: u32,
}

impl PiiState {
    pub fn from_result(result: &ChatResult) -> Self {
        Self {
            found: result.routing.contains_personal_data,
            types: result.routing.personal_data_types.clone(),
            redacted: result.routing.redacted_values.unwrap_or(0),
        }
    }
}

/// How one answer came about.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RouteInfo {
    pub provider: Option<Provider>,
    pub model: String,
    pub reason: String,
    pub pii: Option<PiiState>,
    pub analysis_source: Option<String>,
    /// The models that were asked before, in that order.
    pub failed: Vec<FailedModel>,
    pub injection_signals: Vec<String>,
}

impl RouteInfo {
    pub fn from_result(result: &ChatResult) -> Self {
        let routing = &result.routing;
        Self {
            provider: Some(result.provider()),
            model: result.model.clone(),
            reason: routing.reason.clone(),
            pii: (result.stopped != Some(true)).then(|| PiiState::from_result(result)),
            analysis_source: routing.analysis_source.clone(),
            failed: routing.failed(),
            injection_signals: routing.injection_signals.clone().unwrap_or_default(),
        }
    }
}

/// What the model was sent for one answer. Kept in this tab only, because it
/// holds the personal data that was masked.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Preview {
    pub view: Option<PrivacyView>,
    pub omitted: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsPage {
    /// The list of pages, which only a phone shows by itself.
    Index,
    General,
    Account,
    Tools,
    Users,
    SignIn,
    Prompt,
    Models,
    Privacy,
    Keys,
}

impl SettingsPage {
    pub const ALL: [SettingsPage; 10] = [
        SettingsPage::Index,
        SettingsPage::General,
        SettingsPage::Account,
        SettingsPage::Tools,
        SettingsPage::Users,
        SettingsPage::SignIn,
        SettingsPage::Prompt,
        SettingsPage::Models,
        SettingsPage::Privacy,
        SettingsPage::Keys,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SettingsPage::Index => "Settings",
            SettingsPage::General => "General",
            SettingsPage::Account => "Account",
            SettingsPage::Tools => "Tools",
            SettingsPage::Users => "Users",
            SettingsPage::SignIn => "Sign-in",
            SettingsPage::Prompt => "System prompt",
            SettingsPage::Models => "Models",
            SettingsPage::Privacy => "Privacy",
            SettingsPage::Keys => "API keys",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_partial_answer_has_no_completed_privacy_result() {
        let partial = ChatResult {
            stopped: Some(true),
            ..ChatResult::default()
        };
        assert!(RouteInfo::from_result(&partial).pii.is_none());
    }

    fn conversation(turns: &[&str], covered: Option<usize>) -> Conversation {
        Conversation {
            turns: turns
                .iter()
                .map(|id| ConversationTurn {
                    id: id.to_string(),
                    ..Default::default()
                })
                .collect(),
            memory: covered.map(|covered_turns| ConversationMemory {
                covered_turns,
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    fn left(conversation: &Conversation) -> Vec<&str> {
        conversation.turns.iter().map(|t| t.id.as_str()).collect()
    }

    #[test]
    fn deleting_a_remembered_exchange_drops_the_memory() {
        let before = conversation(&["a", "b", "c", "d", "e"], Some(3));
        let after = before.without_turns(&["b".into(), "e".into()]);
        assert_eq!(left(&after), ["a", "c", "d"]);
        assert_eq!(after.memory, None);
    }

    #[test]
    fn models_that_did_not_respond_are_named() {
        let routing = |value| serde_json::from_value::<Routing>(value).unwrap();
        let new = routing(
            serde_json::json!({"fallback_from": "cloud", "failed_models": [
                {"provider": "cloud", "provider_name": "a", "model": "flash"},
                {"provider": "cloud", "provider_name": "b", "model": "pro"},
            ]}),
        );
        let text = |routing: &Routing| no_response(&routing.failed());
        assert_eq!(
            text(&new).as_deref(),
            Some("flash and pro could not answer")
        );
        let old = routing(serde_json::json!({"fallback_from": "cloud"}));
        assert_eq!(text(&old).as_deref(), Some("Cloud could not answer"));
        assert_eq!(text(&Routing::default()), None);
    }

    #[test]
    fn deleting_later_exchanges_keeps_the_memory() {
        let before = conversation(&["a", "b", "c", "d", "e"], Some(3));
        let after = before.without_turns(&["d".into(), "e".into()]);
        assert_eq!(left(&after), ["a", "b", "c"]);
        assert_eq!(after.memory, before.memory);
    }
}
