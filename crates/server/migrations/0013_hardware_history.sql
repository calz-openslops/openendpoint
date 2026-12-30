-- Phase 3.3: Device hardware & monitor spare-part tracking with 24-hour confirmed history.

CREATE TABLE IF NOT EXISTS agent_hardware_parts (
    id            BIGSERIAL PRIMARY KEY,
    agent_id      TEXT NOT NULL REFERENCES agents(id) ON DELETE CASCADE,
    part_type     TEXT NOT NULL,
    part_key      TEXT NOT NULL,
    part_label    TEXT NOT NULL,
    meta          JSONB NOT NULL DEFAULT '{}'::jsonb,
    status        TEXT NOT NULL DEFAULT 'active',
    first_seen_at BIGINT NOT NULL,
    last_seen_at  BIGINT NOT NULL,
    missing_since BIGINT,
    UNIQUE (agent_id, part_type, part_key)
);

CREATE INDEX IF NOT EXISTS idx_hw_parts_agent_status
    ON agent_hardware_parts (agent_id, status, part_type);

CREATE TABLE IF NOT EXISTS agent_hardware_history (
    id            BIGSERIAL PRIMARY KEY,
    agent_id      TEXT NOT NULL REFERENCES agents(id) ON DELETE CASCADE,
    part_type     TEXT NOT NULL,
    change_type   TEXT NOT NULL,
    old_label     TEXT NOT NULL DEFAULT '',
    new_label     TEXT NOT NULL DEFAULT '',
    old_meta      JSONB NOT NULL DEFAULT '{}'::jsonb,
    new_meta      JSONB NOT NULL DEFAULT '{}'::jsonb,
    first_seen_at BIGINT,
    last_seen_at  BIGINT,
    recorded_at   BIGINT NOT NULL,
    note          TEXT NOT NULL DEFAULT ''
);

CREATE INDEX IF NOT EXISTS idx_hw_history_agent_recorded
    ON agent_hardware_history (agent_id, recorded_at DESC);
