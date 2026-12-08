use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CircuitState {
    Closed,
    Open,
    HalfOpen,
}

impl CircuitState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Closed => "closed",
            Self::Open => "open",
            Self::HalfOpen => "half_open",
        }
    }
}

#[derive(Debug, Clone)]
pub struct CircuitBreaker {
    failure_threshold: u64,
    cooldown: Duration,
    failures: u64,
    opened_at: Option<Instant>,
}

impl CircuitBreaker {
    pub fn new(failure_threshold: u64, cooldown: Duration) -> Self {
        Self {
            failure_threshold,
            cooldown,
            failures: 0,
            opened_at: None,
        }
    }

    pub fn state_at(&self, now: Instant) -> CircuitState {
        match self.opened_at {
            None => CircuitState::Closed,
            Some(opened) if now.saturating_duration_since(opened) >= self.cooldown => {
                CircuitState::HalfOpen
            }
            Some(_) => CircuitState::Open,
        }
    }

    pub fn state(&self) -> CircuitState {
        self.state_at(Instant::now())
    }

    pub fn allow(&self) -> bool {
        self.state() != CircuitState::Open
    }

    pub fn record_success(&mut self) {
        self.failures = 0;
        self.opened_at = None;
    }

    pub fn record_failure_at(&mut self, now: Instant) {
        self.failures += 1;
        if self.state_at(now) == CircuitState::HalfOpen || self.failures >= self.failure_threshold {
            self.opened_at = Some(now);
        }
    }

    pub fn record_failure(&mut self) {
        self.record_failure_at(Instant::now());
    }
}

#[cfg(test)]
mod tests;
