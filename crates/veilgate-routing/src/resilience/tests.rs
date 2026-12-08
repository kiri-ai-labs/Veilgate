use std::time::{Duration, Instant};

use veilgate_providers::ProviderError;

use super::*;

fn status(code: u16) -> ProviderError {
    ProviderError::Status {
        status: code,
        message: "failed".into(),
        body: None,
    }
}

#[test]
fn is_outage_cases() {
    for (error, expected) in [
        (ProviderError::Connection("down".into()), true),
        (ProviderError::Timeout("slow".into()), true),
        (status(503), true),
        (status(429), true),
        (status(400), false),
        (status(401), false),
        (ProviderError::Api("bad".into()), false),
    ] {
        assert_eq!(error.is_outage(), expected, "{error:?}");
    }
}

#[test]
fn circuit_breaker_opens_then_probes_after_cooldown() {
    let start = Instant::now();
    let at = |secs: u64| start + Duration::from_secs(secs);
    let mut breaker = CircuitBreaker::new(2, Duration::from_secs(10));

    breaker.record_failure_at(at(0));
    assert_eq!(breaker.state_at(at(0)), CircuitState::Closed);
    breaker.record_failure_at(at(0));
    assert_eq!(breaker.state_at(at(0)), CircuitState::Open);

    assert_eq!(breaker.state_at(at(10)), CircuitState::HalfOpen);
    breaker.record_failure_at(at(10));
    assert_eq!(breaker.state_at(at(10)), CircuitState::Open);

    breaker.record_success();
    assert_eq!(breaker.state_at(at(25)), CircuitState::Closed);
}
