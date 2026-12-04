//! `GET /config/keys` — backend allowance issuer public keys.
//!
//! The mobile build pins the same keys; this endpoint lets a device pick up a
//! rotation without an app release. `key_id` is always computed by the engine.

use axum::extract::State;
use axum::response::Response;
use serde::Serialize;

use crate::config::IssuerKey;
use crate::envelope::ok;
use crate::state::AppState;

#[derive(Debug, Serialize)]
pub struct KeysResponse {
    pub keys: Vec<IssuerKey>,
}

pub async fn issuer_keys(State(state): State<AppState>) -> Response {
    ok(KeysResponse {
        keys: state.config.issuer_keys.clone(),
    })
}
