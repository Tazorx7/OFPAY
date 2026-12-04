-- OFPAY device enrolment and key lifecycle.
--
-- The private key never leaves the device. A device proves possession by
-- signing the engine's `Challenge` object (`ofpay/challenge/v1`), which binds
-- the user, device, public key and one-time nonce. Rotation keeps the old key
-- row verifiable for a bounded overlap but only one key is active per device.

CREATE TABLE devices (
    id           uuid PRIMARY KEY,
    user_id      uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    status       text NOT NULL DEFAULT 'active'
                 CHECK (status IN ('active', 'revoked')),
    -- CAS target for sync. Rotation must not reset this (P1-3).
    last_counter bigint NOT NULL DEFAULT 0 CHECK (last_counter >= 0),
    created_at   timestamptz NOT NULL DEFAULT now(),
    updated_at   timestamptz NOT NULL DEFAULT now(),
    revoked_at   timestamptz,
    CONSTRAINT devices_revoked_chk
        CHECK ((status = 'revoked') = (revoked_at IS NOT NULL))
);

CREATE INDEX devices_user_idx ON devices (user_id);

CREATE TABLE device_public_keys (
    -- 8-byte truncated SHA-256 of `public_key`, computed by the engine.
    key_id     bytea PRIMARY KEY CHECK (octet_length(key_id) = 8),
    device_id  uuid NOT NULL REFERENCES devices (id) ON DELETE CASCADE,
    public_key bytea NOT NULL UNIQUE CHECK (octet_length(public_key) = 32),
    status     text NOT NULL DEFAULT 'active'
               CHECK (status IN ('active', 'retired', 'revoked')),
    valid_from timestamptz NOT NULL DEFAULT now(),
    -- NULL means no upper bound yet (active key). Retired keys get a bound.
    valid_to   timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT device_public_keys_window_chk
        CHECK (valid_to IS NULL OR valid_to > valid_from)
);

CREATE UNIQUE INDEX device_public_keys_one_active_idx
    ON device_public_keys (device_id)
    WHERE status = 'active';
CREATE INDEX device_public_keys_device_idx ON device_public_keys (device_id);

-- One-time enrolment/rotation nonces. Scoped to the session so `POST /devices`
-- and `POST /devices/{id}/keys` never need the client to echo the nonce.
CREATE TABLE device_challenges (
    id          uuid PRIMARY KEY,
    user_id     uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    session_id  uuid NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    nonce       bytea NOT NULL UNIQUE CHECK (octet_length(nonce) = 32),
    expires_at  timestamptz NOT NULL,
    consumed_at timestamptz,
    created_at  timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX device_challenges_session_idx
    ON device_challenges (session_id, created_at DESC);
CREATE INDEX device_challenges_expiry_idx ON device_challenges (expires_at);
