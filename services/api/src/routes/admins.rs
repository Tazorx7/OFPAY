//! Application admin management (`docs/API.md` §3.5).
//!
//! The active admin set is stored in `admins`, independent of repository
//! roles. Every add/remove also appends an `admin_events` row; changes take
//! effect immediately because the guard reads the table on each request.

use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::response::Response;
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx_core::row::Row;
use uuid::Uuid;

use crate::admin::AppAdmin;
use crate::envelope::{created, ok};
use crate::error::{ApiError, ErrorCode};
use crate::state::AppState;

use super::json_body;

#[derive(Debug, Deserialize)]
pub struct AddAdminRequest {
    #[serde(default)]
    pub user_id: Option<Uuid>,
    #[serde(default)]
    pub phone_e164: Option<String>,
    #[serde(default)]
    pub github_login: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct AdminResponse {
    pub user_id: Uuid,
    pub phone_e164: String,
    pub github_login: Option<String>,
    pub status: &'static str,
}

#[derive(Debug, Serialize)]
pub struct AdminListResponse {
    pub admins: Vec<AdminResponse>,
}

/// `GET /admins` — active admins and their audit metadata.
pub async fn list(State(state): State<AppState>, _admin: AppAdmin) -> Result<Response, ApiError> {
    let rows = sqlx_core::query::query(
        "SELECT a.user_id, u.phone_e164, a.github_login, a.status \
         FROM admins a JOIN users u ON u.id = a.user_id \
         WHERE a.status = 'active' ORDER BY a.added_at, a.user_id",
    )
    .fetch_all(&state.pool)
    .await
    .map_err(|error| ApiError::from_db(error, "list admins"))?;

    let admins = rows
        .iter()
        .map(|row| -> Result<AdminResponse, ApiError> {
            Ok(AdminResponse {
                user_id: row
                    .try_get("user_id")
                    .map_err(|_| ApiError::internal("could not read an admin row"))?,
                phone_e164: row
                    .try_get("phone_e164")
                    .map_err(|_| ApiError::internal("could not read an admin row"))?,
                github_login: row
                    .try_get("github_login")
                    .map_err(|_| ApiError::internal("could not read an admin row"))?,
                status: "active",
            })
        })
        .collect::<Result<Vec<_>, ApiError>>()?;

    Ok(ok(AdminListResponse { admins }))
}

/// `POST /admins` — add an app admin by user id or phone, idempotently.
pub async fn add(
    State(state): State<AppState>,
    admin: AppAdmin,
    body: Result<Json<AddAdminRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let Json(request) = json_body(body)?;
    if request.user_id.is_some() == request.phone_e164.is_some() {
        return Err(ApiError::new(
            ErrorCode::PayloadMalformed,
            "provide exactly one of user_id or phone_e164",
        ));
    }

    let mut transaction = state
        .pool
        .begin()
        .await
        .map_err(|error| ApiError::from_db(error, "begin add admin"))?;
    // Serialise the active-admin set with concurrent remove/add transactions so
    // the last-admin count and the subsequent mutation cannot interleave.
    sqlx_core::query::query("LOCK TABLE admins IN SHARE ROW EXCLUSIVE MODE")
        .execute(&mut *transaction)
        .await
        .map_err(|error| ApiError::from_db(error, "lock admins for add"))?;

    let target = resolve_user(&mut transaction, &request).await?;
    let row = sqlx_core::query::query(
        "SELECT user_id, status, github_login FROM admins WHERE user_id = $1 FOR UPDATE",
    )
    .bind(target.user_id)
    .fetch_optional(&mut *transaction)
    .await
    .map_err(|error| ApiError::from_db(error, "read admin row"))?;

    let row_status = row
        .as_ref()
        .map(|row| {
            row.try_get::<String, _>("status")
                .map_err(|_| ApiError::internal("could not read the admin row"))
        })
        .transpose()?;
    if row_status.as_deref() == Some("active") {
        let github_login: Option<String> = row
            .as_ref()
            .expect("active row exists")
            .try_get("github_login")
            .map_err(|_| ApiError::internal("could not read the admin row"))?;
        return Ok(ok(AdminResponse {
            user_id: target.user_id,
            phone_e164: target.phone_e164,
            github_login,
            status: "active",
        }));
    }

    let github_login = request
        .github_login
        .as_deref()
        .map(str::trim)
        .filter(|login| !login.is_empty());

    if row.is_some() {
        sqlx_core::query::query(
            "UPDATE admins SET status = 'active', github_login = COALESCE($2, github_login), \
             added_by = $3, added_at = now(), removed_at = NULL \
             WHERE user_id = $1",
        )
        .bind(target.user_id)
        .bind(github_login)
        .bind(admin.user_id)
        .execute(&mut *transaction)
        .await
        .map_err(|error| ApiError::from_db(error, "reactivate admin"))?;
    } else {
        sqlx_core::query::query(
            "INSERT INTO admins (user_id, github_login, added_by, status) \
             VALUES ($1, $2, $3, 'active')",
        )
        .bind(target.user_id)
        .bind(github_login)
        .bind(admin.user_id)
        .execute(&mut *transaction)
        .await
        .map_err(|error| ApiError::from_db(error, "insert admin"))?;
    }

    record_event(
        &mut transaction,
        admin.user_id,
        target.user_id,
        "added",
        github_login,
    )
    .await?;
    let persisted = sqlx_core::query::query("SELECT github_login FROM admins WHERE user_id = $1")
        .bind(target.user_id)
        .fetch_one(&mut *transaction)
        .await
        .map_err(|error| ApiError::from_db(error, "read added admin row"))?;
    let persisted_github_login: Option<String> = persisted
        .try_get("github_login")
        .map_err(|_| ApiError::internal("could not read the admin row"))?;
    transaction
        .commit()
        .await
        .map_err(|error| ApiError::from_db(error, "commit add admin"))?;

    Ok(created(AdminResponse {
        user_id: target.user_id,
        phone_e164: target.phone_e164,
        github_login: persisted_github_login,
        status: "active",
    }))
}

/// `DELETE /admins/{user_id}` — remove an admin, refusing to remove the last one.
pub async fn remove(
    State(state): State<AppState>,
    admin: AppAdmin,
    Path(raw_user_id): Path<String>,
) -> Result<Response, ApiError> {
    let target = Uuid::parse_str(raw_user_id.trim()).map_err(|_| {
        ApiError::new(ErrorCode::PayloadMalformed, "user_id must be a UUID")
            .with_details(json!({ "field": "user_id" }))
    })?;

    let mut transaction = state
        .pool
        .begin()
        .await
        .map_err(|error| ApiError::from_db(error, "begin remove admin"))?;
    // Serialise the active-admin set: two concurrent removals must not both
    // count two active admins and then remove the last two.
    sqlx_core::query::query("LOCK TABLE admins IN SHARE ROW EXCLUSIVE MODE")
        .execute(&mut *transaction)
        .await
        .map_err(|error| ApiError::from_db(error, "lock admins for remove"))?;

    let row = sqlx_core::query::query(
        "SELECT phone_e164, admins.status, admins.github_login FROM admins \
         JOIN users ON users.id = admins.user_id \
         WHERE admins.user_id = $1 FOR UPDATE OF admins",
    )
    .bind(target)
    .fetch_optional(&mut *transaction)
    .await
    .map_err(|error| ApiError::from_db(error, "read admin row"))?;

    let Some(row) = row else {
        return Err(ApiError::new(
            ErrorCode::NotFound,
            "user is not an application admin",
        ));
    };
    let status: String = row
        .try_get("status")
        .map_err(|_| ApiError::internal("could not read the admin row"))?;
    if status != "active" {
        return Err(ApiError::new(
            ErrorCode::NotFound,
            "user is not an active application admin",
        ));
    }

    let active: i64 =
        sqlx_core::query::query("SELECT count(*) AS n FROM admins WHERE status = 'active'")
            .fetch_one(&mut *transaction)
            .await
            .map_err(|error| ApiError::from_db(error, "count active admins"))?
            .try_get("n")
            .map_err(|_| ApiError::internal("could not count active admins"))?;
    if active <= 1 {
        return Err(ApiError::new(
            ErrorCode::Conflict,
            "cannot remove the last application admin",
        ));
    }

    sqlx_core::query::query(
        "UPDATE admins SET status = 'removed', removed_at = now() WHERE user_id = $1",
    )
    .bind(target)
    .execute(&mut *transaction)
    .await
    .map_err(|error| ApiError::from_db(error, "remove admin"))?;

    record_event(&mut transaction, admin.user_id, target, "removed", None).await?;
    transaction
        .commit()
        .await
        .map_err(|error| ApiError::from_db(error, "commit remove admin"))?;

    Ok(ok(AdminResponse {
        user_id: target,
        phone_e164: row
            .try_get("phone_e164")
            .map_err(|_| ApiError::internal("could not read the admin row"))?,
        github_login: row
            .try_get("github_login")
            .map_err(|_| ApiError::internal("could not read the admin row"))?,
        status: "removed",
    }))
}

struct AdminTarget {
    user_id: Uuid,
    phone_e164: String,
}

async fn resolve_user(
    conn: &mut sqlx_postgres::PgConnection,
    request: &AddAdminRequest,
) -> Result<AdminTarget, ApiError> {
    let value = if let Some(user_id) = request.user_id {
        user_id.to_string()
    } else {
        request.phone_e164.clone().expect("validated")
    };
    let query = if request.user_id.is_some() {
        "SELECT id, phone_e164 FROM users WHERE id = $1::uuid"
    } else {
        "SELECT id, phone_e164 FROM users WHERE phone_e164 = $1"
    };
    let row = sqlx_core::query::query(query)
        .bind(value)
        .fetch_optional(conn)
        .await
        .map_err(|error| ApiError::from_db(error, "resolve admin user"))?;

    let Some(row) = row else {
        return Err(ApiError::new(
            ErrorCode::NotFound,
            "no user matches that user_id or phone_e164",
        ));
    };
    Ok(AdminTarget {
        user_id: row
            .try_get("id")
            .map_err(|_| ApiError::internal("could not read the user"))?,
        phone_e164: row
            .try_get("phone_e164")
            .map_err(|_| ApiError::internal("could not read the user"))?,
    })
}

async fn record_event(
    conn: &mut sqlx_postgres::PgConnection,
    actor: Uuid,
    target: Uuid,
    action: &'static str,
    github_login: Option<&str>,
) -> Result<(), ApiError> {
    sqlx_core::query::query(
        "INSERT INTO admin_events (id, target_user, action, actor_user, github_login) \
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(Uuid::new_v4())
    .bind(target)
    .bind(action)
    .bind(actor)
    .bind(github_login)
    .execute(conn)
    .await
    .map_err(|error| ApiError::from_db(error, "append admin event"))?;
    Ok(())
}
