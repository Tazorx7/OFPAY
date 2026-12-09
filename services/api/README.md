# OFPAY API (`services/api`)

Rust/Axum HTTP service for OFPAY. The wire contract — envelope, error codes,
endpoints — is [`docs/API.md`](../../docs/API.md); canonical encoding and signature
checks come from `payment-engine`, never from this crate.

## Implemented

| Endpoint | Notes |
| --- | --- |
| `GET /healthz` | Liveness; pings Postgres |
| `POST /auth/register` | Argon2id hash, user + seeded wallet + session in one transaction |
| `POST /auth/login` | New opaque session token; only `SHA-256(token)` stored |
| `GET /devices/challenge` | Session-scoped 32-byte nonce, single use, configurable TTL |
| `POST /devices` | Engine-verified `ofpay/challenge/v1` proof; creates device + active key |
| `POST /devices/{device_id}/keys` | New-key proof; retires the old key with a 24 h overlap, keeps the counter |
| `POST /devices/{device_id}/revoke` | App-admin only; revokes the device and all keys immediately |
| `POST /allowances` | Reserves `min(request, cap, available)`; engine-signed allowance; idempotent replay |
| `GET /allowances/active` | Caller's active/unexpired allowances, optional `?device_id=` |
| `POST /transactions/sync` | One 200 with per-item outcomes; admitted rows + held outbox; engine-owned admission |
| `POST /transactions/verify` | Read-only preflight; `data.valid` + engine code, no DB writes |
| `GET /transactions` | Participant-scoped newest-first history with `status`, `cursor`, `limit` |
| `GET /transactions/{tx_id}` | Participant-scoped detail; `404` when not a party |
| `GET /blockchain/transaction/{tx_id}` | Participant-scoped outbox/chain status from stored state (never calls Besu) |
| `GET /blockchain/audit` | App-admin DB↔chain diff against the notary's registration logs |
| `GET /blockchain/checkpoints` | App-admin list of the newest on-chain audit checkpoints |
| `GET /reviews`, `GET /reviews/{id}` | App-admin review list/detail with both frozen claims and votes |
| `POST /reviews/{id}/decisions` | One immutable vote per admin; 2-of-3 resolves atomically with recusal and chain-bound refusal |
| `GET/POST/DELETE /admins` | App-admin list/add/remove with last-admin protection and audit events |
| `GET /wallets/me` | Wallet id, available/reserved pesewas, version |
| `GET /config/keys` | Issuer public keys with engine-computed `key_id` |

Every response is `{ "data" | "error", "meta": { "request_id", "server_time" } }`
and carries the same `x-request-id` header.

The binary also starts the allowance reserve-release scan every 30 s (§4.8 of
[`docs/architecture.md`](../../docs/architecture.md)). When `BESU_RPC_URL`,
`OFPAY_NOTARY_ADDRESS` and `BACKEND_SIGNER_PRIVATE_KEY` are all set it starts the
chain worker too (§4.7): it submits held outbox rows to the notary and settles
each payment on confirmation. It also runs the DB↔chain integrity audit every
`OFPAY_CHAIN_AUDIT_INTERVAL_SECS` (default 300; `0` disables it) and logs every
discrepancy; `GET /blockchain/audit` runs the same check for an app admin on
demand. Every `OFPAY_CHAIN_CHECKPOINT_INTERVAL_SECS` (default 900; `0` disables
it) it anchors the reconciled `tx_id` set on the notary as a linked checkpoint;
`GET /blockchain/checkpoints` lists them. Without all three chain settings the
worker stays off and the service logs a warning.

## Run

```bash
export DATABASE_URL=postgres://ofpay:ofpay@127.0.0.1:5432/ofpay_test
export OFPAY_BIND=127.0.0.1:8080            # optional
export OFPAY_ISSUER_SEED='<base64-seed>'    # required for POST /allowances
export OFPAY_ISSUER_KEYS='<base64-pubkey>'  # optional, comma separated
export OFPAY_CHAIN_CONTEXT=ofpay-devnet # must match signed payments
export OFPAY_INITIAL_ADMINS='+233...;login=Tazorx7' # optional bootstrap
cargo run -p ofpay-api
```

Migrations in [`database/migrations`](../../database/migrations) run at startup.
`DATABASE_URL` is required; the caps have defaults from `docs/API.md` §4:

| Variable | Default |
| --- | --- |
| `OFPAY_ALLOWANCE_CAP_MINOR` | `10000` |
| `OFPAY_WALLET_SEED_MINOR` | `500000` |
| `OFPAY_CONTEST_WINDOW_SECS` | `300` |
| `OFPAY_SESSION_TTL_SECS` | `86400` |
| `OFPAY_CHALLENGE_TTL_SECS` | `300` |
| `OFPAY_ALLOWANCE_TTL_SECS` | `1800` |
| `OFPAY_CHAIN_CONTEXT` | `ofpay-devnet` |
| `OFPAY_MAX_SYNC_BATCH` | `100` |
| `OFPAY_BIND` | `127.0.0.1:8080` |

`POST /allowances` needs `OFPAY_ISSUER_SEED` (base64 32-byte Ed25519 seed). Its
derived public key is added to `GET /config/keys`; without the seed issuance
returns `INTERNAL`. `OFPAY_INITIAL_ADMINS` is a comma-separated list of user
UUIDs, E.164 phones, or `user_id=…;login=…` / `phone=…;login=…` entries; it seeds
`admins` when the referenced user already exists (also lazily after register/login).

## Test

```bash
DATABASE_URL=postgres://ofpay:ofpay@127.0.0.1:5432/ofpay_test cargo test -p ofpay-api
```

Integration tests run the real router and migrations against `DATABASE_URL`. They
share the database but generate unique phone numbers, device ids and device keys,
so runs are repeatable; `chain_flow` additionally resets the chain tables because
the worker scans the shared outbox. The SQL, migrations and router are exercised
as shipped; the default `chain_flow` suite uses an in-process `ChainClient`, so no
Besu node is needed. `allowances_flow` and `chain_flow` test the release job
directly.

A real-node test is checked in as
`chain_flow::live_besu_submits_and_settles_a_payment` (ignored by default). With a
running Besu/QBFT node and a deployed notary it drives the real `BesuClient`
through submission, receipt polling and settlement, then re-reads the notary's
registration logs through the DB↔chain audit:

```bash
BESU_RPC_URL=http://127.0.0.1:8545 \
OFPAY_NOTARY_ADDRESS=0x… BACKEND_SIGNER_PRIVATE_KEY=0x… \
DATABASE_URL=postgres://ofpay:ofpay@127.0.0.1:5432/ofpay_test \
  cargo test -p ofpay-api --test chain_flow -- --ignored live_
```

It is not part of `ci-gate` because CI has no Besu node; `blockchain/README.md`
covers generating the network and deploying the contract.

## Not implemented yet

Nothing in the P1 backend close-out: sync `Idempotency-Key` replay, reconciliation
history, the chain-exhausted admin retry and idempotency-record retention cleanup
are all implemented. Conflicts are frozen as reviews and resolved by admins;
admitted transactions and awarded claims are submitted by the chain worker and
settle on confirmation. The endpoint contracts live in `docs/API.md`; do not
invent different shapes when extending them.
