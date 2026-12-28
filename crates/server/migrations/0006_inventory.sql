-- Tool 3: Computer Inventory hardware specs (MAC, CPU, RAM, HDD/SSD/M.2, Monitors)
-- plus Organization, Location, Department, Assigned User, Asset Tag & auto-assignment rules.

ALTER TABLE agents ADD COLUMN IF NOT EXISTS organization TEXT NOT NULL DEFAULT '';
ALTER TABLE agents ADD COLUMN IF NOT EXISTS location TEXT NOT NULL DEFAULT '';
ALTER TABLE agents ADD COLUMN IF NOT EXISTS department TEXT NOT NULL DEFAULT '';
ALTER TABLE agents ADD COLUMN IF NOT EXISTS assigned_user TEXT NOT NULL DEFAULT '';
ALTER TABLE agents ADD COLUMN IF NOT EXISTS asset_tag TEXT NOT NULL DEFAULT '';
ALTER TABLE agents ADD COLUMN IF NOT EXISTS mac_addresses JSONB NOT NULL DEFAULT '[]'::jsonb;
ALTER TABLE agents ADD COLUMN IF NOT EXISTS cpu_model TEXT NOT NULL DEFAULT '';
ALTER TABLE agents ADD COLUMN IF NOT EXISTS ram_detail TEXT NOT NULL DEFAULT '';
ALTER TABLE agents ADD COLUMN IF NOT EXISTS storage_drives JSONB NOT NULL DEFAULT '[]'::jsonb;
ALTER TABLE agents ADD COLUMN IF NOT EXISTS monitors JSONB NOT NULL DEFAULT '[]'::jsonb;
ALTER TABLE agents ADD COLUMN IF NOT EXISTS inventory_synced_at BIGINT;

CREATE INDEX IF NOT EXISTS idx_agents_org_loc_dept ON agents (organization, location, department);

CREATE TABLE IF NOT EXISTS inventory_auto_rules (
    id           TEXT PRIMARY KEY,
    name         TEXT NOT NULL,
    match_field  TEXT NOT NULL DEFAULT 'hostname',
    match_value  TEXT NOT NULL,
    organization TEXT NOT NULL DEFAULT '',
    location     TEXT NOT NULL DEFAULT '',
    department   TEXT NOT NULL DEFAULT '',
    enabled      BOOLEAN NOT NULL DEFAULT TRUE,
    created_at   BIGINT NOT NULL
);
