//! OFPAY HTTP service (Axum).
//!
//! This crate only orchestrates: canonical encoding, hashing and signature
//! verification belong to `payment-engine`. The wire contract (envelope, error
//! codes, endpoints) is `docs/API.md`.

pub mod admin;
pub mod audit;
pub mod auth;
pub mod chain;
pub mod checkpoint;
pub mod cleanup;
pub mod config;
pub mod db;
pub mod envelope;
pub mod error;
pub mod idempotency;
pub mod rate_limit;
pub mod release;
pub mod routes;
pub mod state;
pub mod transport;
pub mod vault;

pub use config::Config;
pub use error::{ApiError, ErrorCode};
pub use state::AppState;

/// Builds the application router. Callers supply the pool and config so tests
/// can use a disposable database.
pub fn app(state: AppState) -> axum::Router {
    routes::router(state)
}
