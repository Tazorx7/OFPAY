//! Shared application state.

use std::sync::Arc;
use std::time::Duration;

use sqlx_postgres::PgPool;

use crate::config::Config;
use crate::rate_limit::AuthRateLimiter;

/// Read-only preflight budget: 60 requests per user per 15 minutes.
pub const DEFAULT_VERIFY_MAX_ATTEMPTS: u32 = 60;
pub const DEFAULT_VERIFY_WINDOW_SECS: u64 = 15 * 60;

#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    pub config: Arc<Config>,
    pub auth_limiter: Arc<AuthRateLimiter>,
    pub verify_limiter: Arc<AuthRateLimiter>,
}

impl AppState {
    pub fn new(pool: PgPool, config: Config) -> Self {
        Self {
            pool,
            config: Arc::new(config),
            auth_limiter: Arc::new(AuthRateLimiter::default()),
            verify_limiter: Arc::new(AuthRateLimiter::new(
                DEFAULT_VERIFY_MAX_ATTEMPTS,
                Duration::from_secs(DEFAULT_VERIFY_WINDOW_SECS),
            )),
        }
    }
}
