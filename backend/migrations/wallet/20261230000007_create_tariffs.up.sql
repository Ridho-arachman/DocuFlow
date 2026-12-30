-- Migration: create tariffs table (wallet_db)
-- Service: wallet
-- Up migration
-- Task: T-033 (API.md §10 internal tariffs; DATABASE.md wallet_db tariffs [Proposed])
--
-- Credit tariffs per operation code (PRD §4.1). Job service reads these via
-- GET /internal/v1/tariffs to validate operation_code and snapshots the cost
-- at confirm time (jobs.credits_charged). Later tariff changes never retro-charge.

CREATE TABLE tariffs (
    operation_code VARCHAR(50) NOT NULL PRIMARY KEY,
    cost BIGINT NOT NULL CHECK (cost >= 0),
    platforms JSONB NOT NULL DEFAULT '["web","desktop","mobile"]',
    active BOOLEAN NOT NULL DEFAULT true,
    created_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

INSERT INTO tariffs (operation_code, cost, platforms, active)
VALUES
    ('IMG_TO_WEBP', 1, '["web","desktop","mobile"]'::jsonb, true),
    ('IMG_RESIZE', 1, '["web","desktop","mobile"]'::jsonb, true),
    ('PDF_COMPRESS', 3, '["web","desktop","mobile"]'::jsonb, true),
    ('PDF_MERGE', 5, '["web","desktop","mobile"]'::jsonb, true);

COMMENT ON TABLE tariffs IS 'Credit tariffs per operation code (PRD §4.1), owned by wallet service';
COMMENT ON COLUMN tariffs.operation_code IS 'Operation code (e.g. IMG_TO_WEBP, PDF_COMPRESS)';
COMMENT ON COLUMN tariffs.cost IS 'Credit cost charged at confirm time';
COMMENT ON COLUMN tariffs.platforms IS 'Platforms where this operation is available';
COMMENT ON COLUMN tariffs.active IS 'Whether the tariff is currently offered';
