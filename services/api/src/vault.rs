//! HashiCorp Vault KV read for the backend signer key.
//!
//! The backend signer is the only account the notary accepts
//! `registerTransaction` calls from, so its key is the most valuable secret in
//! the deployment. Instead of exporting it as `BACKEND_SIGNER_PRIVATE_KEY`, a
//! deployment can store it in Vault and let the worker fetch it once at
//! startup: the value never lives in the environment, a compose file or the
//! repository, access is governed by a Vault policy, and every read lands in
//! Vault's audit device.
//!
//! The scope is deliberately narrow: one KV read (v1 or v2 layout), with
//! either a token or an AppRole login. Vault's Transit engine is not used
//! because it cannot sign secp256k1, so the key is necessarily present in
//! process memory while the worker signs; it is zeroed on drop and that is the
//! documented limit of this control (`docs/threat-model.md`).
//!
//! Transport uses HTTPS with certificate validation. Plain HTTP is only allowed
//! to loopback (a local Vault or Vault Agent sidecar) unless the operator sets
//! `OFPAY_VAULT_ALLOW_INSECURE_HTTP=true` for a remote host. Requests have a
//! connect/read deadline and responses are capped in size.

use std::time::Duration;

use bytes::Bytes;
use http_body_util::Full;
use hyper::header::HeaderValue;
use hyper::{Method, Request, StatusCode, Uri};
use serde_json::{json, Value};
use zeroize::Zeroizing;

use crate::config::VaultSignerConfig;

/// A hung Vault must not hang worker startup forever.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

/// Vault secrets and errors are small JSON payloads; anything larger is
/// refused rather than buffered without bound.
const MAX_RESPONSE_BYTES: usize = 64 * 1024;

type HttpClient = crate::transport::HttpClient;

#[derive(Debug, thiserror::Error)]
pub enum VaultError {
    #[error("vault configuration is invalid: {0}")]
    Config(String),
    #[error("vault request failed: {0}")]
    Transport(String),
    #[error("vault returned HTTP {status}: {body}")]
    Status { status: u16, body: String },
    #[error("vault response is not the expected JSON: {0}")]
    Decode(String),
    #[error("vault secret has no string field `{field}`")]
    MissingField { field: String },
    #[error("vault signer key is invalid: {0}")]
    InvalidKey(String),
}

impl VaultError {
    /// Whether retrying later can succeed. A 5xx, 408 or 429 is transient; a
    /// rejected token, a wrong path or a malformed secret is not.
    pub fn is_terminal(&self) -> bool {
        match self {
            Self::Transport(_) => false,
            Self::Status { status, .. } => !matches!(*status, 408 | 429 | 500..=599),
            Self::Config(_) | Self::Decode(_) | Self::MissingField { .. } | Self::InvalidKey(_) => {
                true
            }
        }
    }
}

/// Reads the backend signer key from Vault and returns its 32 bytes.
///
/// The caller owns the zeroizing buffer; Vault remains the system of record.
pub async fn load_signer(config: &VaultSignerConfig) -> Result<Zeroizing<[u8; 32]>, VaultError> {
    let base = config.addr.trim().trim_end_matches('/');
    validate_endpoint(base, config.allow_insecure_http)?;
    let http =
        crate::transport::build_client(crate::transport::CONNECT_TIMEOUT).map_err(|error| {
            VaultError::Config(format!("could not initialise Vault HTTP client: {error}"))
        })?;
    let token = token(&http, base, config).await?;

    let path = config.path.trim().trim_start_matches('/');
    let path = path.strip_prefix("v1/").unwrap_or(path);
    let uri: Uri = format!("{base}/v1/{path}").parse().map_err(|_| {
        VaultError::Config(format!(
            "OFPAY_VAULT_SIGNER_PATH is not a valid Vault path: {}",
            config.path
        ))
    })?;

    let request = Request::builder()
        .method(Method::GET)
        .uri(uri)
        .header("x-vault-token", header_value(token.as_str())?)
        .header("x-vault-request", "true")
        .body(Full::new(Bytes::new()))
        .map_err(|error| VaultError::Config(error.to_string()))?;

    let (status, body) = send(&http, request).await?;
    if status != StatusCode::OK {
        return Err(VaultError::Status {
            status: status.as_u16(),
            body: preview(&body),
        });
    }

    let value: Value =
        serde_json::from_slice(&body).map_err(|error| VaultError::Decode(error.to_string()))?;
    let raw = secret_field(&value, &config.field).ok_or_else(|| VaultError::MissingField {
        field: config.field.clone(),
    })?;
    parse_key(raw)
}

/// Validates `OFPAY_VAULT_ADDR`: HTTPS anywhere, plain HTTP only on loopback
/// or with the explicit insecure opt-in.
fn validate_endpoint(base: &str, allow_insecure_http: bool) -> Result<(), VaultError> {
    let uri: Uri = base
        .parse()
        .map_err(|_| VaultError::Config("OFPAY_VAULT_ADDR is not a valid URL".to_owned()))?;
    if uri.authority().is_none() || uri.host().is_none() {
        return Err(VaultError::Config(
            "OFPAY_VAULT_ADDR must be an absolute URL with a host".to_owned(),
        ));
    }
    match uri.scheme_str() {
        Some("https") => Ok(()),
        Some("http") if crate::transport::is_loopback(&uri) || allow_insecure_http => Ok(()),
        Some("http") => Err(VaultError::Config(
            "OFPAY_VAULT_ADDR must use https:// or loopback http://; set \
             OFPAY_VAULT_ALLOW_INSECURE_HTTP=true to opt in to plaintext HTTP to a remote Vault"
                .to_owned(),
        )),
        _ => Err(VaultError::Config(
            "OFPAY_VAULT_ADDR must be an http:// or https:// URL".to_owned(),
        )),
    }
}

/// Resolves the Vault token from the token itself or an AppRole login.
async fn token(
    http: &HttpClient,
    base: &str,
    config: &VaultSignerConfig,
) -> Result<Zeroizing<String>, VaultError> {
    if let Some(token) = &config.token {
        return Ok(token.clone());
    }

    let (Some(role_id), Some(secret_id)) = (&config.role_id, &config.secret_id) else {
        return Err(VaultError::Config(
            "vault auth is incomplete: set OFPAY_VAULT_TOKEN (or OFPAY_VAULT_TOKEN_FILE), \
             or both OFPAY_VAULT_ROLE_ID and OFPAY_VAULT_SECRET_ID"
                .to_owned(),
        ));
    };

    let payload = json!({ "role_id": role_id, "secret_id": secret_id.as_str() }).to_string();
    let uri: Uri = format!("{base}/v1/auth/approle/login")
        .parse()
        .map_err(|_| VaultError::Config("OFPAY_VAULT_ADDR cannot form the login URL".to_owned()))?;
    let request = Request::builder()
        .method(Method::POST)
        .uri(uri)
        .header("content-type", "application/json")
        .header("x-vault-request", "true")
        .body(Full::new(Bytes::from(payload)))
        .map_err(|error| VaultError::Config(error.to_string()))?;

    let (status, body) = send(http, request).await?;
    if status != StatusCode::OK {
        return Err(VaultError::Status {
            status: status.as_u16(),
            body: preview(&body),
        });
    }

    let value: Value =
        serde_json::from_slice(&body).map_err(|error| VaultError::Decode(error.to_string()))?;
    let token = value
        .pointer("/auth/client_token")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            VaultError::Decode("approle login returned no auth.client_token".to_owned())
        })?;
    Ok(Zeroizing::new(token.to_owned()))
}

/// Sends one request with a deadline and response-size cap.
async fn send(
    http: &HttpClient,
    request: Request<Full<Bytes>>,
) -> Result<(StatusCode, Bytes), VaultError> {
    crate::transport::send(http, request, REQUEST_TIMEOUT, MAX_RESPONSE_BYTES)
        .await
        .map_err(VaultError::Transport)
}

/// Pulls `field` out of a KV v1 (`data.field`) or KV v2 (`data.data.field`)
/// response, so the mount version does not have to be configured.
fn secret_field<'a>(value: &'a Value, field: &str) -> Option<&'a str> {
    let data = value.get("data")?;
    let inner = data
        .get("data")
        .filter(|value| value.is_object())
        .unwrap_or(data);
    inner.get(field)?.as_str()
}

fn parse_key(raw: &str) -> Result<Zeroizing<[u8; 32]>, VaultError> {
    let raw = raw.trim();
    let raw = raw
        .strip_prefix("0x")
        .or_else(|| raw.strip_prefix("0X"))
        .unwrap_or(raw);
    let bytes = Zeroizing::new(
        hex::decode(raw).map_err(|_| VaultError::InvalidKey("value is not hex".to_owned()))?,
    );
    let key: [u8; 32] = bytes
        .as_slice()
        .try_into()
        .map_err(|_| VaultError::InvalidKey("value is not 32 bytes".to_owned()))?;
    Ok(Zeroizing::new(key))
}

fn header_value(raw: &str) -> Result<HeaderValue, VaultError> {
    HeaderValue::from_str(raw).map_err(|_| {
        VaultError::Config("the Vault token contains characters a header cannot carry".to_owned())
    })
}

/// A bounded, lossy body preview so an error message never dumps a secret.
fn preview(body: &Bytes) -> String {
    let text = String::from_utf8_lossy(body);
    let text = text.trim();
    if text.chars().count() > 200 {
        let head: String = text.chars().take(200).collect();
        format!("{head}…")
    } else if text.is_empty() {
        "<empty>".to_owned()
    } else {
        text.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use axum::http::HeaderMap;
    use axum::routing::{get, post};
    use axum::{Json, Router};

    use super::*;
    use crate::config::DEFAULT_VAULT_SIGNER_PATH;

    /// Hardhat account #1: a valid secp256k1 key, never used for anything real.
    const KEY_HEX: &str = "59c6995e998f97a5a0044966f0945389dc9e86dae88c7a8412f4603b6b78690d";

    fn config(addr: String, token: Option<&str>) -> VaultSignerConfig {
        VaultSignerConfig {
            addr,
            token: token.map(|value| Zeroizing::new(value.to_owned())),
            role_id: None,
            secret_id: None,
            path: DEFAULT_VAULT_SIGNER_PATH.to_owned(),
            field: "private_key".to_owned(),
            allow_insecure_http: false,
        }
    }

    /// Serves `router` on an ephemeral loopback port for the length of the test.
    async fn serve(router: Router) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind test listener");
        let addr = listener.local_addr().expect("listener address");
        tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        format!("http://{addr}")
    }

    fn authorized(headers: &HeaderMap, expected: &str) -> bool {
        headers
            .get("x-vault-token")
            .and_then(|value| value.to_str().ok())
            == Some(expected)
    }

    fn denied() -> (StatusCode, Json<Value>) {
        (
            StatusCode::FORBIDDEN,
            Json(json!({ "errors": ["permission denied"] })),
        )
    }

    #[tokio::test]
    async fn reads_a_kv_v2_secret_with_a_token() {
        async fn handler(headers: HeaderMap) -> (StatusCode, Json<Value>) {
            if !authorized(&headers, "s.test-token") {
                return denied();
            }
            (
                StatusCode::OK,
                Json(json!({ "data": { "data": { "private_key": format!("0x{KEY_HEX}") } } })),
            )
        }

        let addr =
            serve(Router::new().route("/v1/secret/data/ofpay/backend-signer", get(handler))).await;
        let key = load_signer(&config(addr, Some("s.test-token")))
            .await
            .expect("key read");

        assert_eq!(hex::encode(key.as_ref()), KEY_HEX);
    }

    #[tokio::test]
    async fn reads_a_kv_v1_secret() {
        async fn handler() -> (StatusCode, Json<Value>) {
            (
                StatusCode::OK,
                Json(json!({ "data": { "private_key": KEY_HEX } })),
            )
        }

        let addr = serve(Router::new().route("/v1/secret/ofpay/signer", get(handler))).await;
        let mut config = config(addr, Some("s.test-token"));
        config.path = "/v1/secret/ofpay/signer".to_owned();

        let key = load_signer(&config).await.expect("key read");
        assert_eq!(hex::encode(key.as_ref()), KEY_HEX);
    }

    #[tokio::test]
    async fn logs_in_with_approle_and_uses_the_issued_token() {
        async fn login(Json(body): Json<Value>) -> (StatusCode, Json<Value>) {
            if body["role_id"] == "role" && body["secret_id"] == "secret" {
                return (
                    StatusCode::OK,
                    Json(json!({ "auth": { "client_token": "s.approle" } })),
                );
            }
            denied()
        }

        async fn secret(headers: HeaderMap) -> (StatusCode, Json<Value>) {
            if !authorized(&headers, "s.approle") {
                return denied();
            }
            (
                StatusCode::OK,
                Json(json!({ "data": { "data": { "private_key": KEY_HEX } } })),
            )
        }

        let addr = serve(
            Router::new()
                .route("/v1/auth/approle/login", post(login))
                .route("/v1/secret/data/ofpay/backend-signer", get(secret)),
        )
        .await;
        let mut config = config(addr, None);
        config.role_id = Some("role".to_owned());
        config.secret_id = Some(Zeroizing::new("secret".to_owned()));

        let key = load_signer(&config).await.expect("key read");
        assert_eq!(hex::encode(key.as_ref()), KEY_HEX);
    }

    #[tokio::test]
    async fn a_rejected_token_is_terminal_and_a_server_error_is_not() {
        async fn forbidden() -> (StatusCode, Json<Value>) {
            denied()
        }
        async fn unavailable() -> (StatusCode, Json<Value>) {
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({ "errors": ["sealed"] })),
            )
        }

        let forbidden_addr =
            serve(Router::new().route("/v1/secret/data/ofpay/backend-signer", get(forbidden)))
                .await;
        let error = load_signer(&config(forbidden_addr, Some("s.bad")))
            .await
            .expect_err("403 rejected");
        assert!(error.is_terminal(), "{error}");

        let sealed_addr =
            serve(Router::new().route("/v1/secret/data/ofpay/backend-signer", get(unavailable)))
                .await;
        let error = load_signer(&config(sealed_addr, Some("s.good")))
            .await
            .expect_err("503 retryable");
        assert!(!error.is_terminal(), "{error}");
    }

    #[tokio::test]
    async fn missing_or_malformed_fields_are_explicit() {
        async fn wrong_shape() -> (StatusCode, Json<Value>) {
            (
                StatusCode::OK,
                Json(json!({ "data": { "data": { "other": "x" } } })),
            )
        }
        async fn short_key() -> (StatusCode, Json<Value>) {
            (
                StatusCode::OK,
                Json(json!({ "data": { "data": { "private_key": "abcd" } } })),
            )
        }

        let addr =
            serve(Router::new().route("/v1/secret/data/ofpay/backend-signer", get(wrong_shape)))
                .await;
        let error = load_signer(&config(addr, Some("s.t")))
            .await
            .expect_err("missing field");
        assert!(matches!(error, VaultError::MissingField { .. }));

        let addr =
            serve(Router::new().route("/v1/secret/data/ofpay/backend-signer", get(short_key)))
                .await;
        let error = load_signer(&config(addr, Some("s.t")))
            .await
            .expect_err("short key");
        assert!(matches!(error, VaultError::InvalidKey(_)));
    }

    #[tokio::test]
    async fn remote_http_is_refused_unless_explicitly_opted_in() {
        let error = load_signer(&config("http://vault.example:8200".to_owned(), Some("s.t")))
            .await
            .expect_err("remote plaintext vault");
        assert!(matches!(error, VaultError::Config(_)), "{error}");
        assert!(
            error
                .to_string()
                .contains("OFPAY_VAULT_ALLOW_INSECURE_HTTP"),
            "{error}"
        );

        assert!(validate_endpoint("http://vault.example:8200", true).is_ok());
        assert!(validate_endpoint("http://127.0.0.1:8200", false).is_ok());
        assert!(validate_endpoint("http://[::1]:8200", false).is_ok());
        assert!(validate_endpoint("https://vault.example:8200", false).is_ok());
        assert!(validate_endpoint("http://vault.example:8200", false).is_err());

        let bad_scheme = load_signer(&config("ftp://127.0.0.1:8200".to_owned(), Some("s.t")))
            .await
            .expect_err("bad scheme");
        assert!(matches!(bad_scheme, VaultError::Config(_)), "{bad_scheme}");

        let missing_host = load_signer(&config("https://".to_owned(), Some("s.t")))
            .await
            .expect_err("missing host");
        assert!(
            matches!(missing_host, VaultError::Config(_)),
            "{missing_host}"
        );
    }

    #[tokio::test]
    async fn oversized_responses_are_refused() {
        async fn huge() -> String {
            "x".repeat(MAX_RESPONSE_BYTES + 1)
        }
        let addr =
            serve(Router::new().route("/v1/secret/data/ofpay/backend-signer", get(huge))).await;
        let error = load_signer(&config(addr, Some("s.t")))
            .await
            .expect_err("oversized response");
        assert!(matches!(error, VaultError::Transport(_)), "{error}");
        assert!(error.to_string().contains("exceeds"), "{error}");
    }
}
