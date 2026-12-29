-- Migration: add request_hash to idempotency_keys (wallet_db)
-- Service: wallet
-- Down migration
-- Task: T-023

ALTER TABLE idempotency_keys DROP COLUMN request_hash;
