-- OFPAY on-chain audit checkpoints (`docs/architecture.md` §4.7).
--
-- The DB↔chain audit detects divergence between Postgres and the notary, but
-- both are writable by the operator. A checkpoint commits the exact reconciled
-- `tx_id` set to a hash that is written to the notary, so a later rewrite of
-- the database (or of an old chain record) no longer matches the immutable
-- anchor. Anchors form a hash chain through `previous_hash`.
--
-- `registrations` is a sorted snapshot of every confirmed `tx_id` at the time
-- the checkpoint was taken. It is stored so the hash can be recomputed exactly;
-- without it a verifier could not distinguish a legitimate later confirmation
-- from an edited historical record.

CREATE TABLE chain_checkpoints (
    epoch               bigint PRIMARY KEY CHECK (epoch > 0),
    chain_id            bigint NOT NULL CHECK (chain_id > 0),
    from_block          bigint NOT NULL CHECK (from_block >= 0),
    to_block            bigint NOT NULL CHECK (to_block >= from_block),
    tx_count            bigint NOT NULL CHECK (tx_count >= 0),
    root                text NOT NULL CHECK (root ~ '^[0-9a-f]{64}$'),
    checkpoint_hash     text NOT NULL UNIQUE
                        CHECK (checkpoint_hash ~ '^[0-9a-f]{64}$'),
    previous_hash       text CHECK (previous_hash IS NULL
                                    OR previous_hash ~ '^[0-9a-f]{64}$'),
    registrations       text[] NOT NULL,
    status              text NOT NULL
                        CHECK (status IN ('pending', 'submitted', 'anchored',
                                          'failed', 'superseded')),
    anchor_tx_hash      text UNIQUE
                        CHECK (anchor_tx_hash IS NULL
                               OR anchor_tx_hash ~ '^0x[0-9a-f]{64}$'),
    -- Informational: a crash between the chain accepting the anchor and this
    -- row being updated is recovered through `checkpointAt`, which does not
    -- expose the anchor's block, so `anchored` rows may have no block.
    anchor_block_number bigint
                        CHECK (anchor_block_number IS NULL
                               OR anchor_block_number >= 0),
    last_error          text,
    created_at          timestamptz NOT NULL DEFAULT now(),
    updated_at          timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT chain_checkpoints_count_chk
        CHECK (cardinality(registrations) = tx_count)
);

CREATE INDEX chain_checkpoints_status_idx ON chain_checkpoints (status);
