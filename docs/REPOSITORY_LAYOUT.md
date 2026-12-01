# Repository layout and workstream ownership

Folder-only map derived from `PRD.md` §14, extended with the folders already created by the payment engine work. Owner tags are **workstreams**, not named people: claim a workstream only after group discussion (`CONTRIBUTING.md`).

- **A** — Mobile application (Flutter, Android, QR, SQLite)
- **B** — Backend and database (Rust/Axum, PostgreSQL)
- **C** — Cryptographic payment engine (Rust, Ed25519, canonical CBOR)
- **D** — Blockchain infrastructure (Besu/QBFT, Solidity)
- **E** — Integration, testing and documentation
- **DevOps** — Infrastructure and CI (owned by `Neequaye279` per the P1 decision)

```text
ofpay/
├── apps/                              # A
│   └── mobile/                        # A — Flutter app: QR, SQLite, keys, sync UI
├── services/                          # B
│   └── api/                           # B — Rust/Axum HTTP service
├── crates/                            # C
│   └── payment-engine/                # C — canonical bytes + crypto contract
│       ├── src/                       # C — already on master
│       │   └── bin/                   # C — vector generator; already on master
│       └── tests/                     # C — engine tests; already on master
├── blockchain/                        # D
│   ├── contracts/                     # D — Solidity notary contract
│   ├── scripts/                       # D — deploy/call scripts
│   └── network/                       # D — Besu/QBFT node config
├── database/                          # B
│   ├── migrations/                    # B — Postgres schema
│   └── seeds/                         # B — wallet/caps/config seed data
├── docs/                              # E — frozen contracts + governance
│   └── diagrams/                      # E — architecture/flow diagrams
├── tests/                             # E — cross-layer scenarios
│   ├── vectors/                       # C generates, everyone consumes; already on master
│   │   └── v1/                        # frozen — schema bump creates v2/
│   ├── integration/                   # E
│   ├── security/                      # E
│   └── performance/                   # E
├── infrastructure/                    # DevOps
│   └── ci/                            # DevOps — compose/CI support
├── scripts/                           # C + DevOps — ci-local.sh; already on master
└── .github/                           # governance
    └── workflows/                     # DevOps — required ci-gate checks
```

Root-level files (`README.md`, `LICENSE`, `.gitignore`) are shared and stay at the root; they are not workstream-owned directories.

## Collision rules

1. **Write inside your own folder.** Cross-folder edits go through a PR that tags the owning workstream.
2. **`tests/vectors/v1/` is frozen.** Only the engine generator writes it; all layers consume it. A schema change creates `v2/`, never edits `v1/`.
3. **`docs/` is contract territory.** PRD §§20–21, `API.md`, `architecture.md` and `threat-model.md` are binding; changing them needs group agreement, not a solo edit.
4. **`.github/workflows/` is DevOps-owned.** Do not weaken `ci-gate`.
5. **Every feature branch starts from `master`; PRs target `master`.** `main` moves only via a promotion PR.
6. CODEOWNERS currently requests all write collaborators on every PR. It is not yet routed by folder; per-folder rules require an explicit workstream-to-person mapping decision.
