-- Migration: create wallet_ledger table (wallet_db)
-- Service: wallet
-- Down migration

-- Drop trigger and function
DROP TRIGGER IF EXISTS wallet_ledger_dedup_insert ON wallet_ledger;
DROP FUNCTION IF EXISTS wallet_ledger_dedup_trigger();

-- Drop dedup table
DROP TABLE IF EXISTS wallet_ledger_dedup;

-- Drop partitioned table (cascades to partitions)
DROP TABLE IF EXISTS wallet_ledger;