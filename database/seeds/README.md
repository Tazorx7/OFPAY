# Demo seeds

Rows that make a local stack usable without hand-crafting fixtures: two payer
wallets and one app admin. Everything else in OFPAY is produced by the system
(devices by enrolment, allowances by `POST /allowances`, settlements by the chain
worker), so seeding it would only create state the engine cannot verify.

These files are **not** migrations. The SQLx migrator and the CI `migrations` job
only read `database/migrations/*.sql`; nothing here runs automatically.

## Apply

Migrations first, then the seeds:

```bash
export DATABASE_URL=postgres://ofpay:ofpay@127.0.0.1:5432/ofpay_test
for f in database/migrations/*.sql; do
  psql "$DATABASE_URL" -v ON_ERROR_STOP=1 -f "$f"
done
for f in database/seeds/*.sql; do
  psql "$DATABASE_URL" -v ON_ERROR_STOP=1 -f "$f"
done
```

Re-running is safe: the inserts are `ON CONFLICT DO NOTHING` and never top up a
balance or change a password.

## Accounts

| Phone | Password | Display name | Wallet |
| --- | --- | --- | --- |
| `+233200000001` | `ofpay-demo-a` | Ama Mensah | `aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaa1` |
| `+233200000002` | `ofpay-demo-b` | Kwame Owusu | `aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaa2` |
| `+233200000003` | `ofpay-demo-admin` | Demo Admin | `aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaa3` |

Each wallet starts at **500,000 pesewas**, which is `OFPAY_WALLET_SEED_MINOR`'s
default. The hashes are argon2id (`m=19456,t=2,p=1`) produced with the same
`argon2` crate and defaults the API verifies with, so `POST /auth/login` works
with the passwords above.

Verify:

```bash
psql "$DATABASE_URL" -c "
  SELECT u.phone_e164, u.display_name, w.available_minor
  FROM users u JOIN wallets w ON w.user_id = u.id
  ORDER BY u.phone_e164;"
```

## Admin bootstrap

The `admins` table is not seeded directly — the API creates those rows at startup
from configuration, and only for users that already exist. To make
`+233200000003` an admin, start the service with:

```bash
export OFPAY_INITIAL_ADMINS='phone=+233200000003;login=Tazorx7'
```

Review decisions need two of three admin votes, so for a full demo run either
add a second entry to that list or insert a second admin through `POST /admins`
with an existing admin's token.

## Why there is no issuer key here

The allowance issuer key is never in the database. It comes from
`OFPAY_ISSUER_SEED` (development) or HashiCorp Vault (`OFPAY_VAULT_ADDR`, see
`services/api/README.md` §"Signer key"), and `GET /config/keys` derives the
public key from it. A seed file with a private key would be exactly the kind of
secret the repository is scanned for.
