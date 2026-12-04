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
| `GET /wallets/me` | Wallet id, available/reserved pesewas, version |
| `GET /config/keys` | Issuer public keys with engine-computed `key_id` |

Every response is `{ "data" | "error", "meta": { "request_id", "server_time" } }`
and carries the same `x-request-id` header.

## Run

```bash
export DATABASE_URL=postgres://ofpay:ofpay@127.0.0.1:5432/ofpay_test
export OFPAY_BIND=127.0.0.1:8080            # optional
export OFPAY_ISSUER_KEYS='<base64-pubkey>'  # optional, comma separated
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
| `OFPAY_BIND` | `127.0.0.1:8080` |

## Test

```bash
DATABASE_URL=postgres://ofpay:ofpay@127.0.0.1:5432/ofpay_test cargo test -p ofpay-api
```

Integration tests run the real router and migrations against `DATABASE_URL`. They
share the database but generate unique phone numbers, device ids and device keys,
so runs are repeatable. No external test doubles, so the SQL is exercised as
shipped.

## Not implemented yet

`POST /devices/{device_id}/revoke` (needs the app-admin guard), allowances,
`/transactions/*`, reviews, `/admins`, idempotency storage and the chain worker.
Their contracts are already in `docs/API.md`; do not invent different shapes when
adding them.
