use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Map, Value};
use tokio::sync::Mutex;
use veilgate_config::routing::{RoutingConfig, load_routing_config};
use veilgate_config::settings::{AnalysisMode, Settings};
use veilgate_core::model::Locality;
use veilgate_privacy::pii::set_custom_finder;
use veilgate_privacy::policy::RoutingPolicy;
use veilgate_privacy::rules::custom::{PrivacySettings, rules_finder};
use veilgate_providers::{ClientConfig, OpenAiCompatibleProvider, Provider};
use veilgate_services::analyzer::RequestAnalyzer;
use veilgate_services::auth::Access;
use veilgate_services::gateway::{GatewayParts, GatewayService};
use veilgate_services::oidc::{OIDC_SETTING, OidcClient, OidcSettings};
use veilgate_services::ratelimit::{InMemoryRateLimiter, RateLimiter};
use veilgate_store::repo::model_config::{
    StoredAnalysisMode, StoredModels, from_settings, to_routing, unsealed,
};
use veilgate_store::{SecretBox, Store};
use veilgate_tools::ToolSettings;

pub const MODELS_SETTING: &str = "models";
pub const PRIVACY_SETTING: &str = "privacy";
pub const GATEWAY_SETTING: &str = "gateway";

type Built = (u64, Result<Arc<GatewayService>, String>);

pub struct Inner {
    pub settings: Settings,
    pub store: Option<Store>,
    pub secret_box: SecretBox,
    pub access: Access,
    pub limiter: Arc<dyn RateLimiter>,
    pub oidc: OidcClient,
    pub tool_settings: Arc<ToolSettings>,
    fixed_gateway: Option<Arc<GatewayService>>,
    gateway: Mutex<Option<Built>>,
    models_version: AtomicU64,
}

#[derive(Clone)]
pub struct AppState(pub Arc<Inner>);

impl std::ops::Deref for AppState {
    type Target = Inner;
    fn deref(&self) -> &Inner {
        &self.0
    }
}

impl AppState {
    pub async fn new(settings: Settings) -> Result<Self, String> {
        let store = if settings.usage_db_path.is_empty() {
            None
        } else {
            Some(
                Store::open(&settings.usage_db_path)
                    .await
                    .map_err(|e| e.to_string())?,
            )
        };
        Self::with_parts(settings, store, None)
    }

    pub fn with_parts(
        settings: Settings,
        store: Option<Store>,
        gateway: Option<Arc<GatewayService>>,
    ) -> Result<Self, String> {
        let secret_box = SecretBox::for_database(&settings.usage_db_path, &settings.secret_key)
            .map_err(|e| e.to_string())?;
        let limiter: Arc<dyn RateLimiter> = Arc::new(InMemoryRateLimiter::new());
        let tool_settings = Arc::new(ToolSettings::from_settings(&settings));
        Ok(Self(Arc::new(Inner {
            access: Access::new(&settings, limiter.clone()),
            settings,
            store,
            secret_box,
            limiter,
            oidc: OidcClient::new(),
            tool_settings,
            fixed_gateway: gateway,
            gateway: Mutex::new(None),
            models_version: AtomicU64::new(0),
        })))
    }

    pub fn store(&self) -> Option<&Store> {
        self.store.as_ref()
    }

    pub fn models_changed(&self) {
        self.models_version.fetch_add(1, Ordering::SeqCst);
    }

    pub async fn gateway(&self) -> Result<Arc<GatewayService>, String> {
        if let Some(fixed) = &self.fixed_gateway {
            return Ok(fixed.clone());
        }
        let version = self.models_version.load(Ordering::SeqCst);
        let mut slot = self.gateway.lock().await;
        if let Some((built_for, result)) = slot.as_ref()
            && *built_for == version
        {
            return result.clone();
        }
        let result = self.build_gateway().await;
        if let Err(message) = &result {
            tracing::error!("The gateway configuration is invalid: {message}");
        }
        *slot = Some((version, result.clone()));
        result
    }

    pub async fn registration_allowed(&self) -> bool {
        let saved = self.load_setting(GATEWAY_SETTING).await;
        saved
            .as_ref()
            .and_then(|v| v.get("allow_registration"))
            .map_or(self.settings.allow_registration, truthy)
    }

    pub async fn load_setting(&self, key: &str) -> Option<Value> {
        match &self.store {
            Some(store) => store.load_setting(key).await.ok().flatten(),
            None => None,
        }
    }

    pub async fn oidc_settings(&self) -> OidcSettings {
        match self.load_setting(OIDC_SETTING).await {
            Some(saved) if truthy(&saved) => {
                OidcSettings::unsealed(&saved, &self.secret_box).unwrap_or_default()
            }
            _ => OidcSettings::default(),
        }
    }

    pub async fn current_models(&self) -> (StoredModels, &'static str) {
        if let Some(saved) = self.load_setting(MODELS_SETTING).await
            && let Ok(models) = unsealed(saved, &self.secret_box)
        {
            return (models, "database");
        }
        (from_settings(&self.settings), "env")
    }

    pub async fn current_privacy(&self) -> PrivacySettings {
        let saved = self.load_setting(PRIVACY_SETTING).await;
        saved
            .and_then(|v| serde_json::from_value::<PrivacySettings>(v).ok())
            .unwrap_or_default()
    }

    async fn build_gateway(&self) -> Result<Arc<GatewayService>, String> {
        let settings = self.settings.clone();
        let privacy = self.current_privacy().await;
        if !settings.routing_config.is_empty() {
            let routing =
                load_routing_config(&settings.routing_config).map_err(|e| e.to_string())?;
            return self
                .service_from_routing(settings, apply_privacy(routing, &privacy)?)
                .await;
        }
        let (models, _) = self.current_models().await;
        if !models.local.base.model.is_empty() {
            let mut settings = settings;
            settings.analysis_mode = match models.analysis_mode {
                StoredAnalysisMode::Hybrid => AnalysisMode::Hybrid,
                StoredAnalysisMode::Llm => AnalysisMode::Llm,
            };
            settings.embedding_model = models.local.embedding_model.clone();
            return self
                .service_from_routing(settings, apply_privacy(to_routing(&models), &privacy)?)
                .await;
        }
        install_rules(&privacy)?;
        let local = provider(
            &settings,
            "local",
            Locality::Local,
            &settings.local_api_key,
            non_empty(&settings.local_base_url),
        )?;
        Ok(GatewayService::new(GatewayParts {
            analyzer: Arc::new(RequestAnalyzer::new(
                local.clone(),
                settings.local_model.clone(),
                None,
                None,
            )),
            local_provider: local,
            cloud_provider: None,
            policy: RoutingPolicy::new(false),
            routing: None,
            providers: None,
            usage_store: self.store.clone(),
            settings,
        })
        .await)
    }

    async fn service_from_routing(
        &self,
        settings: Settings,
        routing: RoutingConfig,
    ) -> Result<Arc<GatewayService>, String> {
        let mut providers: HashMap<String, Arc<dyn Provider>> = HashMap::new();
        for config in &routing.providers {
            let api_key = config.resolved_api_key();
            if api_key.is_empty() {
                tracing::warn!(
                    "Provider {} has no API key; routes to it are disabled",
                    config.name
                );
                continue;
            }
            providers.insert(
                config.name.clone(),
                provider(
                    &settings,
                    &config.name,
                    config.locality,
                    &api_key,
                    config.base_url.clone(),
                )?,
            );
        }
        let (analysis_provider, analysis_model) = routing
            .resolve(&routing.analysis)
            .ok_or("The analysis model is not configured")?;
        let (local_provider, _) = routing
            .resolve(&routing.defaults.local)
            .ok_or("The local model is not configured")?;
        for required in [&analysis_provider.name, &local_provider.name] {
            if !providers.contains_key(required) {
                return Err(format!("Provider {required} is not usable"));
            }
        }
        let analyzer = RequestAnalyzer::new(
            providers[&analysis_provider.name].clone(),
            analysis_model.id.clone(),
            Some(analysis_model.reasoning),
            (settings.analysis_max_tokens > 0).then_some(settings.analysis_max_tokens),
        );
        let local = providers[&local_provider.name].clone();
        Ok(GatewayService::new(GatewayParts {
            settings,
            local_provider: local,
            cloud_provider: None,
            analyzer: Arc::new(analyzer),
            policy: RoutingPolicy::new(true),
            routing: Some(routing),
            providers: Some(providers),
            usage_store: self.store.clone(),
        })
        .await)
    }
}

fn non_empty(value: &str) -> Option<String> {
    (!value.is_empty()).then(|| value.to_string())
}

fn provider(
    settings: &Settings,
    name: &str,
    locality: Locality,
    api_key: &str,
    base_url: Option<String>,
) -> Result<Arc<dyn Provider>, String> {
    let mut config = ClientConfig::new(api_key, base_url);
    config.timeout = settings.request_timeout;
    config.max_retries = u32::try_from(settings.max_retries).unwrap_or(u32::MAX);
    OpenAiCompatibleProvider::new(&config, name, locality)
        .map(|p| Arc::new(p) as Arc<dyn Provider>)
        .map_err(|e| e.to_string())
}

pub fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

pub fn install_rules(privacy: &PrivacySettings) -> Result<(), String> {
    if privacy.rules.is_empty() {
        set_custom_finder(None, Vec::new());
    } else {
        let finder = rules_finder(&privacy.rules)?;
        set_custom_finder(
            Some(finder),
            privacy
                .rules
                .iter()
                .map(|r| r.kind_name())
                .collect::<Vec<_>>(),
        );
    }
    Ok(())
}

fn apply_privacy(
    mut routing: RoutingConfig,
    privacy: &PrivacySettings,
) -> Result<RoutingConfig, String> {
    install_rules(privacy)?;
    for kind in privacy.never_cloud_types() {
        if !routing.privacy.never_cloud.contains(&kind) {
            routing.privacy.never_cloud.push(kind);
        }
    }
    Ok(routing)
}

pub fn object(value: Option<Value>) -> Map<String, Value> {
    match value {
        Some(Value::Object(map)) => map,
        _ => Map::new(),
    }
}
