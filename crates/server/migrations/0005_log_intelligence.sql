-- Log Intelligence: Windows/Linux security log templates (with threat levels & explanations)
-- and per-machine or global alert ignore rules.

CREATE TABLE IF NOT EXISTS log_templates (
    id                 TEXT PRIMARY KEY,
    event_id           TEXT NOT NULL DEFAULT '',
    platform           TEXT NOT NULL DEFAULT 'windows',
    title              TEXT NOT NULL,
    match_source       TEXT NOT NULL DEFAULT '',
    match_pattern      TEXT NOT NULL DEFAULT '',
    threat_level       TEXT NOT NULL DEFAULT 'low',
    explanation        TEXT NOT NULL,
    recommended_action TEXT NOT NULL DEFAULT '',
    alert_enabled      BOOLEAN NOT NULL DEFAULT TRUE,
    builtin            BOOLEAN NOT NULL DEFAULT FALSE,
    created_at         BIGINT NOT NULL,
    updated_at         BIGINT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_log_templates_threat ON log_templates (threat_level);

CREATE TABLE IF NOT EXISTS log_ignore_rules (
    id           TEXT PRIMARY KEY,
    name         TEXT NOT NULL,
    agent_id     TEXT REFERENCES agents(id) ON DELETE CASCADE,
    template_id  TEXT REFERENCES log_templates(id) ON DELETE CASCADE,
    event_id     TEXT NOT NULL DEFAULT '',
    match_source TEXT NOT NULL DEFAULT '',
    match_text   TEXT NOT NULL DEFAULT '',
    reason       TEXT NOT NULL DEFAULT '',
    enabled      BOOLEAN NOT NULL DEFAULT TRUE,
    created_by   TEXT NOT NULL DEFAULT 'system',
    created_at   BIGINT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_log_ignore_agent ON log_ignore_rules (agent_id);

ALTER TABLE logs ADD COLUMN IF NOT EXISTS event_id TEXT;
ALTER TABLE logs ADD COLUMN IF NOT EXISTS template_id TEXT REFERENCES log_templates(id) ON DELETE SET NULL;
ALTER TABLE logs ADD COLUMN IF NOT EXISTS threat_level TEXT;
ALTER TABLE logs ADD COLUMN IF NOT EXISTS alert_suppressed BOOLEAN NOT NULL DEFAULT FALSE;
CREATE INDEX IF NOT EXISTS idx_logs_threat_ts ON logs (threat_level, ts DESC);
