-- OFPAY chain submission records (`docs/architecture.md` §4.7).
--
-- The outbox row is the work queue; this table is the durable record of what the
-- notary accepted for a transaction. One row per `tx_id`, updated as the signed
-- Ethereum transaction moves from submission to a mined receipt.
--
-- `blockchain_tx_hash` is the hash returned by `eth_sendRawTransaction`. It is
-- nullable because a duplicate `AlreadyRegistered` revert is mapped to success
-- without a new hash: the original registration is already on chain.

CREATE TABLE blockchain_records (
    tx_id               text PRIMARY KEY
                        REFERENCES transactions (tx_id) ON DELETE CASCADE,
    chain_id            bigint NOT NULL CHECK (chain_id > 0),
    blockchain_tx_hash  text UNIQUE
                        CHECK (blockchain_tx_hash IS NULL
                               OR blockchain_tx_hash ~ '^0x[0-9a-f]{64}$'),
    block_number        bigint CHECK (block_number IS NULL OR block_number >= 0),
    status              text NOT NULL
                        CHECK (status IN ('submitted', 'confirming',
                                          'confirmed', 'failed')),
    confirmed_at        timestamptz,
    updated_at          timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT blockchain_records_confirmed_chk
        CHECK ((status = 'confirmed') = (confirmed_at IS NOT NULL))
);

CREATE INDEX blockchain_records_status_idx ON blockchain_records (status);
