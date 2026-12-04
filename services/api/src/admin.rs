//! Application admin guard and bootstrap.
//!
//! Repository collaborators and application admins are separate: the latter
//! live in the `admins` table and are checked on every admin-only route. The
//! guard extracts a normal session first, then requires an active admin row.

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use uuid::Uuid;

use crate::auth::AuthenticatedUser;
use crate::error::{ApiError, ErrorCode};
use crate::state::AppState;

#[derive(Debug, Clone, Copy)]
pub struct AppAdmin {
    pub user_id: Uuid,
}

impl FromRequestParts<AppState> for AppAdmin {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let user = AuthenticatedUser::from_request_parts(parts, state).await?;
        let row = sqlx_core::query::query(
            "SELECT 1 FROM admins WHERE user_id = $1 AND status = 'active'",
        )
        .bind(user.user_id)
        .fetch_optional(&state.pool)
        .await
        .map_err(|error| ApiError::from_db(error, "check app admin"))?;

        if row.is_none() {
            return Err(ApiError::new(
                ErrorCode::Forbidden,
                "application admin access is required",
            ));
        }
        Ok(Self {
            user_id: user.user_id,
        })
    }
}
