use std::collections::HashSet;
use std::path::Path;

use serde::{Deserialize, Serialize};
use veilgate_core::model::{Complexity, Locality, Reasoning};

use crate::settings::{CloudFrom, ConfigError, Settings, invalid};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelConfig {
    pub id: String,
    #[serde(default)]
    pub alias: Option<String>,
    #[serde(default)]
    pub input_cost_per_million: f64,
    #[serde(default)]
    pub output_cost_per_million: f64,
    #[serde(default)]
    pub reasoning: Reasoning,
}

impl ModelConfig {
    pub fn new(id: impl Into<String>, alias: Option<String>) -> Self {
        Self {
            id: id.into(),
            alias,
            input_cost_per_million: 0.0,
            output_cost_per_million: 0.0,
            reasoning: Reasoning::default(),
        }
    }

    pub fn public_id(&self) -> &str {
        self.alias.as_deref().unwrap_or(&self.id)
    }

    pub fn answers_to(&self, name: &str) -> bool {
        name == self.id || self.alias.as_deref() == Some(name)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProviderConfig {
    pub name: String,
    pub locality: Locality,
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub api_key_env: Option<String>,
    pub models: Vec<ModelConfig>,
}

impl ProviderConfig {
    pub fn resolved_api_key(&self) -> String {
        if let Some(env) = self.api_key_env.as_deref().filter(|e| !e.is_empty()) {
            return std::env::var(env).unwrap_or_default();
        }
        match self.api_key.as_deref().filter(|k| !k.is_empty()) {
            Some(key) => key.to_string(),
            None if self.locality == Locality::Local => "local".to_string(),
            None => String::new(),
        }
    }

    pub fn model(&self, model_id: &str) -> Option<&ModelConfig> {
        self.models.iter().find(|m| m.answers_to(model_id))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Target {
    pub provider: String,
    #[serde(default)]
    pub model: Option<String>,
}

impl Target {
    pub fn provider(name: &str) -> Self {
        Self {
            provider: name.into(),
            model: None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Condition {
    #[serde(default)]
    pub complexity: Option<Vec<Complexity>>,
    #[serde(default)]
    pub task_type: Option<Vec<String>>,
    #[serde(default)]
    pub contains_personal_data: Option<bool>,
    #[serde(default)]
    pub personal_data_types: Option<Vec<String>>,
    #[serde(default)]
    pub min_chars: Option<u64>,
    #[serde(default)]
    pub max_chars: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Rule {
    pub name: String,
    #[serde(default)]
    pub when: Condition,
    pub route: Target,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Defaults {
    pub local: Target,
    #[serde(default)]
    pub cloud: Option<Target>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PrivacyConfig {
    #[serde(default)]
    pub never_cloud: Vec<String>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoutingConfig {
    pub providers: Vec<ProviderConfig>,
    pub defaults: Defaults,
    pub analysis: Target,
    #[serde(default)]
    pub privacy: PrivacyConfig,
    #[serde(default)]
    pub rules: Vec<Rule>,
    #[serde(default = "default_true")]
    pub show_thinking: bool,
}

impl RoutingConfig {
    pub fn from_value(value: serde_json::Value) -> Result<Self, ConfigError> {
        let config: Self = serde_json::from_value(value).map_err(|e| invalid(e.to_string()))?;
        config.validate()?;
        Ok(config)
    }

    pub fn from_yaml(text: &str) -> Result<Self, ConfigError> {
        let config: Self = serde_yaml::from_str(text).map_err(|e| invalid(e.to_string()))?;
        config.validate()?;
        Ok(config)
    }

    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.providers.is_empty() {
            return Err(invalid("providers: List should have at least 1 item"));
        }
        for provider in &self.providers {
            if provider.name.is_empty() {
                return Err(invalid(
                    "providers.name: String should have at least 1 character",
                ));
            }
            if provider.models.is_empty() {
                return Err(invalid(
                    "providers.models: List should have at least 1 item",
                ));
            }
            for model in &provider.models {
                if model.id.is_empty() || model.alias.as_deref() == Some("") {
                    return Err(invalid(
                        "providers.models: id and alias need at least 1 character",
                    ));
                }
                if model.input_cost_per_million < 0.0 || model.output_cost_per_million < 0.0 {
                    return Err(invalid(
                        "providers.models: cost should be greater than or equal to 0",
                    ));
                }
            }
        }

        let mut names = HashSet::new();
        if !self.providers.iter().all(|p| names.insert(p.name.as_str())) {
            return Err(invalid("Provider names must be unique"));
        }

        let mut targets: Vec<(String, &Target)> = vec![
            ("defaults.local".into(), &self.defaults.local),
            ("analysis".into(), &self.analysis),
        ];
        targets.extend(
            self.rules
                .iter()
                .map(|r| (format!("rules[{}]", r.name), &r.route)),
        );
        if let Some(cloud) = &self.defaults.cloud {
            targets.push(("defaults.cloud".into(), cloud));
        }
        for (place, target) in targets {
            let provider = self.provider(&target.provider).ok_or_else(|| {
                invalid(format!("{place}: unknown provider '{}'", target.provider))
            })?;
            if let Some(model) = &target.model
                && provider.model(model).is_none()
            {
                return Err(invalid(format!(
                    "{place}: provider '{}' has no model '{model}'",
                    provider.name
                )));
            }
        }

        let checks = [
            (
                "defaults.local",
                Some(&self.defaults.local),
                Locality::Local,
            ),
            (
                "defaults.cloud",
                self.defaults.cloud.as_ref(),
                Locality::Cloud,
            ),
            ("analysis", Some(&self.analysis), Locality::Local),
        ];
        for (place, target, locality) in checks {
            if let Some(target) = target
                && self.provider(&target.provider).map(|p| p.locality) != Some(locality)
            {
                return Err(invalid(format!(
                    "{place} must use a {} provider",
                    locality.as_str()
                )));
            }
        }
        Ok(())
    }

    pub fn provider(&self, name: &str) -> Option<&ProviderConfig> {
        self.providers.iter().find(|p| p.name == name)
    }

    pub fn resolve(&self, target: &Target) -> Option<(&ProviderConfig, &ModelConfig)> {
        let provider = self.provider(&target.provider)?;
        let model = match &target.model {
            Some(name) => provider.model(name)?,
            None => provider.models.first()?,
        };
        Some((provider, model))
    }

    pub fn find_model(&self, model_id: &str) -> Option<(&ProviderConfig, &ModelConfig)> {
        self.providers
            .iter()
            .find_map(|p| p.model(model_id).map(|m| (p, m)))
    }
}

pub fn load_routing_config(path: impl AsRef<Path>) -> Result<RoutingConfig, ConfigError> {
    let text = std::fs::read_to_string(path).map_err(|e| invalid(e.to_string()))?;
    RoutingConfig::from_yaml(&text)
}

pub fn cloud_rule(cloud_from: CloudFrom, cloud: Target) -> Rule {
    match cloud_from {
        CloudFrom::Complex => Rule {
            name: "complex-to-cloud".into(),
            when: Condition {
                complexity: Some(vec![Complexity::Complex]),
                ..Condition::default()
            },
            route: cloud,
        },
        CloudFrom::Moderate => Rule {
            name: "moderate-or-complex-to-cloud".into(),
            when: Condition {
                complexity: Some(vec![Complexity::Moderate, Complexity::Complex]),
                ..Condition::default()
            },
            route: cloud,
        },
    }
}

fn non_empty(text: &str) -> Option<String> {
    (!text.is_empty()).then(|| text.to_string())
}

pub fn config_from_settings(settings: &Settings, cloud_enabled: bool) -> RoutingConfig {
    let local_model = if settings.local_model.is_empty() {
        "unconfigured"
    } else {
        &settings.local_model
    };
    let mut providers = vec![ProviderConfig {
        name: "local".into(),
        locality: Locality::Local,
        base_url: non_empty(&settings.local_base_url),
        api_key: Some(settings.local_api_key.clone()),
        api_key_env: None,
        models: vec![ModelConfig::new(
            local_model,
            non_empty(&settings.local_model_alias),
        )],
    }];
    let mut rules = Vec::new();
    let mut cloud = None;
    if cloud_enabled && !settings.cloud_model.is_empty() {
        providers.push(ProviderConfig {
            name: "cloud".into(),
            locality: Locality::Cloud,
            base_url: non_empty(&settings.cloud_base_url),
            api_key: Some(settings.cloud_api_key.clone()),
            api_key_env: None,
            models: vec![ModelConfig::new(
                &settings.cloud_model,
                non_empty(&settings.cloud_model_alias),
            )],
        });
        let target = Target::provider("cloud");
        rules.push(cloud_rule(settings.cloud_from, target.clone()));
        cloud = Some(target);
    }
    RoutingConfig {
        providers,
        defaults: Defaults {
            local: Target::provider("local"),
            cloud,
        },
        analysis: Target::provider("local"),
        privacy: PrivacyConfig::default(),
        rules,
        show_thinking: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn base() -> Value {
        json!({
            "providers": [
                {"name": "ollama", "locality": "local", "models": [{"id": "qwen"}]},
                {"name": "gemini", "locality": "cloud", "api_key": "k",
                 "models": [{"id": "flash", "output_cost_per_million": 2.5}, {"id": "pro"}]},
            ],
            "defaults": {"local": {"provider": "ollama"}, "cloud": {"provider": "gemini"}},
            "analysis": {"provider": "ollama"},
            "privacy": {"never_cloud": ["taiwan_id"]},
            "rules": [
                {"name": "code", "when": {"task_type": ["coding"], "complexity": ["complex"]},
                 "route": {"provider": "gemini", "model": "pro"}},
                {"name": "long", "when": {"min_chars": 100}, "route": {"provider": "gemini"}},
            ],
        })
    }

    fn config(overrides: Value) -> Result<RoutingConfig, ConfigError> {
        let mut data = base();
        for (key, value) in overrides.as_object().unwrap() {
            data[key] = value.clone();
        }
        RoutingConfig::from_value(data)
    }

    #[test]
    fn example_file_is_valid() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../routing.example.yaml");
        let loaded = load_routing_config(path).unwrap();
        assert_eq!(loaded.rules[0].name, "hard-coding-to-pro");
        assert_eq!(
            loaded.find_model("gemini-2.5-pro").unwrap().0.name,
            "gemini"
        );
    }

    #[test]
    fn invalid_configs_are_rejected() {
        let cases = [
            (
                json!({"analysis": {"provider": "gemini"}}),
                "analysis must use a local provider",
            ),
            (
                json!({"defaults": {"local": {"provider": "gemini"}}}),
                "defaults.local must use",
            ),
            (
                json!({"rules": [{"name": "x", "route": {"provider": "nope"}}]}),
                "unknown provider 'nope'",
            ),
            (
                json!({"rules": [{"name": "x", "route": {"provider": "gemini", "model": "ultra"}}]}),
                "has no model 'ultra'",
            ),
        ];
        for (overrides, message) in cases {
            let error = config(overrides).unwrap_err().to_string();
            assert!(error.contains(message), "{error:?} lacks {message:?}");
        }
    }

    #[test]
    fn duplicate_provider_names_are_rejected() {
        let provider = json!({"name": "a", "locality": "local", "models": [{"id": "m"}]});
        let error = config(json!({"providers": [provider.clone(), provider]}))
            .unwrap_err()
            .to_string();
        assert!(error.contains("unique"));
    }

    #[test]
    fn config_from_settings_builds_local_and_cloud() {
        let mut vars = std::collections::HashMap::new();
        vars.insert("LOCAL_MODEL".to_string(), "qwen".to_string());
        vars.insert("CLOUD_MODEL".to_string(), "gpt".to_string());
        vars.insert("CLOUD_FROM".to_string(), "complex".to_string());
        let settings = Settings::from_map(&vars).unwrap();
        let config = config_from_settings(&settings, true);
        config.validate().unwrap();
        assert_eq!(config.rules[0].name, "complex-to-cloud");
        assert_eq!(config.providers[0].resolved_api_key(), "local");
        assert_eq!(config.providers[1].resolved_api_key(), "");
        assert!(
            config_from_settings(&settings, false)
                .defaults
                .cloud
                .is_none()
        );
    }

    #[test]
    fn empty_yaml_is_rejected() {
        assert!(RoutingConfig::from_yaml("").is_err());
    }
}
