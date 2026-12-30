-- Migration: create tariffs table (wallet_db)
-- Service: wallet
-- Down migration (reversible)
-- Task: T-033

DROP TABLE IF EXISTS tariffs;
