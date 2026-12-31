# Repository layout and workstream ownership

Folder-only map derived from `PRD.md` §14, extended with the folders already created by the payment engine work. Entries marked *(planned)* are not in the tree yet. Owner tags are **workstreams**, not named people: claim a workstream only after group discussion (`CONTRIBUTING.md`).

- **A** — Mobile application (Flutter, Android, QR, SQLite)
- **B** — Backend and database (Rust/Axum, PostgreSQL)
- **C** — Cryptographic payment engine (Rust, Ed25519, canonical CBOR)
- **D** — Blockchain infrastructure (Besu/QBFT, Solidity)
- **E** — Integration, testing and documentation
- **DevOps** — Infrastructure and CI (owned by `Neequaye279` per the P1 decision)

```text
ofpay/
├── apps/                              # A
│   └── mobile/                        # A — Flutter app: QR, SQLite, keys, sync UI; tool/build_android.sh builds the APK
├── services/                          # B
│   └── api/                           # B — Rust/Axum HTTP service (auth, sync, reviews, chain)
├── crates/                            # C
│   ├── payment-engine/                # C — canonical bytes + crypto contract
│   │   ├── src/                       # C
│   │   │   └── bin/                   # C — vector generator
│   │   └── tests/                     # C — engine + vector tests
│   └── payment-engine-ffi/            # C — JSON-over-C ABI consumed by Dart
│       ├── src/                       # C — cdylib + rlib
│       └── tests/                     # C — FFI vector/hardening tests
├── blockchain/                        # D — notary + local QBFT guide
│   ├── README.md                      # D — Besu Quickstart + deployment/smoke-test guide
│   ├── contracts/                     # D — Foundry: src/, test/, script/, foundry.toml
│   └── network/                       # generated locally by Quickstart, gitignored
├── database/                          # B
│   ├── migrations/                    # B — Postgres schema (0001 core auth … 0010 audit hardening)
│   └── seeds/                         # B — demo users/wallets (not migrations; see seeds/README.md)
├── docs/                              # E — frozen contracts + governance
│   ├── FFI.md                         # C + E — engine C ABI reference
│   ├── API.md                         # B + E — HTTP contract
│   ├── MOBILE_INTEGRATION.md          # A + E — mobile work package and FFI binding
│   ├── DEVICE_TESTING.md              # A + E — APK build, hosting requirements, E3 device runbook
│   └── diagrams/                      # E — architecture/flow diagrams (planned)
├── tests/                             # E — cross-layer scenarios
│   ├── vectors/                       # C generates, everyone consumes
│   │   └── v1/                        # frozen — schema bump creates v2/
│   ├── integration/                   # E (planned)
│   ├── security/                      # E (planned)
│   └── performance/                   # E (planned)
├── scripts/                           # C + DevOps — ci-local.sh
└── .github/                           # governance
    └── workflows/                     # DevOps — required ci-gate checks + weekly audit
```

Root-level files (`README.md`, `LICENSE`, `.gitignore`, `.env.example`, `Cargo.toml`, `CONTRIBUTING.md`, `osv-scanner.toml`) are shared and stay at the root; they are not workstream-owned directories. `.env` and generated deployment material are ignored by Git.

## Collision rules

1. **Write inside your own folder.** Cross-folder edits go through a PR that tags the owning workstream.
2. **`tests/vectors/v1/` is frozen.** Only the engine generator writes it; all layers consume it. A schema change creates `v2/`, never edits `v1/`.
3. **`docs/` is contract territory.** PRD §§20–21, `API.md`, `architecture.md` and `threat-model.md` are binding; changing them needs group agreement, not a solo edit. `FFI.md` documents the implemented ABI and must be updated alongside any ABI change.
4. **`.github/workflows/` is DevOps-owned.** Do not weaken `ci-gate` or the weekly scheduled audit.
5. **Every feature branch starts from `master`; PRs target `master`.** `main` moves only via a promotion PR.
6. CODEOWNERS requires an owner review on every PR and is folder-routed where it matters:
   `.github/` can only be approved by `@Neequaye279` or `@Tazorx7`, and
   `CODEOWNERS` itself needs one of its listed owners. Everything else is approved by any
   listed owner, which keeps an owner-authored PR from being blocked by the
   no-self-approval rule.
