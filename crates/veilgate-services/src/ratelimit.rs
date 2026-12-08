use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Instant;

pub trait RateLimiter: Send + Sync {
    fn hit(&self, bucket: &str, limit: u64, window_seconds: f64) -> bool;
    fn clear(&self);
}

pub type Clock = Arc<dyn Fn() -> f64 + Send + Sync>;

#[derive(Default)]
struct Inner {
    requests: HashMap<String, VecDeque<f64>>,
    longest_window: f64,
    last_sweep: f64,
}

pub struct InMemoryRateLimiter {
    clock: Clock,
    inner: Mutex<Inner>,
}

impl InMemoryRateLimiter {
    pub const SWEEP_SECONDS: f64 = 300.0;

    pub fn new() -> Self {
        let start = Instant::now();
        Self::with_clock(Arc::new(move || start.elapsed().as_secs_f64()))
    }

    pub fn with_clock(clock: Clock) -> Self {
        let now = clock();
        Self {
            clock,
            inner: Mutex::new(Inner {
                last_sweep: now,
                ..Inner::default()
            }),
        }
    }

    pub fn len(&self) -> usize {
        self.lock().requests.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }
}

impl Default for InMemoryRateLimiter {
    fn default() -> Self {
        Self::new()
    }
}

impl RateLimiter for InMemoryRateLimiter {
    fn hit(&self, bucket: &str, limit: u64, window_seconds: f64) -> bool {
        let now = (self.clock)();
        let mut inner = self.lock();
        inner.longest_window = inner.longest_window.max(window_seconds);
        if now - inner.last_sweep >= Self::SWEEP_SECONDS {
            let cutoff = now - inner.longest_window;
            inner
                .requests
                .retain(|_, t| t.back().is_some_and(|last| *last > cutoff));
            inner.last_sweep = now;
        }
        let timestamps = inner.requests.entry(bucket.to_string()).or_default();
        while timestamps
            .front()
            .is_some_and(|t| *t <= now - window_seconds)
        {
            timestamps.pop_front();
        }
        if timestamps.len() as u64 >= limit {
            return false;
        }
        timestamps.push_back(now);
        true
    }

    fn clear(&self) {
        self.lock().requests.clear();
    }
}
