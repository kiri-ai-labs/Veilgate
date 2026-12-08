use veilgate_core::model::{Complexity, Locality};

use crate::schemas::RequestAnalysis;
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoutingDecision {
    pub provider: Locality,
    pub reason: String,
    pub requires_redaction: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct RoutingPolicy {
    cloud_enabled: bool,
}

impl Default for RoutingPolicy {
    fn default() -> Self {
        Self {
            cloud_enabled: true,
        }
    }
}

impl RoutingPolicy {
    pub fn new(cloud_enabled: bool) -> Self {
        Self { cloud_enabled }
    }

    pub fn cloud_enabled(&self) -> bool {
        self.cloud_enabled
    }

    pub fn decide(&self, analysis: &RequestAnalysis) -> RoutingDecision {
        if self.cloud_enabled && analysis.complexity != Complexity::Simple {
            return RoutingDecision {
                provider: Locality::Cloud,
                reason: "Moderate or complex task; cloud model is enabled.".into(),
                requires_redaction: false,
            };
        }
        RoutingDecision {
            provider: Locality::Local,
            reason: "Local model selected by the default routing policy.".into(),
            requires_redaction: false,
        }
    }
}
