-- Migration: create idempotency_keys table (wallet_db)
-- Service: wallet
-- Down migration

DROP TABLE IF EXISTS idempotency_keys;