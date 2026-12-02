# OFPAY

Offline-first, QR-based payments for unreliable connectivity. A sender holds a
backend-signed allowance, signs a payment on-device, and shows an `OFPAY1` QR; the
recipient verifies it offline. The chain is a notary, not a validator.

## Status

| Area | State |
| --- | --- |
| Cryptographic engine (`crates/payment-engine`) | Implemented: canonical CBOR, domain separation, Ed25519, `tx_id`, offline verify, golden vectors |
| Engine C ABI (`crates/payment-engine-ffi`) | Implemented: JSON-over-C decode/verify plus ABI v2 creation/preflight (signing bytes, allowance hash, encode QR, tx_id) |
| Mobile app (`apps/mobile`) | Flutter UI in progress; Dart FFI wiring and on-device keys pending |
| API / database | Not yet implemented (contracts in `docs/`) |
| Blockchain notary (`blockchain/contracts`) | Implemented: Solidity notary, Foundry tests, deploy script and local QBFT guide (`blockchain/README.md`) |

`main` and `master` are protected: PR + code-owner review, strict required `ci-gate`.
Feature work targets `master`; `main` moves only via a promotion PR (see `docs/BRANCHING.md`).

## Repository layout

```
apps/mobile/              Flutter app
crates/payment-engine/    canonical bytes, crypto, validation, vector generator
crates/payment-engine-ffi/ JSON-over-C ABI consumed by Dart
blockchain/               Solidity notary + Foundry tests (local QBFT network generated, ignored)
services/api/             Rust/Axum HTTP service (planned)
database/                 PostgreSQL migrations (planned)
blockchain/               Besu/QBFT + Solidity notary (planned)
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
flutter analyze --no-fatal-infos --no-fatal-warnings
flutter test
```

## Docs

- [`docs/PRD.md`](docs/PRD.md) — product requirements and locked decisions (§§20–21)
- [`docs/architecture.md`](docs/architecture.md) — components, data model, flows, state machine
- [`docs/FFI.md`](docs/FFI.md) — engine C ABI: envelopes, functions, JSON fields, flows
- [`docs/API.md`](docs/API.md) — HTTP contract (envelope, errors, endpoints)
- [`docs/BRANCHING.md`](docs/BRANCHING.md) — branching, review and promotion rules
- [`docs/threat-model.md`](docs/threat-model.md) — threats and mitigations
- [`blockchain/README.md`](blockchain/README.md) — local Besu/QBFT network and notary deployment
- [`CONTRIBUTING.md`](CONTRIBUTING.md) — how to claim a workstream and open a PR

## License

Apache-2.0. See [`LICENSE`](LICENSE).
