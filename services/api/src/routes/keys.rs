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
    /// The chain context every signed payment must carry, so a device can bind
    /// `ofpay_verify_qr`'s `expected_chain_context` to the server instead of a
    /// build-time guess.
    pub chain_context: String,
}

pub async fn issuer_keys(State(state): State<AppState>) -> Response {
    ok(KeysResponse {
        keys: state.config.issuer_keys.clone(),
        chain_context: state.config.chain_context.clone(),
    })
}
