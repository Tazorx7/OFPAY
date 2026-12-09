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

/// Chain worker settings. The backend signer key is redacted from `Debug` and
/// zeroed on drop; only its matching `BACKEND_SIGNER_ADDRESS` is public.
#[derive(Clone)]
pub struct ChainConfig {
    pub rpc_url: String,
    pub notary: [u8; 20],
    pub signer_key: Zeroizing<[u8; 32]>,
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
            .field("signer_key", &"redacted")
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
    /// Present only when the Besu RPC endpoint, notary address and backend
    /// signer key are all configured. Without it the chain worker stays off.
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
            lookup("BACKEND_SIGNER_PRIVATE_KEY"),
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

/// Parses the three chain settings. They are all-or-nothing: a half-configured
/// worker is a startup error rather than a silently disabled notary.
#[allow(clippy::too_many_arguments)]
fn parse_chain_config(
    rpc_url: Option<String>,
    notary: Option<String>,
    signer_key: Option<String>,
    confirmations: u64,
    gas_limit: u64,
    audit_interval_secs: u64,
    checkpoint_interval_secs: u64,
) -> Result<Option<ChainConfig>, ConfigError> {
    let present = [
        rpc_url.as_deref().map(str::trim).filter(|v| !v.is_empty()),
        notary.as_deref().map(str::trim).filter(|v| !v.is_empty()),
        signer_key
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty()),
    ];
    let configured = present.iter().filter(|value| value.is_some()).count();
    if configured == 0 {
        return Ok(None);
    }
    if configured != present.len() {
        return Err(ConfigError::InvalidChain(
            "BESU_RPC_URL, OFPAY_NOTARY_ADDRESS and BACKEND_SIGNER_PRIVATE_KEY \
             must be set together"
                .to_owned(),
        ));
    }

    let rpc_url = present[0].expect("rpc url is present").to_owned();
    if !(rpc_url.starts_with("http://") || rpc_url.starts_with("https://")) {
        return Err(ConfigError::InvalidChain(
            "BESU_RPC_URL must be an http(s) URL".to_owned(),
        ));
    }

    let notary = parse_fixed_hex::<20>(present[1].expect("notary is present"), "notary address")
        .map_err(ConfigError::InvalidChain)?;
    let signer_key = parse_fixed_hex::<32>(
        present[2].expect("signer key is present"),
        "backend signer private key",
    )
    .map_err(ConfigError::InvalidChain)?;

    Ok(Some(ChainConfig {
        rpc_url,
        notary,
        signer_key: Zeroizing::new(signer_key),
        confirmations,
        gas_limit,
        audit_interval_secs,
        checkpoint_interval_secs,
    }))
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
}
