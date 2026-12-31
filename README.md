# OFPAY

Offline-first, QR-based payments for unreliable connectivity. A sender holds a
backend-signed allowance, signs a payment on-device, and shows an `OFPAY1` QR; the
recipient verifies it offline. The chain is a notary, not a validator.

## Status

| Area | State |
| --- | --- |
| Cryptographic engine (`crates/payment-engine`) | Implemented: canonical CBOR, domain separation, Ed25519, `tx_id`, offline verify, golden vectors |
| Engine C ABI (`crates/payment-engine-ffi`) | Implemented: JSON-over-C decode/verify plus ABI v2 creation/preflight (signing bytes, allowance hash, encode QR, tx_id) |
| Mobile app (`apps/mobile`) | Implemented: 10 screens, engine FFI (17 ABI-v2 symbols), Ed25519 device key, enrolment/payment/wallet-card flows, byte-mode QR rendering, camera scanner, server-anchored clock, SQLite + sync; CI cross-compiles the native library and builds a debug APK, and `apps/mobile/tool/build_android.sh` reproduces the APK locally. Remaining: on-device acceptance and performance measurements — see [`docs/DEVICE_TESTING.md`](docs/DEVICE_TESTING.md) |
| API (`services/api`) | Implemented: envelope + `x-request-id`, `/healthz`, `/auth/*`, device enrolment/rotation/revocation, allowance issuance/discovery, allowance reserve release, `POST /transactions/sync` (held outbox + frozen reviews + `Idempotency-Key`), verify/history reads, `GET /blockchain/transaction/{id}`, reconciliation history, chain-exhausted admin retry, `/reviews` and decisions, `/admins`, `GET /wallets/me`, `GET /config/keys`, chain worker + confirmation settlement, DB↔chain audit, periodic on-chain checkpoints, Vault-backed signer (inline key for local development), hourly idempotency-record cleanup |
| Database (`database/`) | `0001_core_auth` … `0010_audit_hardening` |
| Blockchain notary (`blockchain/contracts`) | Implemented: Solidity notary, Foundry tests, deploy script and local QBFT guide (`blockchain/README.md`) |

`main` and `master` are protected: PR + code-owner review, strict required `ci-gate`.
Feature work targets `master`; `main` moves only via a promotion PR (see `docs/BRANCHING.md`).

## Repository layout

```
apps/mobile/              Flutter app
crates/payment-engine/    canonical bytes, crypto, validation, vector generator
crates/payment-engine-ffi/ JSON-over-C ABI consumed by Dart
services/api/             Rust/Axum HTTP service (auth + devices + allowances + sync/verify/history + reviews + chain worker + audit/checkpoints)
database/                 PostgreSQL migrations (0001 core auth … 0010 audit hardening) and demo seeds
blockchain/               Solidity notary + Foundry tests (local QBFT network generated, ignored)
tests/vectors/v1/         frozen golden vectors
docs/                     contracts and governance
```

Full map and ownership: [`docs/REPOSITORY_LAYOUT.md`](docs/REPOSITORY_LAYOUT.md).

## Build and test

```bash
cargo test --workspace
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
./scripts/ci-local.sh        # adds cargo audit; requires cargo-audit
```

API tests need Postgres; set `DATABASE_URL` first (CI starts one automatically):

```bash
DATABASE_URL=postgres://ofpay:ofpay@127.0.0.1:5432/ofpay_test cargo test -p ofpay-api
```

The service itself reads `DATABASE_URL` and runs the migrations in `database/migrations/`
at startup — see [`services/api/README.md`](services/api/README.md).

Solidity (requires Foundry, from `blockchain/contracts`):

```bash
forge fmt --check
forge build
forge test
```

Flutter (from `apps/mobile`):

```bash
flutter pub get
dart format --output=none --set-exit-if-changed .
flutter analyze --fatal-infos --fatal-warnings
OFPAY_ENGINE_LIB=$PWD/../../target/debug/libpayment_engine_ffi.so flutter test
```

Build the host engine first (`cargo build -p payment-engine-ffi --locked` from the
repository root) so the FFI-backed tests execute instead of skipping; see
[`apps/mobile/README.md`](apps/mobile/README.md).

## Docs

- [`docs/PRD.md`](docs/PRD.md) — product requirements and locked decisions (§§20–21)
- [`docs/architecture.md`](docs/architecture.md) — components, data model, flows, state machine
- [`docs/FFI.md`](docs/FFI.md) — engine C ABI: envelopes, functions, JSON fields, flows
- [`docs/MOBILE_INTEGRATION.md`](docs/MOBILE_INTEGRATION.md) — mobile work package: FFI binding, gaps, API shapes, acceptance
- [`docs/DEVICE_TESTING.md`](docs/DEVICE_TESTING.md) — Android APK build, demo hosting requirements and two-phone acceptance runbook
- [`docs/API.md`](docs/API.md) — HTTP contract (envelope, errors, endpoints)
- [`docs/BRANCHING.md`](docs/BRANCHING.md) — branching, review and promotion rules
- [`docs/threat-model.md`](docs/threat-model.md) — threats and mitigations
- [`blockchain/README.md`](blockchain/README.md) — local Besu/QBFT network and notary deployment
- [`CONTRIBUTING.md`](CONTRIBUTING.md) — how to claim a workstream and open a PR

## License

Apache-2.0. See [`LICENSE`](LICENSE).
