-- OpenEndpoint PostgreSQL initial schema
CREATE EXTENSION IF NOT EXISTS pg_trgm;

CREATE TABLE IF NOT EXISTS users (
    id            TEXT PRIMARY KEY,
    username      TEXT NOT NULL UNIQUE,
    password_hash TEXT NOT NULL,
    role          TEXT NOT NULL DEFAULT 'admin',
    created_at    BIGINT NOT NULL,
    last_login    BIGINT,
    disabled      BOOLEAN NOT NULL DEFAULT FALSE
);
CREATE INDEX IF NOT EXISTS idx_users_username_lower ON users (LOWER(username));

CREATE TABLE IF NOT EXISTS settings (
    key        TEXT PRIMARY KEY,
    value      TEXT NOT NULL,
    updated_at BIGINT NOT NULL
);

CREATE TABLE IF NOT EXISTS agents (
    id              TEXT PRIMARY KEY,
    name            TEXT NOT NULL,
    hostname        TEXT NOT NULL,
    os              TEXT NOT NULL,
    platform        TEXT NOT NULL,
    arch            TEXT NOT NULL,
    version         TEXT NOT NULL DEFAULT '0.0.0',
    agent_key_hash  TEXT NOT NULL UNIQUE,
    tags            JSONB NOT NULL DEFAULT '[]'::jsonb,
    last_seen       BIGINT,
    enrolled_at     BIGINT NOT NULL,
    pending_update  BOOLEAN NOT NULL DEFAULT FALSE,
    update_status   JSONB,
    notes           TEXT NOT NULL DEFAULT '',
    disabled        BOOLEAN NOT NULL DEFAULT FALSE
);
CREATE INDEX IF NOT EXISTS idx_agents_last_seen ON agents (last_seen);
CREATE INDEX IF NOT EXISTS idx_agents_hostname ON agents (hostname);
CREATE INDEX IF NOT EXISTS idx_agents_name_lower ON agents (LOWER(name));

CREATE TABLE IF NOT EXISTS metrics (
    id             BIGSERIAL PRIMARY KEY,
    agent_id       TEXT NOT NULL REFERENCES agents(id) ON DELETE CASCADE,
    ts             BIGINT NOT NULL,
    cpu_pct        DOUBLE PRECISION NOT NULL DEFAULT 0,
    mem_used       BIGINT NOT NULL DEFAULT 0,
    mem_total      BIGINT NOT NULL DEFAULT 0,
    swap_used      BIGINT NOT NULL DEFAULT 0,
    swap_total     BIGINT NOT NULL DEFAULT 0,
    load1          DOUBLE PRECISION NOT NULL DEFAULT 0,
    cpu_temp_c     DOUBLE PRECISION,
    gpu_temp_c     DOUBLE PRECISION,
    gpu_pct        DOUBLE PRECISION,
    cpu_power_w    DOUBLE PRECISION,
    gpu_power_w    DOUBLE PRECISION,
    system_power_w DOUBLE PRECISION,
    power_source   TEXT,
    net_rx_bps     DOUBLE PRECISION NOT NULL DEFAULT 0,
    net_tx_bps     DOUBLE PRECISION NOT NULL DEFAULT 0,
    disk_read_bps  DOUBLE PRECISION NOT NULL DEFAULT 0,
    disk_write_bps DOUBLE PRECISION NOT NULL DEFAULT 0,
    disk_used      BIGINT NOT NULL DEFAULT 0,
    disk_total     BIGINT NOT NULL DEFAULT 0,
    uptime_s       BIGINT NOT NULL DEFAULT 0,
    process_count  BIGINT,
    fps_avg        DOUBLE PRECISION,
    fps_max        DOUBLE PRECISION,
    fps_low1       DOUBLE PRECISION,
    extra          JSONB
);
CREATE INDEX IF NOT EXISTS idx_metrics_agent_ts_desc ON metrics (agent_id, ts DESC);
CREATE INDEX IF NOT EXISTS idx_metrics_ts_desc ON metrics (ts DESC);

CREATE TABLE IF NOT EXISTS logs (
    id          BIGSERIAL PRIMARY KEY,
    agent_id    TEXT NOT NULL REFERENCES agents(id) ON DELETE CASCADE,
    ts          BIGINT NOT NULL,
    source      TEXT NOT NULL,
    severity    TEXT NOT NULL,
    category    TEXT NOT NULL,
    message     TEXT NOT NULL,
    raw         TEXT,
    fingerprint TEXT,
    created_at  BIGINT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_logs_agent_ts_desc ON logs (agent_id, ts DESC);
CREATE INDEX IF NOT EXISTS idx_logs_ts_desc ON logs (ts DESC);
CREATE INDEX IF NOT EXISTS idx_logs_severity_ts ON logs (severity, ts DESC);
CREATE INDEX IF NOT EXISTS idx_logs_category_ts ON logs (category, ts DESC);
CREATE INDEX IF NOT EXISTS idx_logs_fingerprint ON logs (agent_id, fingerprint, ts DESC);
CREATE INDEX IF NOT EXISTS idx_logs_message_trgm ON logs USING GIN (message gin_trgm_ops);
CREATE INDEX IF NOT EXISTS idx_logs_source_trgm ON logs USING GIN (source gin_trgm_ops);

CREATE TABLE IF NOT EXISTS alert_rules (
    id            TEXT PRIMARY KEY,
    name          TEXT NOT NULL,
    kind          TEXT NOT NULL,
    operator      TEXT NOT NULL DEFAULT 'gt',
    threshold     DOUBLE PRECISION NOT NULL,
    severity      TEXT NOT NULL DEFAULT 'warning',
    cooldown_secs BIGINT NOT NULL DEFAULT 600,
    enabled       BOOLEAN NOT NULL DEFAULT TRUE,
    agent_id      TEXT REFERENCES agents(id) ON DELETE CASCADE,
    telegram      BOOLEAN NOT NULL DEFAULT TRUE,
    created_at    BIGINT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_alert_rules_kind ON alert_rules (kind) WHERE enabled = TRUE;

CREATE TABLE IF NOT EXISTS alerts (
    id              TEXT PRIMARY KEY,
    agent_id        TEXT REFERENCES agents(id) ON DELETE CASCADE,
    rule_id         TEXT REFERENCES alert_rules(id) ON DELETE SET NULL,
    severity        TEXT NOT NULL,
    title           TEXT NOT NULL,
    message         TEXT NOT NULL,
    status          TEXT NOT NULL DEFAULT 'open',
    created_at      BIGINT NOT NULL,
    acknowledged_at BIGINT,
    resolved_at     BIGINT,
    resolved_by     TEXT,
    resolution_note TEXT,
    meta            JSONB
);
CREATE INDEX IF NOT EXISTS idx_alerts_created_desc ON alerts (created_at DESC);
CREATE INDEX IF NOT EXISTS idx_alerts_status_created ON alerts (status, created_at DESC);
CREATE INDEX IF NOT EXISTS idx_alerts_agent_created ON alerts (agent_id, created_at DESC);

CREATE TABLE IF NOT EXISTS agent_versions (
    id         TEXT PRIMARY KEY,
    version    TEXT NOT NULL,
    platform   TEXT NOT NULL,
    arch       TEXT NOT NULL,
    filename   TEXT NOT NULL,
    path       TEXT NOT NULL,
    sha256     TEXT NOT NULL,
    size       BIGINT NOT NULL,
    notes      TEXT NOT NULL DEFAULT '',
    is_latest  BOOLEAN NOT NULL DEFAULT TRUE,
    created_at BIGINT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_versions_platform ON agent_versions (platform, arch, is_latest);

CREATE TABLE IF NOT EXISTS audit_log (
    id     BIGSERIAL PRIMARY KEY,
    ts     BIGINT NOT NULL,
    actor  TEXT NOT NULL,
    action TEXT NOT NULL,
    detail TEXT NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS idx_audit_ts_desc ON audit_log (ts DESC);

CREATE TABLE IF NOT EXISTS notification_log (
    id      BIGSERIAL PRIMARY KEY,
    ts      BIGINT NOT NULL,
    channel TEXT NOT NULL,
    success BOOLEAN NOT NULL,
    detail  TEXT NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS idx_notification_ts_desc ON notification_log (ts DESC);
