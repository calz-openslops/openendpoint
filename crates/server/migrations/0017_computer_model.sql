-- Auto-synced computer / motherboard model reported by the agent (editable override preserved in custom_fields)
ALTER TABLE agents
    ADD COLUMN IF NOT EXISTS computer_model TEXT NOT NULL DEFAULT '';

UPDATE inventory_columns
SET data_source = 'agent.computer_model'
WHERE col_key = 'model' AND data_source = 'manual';
