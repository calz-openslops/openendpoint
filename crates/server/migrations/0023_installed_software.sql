ALTER TABLE agents
    ADD COLUMN IF NOT EXISTS installed_software JSONB NOT NULL DEFAULT '[]'::jsonb,
    ADD COLUMN IF NOT EXISTS software_scanned_at BIGINT;
