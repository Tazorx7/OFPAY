//! Shared outbound HTTP client for Vault and Besu JSON-RPC.
//!
//! Both clients must be able to reach an `https://` endpoint with certificate
//! validation, bound connection/read time and response size, and refuse plain
//! HTTP to anything but a loopback address. Building the connector in one
//! place keeps those settings from drifting apart.

use std::time::Duration;

use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Incoming;
use hyper::header::HeaderValue;
use hyper::{Request, StatusCode, Uri};
use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder};
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::client::legacy::Client;
use hyper_util::rt::TokioExecutor;

/// How long a TCP/TLS connection attempt may take.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

/// HTTPS-capable client used by the Vault and Besu integrations.
pub type HttpClient = Client<HttpsConnector<HttpConnector>, Full<Bytes>>;

/// Builds an HTTP/1.1 client that validates TLS certificates against the host
/// trust store (falling back to bundled webpki roots if the native store is
/// unavailable) and gives up on a connection after `connect_timeout`.
pub fn build_client(connect_timeout: Duration) -> Result<HttpClient, String> {
    let mut http = HttpConnector::new();
    http.enforce_http(false);
    http.set_connect_timeout(Some(connect_timeout));
    http.set_nodelay(true);

    let builder = match HttpsConnectorBuilder::new().with_native_roots() {
        Ok(builder) => builder,
        Err(error) => {
            tracing::warn!(%error, "native TLS root store unavailable; using bundled roots");
            HttpsConnectorBuilder::new().with_webpki_roots()
        }
    };
    let connector = builder.https_or_http().enable_http1().wrap_connector(http);
    Ok(Client::builder(TokioExecutor::new()).build(connector))
}

/// Whether `uri` targets loopback (`localhost`, `127.0.0.0/8`, `::1`).
///
/// Plain HTTP is only acceptable on loopback; a remote endpoint must either
/// use HTTPS or be explicitly opted into by the caller.
pub fn is_loopback(uri: &Uri) -> bool {
    let Some(host) = uri.host() else {
        return false;
    };
    let host = host
        .trim()
        .trim_end_matches('.')
        .trim_start_matches('[')
        .trim_end_matches(']');
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    host.parse::<std::net::IpAddr>()
        .is_ok_and(|address| address.is_loopback())
}

/// One request with a deadline, bounded response body, and no redirects.
pub async fn send(
    http: &HttpClient,
    request: Request<Full<Bytes>>,
    timeout: Duration,
    max_response_bytes: usize,
) -> Result<(StatusCode, Bytes), String> {
    let response = tokio::time::timeout(timeout, http.request(request))
        .await
        .map_err(|_| "request timed out".to_owned())?
        .map_err(|error| error.to_string())?;
    let status = response.status();
    let body = collect_limited(response.into_body(), timeout, max_response_bytes).await?;
    Ok((status, body))
}

/// Reads a response body with a deadline and a hard byte cap so a misbehaving
/// or malicious server cannot exhaust memory.
pub async fn collect_limited(
    body: Incoming,
    timeout: Duration,
    limit: usize,
) -> Result<Bytes, String> {
    match tokio::time::timeout(timeout, Limited::new(body, limit).collect()).await {
        Err(_) => Err("response timed out".to_owned()),
        Ok(Err(error)) => {
            if error.is::<http_body_util::LengthLimitError>() {
                Err(format!("response exceeds {limit} bytes"))
            } else {
                Err(error.to_string())
            }
        }
        Ok(Ok(collected)) => Ok(collected.to_bytes()),
    }
}

/// Builds a header value from a secret, used for Vault tokens.
pub fn header_value(raw: &str) -> Result<HeaderValue, String> {
    HeaderValue::from_str(raw).map_err(|_| "header value has invalid characters".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn uri(raw: &str) -> Uri {
        raw.parse().expect("valid test URI")
    }

    #[test]
    fn recognises_loopback_hosts_only() {
        assert!(is_loopback(&uri("http://127.0.0.1:8200")));
        assert!(is_loopback(&uri("http://127.1.2.3:8200")));
        assert!(is_loopback(&uri("http://localhost:8200")));
        assert!(is_loopback(&uri("http://LOCALHOST.:8200")));
        assert!(is_loopback(&uri("http://[::1]:8200")));
        assert!(!is_loopback(&uri("http://vault.example:8200")));
        assert!(!is_loopback(&uri("https://10.0.0.5:8200")));
        assert!(!is_loopback(&uri("http://192.168.1.10:8545")));
    }
}
