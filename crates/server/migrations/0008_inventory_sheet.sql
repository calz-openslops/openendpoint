-- Phase 2.5 (Tool 3): Google-Sheets-style dynamic Inventory columns & per-computer custom cell values.

ALTER TABLE agents ADD COLUMN IF NOT EXISTS custom_fields JSONB NOT NULL DEFAULT '{}'::jsonb;

CREATE TABLE IF NOT EXISTS inventory_columns (
    id          TEXT PRIMARY KEY,
    col_key     TEXT NOT NULL UNIQUE,
    label       TEXT NOT NULL,
    data_source TEXT NOT NULL DEFAULT 'manual',
    col_type    TEXT NOT NULL DEFAULT 'text',
    width_px    INTEGER NOT NULL DEFAULT 140,
    position    INTEGER NOT NULL,
    visible     BOOLEAN NOT NULL DEFAULT TRUE,
    created_at  BIGINT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_inventory_columns_pos ON inventory_columns (position ASC);
