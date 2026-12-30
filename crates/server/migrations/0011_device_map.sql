-- Phase 3.1 (Tool 7 · Device Map): Last known device GPS/IP location, history trail, and missing-device watch.

ALTER TABLE agents ADD COLUMN IF NOT EXISTS last_lat DOUBLE PRECISION;
ALTER TABLE agents ADD COLUMN IF NOT EXISTS last_lng DOUBLE PRECISION;
ALTER TABLE agents ADD COLUMN IF NOT EXISTS location_accuracy_m DOUBLE PRECISION;
ALTER TABLE agents ADD COLUMN IF NOT EXISTS location_source TEXT NOT NULL DEFAULT '';
ALTER TABLE agents ADD COLUMN IF NOT EXISTS location_label TEXT NOT NULL DEFAULT '';
ALTER TABLE agents ADD COLUMN IF NOT EXISTS location_isp TEXT NOT NULL DEFAULT '';
ALTER TABLE agents ADD COLUMN IF NOT EXISTS location_updated_at BIGINT;
ALTER TABLE agents ADD COLUMN IF NOT EXISTS is_missing BOOLEAN NOT NULL DEFAULT FALSE;
ALTER TABLE agents ADD COLUMN IF NOT EXISTS missing_note TEXT NOT NULL DEFAULT '';
ALTER TABLE agents ADD COLUMN IF NOT EXISTS missing_marked_at BIGINT;

CREATE TABLE IF NOT EXISTS agent_locations (
    id          BIGSERIAL PRIMARY KEY,
    agent_id    TEXT NOT NULL REFERENCES agents(id) ON DELETE CASCADE,
    lat         DOUBLE PRECISION NOT NULL,
    lng         DOUBLE PRECISION NOT NULL,
    accuracy_m  DOUBLE PRECISION,
    source      TEXT NOT NULL DEFAULT 'ip',
    label       TEXT NOT NULL DEFAULT '',
    ip          TEXT NOT NULL DEFAULT '',
    isp         TEXT NOT NULL DEFAULT '',
    ts          BIGINT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_agent_locations_agent_ts
    ON agent_locations (agent_id, ts DESC);
