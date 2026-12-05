-- OFPAY review persistence and 2-of-3 decisions (P0 #7, P1 #5).
--
-- A sync conflict creates a review that freezes both claims: the already
-- accepted transaction (`first_tx_id`) and the incoming claim (`review_claims`).
-- App admins vote with one of the three documented decisions; the second
-- matching vote resolves the case in the same transaction that casts it.
--
-- Partial unique indexes replace the blanket counter constraints so a claim
-- that lost a review can stay in `transactions` as `CONFLICT` while the awarded
-- claim is inserted next to it. Only live states keep the one-claim-per-counter
-- invariant.

CREATE TABLE reviews (
    review_id    uuid PRIMARY KEY,
    state        text NOT NULL DEFAULT 'open'
                 CHECK (state IN ('open', 'resolved')),
    decision     text
                 CHECK (decision IN ('CONFIRM_FIRST', 'AWARD_OTHER', 'REJECT_BOTH')),
    reason       text NOT NULL,
    first_tx_id  text NOT NULL REFERENCES transactions (tx_id) ON DELETE RESTRICT,
    other_tx_id  text NOT NULL,
    created_at   timestamptz NOT NULL DEFAULT now(),
    resolved_at  timestamptz,
    CONSTRAINT reviews_other_unique UNIQUE (other_tx_id),
    CONSTRAINT reviews_decision_chk
        CHECK ((state = 'resolved') = (decision IS NOT NULL)),
    CONSTRAINT reviews_resolved_at_chk
        CHECK ((state = 'resolved') = (resolved_at IS NOT NULL))
);

CREATE INDEX reviews_state_idx ON reviews (state, created_at DESC);

CREATE TABLE review_claims (
    review_id           uuid PRIMARY KEY REFERENCES reviews (review_id) ON DELETE CASCADE,
    tx_id               text NOT NULL UNIQUE,
    payload_hash        bytea NOT NULL CHECK (octet_length(payload_hash) = 32),
    batch_id            uuid NOT NULL,
    allowance_id        uuid NOT NULL
                        REFERENCES offline_allowances (allowance_id) ON DELETE RESTRICT,
    sender_wallet_id    uuid NOT NULL REFERENCES wallets (id) ON DELETE RESTRICT,
    recipient_wallet_id uuid NOT NULL REFERENCES wallets (id) ON DELETE RESTRICT,
    sender_device_id    uuid NOT NULL REFERENCES devices (id) ON DELETE RESTRICT,
    sender_key_id       bytea NOT NULL CHECK (octet_length(sender_key_id) = 8),
    amount_minor        bigint NOT NULL CHECK (amount_minor > 0),
    counter             bigint NOT NULL CHECK (counter > 0),
    created_at_device   bigint NOT NULL,
    payment_expires_at  bigint NOT NULL,
    qr_b64              text NOT NULL,
    state               text NOT NULL DEFAULT 'frozen'
                        CHECK (state IN ('frozen', 'accepted', 'rejected')),
    created_at          timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX review_claims_allowance_idx ON review_claims (allowance_id);

CREATE TABLE review_votes (
    review_id      uuid NOT NULL REFERENCES reviews (review_id) ON DELETE CASCADE,
    admin_user_id  uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    decision       text NOT NULL
                   CHECK (decision IN ('CONFIRM_FIRST', 'AWARD_OTHER', 'REJECT_BOTH')),
    created_at     timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (review_id, admin_user_id)
);

-- A resolved claim must not block the awarded claim's counter.
ALTER TABLE transactions DROP CONSTRAINT transactions_device_counter_unique;
ALTER TABLE transactions DROP CONSTRAINT transactions_allowance_counter_unique;

CREATE UNIQUE INDEX transactions_device_counter_unique
    ON transactions (sender_device_id, counter)
    WHERE state NOT IN ('CONFLICT', 'REJECTED');

CREATE UNIQUE INDEX transactions_allowance_counter_unique
    ON transactions (allowance_id, counter)
    WHERE state NOT IN ('CONFLICT', 'REJECTED');
