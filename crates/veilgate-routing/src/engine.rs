use std::collections::HashSet;

use veilgate_config::routing::{ModelConfig, ProviderConfig, RoutingConfig, Target};
use veilgate_core::GatewayError;
use veilgate_core::model::Locality;
use veilgate_privacy::schemas::RequestAnalysis;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Selection {
    #[default]
    Auto,
    Local,
    Cloud,
}

impl Selection {
    /// The side that was asked for.
    pub fn locality(self) -> Option<Locality> {
        match self {
            Self::Auto => None,
            Self::Local => Some(Locality::Local),
            Self::Cloud => Some(Locality::Cloud),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Route {
    pub provider: ProviderConfig,
    pub model: ModelConfig,
    pub reason: String,
    pub rule: Option<String>,
}

impl Route {
    pub fn locality(&self) -> Locality {
        self.provider.locality
    }

    pub fn same_model(&self, other: &Self) -> bool {
        self.provider.name == other.provider.name && self.model.id == other.model.id
    }
}

#[derive(Debug, Clone)]
pub struct RuleEngine {
    config: RoutingConfig,
    available: HashSet<String>,
}

impl RuleEngine {
    pub fn new(config: RoutingConfig) -> Self {
        let available = config.providers.iter().map(|p| p.name.clone()).collect();
        Self { config, available }
    }

    pub fn with_available(config: RoutingConfig, available: HashSet<String>) -> Self {
        Self { config, available }
    }

    pub fn config(&self) -> &RoutingConfig {
        &self.config
    }

    pub fn is_available(&self, provider: &str) -> bool {
        self.available.contains(provider)
    }

    /// Every usable model that can answer a chat: each side in the order in
    /// which it is tried, then what only answers when it is asked for.
    pub fn models(&self) -> Vec<Route> {
        let mut models: Vec<Route> = Vec::new();
        for side in [Locality::Local, Locality::Cloud] {
            let asked = self
                .config
                .chat_models()
                .filter(|(provider, _)| {
                    provider.locality == side && self.is_available(&provider.name)
                })
                .map(|(provider, model)| Route {
                    provider: provider.clone(),
                    model: model.clone(),
                    reason: String::new(),
                    rule: None,
                });
            for route in self.chain(side).chain(asked) {
                if !models.iter().any(|other| other.same_model(&route)) {
                    models.push(route);
                }
            }
        }
        models
    }

    pub fn resolve(&self, target: &Target) -> Option<Route> {
        let (provider, model) = self.config.resolve(target)?;
        Some(Route {
            provider: provider.clone(),
            model: model.clone(),
            reason: String::new(),
            rule: None,
        })
    }

    /// The usable models of one side that answer when none is asked for by
    /// name, in the order in which they are tried.
    pub fn chain(&self, locality: Locality) -> impl Iterator<Item = Route> + '_ {
        self.config
            .defaults
            .on(locality)
            .iter()
            .filter(|target| self.is_available(&target.provider))
            .filter_map(move |target| {
                Some(Route {
                    reason: format!("Default {} model.", locality.as_str()),
                    ..self.resolve(target)?
                })
            })
    }

    /// The usable chat model with this name, on one side or on any.
    pub fn named(&self, name: &str, locality: Option<Locality>) -> Option<Route> {
        let (provider, model) = self.config.find_model(name, locality)?;
        self.is_available(&provider.name).then(|| Route {
            provider: provider.clone(),
            model: model.clone(),
            reason: format!("Model {name} requested."),
            rule: None,
        })
    }

    pub fn default_route(&self, locality: Locality) -> Option<Route> {
        self.chain(locality).next()
    }

    /// What may answer instead of `route`, best first. A model that was asked
    /// for by name has no substitute, and what is on this machine stays on it.
    pub fn substitutes(
        &self,
        route: &Route,
        selection: Selection,
        model: Option<&str>,
        cloud_to_local: bool,
    ) -> Vec<Route> {
        if model.is_some_and(|name| route.model.answers_to(name)) {
            return Vec::new();
        }
        let side = route.locality();
        let home = (side == Locality::Cloud && selection == Selection::Auto && cloud_to_local)
            .then(|| self.chain(Locality::Local));
        self.chain(side)
            .chain(home.into_iter().flatten())
            .filter(|other| !other.same_model(route))
            .collect()
    }

    pub fn decide(
        &self,
        analysis: &RequestAnalysis,
        selection: Selection,
        model: Option<&str>,
    ) -> Result<Route, GatewayError> {
        let model = model.filter(|name| !name.is_empty());
        let route = self.choose(selection, model)?;
        let auto_can_use_cloud = selection == Selection::Auto
            && model.is_none()
            && self.default_route(Locality::Cloud).is_some();
        if route.locality() == Locality::Local && !auto_can_use_cloud {
            return Ok(route);
        }
        let Some(reason) = self.never_cloud_reason(analysis) else {
            return Ok(route);
        };
        let local = if route.locality() == Locality::Cloud {
            self.first(Locality::Local)?
        } else {
            route
        };
        Ok(Route {
            reason,
            rule: Some("privacy.never_cloud".into()),
            ..local
        })
    }

    pub fn never_cloud_reason(&self, analysis: &RequestAnalysis) -> Option<String> {
        let mut blocked: Vec<&str> = self
            .config
            .privacy
            .never_cloud
            .iter()
            .filter(|t| analysis.personal_data_types.contains(t))
            .map(String::as_str)
            .collect();
        blocked.sort_unstable();
        blocked.dedup();
        (!blocked.is_empty())
            .then(|| format!("Contains {}; policy keeps it local.", blocked.join(", ")))
    }

    fn choose(&self, selection: Selection, model: Option<&str>) -> Result<Route, GatewayError> {
        if let Some(name) = model {
            let side = selection.locality();
            return self.named(name, side).ok_or_else(|| {
                match self.config.find_model(name, side) {
                    Some(_) => GatewayError::ProviderUnavailable(format!(
                        "The model '{name}' is unavailable"
                    )),
                    None => {
                        GatewayError::ModelNotFound(format!("The model '{name}' does not exist"))
                    }
                }
            });
        }
        let route = self.first(selection.locality().unwrap_or(Locality::Local))?;
        let reason = match selection {
            Selection::Auto => "Local model selected by the default routing policy.",
            Selection::Local => "Local model selected manually.",
            Selection::Cloud => "Cloud model selected manually.",
        };
        Ok(Route {
            reason: reason.into(),
            ..route
        })
    }

    fn first(&self, locality: Locality) -> Result<Route, GatewayError> {
        self.default_route(locality).ok_or_else(|| {
            let side = match locality {
                Locality::Local => "Local",
                Locality::Cloud => "Cloud",
            };
            GatewayError::ProviderUnavailable(format!("{side} provider is unavailable"))
        })
    }
}

#[cfg(test)]
mod tests;
