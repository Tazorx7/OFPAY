//! Database pool helpers and migrations.
//!
//! Migrations are loaded at runtime (not embedded with a macro) so the service
//! and the CI `migrations` job apply exactly the same files, and so the build
//! does not pull every sqlx driver.

use std::path::Path;

use sqlx_core::migrate::{MigrateError, Migrator};
use sqlx_postgres::PgPool;

/// Path to the checked-in migrations, resolved from the crate at compile time.
pub const MIGRATIONS_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../database/migrations");

/// Applies every pending migration from [`MIGRATIONS_DIR`].
pub async fn migrate(pool: &PgPool) -> Result<(), MigrateError> {
    let migrator = Migrator::new(Path::new(MIGRATIONS_DIR)).await?;
    migrator.run(pool).await?;
    Ok(())
}
