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

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct Routing {
    #[serde(default)]
    pub complexity: String,
    #[serde(default)]
    pub task_type: String,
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
    pub requests: u64,
    #[serde(default)]
    pub cloud: u64,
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
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToolOption {
    pub name: String,
    pub description: String,
    pub group: &'static str,
}

#[derive(Clone, Debug, PartialEq)]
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsPage {
    Account,
    Tools,
    Users,
    Models,
    Privacy,
    Keys,
}

impl SettingsPage {
    pub fn label(self) -> &'static str {
        match self {
            SettingsPage::Account => "Account",
            SettingsPage::Tools => "Tools",
            SettingsPage::Users => "Users",
            SettingsPage::Models => "Models",
            SettingsPage::Privacy => "Privacy",
            SettingsPage::Keys => "API keys",
        }
    }
}
