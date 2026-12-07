//! Binary entry point: configuration → pool → migrations → HTTP.

use std::time::Duration;

use ofpay_api::{app, AppState, Config};
use sqlx_postgres::PgPoolOptions;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let config = Config::from_env()?;

    let pool = PgPoolOptions::new()
        .max_connections(10)
        .acquire_timeout(Duration::from_secs(5))
        .connect(&config.database_url)
        .await?;

    ofpay_api::db::migrate(&pool).await?;
    ofpay_api::db::bootstrap_admins(&pool, &config.initial_admins).await?;

    // Release unused allowance reserves at expiry + contest window.
    tokio::spawn(ofpay_api::release::run(
        pool.clone(),
        config.contest_window_secs,
    ));

    // Delete expired idempotency records once per hour (`docs/API.md` §3.4).
    tokio::spawn(ofpay_api::idempotency::run_cleanup(pool.clone()));

    // Submit held outbox rows to the notary and settle confirmed payments.
    match config.chain.clone() {
        Some(chain) => {
            tokio::spawn(ofpay_api::chain::run(pool.clone(), chain));
        }
        None => tracing::warn!(
            "chain worker disabled: set BESU_RPC_URL and OFPAY_NOTARY_ADDRESS plus \
             BACKEND_SIGNER_PRIVATE_KEY (dev) or OFPAY_VAULT_ADDR (Vault) to enable settlement"
        ),
    }

    let bind = config.bind.clone();
    let listener = tokio::net::TcpListener::bind(&bind).await?;
    tracing::info!(address = %bind, "ofpay-api listening");

    axum::serve(listener, app(AppState::new(pool, config)))
        .with_graceful_shutdown(shutdown_signal())
        .await?;

    Ok(())
}

async fn shutdown_signal() {
    if let Err(error) = tokio::signal::ctrl_c().await {
        tracing::error!(%error, "could not listen for ctrl-c");
    }
    tracing::info!("shutting down");
}
