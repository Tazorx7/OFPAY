# OFPAY threat model (agreed P0 and P1 decisions)

**Status:** agreed P0 and P1 decisions (see `PRD.md` §§20–21). The engine, its C ABI, the Solidity notary, the full Axum API, the chain worker, the Vault-backed backend signer, the DB↔chain integrity audit and periodic on-chain checkpoints are implemented; this document makes PRD §9's limitations explicit rather than hiding them.

## 1. Principle and trust boundaries

PRD §19: OFPAY does **not** perform offline consensus. Phones exchange and locally verify signed payments; the backend is the authority; the permissioned chain is a tamper-evident record of **reconciled** transactions only.

| Boundary | Trusted for | Not trusted for |
| --- | --- | --- |
| Device key store | Signing with the device key (StrongBox preferred; Keystore/software fallback documented as weaker) | Resistance to a rooted device or physical extraction |
| Mobile app / SQLite | Local verification, pending-queue display, counter persistence | Final settlement, authoritative balance, authoritative time |
| Axum backend | Balances, reservations, expiry, conflict decisions, chain submission | Nothing — it is the authority but is still audited via events |
| Besu/QBFT contract | Duplicate `tx_id` registration, event evidence | Validation, balances, privacy |
| QR channel | Transport of raw CBOR signed bytes (`OFPAY1`) | Confidentiality; display text that is not bound in the signature |

Assets: device private keys, backend allowance issuer key, signed allowances, pending transactions, simulated wallet balances, canonical payload format. No real money, bank or mobile-money integration (PRD §4).

## 2. Layered defences

Preventive → detective → corrective:

| Threat | Preventive | Detective | Corrective / residual |
| --- | --- | --- | --- |
| Replay of an old payment | Ed25519 signature, domain strings, `tx_id` hash, device-wide counter | `UNIQUE(tx_id)`; `counter > last_seen` CAS | `DUPLICATE_TX` returns prior status; replayed counter → `REVIEW_REQUIRED` |
| Duplicate submission | Idempotency key (`user_id, device_id, route, key`, canonicalised-body hash, 7-day retention) + `batch_id` + `tx_id` | Per-item status comparison; replays recompute current state | No second debit; prior status returned |
| Double spend via copied wallet / restored backup / cloned device | Reserved allowance bound to device `key_id`; monotonic counter; cumulative cap | Two claims with same allowance/counter or conflicting spends during the 5-min contest window | One claim settles, loser frozen → `REVIEW_REQUIRED`; **cannot be prevented offline in software** |
| Allowance reuse / overspend | `allowance_hash` bound in payment; signed cap; full allowance in QR | `consumed_minor + amount <= max` with `checked_add`; `ALLOWANCE_EXHAUSTED` | Conflict freeze; unused reserve held for review |
| Tampered QR payload | Signature over canonical CBOR; recipient wallet ID bound; `chain_context`; `OFPAY1` header | Backend re-verifies with registered keys and recomputes `tx_id` | `SIGNATURE_INVALID` / `TX_ID_MISMATCH` → `REJECTED`; UI shows only verified fields |
| Expired allowance or payment | Signed `expires_at`; short-lived validity | **Strict server-time check, no grace** | `EXPIRED` (422); unused reserve auto-released at expiry + contest window unless under review |
| Clock skew / backdated claim | Device timestamps signed but advisory only | Server time authoritative; batch ordering by `server_received_at` | A backdated `created_at_device` cannot win "first" status |
| Rolled-back device clock revives expired payment (A4) | `meta.server_time` anchored to a monotonic reference; persisted in SQLite `meta`; `effectiveServerNow` refuses unknown/stale/rolled-back time | `test/server_clock_test.dart` covers rollback and staleness | Offline verify and payment creation refuse: "Server time unavailable; connect to the network once" |
| Rooted / jailbroken device | StrongBox preferred; software fallback labelled weaker; private key never in Dart (opaque key handles) | None — root status is not reliably detectable on all platforms | Key extraction means full compromise of that device; recovery = new `device_id`/key, admin revocation via `key_id` validity windows |
| MITM on API connection | TLS by default; certificate-pinning decision deferred (see below) | None currently | Pinning decision recorded as an open item; no certificate-pinning in MVP |
| MITM/tampering on internal service calls (Vault, Besu RPC) | HTTPS with certificate validation (native root store, webpki fallback); plain HTTP refused except loopback, and for remote Vault only with explicit `OFPAY_VAULT_ALLOW_INSECURE_HTTP=true`; bounded 5 s connect and 10 s/30 s request deadlines; response caps (Vault 64 KiB, Besu 4 MiB); malformed RPC results are transport errors | Vault audit logs and Besu node logs/audit; cap and parse failures surface as transport errors and retries | A remote Vault explicitly opted into plaintext HTTP is unencrypted; certificate pinning for service endpoints is not implemented |
| Verify used as cross-account oracle or DoS | Verify looks up only the caller's own device and allowance; foreign IDs return the same invalid result; per-user 60 requests per 15 min limiter | Generic invalid responses do not distinguish foreign IDs; rate-limited responses carry `retry_after_secs` | Limiter is in-process per API instance; multi-instance deployments rely on front-proxy rate limiting |
| Stuck release row starving expired allowances | Invariant failures quarantined (`release_failed_at`/`release_error`) with one `allowance_release_failed` event; each row claimed with `FOR UPDATE SKIP LOCKED` | Quarantine event and columns are visible for operator review | Quarantined row stays `active` until the data is repaired and `release_failed_at` cleared |
| Audit history erased or nulled via user deletion | `ON DELETE RESTRICT` user foreign keys on `admins`, `admin_events`, `review_votes` and `reconciliation_events`; append-only events; hourly cleanup only removes expired sessions, device challenges and idempotency records | Reconciliation/admin events remain queryable for review | No user-delete endpoint exists; a future soft-delete flow must preserve audit rows |
| Canonicalisation drift / cross-protocol reuse | One Rust engine owns canonical CBOR; domain strings inside signed bytes; fixed field set; immutable `v1/` vectors | Golden vectors in engine/FFI CI (`cargo test --workspace`), committed and checked for drift | `SCHEMA_UNSUPPORTED` / signature failure; no silent field changes; schema bumps get `v2/` |
| QR size / scan failure | Raw binary CBOR + compact 8-byte `key_id`; 600 B target / 800 B hard cap at ECC M | Golden-vector size fixture fails CI above target | No multi-frame QR in MVP; a real oversize requires review, not silent field changes |
| Chain failure / stuck submission | Outbox written in same DB commit as validation; held during contest window | Bounded backoff with attempt counter | Retry exhaustion → `REVIEW_REQUIRED`; never `RECONCILED` without receipt |
| Silent DB↔chain divergence (faked settlement, edited chain record, unknown registration) | Backend remains the authority; chain write path restricted to the immutable backend signer | DB↔chain audit runs every `OFPAY_CHAIN_AUDIT_INTERVAL_SECS` (default 300 s) and on demand via `GET /blockchain/audit`; diffs confirmed records against `TransactionRegistered` logs (block/hash too) and flags chain registrations the DB does not know or has parked | Findings logged and surfaced to admins; the operator investigates from Postgres + signed payloads. Detection assumes the audit is actually run and the node retains logs |
| History rewrite (DB and chain records edited together to deny a settled payment) | Periodic checkpoints anchor the reconciled `tx_id` set as a hash chain on the notary, signed by the same immutable backend signer | Every `OFPAY_CHAIN_CHECKPOINT_INTERVAL_SECS` (default 900 s) a checkpoint is anchored; the audit recomputes its root/hash, reads `checkpointAt`, verifies the `previous_hash` link and requires every committed id to remain confirmed | A rewritten row no longer matches the immutable anchor; detection still depends on running the audit, and a validator majority can rewrite the chain itself (limitation 9) |
| On-chain privacy leak | Notary stores `txId` only + minimal event (`txId`, submitter, time); immutable `backendSigner` (zero-address constructor guard) | No amount, wallet ID or identity fields in call/event; Foundry tests cover duplicates and unauthorised callers | No pause/admin/rotation key in MVP; disputes stay off-chain |
| Backend signer key theft or misuse | Key stored in Vault KV and read once at startup by a policy-scoped token or AppRole login (inline `BACKEND_SIGNER_PRIVATE_KEY` only for local development); loaded key checked against `BACKEND_SIGNER_ADDRESS`; never logged and zeroized on drop | Vault audit device records every read; the worker logs the signer address at startup; unauthorised registrations revert on-chain | The notary only accepts `backendSigner`, so a stolen key cannot be used for anything but duplicate reverts; a compromised API host can still read the key while the worker runs (see limitation 11); rotation needs a contract redeploy in the MVP |
| Malicious or monopolised dispute decision | App-level `admins` table (`Tazorx7`, `asarepok`, `Neequaye279`, changeable via `/admins`); recusal of involved admins | 2-of-3 distinct approvals recorded in append-only `review_decisions`; admin changes append events | Owner alone cannot resolve; late conflicts after chain submission are not reversed |

## 3. Honest limitations to demonstrate

1. **Offline double spending is not prevented.** Two signed payments against the same allowance can both be locally verified. The backend detects the conflict at sync. Demonstrate this with PRD §15's double-spending simulation: two `LOCALLY_VERIFIED` payments → one `RECONCILED`, one `REVIEW_REQUIRED`.
2. **Rollback/cloning is indistinguishable.** A restored backup with an old counter is rejected by server-side CAS, but the original device and a clone sharing the same key look identical. Recovery re-enrols with a new key; evidence of the old conflict is retained.
3. **Late conflicts cannot undo chain records.** QBFT finality plus the 5-minute contest window reduce but do not eliminate a conflicting claim arriving after submission. Such claims stay as off-chain evidence; no on-chain reversal exists in MVP.
4. **Allowances can expire while offline.** Users may hold unusable credentials; UI must show advisory local expiry and authoritative server status after sync.
5. **Software key storage is extractable on rooted devices.** StrongBox is preferred where supported; the software fallback is documented as weaker.
6. **Old-key overlap is a real exposure window.** After user rotation, a compromised old key can still authorise against its existing allowances until `min(24h, allowance.expires_at)`. Short allowance lifetimes keep the window small; admin revocation overrides it immediately.
7. **QR size is a measured metric with a fixed budget (PRD §15).** The QR carries the full signed allowance so the recipient can verify offline; raw CBOR with 8-byte `key_id` targets 600 B, hard cap 800 B at ECC M, verified by golden-vector CI.
8. **Besu/QBFT gate reaffirmed.** Complexity is accepted for the MVP; DevOps adds initial infrastructure later.
9. **QBFT with four validators is `f = 1`.** The chain survives one Byzantine node; two colluding validators — or an operator running all four — can rewrite history in principle. The notary is tamper-evident against outsiders and a single compromised node, **not** against a validator majority or the operator.
10. **The chain only proves registration and checkpoint facts, and only if checked.** It stores `txId → true` plus a `TransactionRegistered(txId, submitter, timestamp)` event and periodic checkpoint hashes — no amounts, wallets or decisions. The DB↔chain audit and checkpoint verification (item 1 above) are what make tampering detectable; a chain that is never audited is storage, not a control. The audit also depends on the node retaining the registration logs (a pruned node audits only its retained window).
11. **The signer key is only as safe as the API host at runtime.** Vault keeps the key out of the environment, images and the repository, scopes reads by policy and audits them, but Vault Transit cannot sign secp256k1, so the worker must hold the key in process memory to sign. A compromised API host can read it while the worker runs; an HSM (or a separate signing service) is the next step if that becomes unacceptable. The notary's `backendSigner` is immutable, so rotating the key also needs a contract redeploy in the MVP.
12. **Certificate pinning is deferred.** The mobile app uses the platform TLS stack without certificate pinning in the MVP. The decision is recorded as open; pinning can be added when the API endpoint is stable and a pinned-cert update path exists. Until then, a compromised CA or compromised device trust store enables MITM on the API channel; offline verification (A4) and signed payloads limit the blast radius to auth/enrolment transactions, not settled payments.
13. **Internal service transport is validated TLS, not pinned.** Vault and Besu clients verify certificates against the host trust store (native roots with webpki fallback) or use loopback HTTP for a local agent/node. A compromised CA could MITM service calls, and an operator can explicitly opt a remote Vault into plaintext HTTP with `OFPAY_VAULT_ALLOW_INSECURE_HTTP=true`, which removes transport confidentiality; production should use HTTPS with a private CA.

## 4. Test scenarios from PRD §15

| Scenario | Expected result under these decisions |
| --- | --- |
| Offline payment | Two devices exchange QR; recipient verifies both signatures locally; state `PENDING_SYNC` |
| Synchronisation | Batch accepted per item; outbox held for contest window; status moves to `BLOCKCHAIN_SUBMISSION` |
| Invalid signature | `SIGNATURE_INVALID` 422 → `REJECTED`; golden vector covers tampered bytes |
| Replay attempt | Same `tx_id` returns prior status; different bytes → `DUPLICATE_TX_DIFFERENT_PAYLOAD`; old counter → `COUNTER_REPLAY` |
| Double-spending simulation | One claim settles, one `REVIEW_REQUIRED`; 2-of-3 admin review can award either before chain submission |
| Interrupted sync | Repeated batch/key replays produce identical per-item statuses and no second debit (7-day idempotency window) |
| Expired allowance | Strict server-time rejection with no grace; reserve released after expiry + contest window |
| Clock tamper (device rolled back) | Expired payment rejected even with device clock wound back; server-time anchor wins | `test/server_clock_test.dart` |
| Chain failure | Retry backoff; after 5 attempts `REVIEW_REQUIRED`; no `RECONCILED` without receipt |
| Key rotation | Old key accepted inside overlap, rejected after; continued counter accepted; revoked key rejected |
| Signer key custody | Worker starts with a Vault-issued key (HTTPS-validated or loopback transport), verifies it against `BACKEND_SIGNER_ADDRESS` and signs; a rejected token, wrong path or address mismatch stops the worker with an error instead of retrying forever |
| Verify scoping | Foreign device/allowance returns `valid=false` with a generic reason; the 61st call per user in 15 minutes returns `RATE_LIMITED` (429) |
| Release invariant failure | Bad row is quarantined with `release_failed_at`/`release_error` and one `allowance_release_failed` event; later rows still release; clearing `release_failed_at` retries it |
| Notary contract | `forge test`: one registration accepted, duplicate reverts `AlreadyRegistered`, unauthorised caller reverts; local deploy guide verifies bytecode, `backendSigner()` and `isRegistered` |
| Golden vectors | Engine/backend/mobile decode the same `v1/` fixtures; CI fails on drift or QR oversize |

## 5. Operational notes

- Admin decisions, admin-list changes, auto-release, key rotation/revocation and conflict outcomes are append-only events; no silent rewrites.
- The DB↔chain audit runs on a timer in the chain worker and on demand at `GET /blockchain/audit` (app admin); findings are logged with `kind`, `tx_id`/`epoch` so an operator can investigate. Checkpoints are anchored on the same timer family and verified on every audit pass. Both are read-only and never on the payment path.
- Only accepted claims go on-chain; the contract stores `tx_id` (the SHA-256 hash) only — no network field, PII, private keys or sensitive payloads.
- All server configuration (caps, contest window, backoff, release delay, issuer keys) is versioned and reviewed like code.
- The backend signer key is provisioned through Vault (`services/api/src/vault.rs`): a KV v1/v2 read over HTTPS with certificate validation or loopback HTTP (a local Vault or Vault Agent sidecar; remote plaintext requires `OFPAY_VAULT_ALLOW_INSECURE_HTTP=true`), authenticated by a token (inline or `OFPAY_VAULT_TOKEN_FILE` from an agent/secret mount) or AppRole. `BACKEND_SIGNER_PRIVATE_KEY` remains for local development only. An invalid configuration stops the chain worker with an error; transient RPC/Vault failures are retried every 30 s.
- Outbound service transport is hardened: HTTPS certificate validation, loopback-only plaintext by default, bounded connect/request deadlines and response sizes (Vault 10 s/64 KiB, Besu 30 s/4 MiB), with malformed RPC results treated as transport errors. There is no certificate pinning for these service-to-service calls.
- Expired idempotency records, sessions and device challenges are swept hourly (auth rows in bounded batches); a release row that cannot pass its invariant is quarantined with an audit event rather than blocking later allowances. `SIGINT`/`SIGTERM` drains HTTP requests and stops background workers within 15 s per task.
- CI is live in `.github/workflows/ci.yml`; the golden-vector and FFI tests run there, and `ci-gate` is required on `main` and `master`.
