//! Binary entry point: configuration → pool → migrations → HTTP.

use std::time::Duration;

use ofpay_api::{app, AppState, Config};
use sqlx_postgres::PgPoolOptions;
use tokio::sync::watch;
use tracing_subscriber::EnvFilter;

/// How long shutdown waits for background workers to finish their current pass.
const WORKER_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(15);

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

    // One watch channel fans out SIGINT/SIGTERM to every background worker and
    // lets the HTTP server drain in-flight requests before the process exits.
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let mut workers = Vec::new();

    // Release unused allowance reserves at expiry + contest window.
    workers.push(tokio::spawn(ofpay_api::release::run(
        pool.clone(),
        config.contest_window_secs,
        shutdown_rx.clone(),
    )));

    // Delete expired idempotency records once per hour (`docs/API.md` §3.4).
    workers.push(tokio::spawn(ofpay_api::idempotency::run_cleanup(
        pool.clone(),
        shutdown_rx.clone(),
    )));

    // Delete expired sessions and device challenges once per hour.
    workers.push(tokio::spawn(ofpay_api::cleanup::run(
        pool.clone(),
        shutdown_rx.clone(),
    )));

    // Submit held outbox rows to the notary and settle confirmed payments.
    match config.chain.clone() {
        Some(chain) => {
            workers.push(tokio::spawn(ofpay_api::chain::run(
                pool.clone(),
                chain,
                shutdown_rx.clone(),
            )));
        }
        None => tracing::warn!(
            "chain worker disabled: set BESU_RPC_URL and OFPAY_NOTARY_ADDRESS plus \
             BACKEND_SIGNER_PRIVATE_KEY (dev) or OFPAY_VAULT_ADDR (Vault) to enable settlement"
        ),
    }

    let bind = config.bind.clone();
    let listener = tokio::net::TcpListener::bind(&bind).await?;
    tracing::info!(address = %bind, "ofpay-api listening");

    let signal_tx = shutdown_tx.clone();
    let server = axum::serve(listener, app(AppState::new(pool, config))).with_graceful_shutdown(
        async move {
            wait_for_shutdown_signal().await;
            let _ = signal_tx.send(true);
        },
    );
    let server_result = server.await;

    // Even if the server stopped for another reason, stop the workers and wait
    // for their current pass to finish before dropping the pool.
    let _ = shutdown_tx.send(true);
    for worker in workers {
        match tokio::time::timeout(WORKER_SHUTDOWN_TIMEOUT, worker).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => tracing::error!(%error, "background worker task failed"),
            Err(_) => tracing::warn!("background worker did not stop before shutdown deadline"),
        }
    }
    server_result?;

    Ok(())
}

async fn wait_for_shutdown_signal() {
    let ctrl_c = async {
        if let Err(error) = tokio::signal::ctrl_c().await {
            tracing::error!(%error, "could not listen for ctrl-c");
            std::future::pending::<()>().await;
        }
    };

    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(error) => {
                tracing::error!(%error, "could not listen for SIGTERM");
                std::future::pending::<()>().await;
            }
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
    }
    tracing::info!("shutdown signal received");
}
