-- DocuFlow dev init: database-per-service (ADR 004).
-- Runs once on first boot of an empty pgdata volume (docker-entrypoint-initdb.d).
-- Production may split these into separate instances; services only see their own URL.

CREATE DATABASE identity_db;
CREATE DATABASE wallet_db;
CREATE DATABASE job_db;
CREATE DATABASE processing_db;
CREATE DATABASE notification_db;
