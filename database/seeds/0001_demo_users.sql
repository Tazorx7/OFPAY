-- Demo users and wallets for local development and the two-phone acceptance run.
--
-- Safe to re-run: nothing is updated, nothing is topped up, and a phone number
-- that already belongs to a different user simply leaves that user alone.
--
-- Passwords (argon2id, the same `Argon2::default()` the API verifies with):
--   +233200000001 -> ofpay-demo-a
--   +233200000002 -> ofpay-demo-b
--   +233200000003 -> ofpay-demo-admin
--
-- Balances use the default OFPAY_WALLET_SEED_MINOR (500,000 pesewas). If a
-- deployment raises that value, new registrations get more than these rows.
--
-- What is deliberately absent: devices, allowances, transactions, reviews and
-- chain rows. Devices must be enrolled by the phone that will sign (their seeds
-- live in the device keystore), and allowances are issued by `POST /allowances`
-- so the issuer signature is the server's, not a fixture.

INSERT INTO users (id, phone_e164, password_hash, display_name)
VALUES
    ('11111111-1111-4111-8111-111111111111', '+233200000001',
     '$argon2id$v=19$m=19456,t=2,p=1$eUf/3Ra9GNLU/LaAnhNDpQ$TcP67aUaL3Q3kJI8Qs8zRh8IAoACeiRC0/9SoJPv+oA',
     'Ama Mensah'),
    ('22222222-2222-4222-8222-222222222222', '+233200000002',
     '$argon2id$v=19$m=19456,t=2,p=1$85xXtyXGAdZ7SEA5AEF6Yw$z5gFsGTTCEPCS9ieCVYsBTB96dc7UjyDaGT+Si2kD0o',
     'Kwame Owusu'),
    ('33333333-3333-4333-8333-333333333333', '+233200000003',
     '$argon2id$v=19$m=19456,t=2,p=1$8gHOPaa1T+2oDoRy7WVI5A$iL6vBb8JvRlRZxkL0kY+FpZVwvRHamGAqL6sisInwzA',
     'Demo Admin')
ON CONFLICT DO NOTHING;

-- One wallet per seeded user. The WHERE clauses keep this a no-op when the
-- phone was already taken by someone else, or when the wallet already exists.
INSERT INTO wallets (id, user_id, available_minor, reserved_minor, version)
SELECT seed.wallet_id, seed.user_id, seed.available_minor, 0, 0
FROM (
    VALUES
        ('aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaa1'::uuid,
         '11111111-1111-4111-8111-111111111111'::uuid, 500000::bigint),
        ('aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaa2'::uuid,
         '22222222-2222-4222-8222-222222222222'::uuid, 500000::bigint),
        ('aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaa3'::uuid,
         '33333333-3333-4333-8333-333333333333'::uuid, 500000::bigint)
) AS seed(wallet_id, user_id, available_minor)
WHERE EXISTS (SELECT 1 FROM users u WHERE u.id = seed.user_id)
  AND NOT EXISTS (SELECT 1 FROM wallets w WHERE w.user_id = seed.user_id)
ON CONFLICT DO NOTHING;
