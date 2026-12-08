use std::collections::HashMap;

use serde::Deserialize;
use thiserror::Error;

#[derive(Debug, Error, PartialEq)]
pub enum ConfigError {
    #[error("{0}")]
    Invalid(String),
}

pub(crate) fn invalid(msg: impl Into<String>) -> ConfigError {
    ConfigError::Invalid(msg.into())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PiiNer {
    None,
    Presidio,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AnalysisMode {
    Llm,
    Rules,
    Hybrid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CloudFrom {
    Moderate,
    Complex,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InjectionAction {
    Off,
    Flag,
    Local,
    Block,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OutputPiiAction {
    Off,
    Flag,
    Redact,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub app_name: String,
    pub app_env: String,
    pub local_api_key: String,
    pub local_base_url: String,
    pub local_model: String,
    pub local_model_alias: String,
    pub embedding_model: String,
    pub cloud_api_key: String,
    pub cloud_base_url: String,
    pub cloud_model: String,
    pub cloud_model_alias: String,
    pub routing_config: String,
    pub pii_ner: PiiNer,
    pub pii_ner_language: String,
    pub pii_ner_spacy_model: String,
    pub pii_ner_score_threshold: f64,
    pub analysis_mode: AnalysisMode,
    pub cloud_from: CloudFrom,
    pub analysis_max_tokens: u64,
    pub analysis_cache_size: u64,
    pub analysis_cache_ttl_seconds: f64,
    pub injection_action: InjectionAction,
    pub output_pii_action: OutputPiiAction,
    pub admin_api_key: String,
    pub usage_db_path: String,
    pub gateway_api_key: String,
    pub secret_key: String,
    pub allow_registration: bool,
    pub session_ttl_days: f64,
    pub conversation_storage_mb: f64,
    pub static_dir: String,
    pub rate_limit_requests: u64,
    pub rate_limit_window_seconds: u64,
    pub request_timeout: f64,
    pub max_retries: u64,
    pub tools_enabled: bool,
    pub tool_allowed_hosts: String,
    pub tool_timeout_seconds: f64,
    pub tool_max_result_chars: u64,
    pub tool_items_per_user: u64,
    pub fallback_to_local: bool,
    pub fallback_to_cloud: bool,
    pub circuit_failure_threshold: u64,
    pub circuit_cooldown_seconds: f64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            app_name: "Veilgate".into(),
            app_env: "development".into(),
            local_api_key: "local".into(),
            local_base_url: String::new(),
            local_model: String::new(),
            local_model_alias: String::new(),
            embedding_model: String::new(),
            cloud_api_key: String::new(),
            cloud_base_url: String::new(),
            cloud_model: String::new(),
            cloud_model_alias: String::new(),
            routing_config: String::new(),
            pii_ner: PiiNer::None,
            pii_ner_language: "zh".into(),
            pii_ner_spacy_model: "zh_core_web_sm".into(),
            pii_ner_score_threshold: 0.5,
            analysis_mode: AnalysisMode::Hybrid,
            cloud_from: CloudFrom::Moderate,
            analysis_max_tokens: 1024,
            analysis_cache_size: 256,
            analysis_cache_ttl_seconds: 600.0,
            injection_action: InjectionAction::Flag,
            output_pii_action: OutputPiiAction::Off,
            admin_api_key: String::new(),
            usage_db_path: "data/veilgate.db".into(),
            gateway_api_key: String::new(),
            secret_key: String::new(),
            allow_registration: true,
            session_ttl_days: 30.0,
            conversation_storage_mb: 200.0,
            static_dir: String::new(),
            rate_limit_requests: 60,
            rate_limit_window_seconds: 60,
            request_timeout: 300.0,
            max_retries: 2,
            tools_enabled: true,
            tool_allowed_hosts: String::new(),
            tool_timeout_seconds: 20.0,
            tool_max_result_chars: 12_000,
            tool_items_per_user: 30,
            fallback_to_local: true,
            fallback_to_cloud: false,
            circuit_failure_threshold: 3,
            circuit_cooldown_seconds: 30.0,
        }
    }
}

fn ensure(ok: bool, message: &str) -> Result<(), ConfigError> {
    if ok { Ok(()) } else { Err(invalid(message)) }
}

impl Settings {
    pub fn load() -> Result<Self, ConfigError> {
        Self::from_vars(std::env::vars())
    }

    pub fn from_map(vars: &HashMap<String, String>) -> Result<Self, ConfigError> {
        Self::from_vars(vars.iter().map(|(k, v)| (k.clone(), v.clone())))
    }

    fn from_vars(vars: impl Iterator<Item = (String, String)>) -> Result<Self, ConfigError> {
        let settings: Self = envy::from_iter(vars).map_err(|e| invalid(e.to_string()))?;
        settings.validate()?;
        Ok(settings)
    }

    fn validate(&self) -> Result<(), ConfigError> {
        ensure(
            (0.0..=1.0).contains(&self.pii_ner_score_threshold),
            "PII_NER_SCORE_THRESHOLD: input should be between 0 and 1",
        )?;
        ensure(
            self.analysis_cache_ttl_seconds > 0.0,
            "ANALYSIS_CACHE_TTL_SECONDS: input should be greater than 0",
        )?;
        ensure(
            self.session_ttl_days > 0.0,
            "SESSION_TTL_DAYS: input should be greater than 0",
        )?;
        ensure(
            self.conversation_storage_mb > 0.0,
            "CONVERSATION_STORAGE_MB: input should be greater than 0",
        )?;
        ensure(
            self.rate_limit_requests >= 1,
            "RATE_LIMIT_REQUESTS: input should be at least 1",
        )?;
        ensure(
            self.rate_limit_window_seconds >= 1,
            "RATE_LIMIT_WINDOW_SECONDS: input should be at least 1",
        )?;
        ensure(
            self.request_timeout > 0.0 && self.request_timeout <= 600.0,
            "REQUEST_TIMEOUT: input should be greater than 0 and at most 600",
        )?;
        ensure(
            self.max_retries <= 10,
            "MAX_RETRIES: input should be at most 10",
        )?;
        ensure(
            self.tool_timeout_seconds > 0.0 && self.tool_timeout_seconds <= 120.0,
            "TOOL_TIMEOUT_SECONDS: input should be greater than 0 and at most 120",
        )?;
        ensure(
            self.tool_max_result_chars >= 1,
            "TOOL_MAX_RESULT_CHARS: input should be at least 1",
        )?;
        ensure(
            self.tool_items_per_user >= 1,
            "TOOL_ITEMS_PER_USER: input should be at least 1",
        )?;
        ensure(
            self.circuit_failure_threshold >= 1,
            "CIRCUIT_FAILURE_THRESHOLD: input should be at least 1",
        )?;
        ensure(
            self.circuit_cooldown_seconds > 0.0,
            "CIRCUIT_COOLDOWN_SECONDS: input should be greater than 0",
        )?;
        ensure(
            !(self.app_env.eq_ignore_ascii_case("production") && self.gateway_api_key.is_empty()),
            "GATEWAY_API_KEY is required in production",
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn defaults_are_expected() {
        let s = Settings::from_map(&HashMap::new()).unwrap();
        assert_eq!(s, Settings::default());
        assert_eq!(s.app_name, "Veilgate");
        assert_eq!(s.local_api_key, "local");
        assert_eq!(s.usage_db_path, "data/veilgate.db");
        assert_eq!(s.analysis_mode, AnalysisMode::Hybrid);
        assert_eq!(s.injection_action, InjectionAction::Flag);
        assert_eq!(s.output_pii_action, OutputPiiAction::Off);
        assert_eq!(s.rate_limit_requests, 60);
        assert_eq!(s.request_timeout, 300.0);
        assert_eq!(s.max_retries, 2);
        assert!(s.tools_enabled && s.allow_registration && s.fallback_to_local);
        assert!(!s.fallback_to_cloud);
        assert_eq!(s.tool_max_result_chars, 12_000);
        assert_eq!(s.circuit_cooldown_seconds, 30.0);
    }

    #[test]
    fn names_are_case_insensitive_and_bools_parse() {
        let s = Settings::from_map(&map(&[
            ("local_model", "m"),
            ("ALLOW_REGISTRATION", "false"),
            ("CLOUD_FROM", "complex"),
        ]))
        .unwrap();
        assert_eq!(s.local_model, "m");
        assert!(!s.allow_registration);
        assert_eq!(s.cloud_from, CloudFrom::Complex);
    }

    #[test]
    fn constraints_are_enforced() {
        for (name, value) in [
            ("MAX_RETRIES", "11"),
            ("REQUEST_TIMEOUT", "601"),
            ("RATE_LIMIT_REQUESTS", "0"),
            ("INJECTION_ACTION", "maybe"),
            ("PII_NER_SCORE_THRESHOLD", "1.5"),
            ("MAX_RETRIES", ""),
        ] {
            assert!(Settings::from_map(&map(&[(name, value)])).is_err());
        }
    }

    #[test]
    fn production_requires_gateway_api_key() {
        let err = Settings::from_map(&map(&[("APP_ENV", "Production")])).unwrap_err();
        assert!(
            err.to_string()
                .contains("GATEWAY_API_KEY is required in production")
        );
        assert!(
            Settings::from_map(&map(&[("APP_ENV", "production"), ("GATEWAY_API_KEY", "k")]))
                .is_ok()
        );
    }
}

#[cfg(test)]
mod env_example_tests {
    use super::*;

    #[test]
    fn env_example_is_valid() {
        let vars = include_str!("../../../.env.example")
            .lines()
            .filter(|l| !l.starts_with('#'))
            .filter_map(|l| l.split_once('='))
            .map(|(k, v)| (k.to_string(), v.to_string()));
        assert!(Settings::from_vars(vars).is_ok());
    }
}
