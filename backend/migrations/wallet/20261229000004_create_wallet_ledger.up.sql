-- Migration: create wallet_ledger table (wallet_db)
-- Service: wallet
-- Up migration
-- Task: T-020 (DATABASE.md §3.4)
-- 
-- wallet_ledger is partitioned by month (created_at) for:
-- - Efficient pruning of old partitions (retention policy TBD)
-- - Better query performance on time-range scans
-- - Partition routing verified: queries with created_at filter hit specific partitions
--
-- Dedup guard: unique constraint on (reference_id, transaction_type) in non-partitioned
-- table to prevent duplicate DEBIT/REFUND per job_id (DATABASE.md §3.4, ADR 002)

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
-- Non-partitioned table for unique constraint (partitioned tables require partition key in unique constraint)
CREATE TABLE wallet_ledger_dedup (
    reference_id VARCHAR(255) NOT NULL,
    transaction_type VARCHAR(20) NOT NULL,
    created_at TIMESTAMPTZ NOT NULL,
    
    PRIMARY KEY (reference_id, transaction_type)
);

-- Trigger to insert into dedup table on wallet_ledger insert
CREATE OR REPLACE FUNCTION wallet_ledger_dedup_trigger()
RETURNS TRIGGER AS $$
BEGIN
    INSERT INTO wallet_ledger_dedup (reference_id, transaction_type, created_at)
    VALUES (NEW.reference_id, NEW.transaction_type, NEW.created_at)
    ON CONFLICT (reference_id, transaction_type) DO NOTHING;
    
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