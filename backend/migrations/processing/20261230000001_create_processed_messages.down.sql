-- Migration: create processed_messages table (processing_db)
-- Service: processing
-- Down migration
-- Task: T-030

DROP TABLE IF EXISTS processed_messages;
