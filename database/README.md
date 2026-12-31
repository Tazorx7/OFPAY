# Database

PostgreSQL migrations for the OFPAY API. The schema contract is
[`docs/architecture.md` §3](../docs/architecture.md); money is `bigint` pesewas
with `CHECK >= 0`, timestamps are `timestamptz` (UTC).

| Migration | Contents |
| --- | --- |
| `0001_core_auth.sql` | `users`, `wallets`, `sessions` |
| `0002_devices.sql` | `devices`, `device_public_keys`, `device_challenges` |
| `0003_allowances.sql` | `offline_allowances` |
| `0004_idempotency.sql` | `idempotency_keys` |
| `0005_admins.sql` | `admins`, `admin_events` |
| `0006_transactions.sql` | `transactions`, `blockchain_outbox`, `reconciliation_events` |
| `0007_reviews.sql` | `reviews`, `review_claims`, `review_votes`; live-state partial unique indexes on `transactions` |
| `0008_chain_records.sql` | `blockchain_records`; one durable record per submitted `tx_id`, nullable hash for `AlreadyRegistered` |
| `0009_chain_checkpoints.sql` | `chain_checkpoints`; monotonic epochs, committed `registrations` snapshot, `checkpoint_hash`/`previous_hash` anchor chain |
| `0010_audit_hardening.sql` | release quarantine columns (`release_failed_at`, `release_error`) and `ON DELETE RESTRICT` audit FKs on admins, admin events, review votes and reconciliation events |

## Rules

- **Append-only.** Never edit a migration that has been merged; add the next
  numbered file. The CI `migrations` job applies every file with
  `psql -v ON_ERROR_STOP=1` in glob order.
- **One concern per file.** Name it `<4-digit version>_<snake_case>.sql`.
- The API runs the same files at startup through the SQLx runtime migrator, so
  both paths must stay compatible with plain `psql`.

## Apply locally

```bash
DATABASE_URL=postgres://ofpay:ofpay@127.0.0.1:5432/ofpay_test
for f in database/migrations/*.sql; do
  psql "$DATABASE_URL" -v ON_ERROR_STOP=1 -f "$f"
done
```

Or just start the service: `cargo run -p ofpay-api` applies pending migrations.

Optional demo rows live in [`seeds/`](seeds/README.md) (three users with wallets,
`psql -f` after the migrations). Seeds are not migrations and never run
automatically; CI only applies `migrations/*.sql`.
