ALTER TABLE inventory_disposals
    ADD COLUMN IF NOT EXISTS disposal_status TEXT NOT NULL DEFAULT 'disposed',
    ADD COLUMN IF NOT EXISTS approved_by TEXT NOT NULL DEFAULT '',
    ADD COLUMN IF NOT EXISTS approved_at BIGINT;

CREATE INDEX IF NOT EXISTS idx_inventory_disposals_status
    ON inventory_disposals(disposal_status);
