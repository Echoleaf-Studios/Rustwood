use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const DEFAULT_MAX_FAILURES: usize = 5;
const DEFAULT_FAILURE_WINDOW: Duration = Duration::from_secs(15 * 60);
const DEFAULT_LOCKOUT: Duration = Duration::from_secs(15 * 60);
const DEFAULT_MAX_KEYS: usize = 10_000;

#[derive(Debug)]
struct AttemptState {
    failures: VecDeque<Instant>,
    blocked_until: Option<Instant>,
    last_seen: Instant,
}

#[derive(Debug, Default)]
struct Attempts {
    entries: HashMap<String, AttemptState>,
}

#[derive(Debug, Clone)]
pub struct AuthLimiter {
    inner: Arc<Mutex<Attempts>>,
    max_failures: usize,
    failure_window: Duration,
    lockout: Duration,
    max_keys: usize,
}

impl Default for AuthLimiter {
    fn default() -> Self {
        Self::new(
            DEFAULT_MAX_FAILURES,
            DEFAULT_FAILURE_WINDOW,
            DEFAULT_LOCKOUT,
        )
    }
}

impl AuthLimiter {
    pub fn new(max_failures: usize, failure_window: Duration, lockout: Duration) -> Self {
        Self {
            inner: Arc::new(Mutex::new(Attempts::default())),
            max_failures: max_failures.max(1),
            failure_window: failure_window.max(Duration::from_millis(1)),
            lockout: lockout.max(Duration::from_millis(1)),
            max_keys: DEFAULT_MAX_KEYS,
        }
    }

    pub fn check(&self, key: &str) -> Result<(), Duration> {
        self.check_at(key, Instant::now())
    }

    pub fn record_failure(&self, key: &str) {
        self.record_failure_at(key, Instant::now());
    }

    pub fn record_success(&self, key: &str) {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        inner.entries.remove(key);
    }

    fn check_at(&self, key: &str, now: Instant) -> Result<(), Duration> {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(entry) = inner.entries.get_mut(key) else {
            return Ok(());
        };

        entry
            .failures
            .retain(|failure| *failure + self.failure_window > now);

        if let Some(blocked_until) = entry.blocked_until {
            if blocked_until > now {
                return Err(blocked_until.duration_since(now));
            }
            entry.blocked_until = None;
            entry.failures.clear();
        }

        let remove = entry.failures.is_empty() && entry.blocked_until.is_none();
        if remove {
            inner.entries.remove(key);
        }
        Ok(())
    }

    fn record_failure_at(&self, key: &str, now: Instant) {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let entry = inner
            .entries
            .entry(key.to_string())
            .or_insert_with(|| AttemptState {
                failures: VecDeque::new(),
                blocked_until: None,
                last_seen: now,
            });
        entry.last_seen = now;
        entry
            .failures
            .retain(|failure| *failure + self.failure_window > now);

        if entry.blocked_until.is_some_and(|blocked| blocked > now) {
            return;
        }

        entry.failures.push_back(now);
        if entry.failures.len() >= self.max_failures {
            entry.blocked_until = Some(now + self.lockout);
            entry.failures.clear();
        }

        if inner.entries.len() > self.max_keys
            && let Some(oldest_key) = inner
                .entries
                .iter()
                .min_by_key(|(_, state)| state.last_seen)
                .map(|(key, _)| key.clone())
        {
            inner.entries.remove(&oldest_key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failures_lock_a_key_and_lockout_expires() {
        let limiter = AuthLimiter::new(3, Duration::from_secs(60), Duration::from_secs(300));
        let now = Instant::now();
        for _ in 0..3 {
            limiter.record_failure_at("admin:ip:203.0.113.5", now);
        }

        assert!(limiter.check_at("admin:ip:203.0.113.5", now).is_err());
        assert!(
            limiter
                .check_at("admin:ip:203.0.113.5", now + Duration::from_secs(301))
                .is_ok()
        );
    }

    #[test]
    fn success_clears_failures_and_successful_key_is_not_blocked() {
        let limiter = AuthLimiter::new(3, Duration::from_secs(60), Duration::from_secs(300));
        let now = Instant::now();
        limiter.record_failure_at("imap:account:sales@example.test", now);
        limiter.record_failure_at("imap:account:sales@example.test", now);
        limiter.record_success("imap:account:sales@example.test");
        assert!(
            limiter
                .check_at("imap:account:sales@example.test", now)
                .is_ok()
        );

        limiter.record_failure_at("smtp:ip:203.0.113.5", now);
        limiter.record_failure_at("smtp:ip:203.0.113.5", now);
        limiter.record_success("smtp:ip:203.0.113.5");
        limiter.record_failure_at("smtp:ip:203.0.113.5", now);
        limiter.record_failure_at("smtp:ip:203.0.113.5", now);
        assert!(limiter.check_at("smtp:ip:203.0.113.5", now).is_ok());
    }
}
