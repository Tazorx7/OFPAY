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

/// Seeds configured initial app admins. Idempotent: it only inserts when the
/// referenced user exists and has no admin row yet. Existing rows are never
/// modified, so a removed admin is not silently restored; clearing a removal
/// stays an explicit `/admins` action. The admin inserts and their audit events
/// are applied in a single transaction, so a failed run leaves no partial
/// bootstrap state to reconcile.
pub async fn bootstrap_admins(
    pool: &PgPool,
    admins: &[crate::config::InitialAdmin],
) -> Result<(), sqlx_core::Error> {
    let mut transaction = pool.begin().await?;
    for admin in admins {
        let row = if let Some(user_id) = admin.user_id {
            sqlx_core::query::query("SELECT id FROM users WHERE id = $1")
                .bind(user_id)
                .fetch_optional(&mut *transaction)
                .await?
        } else if let Some(phone) = &admin.phone_e164 {
            sqlx_core::query::query("SELECT id FROM users WHERE phone_e164 = $1")
                .bind(phone)
                .fetch_optional(&mut *transaction)
                .await?
        } else {
            continue;
        };
        let Some(row) = row else {
            continue;
        };
        let user_id: uuid::Uuid = sqlx_core::row::Row::try_get(&row, "id")?;
        let github_login = admin.github_login.as_deref();
        let inserted = sqlx_core::query::query(
            "INSERT INTO admins (user_id, github_login, added_by, status) \
             VALUES ($1, $2, NULL, 'active') \
             ON CONFLICT (user_id) DO NOTHING",
        )
        .bind(user_id)
        .bind(github_login)
        .execute(&mut *transaction)
        .await?
        .rows_affected()
            == 1;
        if inserted {
            sqlx_core::query::query(
                "INSERT INTO admin_events (id, target_user, action, actor_user, github_login, detail) \
                 VALUES ($1, $2, 'added', NULL, $3, '{\"source\":\"bootstrap\"}'::jsonb)",
            )
            .bind(uuid::Uuid::new_v4())
            .bind(user_id)
            .bind(github_login)
            .execute(&mut *transaction)
            .await?;
        }
    }
    transaction.commit().await?;
    Ok(())
}
