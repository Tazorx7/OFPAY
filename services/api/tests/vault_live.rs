//! Live Vault check for the backend signer key.
//!
//! Opt-in and CI-skipped: it needs a running Vault and a provisioned secret.
//!
//! ```bash
//! podman run --rm -d --name ofpay-vault -p 8201:8200 \
//!   -e VAULT_DEV_ROOT_TOKEN_ID=root docker.io/hashicorp/vault
//! curl -fsS -X POST -H 'X-Vault-Token: root' \
//!   -d '{"data":{"private_key":"<64 hex>"}}' \
//!   http://127.0.0.1:8201/v1/secret/data/ofpay/backend-signer
//!
//! export DATABASE_URL=postgres://ofpay:ofpay@127.0.0.1:5432/ofpay_test
//! export BESU_RPC_URL=http://127.0.0.1:8545
//! export OFPAY_NOTARY_ADDRESS=0x42699A7612A82f1d9C36148af9C77354759b210b
//! export OFPAY_VAULT_ADDR=http://127.0.0.1:8201
//! export OFPAY_VAULT_TOKEN=root
//! cargo test -p ofpay-api --test vault_live -- --ignored live_
//! ```

use ofpay_api::config::SignerKeySource;
use ofpay_api::Config;

#[tokio::test]
#[ignore = "requires a live Vault; run with --ignored live_"]
async fn live_vault_reads_the_backend_signer() {
    let config = Config::from_env().expect("config from env");
    let chain = config.chain.expect("chain configured from env");
    assert!(
        matches!(chain.signer, SignerKeySource::Vault(_)),
        "set OFPAY_VAULT_ADDR and a Vault credential instead of an inline key"
    );

    // Resolution performs the KV read and enforces BACKEND_SIGNER_ADDRESS when set.
    let signer = ofpay_api::chain::resolve_signer(&chain)
        .await
        .expect("Vault returns the signer key");

    // A second read proves the token/file path is stable, not a one-shot.
    let again = ofpay_api::chain::resolve_signer(&chain)
        .await
        .expect("Vault read is repeatable");
    assert_eq!(signer.to_bytes(), again.to_bytes());
}
