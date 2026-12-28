//! In-process rate limiting for authentication endpoints.
//!
//! The service is a single process in the demo deployment, so a small
//! fixed-window limiter is enough to stop online password guessing and
//! register/login flooding. Multi-instance deployments must move this counter
//! to a shared store (or apply it at the edge proxy); the API boundary and
//! error code (`RATE_LIMITED`) stay the same.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Default authentication budget: 10 attempts per phone per 15 minutes.
pub const DEFAULT_AUTH_MAX_ATTEMPTS: u32 = 10;
pub const DEFAULT_AUTH_WINDOW_SECS: u64 = 15 * 60;

/// How many expired buckets we tolerate before pruning on the next check.
const PRUNE_THRESHOLD: usize = 1_024;
/// Hard bound on tracked keys so random phone floods cannot exhaust memory.
const MAX_BUCKETS: usize = 4_096;

#[derive(Debug)]
struct Bucket {
    attempts: u32,
    reset_at: Instant,
}

#[derive(Debug)]
pub struct AuthRateLimiter {
    max_attempts: u32,
    window: Duration,
    buckets: Mutex<HashMap<String, Bucket>>,
}

impl Default for AuthRateLimiter {
    fn default() -> Self {
        Self::new(
            DEFAULT_AUTH_MAX_ATTEMPTS,
            Duration::from_secs(DEFAULT_AUTH_WINDOW_SECS),
        )
    }
}

impl AuthRateLimiter {
    pub fn new(max_attempts: u32, window: Duration) -> Self {
        Self {
            max_attempts: max_attempts.max(1),
            window,
            buckets: Mutex::new(HashMap::new()),
        }
    }

    /// Records one attempt for `key`. Returns `Err(retry_after)` when the
    /// budget for the current window is already exhausted.
    pub fn check_and_record(&self, key: &str) -> Result<(), Duration> {
        let now = Instant::now();
        let mut buckets = match self.buckets.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };

        if buckets.len() > PRUNE_THRESHOLD {
            buckets.retain(|_, bucket| bucket.reset_at > now);
        }
        if !buckets.contains_key(key) && buckets.len() >= MAX_BUCKETS {
            buckets.retain(|_, bucket| bucket.reset_at > now);
            if buckets.len() >= MAX_BUCKETS {
                // Fail closed for new keys rather than letting the map grow
                // without bound; existing buckets still expire normally.
                return Err(self.window);
            }
        }

        let bucket = buckets.entry(key.to_owned()).or_insert(Bucket {
            attempts: 0,
            reset_at: now + self.window,
        });
        if bucket.reset_at <= now {
            bucket.attempts = 0;
            bucket.reset_at = now + self.window;
        }
        if bucket.attempts >= self.max_attempts {
            return Err(bucket.reset_at.saturating_duration_since(now));
        }
        bucket.attempts += 1;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_attempts_after_the_budget_is_used() {
        let limiter = AuthRateLimiter::new(2, Duration::from_secs(60));
        assert!(limiter.check_and_record("login:+233200000001").is_ok());
        assert!(limiter.check_and_record("login:+233200000001").is_ok());
        let retry_after = limiter
            .check_and_record("login:+233200000001")
            .expect_err("third attempt is limited");
        assert!(retry_after <= Duration::from_secs(60));
        assert!(limiter.check_and_record("login:+233200000002").is_ok());
    }

    #[test]
    fn window_resets_after_expiry() {
        let limiter = AuthRateLimiter::new(1, Duration::from_millis(5));
        assert!(limiter.check_and_record("k").is_ok());
        assert!(limiter.check_and_record("k").is_err());
        std::thread::sleep(Duration::from_millis(10));
        assert!(limiter.check_and_record("k").is_ok());
    }
}
