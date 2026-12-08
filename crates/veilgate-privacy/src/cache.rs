use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use sha2::{Digest, Sha256};

use crate::schemas::RequestAnalysis;
pub type Clock = Arc<dyn Fn() -> f64 + Send + Sync>;

pub struct AnalysisCache {
    max_size: usize,
    ttl_seconds: f64,
    clock: Clock,
    entries: HashMap<String, (f64, RequestAnalysis)>,
    order: Vec<String>,
}

impl AnalysisCache {
    pub fn new(max_size: usize, ttl_seconds: f64) -> Self {
        let start = Instant::now();
        Self::with_clock(
            max_size,
            ttl_seconds,
            Arc::new(move || start.elapsed().as_secs_f64()),
        )
    }

    pub fn with_clock(max_size: usize, ttl_seconds: f64, clock: Clock) -> Self {
        Self {
            max_size,
            ttl_seconds,
            clock,
            entries: HashMap::new(),
            order: Vec::new(),
        }
    }

    pub fn key(user_input: &str) -> String {
        format!("{:x}", Sha256::digest(user_input.as_bytes()))
    }

    fn touch(&mut self, key: &str) {
        self.order.retain(|k| k != key);
        self.order.push(key.to_string());
    }

    pub fn get(&mut self, user_input: &str) -> Option<RequestAnalysis> {
        if self.max_size == 0 {
            return None;
        }
        let key = Self::key(user_input);
        let (stored_at, analysis) = self.entries.get(&key)?.clone();
        if (self.clock)() - stored_at > self.ttl_seconds {
            self.entries.remove(&key);
            self.order.retain(|k| *k != key);
            return None;
        }
        self.touch(&key);
        Some(analysis)
    }

    pub fn put(&mut self, user_input: &str, analysis: RequestAnalysis) {
        if self.max_size == 0 {
            return;
        }
        let key = Self::key(user_input);
        self.entries.insert(key.clone(), ((self.clock)(), analysis));
        self.touch(&key);
        while self.entries.len() > self.max_size {
            let oldest = self.order.remove(0);
            self.entries.remove(&oldest);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use veilgate_core::model::{Complexity, TaskType};

    use super::*;

    fn make_analysis() -> RequestAnalysis {
        RequestAnalysis {
            contains_personal_data: false,
            personal_data_types: vec![],
            personal_data_values: vec![],
            complexity: Complexity::Simple,
            task_type: TaskType::General,
            reason: "r".into(),
            usage: None,
        }
    }
    #[test]
    fn cache_expires_entries_after_ttl() {
        let now = Arc::new(Mutex::new(100.0));
        let clock_now = now.clone();
        let mut cache =
            AnalysisCache::with_clock(4, 10.0, Arc::new(move || *clock_now.lock().unwrap()));
        cache.put("a", make_analysis());

        *now.lock().unwrap() = 109.0;
        assert!(cache.get("a").is_some());
        *now.lock().unwrap() = 111.0;
        assert!(cache.get("a").is_none());
    }
    #[test]
    fn cache_evicts_least_recently_used() {
        let mut cache = AnalysisCache::new(2, 60.0);
        cache.put("a", make_analysis());
        cache.put("b", make_analysis());
        cache.get("a");
        cache.put("c", make_analysis());

        assert!(cache.get("a").is_some());
        assert!(cache.get("b").is_none());
        assert!(cache.get("c").is_some());
    }
    #[test]
    fn cache_disabled_when_size_is_zero() {
        let mut cache = AnalysisCache::new(0, 60.0);
        cache.put("a", make_analysis());

        assert!(cache.get("a").is_none());
    }
}
