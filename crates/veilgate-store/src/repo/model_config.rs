use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use veilgate_config::routing::{
    Condition, Defaults, ModelConfig, PrivacyConfig, ProviderConfig, RoutingConfig, Rule, Target,
    cloud_rule,
};
use veilgate_config::settings::{CloudFrom, Settings};
use veilgate_core::model::{Complexity, Locality, Reasoning, TaskType};

use crate::secret_box::SecretBox;

pub const MODELS_SETTING: &str = "models";

fn len_ok(value: &str, max: usize) -> bool {
    value.chars().count() <= max
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LocalModel {
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    pub alias: String,
    pub reasoning: Reasoning,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LocalSettings {
    #[serde(flatten)]
    pub base: LocalModel,
    pub analysis_model: String,
    pub embedding_model: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CloudModel {
    #[serde(flatten)]
    pub base: LocalModel,
    pub input_cost_per_million: f64,
    pub output_cost_per_million: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExtraLocality {
    Local,
    #[default]
    Cloud,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExtraModel {
    #[serde(flatten)]
    pub cloud: CloudModel,
    pub id: String,
    pub name: String,
    pub locality: ExtraLocality,
}

impl Default for ExtraModel {
    fn default() -> Self {
        Self {
            cloud: CloudModel::default(),
            id: String::new(),
            name: String::new(),
            locality: ExtraLocality::Cloud,
        }
    }
}

impl ExtraModel {
    pub fn usable(&self) -> bool {
        let base = &self.cloud.base;
        !base.base_url.is_empty()
            && !base.model.is_empty()
            && (!base.api_key.is_empty() || self.locality == ExtraLocality::Local)
    }

    pub fn provider(&self) -> String {
        format!("extra-{}", self.id)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RuleCondition {
    pub complexity: Vec<Complexity>,
    pub task_type: Vec<TaskType>,
    pub contains_personal_data: Option<bool>,
    pub min_chars: Option<u64>,
    pub max_chars: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RouteRule {
    pub name: String,
    #[serde(default)]
    pub when: RuleCondition,
    pub target: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StoredAnalysisMode {
    #[default]
    Hybrid,
    Llm,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StoredCloudFrom {
    #[default]
    Moderate,
    Complex,
}

impl From<StoredCloudFrom> for CloudFrom {
    fn from(value: StoredCloudFrom) -> Self {
        match value {
            StoredCloudFrom::Moderate => CloudFrom::Moderate,
            StoredCloudFrom::Complex => CloudFrom::Complex,
        }
    }
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StoredModels {
    pub local: LocalSettings,
    pub cloud_enabled: bool,
    pub cloud: CloudModel,
    pub analysis_mode: StoredAnalysisMode,
    pub cloud_from: StoredCloudFrom,
    pub show_thinking: bool,
    pub extra: Vec<ExtraModel>,
    pub rules: Vec<RouteRule>,
    pub order: Vec<String>,
}

impl Default for StoredModels {
    fn default() -> Self {
        Self {
            local: LocalSettings::default(),
            cloud_enabled: false,
            cloud: CloudModel::default(),
            analysis_mode: StoredAnalysisMode::default(),
            cloud_from: StoredCloudFrom::default(),
            show_thinking: default_true(),
            extra: Vec::new(),
            rules: Vec::new(),
            order: Vec::new(),
        }
    }
}

fn valid_extra_id(id: &str) -> bool {
    let mut chars = id.chars();
    let first_ok = chars
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
    first_ok
        && id.chars().count() <= 32
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

impl StoredModels {
    pub fn from_value(mut data: Value) -> Result<Self, String> {
        Self::from_preset_layout(&mut data);
        let mut stored: Self = serde_json::from_value(data).map_err(|e| e.to_string())?;
        stored.validate()?;
        Ok(stored)
    }

    fn from_preset_layout(data: &mut Value) {
        let Some(map) = data.as_object_mut() else {
            return;
        };
        if !map.contains_key("cloud_active") {
            return;
        }
        let active = map.remove("cloud_active");
        let clouds = map.remove("cloud");
        let chosen = match (clouds, active.as_ref().and_then(Value::as_str)) {
            (Some(Value::Object(clouds)), Some(name)) => clouds.get(name).cloned(),
            _ => None,
        };
        map.insert("cloud".into(), chosen.unwrap_or_else(|| json!({})));
        if let Some(Value::Object(local)) = map.get_mut("local") {
            local.remove("preset");
        }
    }

    fn validate(&mut self) -> Result<(), String> {
        fn check_model(label: &str, model: &LocalModel) -> Result<(), String> {
            for (name, value, max) in [
                ("base_url", &model.base_url, 500),
                ("api_key", &model.api_key, 500),
                ("model", &model.model, 200),
                ("alias", &model.alias, 100),
            ] {
                if !len_ok(value, max) {
                    return Err(format!(
                        "{label}.{name}: String should have at most {max} characters"
                    ));
                }
            }
            Ok(())
        }
        check_model("local", &self.local.base)?;
        for (name, value) in [
            ("analysis_model", &self.local.analysis_model),
            ("embedding_model", &self.local.embedding_model),
        ] {
            if !len_ok(value, 200) {
                return Err(format!(
                    "local.{name}: String should have at most 200 characters"
                ));
            }
        }
        check_model("cloud", &self.cloud.base)?;
        for model in std::iter::once(&self.cloud).chain(self.extra.iter().map(|e| &e.cloud)) {
            if model.input_cost_per_million < 0.0 || model.output_cost_per_million < 0.0 {
                return Err("Input should be greater than or equal to 0".into());
            }
        }
        if self.extra.len() > 20 {
            return Err("extra: List should have at most 20 items".into());
        }
        if self.rules.len() > 50 {
            return Err("rules: List should have at most 50 items".into());
        }
        if self.order.len() > 50 {
            return Err("order: List should have at most 50 items".into());
        }
        for extra in &self.extra {
            check_model(&format!("extra.{}", extra.id), &extra.cloud.base)?;
            if !valid_extra_id(&extra.id) {
                return Err(format!(
                    "extra.id: String should match pattern '^[a-z0-9][a-z0-9-]{{0,31}}$': {}",
                    extra.id
                ));
            }
            let name_len = extra.name.chars().count();
            if !(1..=60).contains(&name_len) {
                return Err("extra.name: String should have between 1 and 60 characters".into());
            }
        }
        for rule in &self.rules {
            if !(1..=60).contains(&rule.name.chars().count()) {
                return Err("rules.name: String should have between 1 and 60 characters".into());
            }
            if !(1..=40).contains(&rule.target.chars().count()) {
                return Err("rules.target: String should have between 1 and 40 characters".into());
            }
        }
        self.check_references()
    }

    fn check_references(&mut self) -> Result<(), String> {
        let ids: Vec<String> = self.extra.iter().map(|m| m.id.clone()).collect();
        let mut unique = ids.clone();
        unique.sort();
        unique.dedup();
        if unique.len() != ids.len() {
            return Err("Value error, Extra model ids must be different".into());
        }
        let mut targets: Vec<String> = vec!["local".into(), "cloud".into()];
        targets.extend(ids);
        let mut known: Vec<String> = Vec::new();
        for name in &self.order {
            if targets.contains(name) && !known.contains(name) {
                known.push(name.clone());
            }
        }
        for name in &targets {
            if !known.contains(name) {
                known.push(name.clone());
            }
        }
        self.order = known;
        for rule in &self.rules {
            if !targets.contains(&rule.target) {
                return Err(format!(
                    "Value error, Rule '{}' sends requests to an unknown model",
                    rule.name
                ));
            }
        }
        Ok(())
    }

    pub fn active_cloud(&self) -> Option<&CloudModel> {
        let cloud = &self.cloud;
        let base = &cloud.base;
        (self.cloud_enabled
            && !base.base_url.is_empty()
            && !base.api_key.is_empty()
            && !base.model.is_empty())
        .then_some(cloud)
    }
}

pub fn sealed(stored: &StoredModels, sealer: &SecretBox) -> Value {
    let mut copy = stored.clone();
    copy.local.base.api_key = sealer.seal(&copy.local.base.api_key);
    copy.cloud.base.api_key = sealer.seal(&copy.cloud.base.api_key);
    for extra in &mut copy.extra {
        extra.cloud.base.api_key = sealer.seal(&extra.cloud.base.api_key);
    }
    serde_json::to_value(copy).unwrap_or(Value::Null)
}

pub fn unsealed(data: Value, sealer: &SecretBox) -> Result<StoredModels, String> {
    let mut stored = StoredModels::from_value(data)?;
    stored.local.base.api_key = sealer.open(&stored.local.base.api_key);
    stored.cloud.base.api_key = sealer.open(&stored.cloud.base.api_key);
    for extra in &mut stored.extra {
        extra.cloud.base.api_key = sealer.open(&extra.cloud.base.api_key);
    }
    Ok(stored)
}

pub fn from_settings(settings: &Settings) -> StoredModels {
    use veilgate_config::settings::AnalysisMode;
    StoredModels {
        local: LocalSettings {
            base: LocalModel {
                base_url: settings.local_base_url.clone(),
                api_key: if settings.local_api_key == "local" {
                    String::new()
                } else {
                    settings.local_api_key.clone()
                },
                model: settings.local_model.clone(),
                alias: settings.local_model_alias.clone(),
                reasoning: Reasoning::default(),
            },
            ..LocalSettings::default()
        },
        cloud: CloudModel {
            base: LocalModel {
                base_url: if !settings.cloud_base_url.is_empty() {
                    settings.cloud_base_url.clone()
                } else if !settings.cloud_api_key.is_empty() {
                    "https://api.openai.com/v1".into()
                } else {
                    String::new()
                },
                api_key: settings.cloud_api_key.clone(),
                model: settings.cloud_model.clone(),
                alias: settings.cloud_model_alias.clone(),
                reasoning: Reasoning::default(),
            },
            ..CloudModel::default()
        },
        cloud_enabled: !settings.cloud_api_key.is_empty() && !settings.cloud_model.is_empty(),
        analysis_mode: if settings.analysis_mode == AnalysisMode::Llm {
            StoredAnalysisMode::Llm
        } else {
            StoredAnalysisMode::Hybrid
        },
        cloud_from: match settings.cloud_from {
            CloudFrom::Moderate => StoredCloudFrom::Moderate,
            CloudFrom::Complex => StoredCloudFrom::Complex,
        },
        ..StoredModels::default()
    }
}

fn non_empty(text: &str) -> Option<String> {
    (!text.is_empty()).then(|| text.to_string())
}

fn task_type_name(task: TaskType) -> String {
    serde_json::to_value(task)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default()
}

pub fn to_routing(stored: &StoredModels) -> RoutingConfig {
    let local = &stored.local;
    let mut local_models = vec![ModelConfig {
        id: local.base.model.clone(),
        alias: non_empty(&local.base.alias),
        input_cost_per_million: 0.0,
        output_cost_per_million: 0.0,
        reasoning: local.base.reasoning,
    }];
    if !local.analysis_model.is_empty() && local.analysis_model != local.base.model {
        local_models.push(ModelConfig {
            id: local.analysis_model.clone(),
            alias: None,
            input_cost_per_million: 0.0,
            output_cost_per_million: 0.0,
            reasoning: local.base.reasoning,
        });
    }
    let mut providers = vec![ProviderConfig {
        name: "local".into(),
        locality: Locality::Local,
        base_url: non_empty(&local.base.base_url),
        api_key: Some(if local.base.api_key.is_empty() {
            "local".into()
        } else {
            local.base.api_key.clone()
        }),
        api_key_env: None,
        models: local_models,
    }];
    let mut targets: Vec<(String, Target)> = vec![("local".into(), Target::provider("local"))];
    for extra in &stored.extra {
        if !extra.usable() {
            continue;
        }
        let base = &extra.cloud.base;
        providers.push(ProviderConfig {
            name: extra.provider(),
            locality: match extra.locality {
                ExtraLocality::Local => Locality::Local,
                ExtraLocality::Cloud => Locality::Cloud,
            },
            base_url: Some(base.base_url.clone()),
            api_key: Some(if base.api_key.is_empty() {
                "local".into()
            } else {
                base.api_key.clone()
            }),
            api_key_env: None,
            models: vec![ModelConfig {
                id: base.model.clone(),
                alias: non_empty(&base.alias),
                input_cost_per_million: extra.cloud.input_cost_per_million,
                output_cost_per_million: extra.cloud.output_cost_per_million,
                reasoning: base.reasoning,
            }],
        });
        targets.push((extra.id.clone(), Target::provider(&extra.provider())));
    }
    let mut cloud_target = None;
    if let Some(cloud) = stored.active_cloud() {
        providers.push(ProviderConfig {
            name: "cloud".into(),
            locality: Locality::Cloud,
            base_url: non_empty(&cloud.base.base_url),
            api_key: Some(cloud.base.api_key.clone()),
            api_key_env: None,
            models: vec![ModelConfig {
                id: cloud.base.model.clone(),
                alias: non_empty(&cloud.base.alias),
                input_cost_per_million: cloud.input_cost_per_million,
                output_cost_per_million: cloud.output_cost_per_million,
                reasoning: cloud.base.reasoning,
            }],
        });
        let target = Target::provider("cloud");
        targets.push(("cloud".into(), target.clone()));
        cloud_target = Some(target);
    }
    let mut rules = Vec::new();
    for rule in &stored.rules {
        let Some((_, route)) = targets.iter().find(|(name, _)| *name == rule.target) else {
            continue;
        };
        let when = &rule.when;
        rules.push(Rule {
            name: rule.name.clone(),
            when: Condition {
                complexity: (!when.complexity.is_empty()).then(|| when.complexity.clone()),
                task_type: (!when.task_type.is_empty())
                    .then(|| when.task_type.iter().map(|t| task_type_name(*t)).collect()),
                contains_personal_data: when.contains_personal_data,
                personal_data_types: None,
                min_chars: when.min_chars,
                max_chars: when.max_chars,
            },
            route: route.clone(),
        });
    }
    if let Some(target) = &cloud_target {
        rules.push(cloud_rule(stored.cloud_from.into(), target.clone()));
    }
    RoutingConfig {
        providers,
        defaults: Defaults {
            local: Target::provider("local"),
            cloud: cloud_target,
        },
        analysis: Target {
            provider: "local".into(),
            model: non_empty(&local.analysis_model),
        },
        privacy: PrivacyConfig::default(),
        rules,
        show_thinking: stored.show_thinking,
    }
}

fn key_hint(key: &str) -> String {
    let count = key.chars().count();
    if count > 8 {
        let tail: String = key.chars().skip(count - 4).collect();
        format!("…{tail}")
    } else if key.is_empty() {
        String::new()
    } else {
        "set".into()
    }
}

fn masked<T: Serialize>(model: &T) -> Value {
    let mut data = match serde_json::to_value(model) {
        Ok(Value::Object(map)) => map,
        _ => Map::new(),
    };
    let key = match data.remove("api_key") {
        Some(Value::String(key)) => key,
        _ => String::new(),
    };
    data.insert("has_api_key".into(), json!(!key.is_empty()));
    data.insert("api_key_hint".into(), json!(key_hint(&key)));
    Value::Object(data)
}

pub fn public_view(stored: &StoredModels) -> Value {
    json!({
        "local": masked(&stored.local),
        "cloud_enabled": stored.cloud_enabled,
        "cloud": masked(&stored.cloud),
        "analysis_mode": stored.analysis_mode,
        "cloud_from": stored.cloud_from,
        "show_thinking": stored.show_thinking,
        "extra": stored.extra.iter().map(masked).collect::<Vec<_>>(),
        "rules": stored.rules,
        "order": stored.order,
    })
}
