-- Phase 3.2: Stable hardware device ID (SMBIOS UUID / serial / physical MAC hash) and BIOS serial number.
-- Prevents duplicate devices across agent reinstalls, Windows/Linux OS reinstalls, and hostname renames.

ALTER TABLE agents ADD COLUMN IF NOT EXISTS hardware_id TEXT NOT NULL DEFAULT '';
ALTER TABLE agents ADD COLUMN IF NOT EXISTS serial_number TEXT NOT NULL DEFAULT '';

CREATE UNIQUE INDEX IF NOT EXISTS idx_agents_hardware_id_unique
    ON agents (hardware_id)
    WHERE hardware_id <> '';
