-- Migration: create wallet_ledger table (wallet_db)
-- Service: wallet
-- Up migration
-- Task: T-020 (DATABASE.md §3.4); dedup trigger fix T-021 (ADR 006)
-- 
-- wallet_ledger is partitioned by month (created_at) for:
-- - Efficient pruning of old partitions (retention policy TBD)
-- - Better query performance on time-range scans
-- - Partition routing verified: queries with created_at filter hit specific partitions
--
-- Dedup guard (T-021, ADR 006): a unique key on (reference_id, transaction_type)
-- in a NON-partitioned wallet_ledger_dedup table. A partitioned table cannot
-- carry a unique constraint that excludes the partition key, so the guard
-- lives outside the partitioned table; the AFTER INSERT trigger inserts the
-- key and lets a duplicate raise unique_violation (23505), which rejects the
-- wallet_ledger INSERT — at-most-once DEBIT/REFUND per job_id, enforced
-- structurally and across partitions (PRD §1.3 zero double-spend).
--
-- T-021 fix: the trigger must NOT use ON CONFLICT DO NOTHING. That silently
-- accepted duplicates (a second DEBIT row per job_id was committed — double
-- spend) instead of rejecting them. Proven by tests/ledger_dedup.rs before
-- and after this fix.

-- Create partitioned table (monthly partitions via PARTITION BY RANGE)
CREATE TABLE wallet_ledger (
    id UUID NOT NULL,
    user_id UUID NOT NULL,
    amount BIGINT NOT NULL,
    transaction_type VARCHAR(20) NOT NULL CHECK (transaction_type IN ('TOPUP', 'DEBIT', 'REFUND')),
    reference_id VARCHAR(255) NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    
    PRIMARY KEY (id, created_at)
) PARTITION BY RANGE (created_at);

-- Create initial partitions (current month + next 2 months)
-- More partitions will be created automatically or via scheduled job
CREATE TABLE wallet_ledger_2026_12 PARTITION OF wallet_ledger
    FOR VALUES FROM ('2026-12-01') TO ('2027-01-01');

CREATE TABLE wallet_ledger_2027_01 PARTITION OF wallet_ledger
    FOR VALUES FROM ('2027-01-01') TO ('2027-02-01');

CREATE TABLE wallet_ledger_2027_02 PARTITION OF wallet_ledger
    FOR VALUES FROM ('2027-02-01') TO ('2027-03-01');

-- Indexes (DATABASE.md §5)
CREATE INDEX idx_wallet_ledger_user_id ON wallet_ledger (user_id);
CREATE INDEX idx_wallet_ledger_reference_id ON wallet_ledger (reference_id);
CREATE INDEX idx_wallet_ledger_created_at ON wallet_ledger (created_at DESC);
CREATE INDEX idx_wallet_ledger_user_created ON wallet_ledger (user_id, created_at DESC);

-- Dedup guard: prevent duplicate DEBIT/REFUND per job_id
-- Non-partitioned table so the unique key (reference_id, transaction_type)
-- is enforced globally — a partitioned table cannot carry a unique constraint
-- that excludes the partition key (DATABASE.md §3.4, ADR 006).
CREATE TABLE wallet_ledger_dedup (
    reference_id VARCHAR(255) NOT NULL,
    transaction_type VARCHAR(20) NOT NULL,
    created_at TIMESTAMPTZ NOT NULL,
    
    PRIMARY KEY (reference_id, transaction_type)
);

-- Trigger: insert the dedup key on every wallet_ledger INSERT. A duplicate
-- key raises unique_violation (23505) which aborts the ledger INSERT
-- (at-most-once per reference_id + transaction_type). No ON CONFLICT here —
-- swallowing the conflict would accept the duplicate (T-021 bug fix, ADR 006).
CREATE OR REPLACE FUNCTION wallet_ledger_dedup_trigger()
RETURNS TRIGGER AS $$
BEGIN
    INSERT INTO wallet_ledger_dedup (reference_id, transaction_type, created_at)
    VALUES (NEW.reference_id, NEW.transaction_type, NEW.created_at);

    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER wallet_ledger_dedup_insert
    AFTER INSERT ON wallet_ledger
    FOR EACH ROW
    EXECUTE FUNCTION wallet_ledger_dedup_trigger();

-- Comments for documentation
COMMENT ON TABLE wallet_ledger IS 'Immutable audit trail of all wallet transactions (append-only, partitioned by month)';
COMMENT ON TABLE wallet_ledger_dedup IS 'Dedup guard to prevent duplicate DEBIT/REFUND per job_id (DATABASE.md §3.4)';
COMMENT ON COLUMN wallet_ledger.amount IS 'Positive = TOPUP/REFUND, negative = DEBIT';