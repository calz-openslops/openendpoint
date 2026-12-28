-- Phase 2.4: Direct software installer uploads, PowerShell/Display Portal actions,
-- and Emergency Full-Screen Take-Control Broadcasts.

ALTER TABLE software_packages ADD COLUMN IF NOT EXISTS source_type TEXT NOT NULL DEFAULT 'command';
ALTER TABLE software_packages ADD COLUMN IF NOT EXISTS filename TEXT NOT NULL DEFAULT '';
ALTER TABLE software_packages ADD COLUMN IF NOT EXISTS file_path TEXT NOT NULL DEFAULT '';
ALTER TABLE software_packages ADD COLUMN IF NOT EXISTS file_size BIGINT NOT NULL DEFAULT 0;
ALTER TABLE software_packages ADD COLUMN IF NOT EXISTS sha256 TEXT NOT NULL DEFAULT '';
ALTER TABLE software_packages ADD COLUMN IF NOT EXISTS silent_args TEXT NOT NULL DEFAULT '';

ALTER TABLE remote_actions ADD COLUMN IF NOT EXISTS command TEXT NOT NULL DEFAULT '';
ALTER TABLE remote_actions ADD COLUMN IF NOT EXISTS output TEXT NOT NULL DEFAULT '';
ALTER TABLE remote_actions ADD COLUMN IF NOT EXISTS updated_at BIGINT NOT NULL DEFAULT 0;

CREATE TABLE IF NOT EXISTS emergency_broadcasts (
    id           TEXT PRIMARY KEY,
    preset       TEXT NOT NULL DEFAULT 'custom',
    title        TEXT NOT NULL,
    message      TEXT NOT NULL,
    severity     TEXT NOT NULL DEFAULT 'emergency',
    scope_type   TEXT NOT NULL DEFAULT 'all',
    scope_value  TEXT NOT NULL DEFAULT '',
    agent_ids    JSONB NOT NULL DEFAULT '[]'::jsonb,
    fullscreen   BOOLEAN NOT NULL DEFAULT TRUE,
    play_sound   BOOLEAN NOT NULL DEFAULT TRUE,
    lock_input   BOOLEAN NOT NULL DEFAULT FALSE,
    require_ack  BOOLEAN NOT NULL DEFAULT TRUE,
    status       TEXT NOT NULL DEFAULT 'active',
    ack_count    INTEGER NOT NULL DEFAULT 0,
    target_count INTEGER NOT NULL DEFAULT 0,
    triggered_by TEXT NOT NULL,
    cleared_by   TEXT,
    created_at   BIGINT NOT NULL,
    cleared_at   BIGINT
);
CREATE INDEX IF NOT EXISTS idx_emergency_broadcasts_status ON emergency_broadcasts (status, created_at DESC);
