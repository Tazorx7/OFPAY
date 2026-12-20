//! Shared application state.

use std::sync::Arc;

use sqlx_postgres::PgPool;

use crate::config::Config;
use crate::rate_limit::AuthRateLimiter;

#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    pub config: Arc<Config>,
    pub auth_limiter: Arc<AuthRateLimiter>,
}

impl AppState {
    pub fn new(pool: PgPool, config: Config) -> Self {
        Self {
            pool,
            config: Arc::new(config),
            auth_limiter: Arc::new(AuthRateLimiter::default()),
        }
    }
}
