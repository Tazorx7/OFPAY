//! Server configuration from the environment.
//!
//! Caps are locked in `docs/API.md` §4; the values here are the defaults the
//! demo runs with and can be overridden for tests.

use std::env;

use base64::engine::general_purpose::{STANDARD, URL_SAFE, URL_SAFE_NO_PAD};
use base64::Engine as _;
use payment_engine::key_id;
use serde::Serialize;
use uuid::Uuid;
use zeroize::Zeroizing;

pub const DEFAULT_ALLOWANCE_CAP_MINOR: u64 = 10_000;
pub const DEFAULT_WALLET_SEED_MINOR: u64 = 500_000;
pub const DEFAULT_CONTEST_WINDOW_SECS: i64 = 300;
pub const DEFAULT_SESSION_TTL_SECS: i64 = 24 * 60 * 60;
pub const DEFAULT_CHALLENGE_TTL_SECS: i64 = 5 * 60;
pub const DEFAULT_ALLOWANCE_TTL_SECS: i64 = 30 * 60;
pub const DEFAULT_BIND: &str = "127.0.0.1:8080";
/// Network id embedded in every signed payment; the server rejects other chains.
pub const DEFAULT_CHAIN_CONTEXT: &str = "ofpay-devnet";
/// Maximum number of items accepted by one `POST /transactions/sync` batch.
pub const DEFAULT_MAX_SYNC_BATCH: usize = 100;
/// QBFT gives immediate finality, so one inclusion block is enough by default.
pub const DEFAULT_CHAIN_CONFIRMATIONS: u64 = 1;
/// Gas limit used for a `registerTransaction(bytes32)` call.
pub const DEFAULT_CHAIN_GAS_LIMIT: u64 = 100_000;
/// How often the DB↔chain integrity audit runs. `0` disables the timer; the
/// admin endpoint still runs it on demand.
pub const DEFAULT_CHAIN_AUDIT_INTERVAL_SECS: u64 = 300;
/// How often the worker anchors an audit checkpoint on-chain. `0` disables
/// anchoring; the DB↔chain audit still runs.
pub const DEFAULT_CHAIN_CHECKPOINT_INTERVAL_SECS: u64 = 900;
/// Default Vault path for the backend signer key (KV v2 API path).
pub const DEFAULT_VAULT_SIGNER_PATH: &str = "secret/data/ofpay/backend-signer";
/// Default field inside the Vault secret that holds the 32-byte hex key.
pub const DEFAULT_VAULT_SIGNER_FIELD: &str = "private_key";

/// An allowance issuer key exposed by `GET /config/keys`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct IssuerKey {
    /// Lower-case hex of `payment_engine::key_id(public_key)`.
    pub key_id: String,
    /// Base64 (standard, padded) Ed25519 public key.
    pub public_key_b64: String,
    pub algorithm: &'static str,
}

/// The backend's Ed25519 signing seed. Never logged: the custom `Debug` is
/// redacted and the bytes are zeroed on drop.
#[derive(Clone)]
pub struct IssuerSeed(Zeroizing<[u8; 32]>);

impl IssuerSeed {
    pub fn from_seed(seed: [u8; 32]) -> Self {
        Self(Zeroizing::new(seed))
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl std::fmt::Debug for IssuerSeed {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("IssuerSeed(redacted)")
    }
}

/// One entry of `OFPAY_INITIAL_ADMINS`. The API has no GitHub identity, so the
/// initial named admins are matched to app users by phone number or user id;
/// `github_login` is recorded for audit when provided.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InitialAdmin {
    pub user_id: Option<Uuid>,
    pub phone_e164: Option<String>,
    pub github_login: Option<String>,
}

/// Where the backend signer key comes from.
///
/// `Inline` is the local-dev escape hatch (`BACKEND_SIGNER_PRIVATE_KEY`, 32-byte
/// hex). `Vault` keeps the key in a Vault KV secret and fetches it at startup;
/// the private key never appears in the process environment. Both variants are
/// redacted from `Debug` and the loaded key is zeroed on drop.
#[derive(Clone)]
pub enum SignerKeySource {
    Inline(Zeroizing<[u8; 32]>),
    Vault(VaultSignerConfig),
}

impl std::fmt::Debug for SignerKeySource {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Inline(_) => formatter.write_str("SignerKeySource::Inline(redacted)"),
            Self::Vault(config) => formatter
                .debug_tuple("SignerKeySource::Vault")
                .field(config)
                .finish(),
        }
    }
}

/// HashiCorp Vault KV signer settings. Authentication is either a token or
/// AppRole role/secret; the key is read from `path` (KV v2 or v1) under `field`.
#[derive(Clone)]
pub struct VaultSignerConfig {
    pub addr: String,
    pub token: Option<Zeroizing<String>>,
    pub role_id: Option<String>,
    pub secret_id: Option<Zeroizing<String>>,
    pub path: String,
    pub field: String,
    /// Explicit opt-in for plaintext HTTP to a non-loopback Vault host. HTTPS
    /// and loopback HTTP need no opt-in.
    pub allow_insecure_http: bool,
}

impl std::fmt::Debug for VaultSignerConfig {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("VaultSignerConfig")
            .field("addr", &self.addr)
            .field("token", &self.token.as_ref().map(|_| "redacted"))
            .field("role_id", &self.role_id)
            .field("secret_id", &self.secret_id.as_ref().map(|_| "redacted"))
            .field("path", &self.path)
            .field("field", &self.field)
            .field("allow_insecure_http", &self.allow_insecure_http)
            .finish()
    }
}

/// Chain worker settings. The signer key is redacted from `Debug` and zeroed
/// on drop; only its matching `BACKEND_SIGNER_ADDRESS` is public.
#[derive(Clone)]
pub struct ChainConfig {
    pub rpc_url: String,
    pub notary: [u8; 20],
    pub signer: SignerKeySource,
    /// Optional expected signer address; a Vault/misconfigured key that does
    /// not match is rejected before the worker starts.
    pub expected_signer: Option<[u8; 20]>,
    pub confirmations: u64,
    pub gas_limit: u64,
    /// Seconds between DB↔chain audits inside the worker; `0` disables them.
    pub audit_interval_secs: u64,
    /// Seconds between on-chain audit checkpoints; `0` disables anchoring.
    pub checkpoint_interval_secs: u64,
}

impl std::fmt::Debug for ChainConfig {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ChainConfig")
            .field("rpc_url", &self.rpc_url)
            .field("notary", &format_args!("0x{}", hex_lower(&self.notary)))
            .field("signer", &self.signer)
            .field(
                "expected_signer",
                &self
                    .expected_signer
                    .map(|address| format!("0x{}", hex_lower(&address))),
            )
            .field("confirmations", &self.confirmations)
            .field("gas_limit", &self.gas_limit)
            .field("audit_interval_secs", &self.audit_interval_secs)
            .field("checkpoint_interval_secs", &self.checkpoint_interval_secs)
            .finish()
    }
}

#[derive(Debug, Clone)]
pub struct Config {
    pub bind: String,
    pub database_url: String,
    pub allowance_cap_minor: u64,
    pub wallet_seed_minor: u64,
    pub contest_window_secs: i64,
    pub session_ttl_secs: i64,
    pub challenge_ttl_secs: i64,
    pub allowance_ttl_secs: i64,
    pub issuer_seed: Option<IssuerSeed>,
    pub issuer_keys: Vec<IssuerKey>,
    pub chain_context: String,
    pub max_sync_batch: usize,
    pub initial_admins: Vec<InitialAdmin>,
    /// Present only when the Besu RPC endpoint, the notary address and a
    /// backend signer (inline key or Vault) are configured. Without it the
    /// chain worker stays off.
    pub chain: Option<ChainConfig>,
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("{0} must be set")]
    Missing(&'static str),
    #[error("{0} is not a valid number")]
    InvalidNumber(&'static str),
    #[error("{name} must be greater than zero")]
    NotPositive { name: &'static str },
    #[error("OFPAY_ISSUER_KEYS contains an invalid entry: {0}")]
    InvalidIssuerKey(String),
    #[error("OFPAY_ISSUER_SEED is invalid: {0}")]
    InvalidIssuerSeed(String),
    #[error("OFPAY_INITIAL_ADMINS contains an invalid entry: {0}")]
    InvalidInitialAdmin(String),
    #[error("chain configuration is invalid: {0}")]
    InvalidChain(String),
}

impl Config {
    /// Reads the environment. `DATABASE_URL` is required; everything else has a
    /// documented default.
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_lookup(|name| env::var(name).ok())
    }

    /// Same as [`Config::from_env`] but with an injectable lookup, so the
    /// parsing rules are unit-testable without touching process globals.
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Result<Self, ConfigError> {
        let database_url = lookup("DATABASE_URL").ok_or(ConfigError::Missing("DATABASE_URL"))?;
        if database_url.trim().is_empty() {
            return Err(ConfigError::Missing("DATABASE_URL"));
        }

        let bind = lookup("OFPAY_BIND").unwrap_or_else(|| DEFAULT_BIND.to_owned());
        let allowance_cap_minor = number(
            lookup("OFPAY_ALLOWANCE_CAP_MINOR"),
            "OFPAY_ALLOWANCE_CAP_MINOR",
            DEFAULT_ALLOWANCE_CAP_MINOR,
        )?;
        if allowance_cap_minor == 0 {
            return Err(ConfigError::NotPositive {
                name: "OFPAY_ALLOWANCE_CAP_MINOR",
            });
        }
        let wallet_seed_minor = number(
            lookup("OFPAY_WALLET_SEED_MINOR"),
            "OFPAY_WALLET_SEED_MINOR",
            DEFAULT_WALLET_SEED_MINOR,
        )?;
        let contest_window_secs = number(
            lookup("OFPAY_CONTEST_WINDOW_SECS"),
            "OFPAY_CONTEST_WINDOW_SECS",
            DEFAULT_CONTEST_WINDOW_SECS,
        )?;
        let session_ttl_secs = number(
            lookup("OFPAY_SESSION_TTL_SECS"),
            "OFPAY_SESSION_TTL_SECS",
            DEFAULT_SESSION_TTL_SECS,
        )?;
        if session_ttl_secs <= 0 {
            return Err(ConfigError::NotPositive {
                name: "OFPAY_SESSION_TTL_SECS",
            });
        }
        let challenge_ttl_secs = number(
            lookup("OFPAY_CHALLENGE_TTL_SECS"),
            "OFPAY_CHALLENGE_TTL_SECS",
            DEFAULT_CHALLENGE_TTL_SECS,
        )?;
        if challenge_ttl_secs <= 0 {
            return Err(ConfigError::NotPositive {
                name: "OFPAY_CHALLENGE_TTL_SECS",
            });
        }
        let allowance_ttl_secs = number(
            lookup("OFPAY_ALLOWANCE_TTL_SECS"),
            "OFPAY_ALLOWANCE_TTL_SECS",
            DEFAULT_ALLOWANCE_TTL_SECS,
        )?;
        if allowance_ttl_secs <= 0 {
            return Err(ConfigError::NotPositive {
                name: "OFPAY_ALLOWANCE_TTL_SECS",
            });
        }

        let chain_context = lookup("OFPAY_CHAIN_CONTEXT")
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| DEFAULT_CHAIN_CONTEXT.to_owned());
        let max_sync_batch = number::<usize>(
            lookup("OFPAY_MAX_SYNC_BATCH"),
            "OFPAY_MAX_SYNC_BATCH",
            DEFAULT_MAX_SYNC_BATCH,
        )?;
        if max_sync_batch == 0 {
            return Err(ConfigError::NotPositive {
                name: "OFPAY_MAX_SYNC_BATCH",
            });
        }
        let initial_admins = parse_initial_admins(lookup("OFPAY_INITIAL_ADMINS").as_deref())?;

        let chain_confirmations = number(
            lookup("OFPAY_CHAIN_CONFIRMATIONS"),
            "OFPAY_CHAIN_CONFIRMATIONS",
            DEFAULT_CHAIN_CONFIRMATIONS,
        )?;
        if chain_confirmations == 0 {
            return Err(ConfigError::NotPositive {
                name: "OFPAY_CHAIN_CONFIRMATIONS",
            });
        }
        let chain_gas_limit = number(
            lookup("OFPAY_CHAIN_GAS_LIMIT"),
            "OFPAY_CHAIN_GAS_LIMIT",
            DEFAULT_CHAIN_GAS_LIMIT,
        )?;
        if chain_gas_limit == 0 {
            return Err(ConfigError::NotPositive {
                name: "OFPAY_CHAIN_GAS_LIMIT",
            });
        }
        let chain_audit_interval_secs = number(
            lookup("OFPAY_CHAIN_AUDIT_INTERVAL_SECS"),
            "OFPAY_CHAIN_AUDIT_INTERVAL_SECS",
            DEFAULT_CHAIN_AUDIT_INTERVAL_SECS,
        )?;
        let chain_checkpoint_interval_secs = number(
            lookup("OFPAY_CHAIN_CHECKPOINT_INTERVAL_SECS"),
            "OFPAY_CHAIN_CHECKPOINT_INTERVAL_SECS",
            DEFAULT_CHAIN_CHECKPOINT_INTERVAL_SECS,
        )?;
        let chain = parse_chain_config(
            lookup("BESU_RPC_URL"),
            lookup("OFPAY_NOTARY_ADDRESS"),
            lookup("BACKEND_SIGNER_ADDRESS"),
            lookup("BACKEND_SIGNER_PRIVATE_KEY"),
            parse_vault_signer(&lookup)?,
            chain_confirmations,
            chain_gas_limit,
            chain_audit_interval_secs,
            chain_checkpoint_interval_secs,
        )?;

        let issuer_seed = parse_issuer_seed(lookup("OFPAY_ISSUER_SEED").as_deref())?;
        let mut issuer_keys = parse_issuer_keys(lookup("OFPAY_ISSUER_KEYS").as_deref())?;
        if let Some(seed) = &issuer_seed {
            let public_key = payment_engine::public_key_from_seed(seed.as_bytes());
            let derived = IssuerKey {
                key_id: hex_lower(&payment_engine::key_id(&public_key)),
                public_key_b64: STANDARD.encode(public_key),
                algorithm: "Ed25519",
            };
            if !issuer_keys.iter().any(|key| key.key_id == derived.key_id) {
                issuer_keys.insert(0, derived);
            }
        }

        Ok(Self {
            bind,
            database_url,
            allowance_cap_minor,
            wallet_seed_minor,
            contest_window_secs,
            session_ttl_secs,
            challenge_ttl_secs,
            allowance_ttl_secs,
            issuer_seed,
            issuer_keys,
            chain_context,
            max_sync_batch,
            initial_admins,
            chain,
        })
    }

    /// Resolves an issuer public key from the 8-byte id embedded in an
    /// allowance. The configured signing seed is preferred so a single-key
    /// deployment works without duplicating `OFPAY_ISSUER_KEYS`.
    pub fn issuer_public_key(&self, key_id_bytes: &[u8]) -> Option<[u8; 32]> {
        if let Some(seed) = &self.issuer_seed {
            let public = payment_engine::public_key_from_seed(seed.as_bytes());
            if payment_engine::key_id(&public).as_slice() == key_id_bytes {
                return Some(public);
            }
        }
        self.issuer_keys
            .iter()
            .find(|key| key.key_id == hex_lower(key_id_bytes))
            .and_then(|key| STANDARD.decode(&key.public_key_b64).ok())
            .and_then(|bytes| bytes.try_into().ok())
    }
}

fn number<T>(raw: Option<String>, name: &'static str, default: T) -> Result<T, ConfigError>
where
    T: std::str::FromStr,
{
    match raw {
        None => Ok(default),
        Some(value) if value.trim().is_empty() => Ok(default),
        Some(value) => value
            .trim()
            .parse()
            .map_err(|_| ConfigError::InvalidNumber(name)),
    }
}

/// Parses a comma-separated list of base64 Ed25519 public keys.
///
/// Standard and base64url (unpadded) encodings are both accepted so keys can be
/// copied from the mobile bundle or from `payment-engine` test fixtures.
pub fn parse_issuer_keys(raw: Option<&str>) -> Result<Vec<IssuerKey>, ConfigError> {
    let Some(raw) = raw else {
        return Ok(Vec::new());
    };

    raw.split(',')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .map(|entry| {
            let bytes = STANDARD
                .decode(entry)
                .or_else(|_| URL_SAFE_NO_PAD.decode(entry))
                .map_err(|_| ConfigError::InvalidIssuerKey("not valid base64".to_owned()))?;
            let public_key: [u8; 32] = bytes.try_into().map_err(|_| {
                ConfigError::InvalidIssuerKey("expected a 32-byte Ed25519 key".to_owned())
            })?;
            Ok(IssuerKey {
                key_id: hex_lower(&key_id(&public_key)),
                public_key_b64: STANDARD.encode(public_key),
                algorithm: "Ed25519",
            })
        })
        .collect()
}

/// Parses the chain settings.
///
/// The worker is all-or-nothing: a half-configured worker is a startup error
/// rather than a silently disabled notary. The signer key comes either from
/// `BACKEND_SIGNER_PRIVATE_KEY` (local development) or from Vault
/// (`OFPAY_VAULT_*`, deployments); setting both is rejected because it hides
/// which key actually signs.
#[allow(clippy::too_many_arguments)]
fn parse_chain_config(
    rpc_url: Option<String>,
    notary: Option<String>,
    expected_signer: Option<String>,
    signer_key: Option<String>,
    vault: Option<VaultSignerConfig>,
    confirmations: u64,
    gas_limit: u64,
    audit_interval_secs: u64,
    checkpoint_interval_secs: u64,
) -> Result<Option<ChainConfig>, ConfigError> {
    let rpc_url = non_empty(rpc_url);
    let notary = non_empty(notary);
    let signer_key = non_empty(signer_key);
    // The example env file ships the zero address; treat it as "not set".
    let expected_signer = match non_empty(expected_signer) {
        Some(raw) => {
            let address = parse_fixed_hex::<20>(&raw, "backend signer address")
                .map_err(ConfigError::InvalidChain)?;
            (address != [0u8; 20]).then_some(address)
        }
        None => None,
    };

    if rpc_url.is_none()
        && notary.is_none()
        && signer_key.is_none()
        && vault.is_none()
        && expected_signer.is_none()
    {
        return Ok(None);
    }

    let (Some(rpc_url), Some(notary)) = (rpc_url, notary) else {
        return Err(ConfigError::InvalidChain(
            "BESU_RPC_URL and OFPAY_NOTARY_ADDRESS must be set together".to_owned(),
        ));
    };
    let rpc_uri = parse_endpoint(&rpc_url, "BESU_RPC_URL").map_err(ConfigError::InvalidChain)?;
    if rpc_uri.scheme_str() == Some("http") && !crate::transport::is_loopback(&rpc_uri) {
        return Err(ConfigError::InvalidChain(
            "BESU_RPC_URL must use https:// or loopback http://; remote plaintext HTTP is \
             refused"
                .to_owned(),
        ));
    }
    let notary =
        parse_fixed_hex::<20>(&notary, "notary address").map_err(ConfigError::InvalidChain)?;

    let signer = match (signer_key, vault) {
        (Some(_), Some(_)) => {
            return Err(ConfigError::InvalidChain(
                "set either BACKEND_SIGNER_PRIVATE_KEY or the OFPAY_VAULT_* settings, \
                 not both"
                    .to_owned(),
            ))
        }
        (Some(raw), None) => {
            let key = parse_fixed_hex::<32>(&raw, "backend signer private key")
                .map_err(ConfigError::InvalidChain)?;
            SignerKeySource::Inline(Zeroizing::new(key))
        }
        (None, Some(vault)) => SignerKeySource::Vault(vault),
        (None, None) => {
            return Err(ConfigError::InvalidChain(
                "no backend signer configured: set BACKEND_SIGNER_PRIVATE_KEY for local \
                 development or OFPAY_VAULT_ADDR to read the key from Vault"
                    .to_owned(),
            ))
        }
    };

    Ok(Some(ChainConfig {
        rpc_url,
        notary,
        signer,
        expected_signer,
        confirmations,
        gas_limit,
        audit_interval_secs,
        checkpoint_interval_secs,
    }))
}

/// Settings that only make sense together with `OFPAY_VAULT_ADDR`.
const VAULT_DEPENDENT_SETTINGS: [&str; 7] = [
    "OFPAY_VAULT_TOKEN",
    "OFPAY_VAULT_TOKEN_FILE",
    "OFPAY_VAULT_ROLE_ID",
    "OFPAY_VAULT_SECRET_ID",
    "OFPAY_VAULT_SIGNER_PATH",
    "OFPAY_VAULT_SIGNER_FIELD",
    "OFPAY_VAULT_ALLOW_INSECURE_HTTP",
];

/// Parses the Vault signer settings. `None` means "no Vault configured"; a
/// partially configured Vault is an error, not a silently ignored feature.
fn parse_vault_signer<F>(lookup: &F) -> Result<Option<VaultSignerConfig>, ConfigError>
where
    F: Fn(&str) -> Option<String>,
{
    let Some(addr) = non_empty(lookup("OFPAY_VAULT_ADDR")) else {
        for name in VAULT_DEPENDENT_SETTINGS {
            if non_empty(lookup(name)).is_some() {
                return Err(ConfigError::InvalidChain(format!(
                    "{name} is set but OFPAY_VAULT_ADDR is not; set both or neither"
                )));
            }
        }
        return Ok(None);
    };
    let allow_insecure_http = parse_flag(
        lookup("OFPAY_VAULT_ALLOW_INSECURE_HTTP"),
        "OFPAY_VAULT_ALLOW_INSECURE_HTTP",
    )?;
    let uri = parse_endpoint(&addr, "OFPAY_VAULT_ADDR").map_err(ConfigError::InvalidChain)?;
    if uri.scheme_str() == Some("http")
        && !crate::transport::is_loopback(&uri)
        && !allow_insecure_http
    {
        return Err(ConfigError::InvalidChain(
            "OFPAY_VAULT_ADDR must use https:// or loopback http://; set \
             OFPAY_VAULT_ALLOW_INSECURE_HTTP=true to opt in to plaintext HTTP to a remote Vault"
                .to_owned(),
        ));
    }

    let token = non_empty(lookup("OFPAY_VAULT_TOKEN"));
    let token_file = non_empty(lookup("OFPAY_VAULT_TOKEN_FILE"));
    if token.is_some() && token_file.is_some() {
        return Err(ConfigError::InvalidChain(
            "set either OFPAY_VAULT_TOKEN or OFPAY_VAULT_TOKEN_FILE, not both".to_owned(),
        ));
    }
    let token = match token_file {
        Some(path) => Some(read_token_file(&path)?),
        None => token.map(Zeroizing::new),
    };

    let role_id = non_empty(lookup("OFPAY_VAULT_ROLE_ID"));
    let secret_id = non_empty(lookup("OFPAY_VAULT_SECRET_ID")).map(Zeroizing::new);
    match (&token, &role_id, &secret_id) {
        (Some(_), None, None) | (None, Some(_), Some(_)) => {}
        _ => {
            return Err(ConfigError::InvalidChain(
                "Vault needs either OFPAY_VAULT_TOKEN (or OFPAY_VAULT_TOKEN_FILE) or both \
                 OFPAY_VAULT_ROLE_ID and OFPAY_VAULT_SECRET_ID"
                    .to_owned(),
            ))
        }
    }

    Ok(Some(VaultSignerConfig {
        addr,
        token,
        role_id,
        secret_id,
        path: non_empty(lookup("OFPAY_VAULT_SIGNER_PATH"))
            .unwrap_or_else(|| DEFAULT_VAULT_SIGNER_PATH.to_owned()),
        field: non_empty(lookup("OFPAY_VAULT_SIGNER_FIELD"))
            .unwrap_or_else(|| DEFAULT_VAULT_SIGNER_FIELD.to_owned()),
        allow_insecure_http,
    }))
}

/// Reads a token written by a Vault Agent or mounted as a container secret.
fn read_token_file(path: &str) -> Result<Zeroizing<String>, ConfigError> {
    let raw = Zeroizing::new(std::fs::read_to_string(path).map_err(|error| {
        ConfigError::InvalidChain(format!("OFPAY_VAULT_TOKEN_FILE cannot be read: {error}"))
    })?);
    let token = raw.trim();
    if token.is_empty() {
        return Err(ConfigError::InvalidChain(
            "OFPAY_VAULT_TOKEN_FILE is empty".to_owned(),
        ));
    }
    Ok(Zeroizing::new(token.to_owned()))
}

/// Trims an optional setting and treats blank as absent.
fn non_empty(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

/// Parses an omitted/blank/true/false flag, rejecting anything ambiguous.
fn parse_flag(raw: Option<String>, name: &'static str) -> Result<bool, ConfigError> {
    match non_empty(raw)
        .map(|value| value.to_ascii_lowercase())
        .as_deref()
    {
        None => Ok(false),
        Some("1" | "true" | "yes" | "on") => Ok(true),
        Some("0" | "false" | "no" | "off") => Ok(false),
        Some(_) => Err(ConfigError::InvalidChain(format!(
            "{name} must be true or false"
        ))),
    }
}

/// Parses an absolute http(s) URL with a host.
fn parse_endpoint(raw: &str, label: &str) -> Result<hyper::Uri, String> {
    let uri: hyper::Uri = raw
        .parse()
        .map_err(|_| format!("{label} is not a valid URL"))?;
    if uri.authority().is_none() || uri.host().is_none() {
        return Err(format!("{label} must be an absolute URL with a host"));
    }
    if !matches!(uri.scheme_str(), Some("http" | "https")) {
        return Err(format!("{label} must be an http:// or https:// URL"));
    }
    Ok(uri)
}

fn parse_fixed_hex<const N: usize>(raw: &str, label: &str) -> Result<[u8; N], String> {
    let raw = raw.trim();
    let raw = raw
        .strip_prefix("0x")
        .or_else(|| raw.strip_prefix("0X"))
        .unwrap_or(raw);
    let bytes = hex::decode(raw).map_err(|_| format!("{label} must be hex"))?;
    bytes
        .try_into()
        .map_err(|_| format!("{label} must be {N} bytes"))
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(char::from_digit((byte >> 4) as u32, 16).expect("nibble"));
        out.push(char::from_digit((byte & 0x0f) as u32, 16).expect("nibble"));
    }
    out
}

/// `OFPAY_INITIAL_ADMINS` is a comma-separated list. Each entry is:
/// - a UUID (`00000000-...`) matching a `users.id`,
/// - an E.164 phone (`+233...`) matching a `users.phone_e164`, or
/// - `phone=+233...;login=Tazorx7` / `user_id=<uuid>;login=Tazorx7`.
///
/// The list only seeds the app-admin table when that user already exists; it
/// never creates users or changes existing admin rows.
pub fn parse_initial_admins(raw: Option<&str>) -> Result<Vec<InitialAdmin>, ConfigError> {
    let Some(raw) = raw else {
        return Ok(Vec::new());
    };

    raw.split(',')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .map(parse_initial_admin)
        .collect()
}

fn parse_initial_admin(entry: &str) -> Result<InitialAdmin, ConfigError> {
    // Shorthand: bare UUID or E.164 phone.
    if !entry.contains('=') {
        if let Ok(user_id) = Uuid::parse_str(entry) {
            return Ok(InitialAdmin {
                user_id: Some(user_id),
                phone_e164: None,
                github_login: None,
            });
        }
        if entry.starts_with('+') {
            return Ok(InitialAdmin {
                user_id: None,
                phone_e164: Some(entry.to_owned()),
                github_login: None,
            });
        }
        return Err(ConfigError::InvalidInitialAdmin(
            "expected a UUID, an E.164 phone, or key=value pairs".to_owned(),
        ));
    }

    let mut user_id = None;
    let mut phone_e164 = None;
    let mut github_login = None;
    for part in entry.split(';') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let (key, value) = part
            .split_once('=')
            .ok_or_else(|| ConfigError::InvalidInitialAdmin("expected key=value".to_owned()))?;
        match key.trim() {
            "user_id" | "id" => {
                user_id = Some(Uuid::parse_str(value.trim()).map_err(|_| {
                    ConfigError::InvalidInitialAdmin("user_id is not a UUID".to_owned())
                })?)
            }
            "phone" | "phone_e164" => phone_e164 = Some(value.trim().to_owned()),
            "login" | "github" | "github_login" => {
                let login = value.trim();
                if !login.is_empty() {
                    github_login = Some(login.to_owned());
                }
            }
            _ => {
                return Err(ConfigError::InvalidInitialAdmin(format!(
                    "unknown key `{}`",
                    key.trim()
                )))
            }
        }
    }

    if user_id.is_none() && phone_e164.is_none() {
        return Err(ConfigError::InvalidInitialAdmin(
            "entry must include user_id or phone".to_owned(),
        ));
    }
    Ok(InitialAdmin {
        user_id,
        phone_e164,
        github_login,
    })
}

/// Parses the base64 Ed25519 seed used to sign allowances. Empty means "not
/// configured": the service still runs, but `POST /allowances` returns
/// `INTERNAL` until a seed is supplied.
pub fn parse_issuer_seed(raw: Option<&str>) -> Result<Option<IssuerSeed>, ConfigError> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(None);
    }

    let bytes = STANDARD
        .decode(raw)
        .or_else(|_| URL_SAFE_NO_PAD.decode(raw))
        .or_else(|_| URL_SAFE.decode(raw))
        .map_err(|_| ConfigError::InvalidIssuerSeed("not valid base64".to_owned()))?;
    let seed: [u8; 32] = bytes.try_into().map_err(|_| {
        ConfigError::InvalidIssuerSeed("expected a 32-byte Ed25519 seed".to_owned())
    })?;
    Ok(Some(IssuerSeed::from_seed(seed)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lookup<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |name| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| (*value).to_owned())
        }
    }

    #[test]
    fn defaults_apply_when_only_database_url_is_set() {
        let config = Config::from_lookup(lookup(&[(
            "DATABASE_URL",
            "postgres://localhost/ofpay_test",
        )]))
        .expect("valid config");

        assert_eq!(config.bind, DEFAULT_BIND);
        assert_eq!(config.allowance_cap_minor, 10_000);
        assert_eq!(config.wallet_seed_minor, 500_000);
        assert_eq!(config.contest_window_secs, 300);
        assert_eq!(config.session_ttl_secs, 86_400);
        assert_eq!(config.challenge_ttl_secs, 300);
        assert_eq!(config.allowance_ttl_secs, 1_800);
        assert!(config.issuer_seed.is_none());
        assert!(config.issuer_keys.is_empty());
    }

    #[test]
    fn database_url_is_required() {
        let error = Config::from_lookup(|_| None).expect_err("missing database url");
        assert!(matches!(error, ConfigError::Missing("DATABASE_URL")));
    }

    #[test]
    fn rejects_zero_or_negative_settings() {
        let zero = Config::from_lookup(lookup(&[
            ("DATABASE_URL", "postgres://localhost/ofpay_test"),
            ("OFPAY_ALLOWANCE_CAP_MINOR", "0"),
        ]))
        .expect_err("zero cap");
        assert!(matches!(zero, ConfigError::NotPositive { .. }));

        let negative = Config::from_lookup(lookup(&[
            ("DATABASE_URL", "postgres://localhost/ofpay_test"),
            ("OFPAY_SESSION_TTL_SECS", "-1"),
        ]))
        .expect_err("negative ttl");
        assert!(matches!(negative, ConfigError::NotPositive { .. }));

        let challenge = Config::from_lookup(lookup(&[
            ("DATABASE_URL", "postgres://localhost/ofpay_test"),
            ("OFPAY_CHALLENGE_TTL_SECS", "0"),
        ]))
        .expect_err("zero challenge ttl");
        assert!(matches!(
            challenge,
            ConfigError::NotPositive {
                name: "OFPAY_CHALLENGE_TTL_SECS"
            }
        ));

        let allowance = Config::from_lookup(lookup(&[
            ("DATABASE_URL", "postgres://localhost/ofpay_test"),
            ("OFPAY_ALLOWANCE_TTL_SECS", "-5"),
        ]))
        .expect_err("negative allowance ttl");
        assert!(matches!(
            allowance,
            ConfigError::NotPositive {
                name: "OFPAY_ALLOWANCE_TTL_SECS"
            }
        ));
    }

    #[test]
    fn issuer_keys_use_the_engine_key_id() {
        let public_key = [7u8; 32];
        let encoded = STANDARD.encode(public_key);
        let keys = parse_issuer_keys(Some(&format!(" {encoded} , "))).expect("parsed");

        assert_eq!(keys.len(), 1);
        assert_eq!(keys[0].public_key_b64, encoded);
        assert_eq!(keys[0].key_id, hex_lower(&key_id(&public_key)));
        assert_eq!(keys[0].algorithm, "Ed25519");
    }

    #[test]
    fn issuer_seed_derives_the_public_key_and_is_not_logged() {
        let seed = [11u8; 32];
        let encoded = STANDARD.encode(seed);
        let config = Config::from_lookup(lookup(&[
            ("DATABASE_URL", "postgres://localhost/ofpay_test"),
            ("OFPAY_ISSUER_SEED", &encoded),
        ]))
        .expect("valid config");

        let public_key = payment_engine::public_key_from_seed(&seed);
        let seed = config.issuer_seed.expect("seed parsed");
        assert_eq!(seed.as_bytes(), &[11u8; 32]);
        assert!(!format!("{seed:?}").contains("11"));

        assert_eq!(config.issuer_keys.len(), 1);
        assert_eq!(
            config.issuer_keys[0].public_key_b64,
            STANDARD.encode(public_key)
        );
        assert_eq!(
            config.issuer_keys[0].key_id,
            hex_lower(&key_id(&public_key))
        );

        let wrong_seed = STANDARD.encode([1u8; 31]);
        let invalid = Config::from_lookup(lookup(&[
            ("DATABASE_URL", "postgres://localhost/ofpay_test"),
            ("OFPAY_ISSUER_SEED", &wrong_seed),
        ]))
        .expect_err("wrong seed length");
        assert!(matches!(invalid, ConfigError::InvalidIssuerSeed(_)));
    }

    #[test]
    fn issuer_key_errors_are_explicit() {
        let not_base64 = parse_issuer_keys(Some("!!!")).expect_err("bad base64");
        assert!(matches!(not_base64, ConfigError::InvalidIssuerKey(_)));

        let too_short = parse_issuer_keys(Some(&STANDARD.encode([1u8; 31]))).expect_err("31 bytes");
        assert!(matches!(too_short, ConfigError::InvalidIssuerKey(_)));
    }

    fn chain_settings() -> Vec<(&'static str, &'static str)> {
        vec![
            ("DATABASE_URL", "postgres://localhost/ofpay_test"),
            ("BESU_RPC_URL", "http://127.0.0.1:8545"),
            (
                "OFPAY_NOTARY_ADDRESS",
                "0x42699A7612A82f1d9C36148af9C77354759b210b",
            ),
        ]
    }

    fn with_chain(pairs: &[(&str, &str)]) -> Result<Config, ConfigError> {
        let mut all: Vec<(&str, &str)> = chain_settings()
            .into_iter()
            .filter(|(key, _)| !pairs.iter().any(|(override_key, _)| override_key == key))
            .collect();
        all.extend_from_slice(pairs);
        Config::from_lookup(lookup(&all))
    }

    fn chain(pairs: &[(&str, &str)]) -> ChainConfig {
        with_chain(pairs)
            .expect("valid chain config")
            .chain
            .expect("chain enabled")
    }

    #[test]
    fn an_inline_key_still_configures_the_worker_and_stays_redacted() {
        let key_hex = "11".repeat(32);
        let config = chain(&[("BACKEND_SIGNER_PRIVATE_KEY", key_hex.as_str())]);

        match &config.signer {
            SignerKeySource::Inline(key) => assert_eq!(key.as_ref(), &[0x11u8; 32]),
            SignerKeySource::Vault(_) => panic!("expected the inline key"),
        }
        assert!(config.expected_signer.is_none());
        assert!(!format!("{config:?}").contains(&key_hex));
    }

    #[test]
    fn a_vault_address_replaces_the_inline_key() {
        let config = chain(&[
            ("OFPAY_VAULT_ADDR", "http://127.0.0.1:8200"),
            ("OFPAY_VAULT_TOKEN", "s.token"),
        ]);

        let SignerKeySource::Vault(vault) = &config.signer else {
            panic!("expected Vault");
        };
        assert_eq!(vault.addr, "http://127.0.0.1:8200");
        assert_eq!(vault.path, DEFAULT_VAULT_SIGNER_PATH);
        assert_eq!(vault.field, DEFAULT_VAULT_SIGNER_FIELD);
        assert!(!vault.allow_insecure_http);
        assert_eq!(vault.token.as_ref().expect("token").as_str(), "s.token");
        assert!(!format!("{config:?}").contains("s.token"));
    }

    #[test]
    fn approle_credentials_are_accepted_and_redacted() {
        let config = chain(&[
            ("OFPAY_VAULT_ADDR", "http://127.0.0.1:8200"),
            ("OFPAY_VAULT_ROLE_ID", "ofpay-api"),
            ("OFPAY_VAULT_SECRET_ID", "s.approle-secret"),
        ]);

        let SignerKeySource::Vault(vault) = &config.signer else {
            panic!("expected Vault");
        };
        assert!(vault.token.is_none());
        assert_eq!(vault.role_id.as_deref(), Some("ofpay-api"));
        assert_eq!(
            vault.secret_id.as_ref().map(|value| value.as_str()),
            Some("s.approle-secret")
        );
        assert!(!format!("{vault:?}").contains("s.approle-secret"));
    }

    #[test]
    fn a_token_file_is_read_and_conflicts_with_an_inline_token() {
        let path = std::env::temp_dir().join(format!("ofpay-vault-token-{}", std::process::id()));
        std::fs::write(&path, "  s.from-file\n").expect("write token");
        let token_file = path.to_str().expect("utf-8 temp path");

        let config = chain(&[
            ("OFPAY_VAULT_ADDR", "http://127.0.0.1:8200"),
            ("OFPAY_VAULT_TOKEN_FILE", token_file),
        ]);
        let SignerKeySource::Vault(vault) = &config.signer else {
            panic!("expected Vault");
        };
        assert_eq!(vault.token.as_ref().expect("token").as_str(), "s.from-file");

        let error = with_chain(&[
            ("OFPAY_VAULT_ADDR", "http://127.0.0.1:8200"),
            ("OFPAY_VAULT_TOKEN", "s.token"),
            ("OFPAY_VAULT_TOKEN_FILE", token_file),
        ])
        .expect_err("token and file");
        assert!(error.to_string().contains("not both"), "{error}");

        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn a_chain_needs_exactly_one_signer_source() {
        let key = "11".repeat(32);

        let ambiguous = with_chain(&[
            ("BACKEND_SIGNER_PRIVATE_KEY", key.as_str()),
            ("OFPAY_VAULT_ADDR", "http://127.0.0.1:8200"),
            ("OFPAY_VAULT_TOKEN", "s.token"),
        ])
        .expect_err("two signer sources");
        assert!(ambiguous.to_string().contains("not both"), "{ambiguous}");

        let none = with_chain(&[]).expect_err("no signer");
        assert!(none.to_string().contains("no backend signer"), "{none}");
    }

    #[test]
    fn vault_settings_without_an_address_or_auth_are_errors() {
        let orphan_token =
            with_chain(&[("OFPAY_VAULT_TOKEN", "s.token")]).expect_err("token without address");
        assert!(
            orphan_token.to_string().contains("OFPAY_VAULT_ADDR"),
            "{orphan_token}"
        );

        let no_auth =
            with_chain(&[("OFPAY_VAULT_ADDR", "http://127.0.0.1:8200")]).expect_err("no auth");
        assert!(
            no_auth.to_string().contains("OFPAY_VAULT_TOKEN"),
            "{no_auth}"
        );

        let half_approle = with_chain(&[
            ("OFPAY_VAULT_ADDR", "http://127.0.0.1:8200"),
            ("OFPAY_VAULT_ROLE_ID", "ofpay-api"),
        ])
        .expect_err("role without secret");
        assert!(half_approle.to_string().contains("OFPAY_VAULT_SECRET_ID"));

        let bad_flag = with_chain(&[
            ("OFPAY_VAULT_ADDR", "http://127.0.0.1:8200"),
            ("OFPAY_VAULT_TOKEN", "s.token"),
            ("OFPAY_VAULT_ALLOW_INSECURE_HTTP", "sometimes"),
        ])
        .expect_err("ambiguous flag");
        assert!(bad_flag.to_string().contains("true or false"), "{bad_flag}");
    }

    #[test]
    fn vault_uses_https_or_loopback_http_unless_explicitly_opted_in() {
        let https = chain(&[
            ("OFPAY_VAULT_ADDR", "https://vault.example:8200"),
            ("OFPAY_VAULT_TOKEN", "s.token"),
        ]);
        let SignerKeySource::Vault(vault) = &https.signer else {
            panic!("expected Vault");
        };
        assert_eq!(vault.addr, "https://vault.example:8200");
        assert!(!vault.allow_insecure_http);

        let remote_http = with_chain(&[
            ("OFPAY_VAULT_ADDR", "http://vault.example:8200"),
            ("OFPAY_VAULT_TOKEN", "s.token"),
        ])
        .expect_err("remote plaintext vault");
        assert!(
            remote_http
                .to_string()
                .contains("OFPAY_VAULT_ALLOW_INSECURE_HTTP"),
            "{remote_http}"
        );

        let opted_in = chain(&[
            ("OFPAY_VAULT_ADDR", "http://vault.internal:8200"),
            ("OFPAY_VAULT_TOKEN", "s.token"),
            ("OFPAY_VAULT_ALLOW_INSECURE_HTTP", "true"),
        ]);
        let SignerKeySource::Vault(vault) = &opted_in.signer else {
            panic!("expected Vault");
        };
        assert!(vault.allow_insecure_http);

        for loopback in ["http://localhost:8200", "http://[::1]:8200"] {
            let config = chain(&[
                ("OFPAY_VAULT_ADDR", loopback),
                ("OFPAY_VAULT_TOKEN", "s.token"),
            ]);
            let SignerKeySource::Vault(vault) = &config.signer else {
                panic!("expected Vault");
            };
            assert!(!vault.allow_insecure_http, "{loopback} needs no opt-in");
        }

        let bad_url = with_chain(&[
            ("OFPAY_VAULT_ADDR", "vault.example:8200"),
            ("OFPAY_VAULT_TOKEN", "s.token"),
        ])
        .expect_err("relative URL");
        assert!(
            bad_url.to_string().contains("OFPAY_VAULT_ADDR"),
            "{bad_url}"
        );
    }

    #[test]
    fn chain_rpc_requires_tls_off_loopback() {
        let key = "11".repeat(32);

        let remote = with_chain(&[
            ("BESU_RPC_URL", "http://rpc.example:8545"),
            ("BACKEND_SIGNER_PRIVATE_KEY", key.as_str()),
        ])
        .expect_err("remote plaintext rpc");
        assert!(remote.to_string().contains("https://"), "{remote}");

        let https = chain(&[
            ("BESU_RPC_URL", "https://rpc.example:8545"),
            ("BACKEND_SIGNER_PRIVATE_KEY", key.as_str()),
        ]);
        assert_eq!(https.rpc_url, "https://rpc.example:8545");

        for loopback in [
            "http://127.0.0.1:8545",
            "http://localhost:8545",
            "http://[::1]:8545",
        ] {
            let config = chain(&[
                ("BESU_RPC_URL", loopback),
                ("BACKEND_SIGNER_PRIVATE_KEY", key.as_str()),
            ]);
            assert_eq!(config.rpc_url, loopback);
        }

        let bad_scheme = with_chain(&[
            ("BESU_RPC_URL", "ws://127.0.0.1:8545"),
            ("BACKEND_SIGNER_PRIVATE_KEY", key.as_str()),
        ])
        .expect_err("websocket scheme");
        assert!(
            bad_scheme.to_string().contains("BESU_RPC_URL"),
            "{bad_scheme}"
        );
    }

    #[test]
    fn the_expected_signer_address_is_optional_and_zero_means_unset() {
        let key = "11".repeat(32);

        let unset = chain(&[
            ("BACKEND_SIGNER_PRIVATE_KEY", key.as_str()),
            (
                "BACKEND_SIGNER_ADDRESS",
                "0x0000000000000000000000000000000000000000",
            ),
        ]);
        assert!(unset.expected_signer.is_none());

        let set = chain(&[
            ("BACKEND_SIGNER_PRIVATE_KEY", key.as_str()),
            (
                "BACKEND_SIGNER_ADDRESS",
                "0x1111111111111111111111111111111111111111",
            ),
        ]);
        assert_eq!(set.expected_signer, Some([0x11u8; 20]));

        let invalid = with_chain(&[
            ("BACKEND_SIGNER_PRIVATE_KEY", key.as_str()),
            ("BACKEND_SIGNER_ADDRESS", "not-an-address"),
        ])
        .expect_err("bad address");
        assert!(invalid.to_string().contains("backend signer address"));
    }
}
