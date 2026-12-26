-- Migration: create users table (identity_db)
-- Service: identity
-- Down migration

DROP INDEX IF EXISTS idx_users_role;
DROP INDEX IF EXISTS idx_users_email;
DROP TABLE IF EXISTS users;
