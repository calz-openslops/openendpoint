-- Phoenix initial schema
PRAGMA journal_mode = WAL;
PRAGMA foreign_keys = ON;

CREATE TABLE IF NOT EXISTS users (
    id            TEXT PRIMARY KEY,
    username      TEXT NOT NULL UNIQUE,
    password_hash TEXT NOT NULL,
    role          TEXT NOT NULL DEFAULT 'admin',
    created_at    INTEGER NOT NULL,
    last_login    INTEGER
);

CREATE TABLE IF NOT EXISTS settings (
    key        TEXT PRIMARY KEY,
    value      TEXT NOT NULL,
    updated_at INTEGER NOT NULL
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
    tags            TEXT NOT NULL DEFAULT '[]',
    last_seen       INTEGER,
    enrolled_at     INTEGER NOT NULL,
    pending_update  INTEGER NOT NULL DEFAULT 0,
    update_status   TEXT,
    notes           TEXT NOT NULL DEFAULT '',
    disabled        INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS idx_agents_last_seen ON agents(last_seen);

CREATE TABLE IF NOT EXISTS metrics (
    id             INTEGER PRIMARY KEY AUTOINCREMENT,
    agent_id       TEXT NOT NULL REFERENCES agents(id) ON DELETE CASCADE,
    ts             INTEGER NOT NULL,
    cpu_pct        REAL NOT NULL DEFAULT 0,
    mem_used       INTEGER NOT NULL DEFAULT 0,
    mem_total      INTEGER NOT NULL DEFAULT 0,
    swap_used      INTEGER NOT NULL DEFAULT 0,
    swap_total     INTEGER NOT NULL DEFAULT 0,
    load1          REAL NOT NULL DEFAULT 0,
    cpu_temp_c     REAL,
    gpu_temp_c     REAL,
    gpu_pct        REAL,
    cpu_power_w    REAL,
    gpu_power_w    REAL,
    system_power_w REAL,
    power_source   TEXT,
    net_rx_bps     REAL NOT NULL DEFAULT 0,
    net_tx_bps     REAL NOT NULL DEFAULT 0,
    disk_read_bps  REAL NOT NULL DEFAULT 0,
    disk_write_bps REAL NOT NULL DEFAULT 0,
    disk_used      INTEGER NOT NULL DEFAULT 0,
    disk_total     INTEGER NOT NULL DEFAULT 0,
    uptime_s       INTEGER NOT NULL DEFAULT 0,
    process_count  INTEGER,
    fps_avg        REAL,
    fps_max        REAL,
    fps_low1       REAL,
    extra          TEXT
);
CREATE INDEX IF NOT EXISTS idx_metrics_agent_ts ON metrics(agent_id, ts);
CREATE INDEX IF NOT EXISTS idx_metrics_ts ON metrics(ts);

CREATE TABLE IF NOT EXISTS logs (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    agent_id    TEXT NOT NULL REFERENCES agents(id) ON DELETE CASCADE,
    ts          INTEGER NOT NULL,
    source      TEXT NOT NULL,
    severity    TEXT NOT NULL,
    category    TEXT NOT NULL,
    message     TEXT NOT NULL,
    raw         TEXT,
    fingerprint TEXT,
    created_at  INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_logs_agent_ts ON logs(agent_id, ts);
CREATE INDEX IF NOT EXISTS idx_logs_ts ON logs(ts);
CREATE INDEX IF NOT EXISTS idx_logs_severity ON logs(severity);

CREATE TABLE IF NOT EXISTS alert_rules (
    id            TEXT PRIMARY KEY,
    name          TEXT NOT NULL,
    kind          TEXT NOT NULL,
    operator      TEXT NOT NULL DEFAULT 'gt',
    threshold     REAL NOT NULL,
    severity      TEXT NOT NULL DEFAULT 'warning',
    cooldown_secs INTEGER NOT NULL DEFAULT 600,
    enabled       INTEGER NOT NULL DEFAULT 1,
    agent_id      TEXT REFERENCES agents(id) ON DELETE CASCADE,
    telegram      INTEGER NOT NULL DEFAULT 1,
    created_at    INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS alerts (
    id              TEXT PRIMARY KEY,
    agent_id        TEXT REFERENCES agents(id) ON DELETE CASCADE,
    rule_id         TEXT REFERENCES alert_rules(id) ON DELETE SET NULL,
    severity        TEXT NOT NULL,
    title           TEXT NOT NULL,
    message         TEXT NOT NULL,
    status          TEXT NOT NULL DEFAULT 'open',
    created_at      INTEGER NOT NULL,
    acknowledged_at INTEGER,
    resolved_at     INTEGER,
    meta            TEXT
);
CREATE INDEX IF NOT EXISTS idx_alerts_created ON alerts(created_at);
CREATE INDEX IF NOT EXISTS idx_alerts_status ON alerts(status);

CREATE TABLE IF NOT EXISTS agent_versions (
    id         TEXT PRIMARY KEY,
    version    TEXT NOT NULL,
    platform   TEXT NOT NULL,
    arch       TEXT NOT NULL,
    filename   TEXT NOT NULL,
    path       TEXT NOT NULL,
    sha256     TEXT NOT NULL,
    size       INTEGER NOT NULL,
    notes      TEXT NOT NULL DEFAULT '',
    is_latest  INTEGER NOT NULL DEFAULT 1,
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_versions_platform ON agent_versions(platform, arch, is_latest);

CREATE TABLE IF NOT EXISTS audit_log (
    id        INTEGER PRIMARY KEY AUTOINCREMENT,
    ts        INTEGER NOT NULL,
    user      TEXT NOT NULL,
    action    TEXT NOT NULL,
    detail    TEXT NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS idx_audit_ts ON audit_log(ts);

CREATE TABLE IF NOT EXISTS notification_log (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    ts         INTEGER NOT NULL,
    channel    TEXT NOT NULL,
    success    INTEGER NOT NULL,
    detail     TEXT NOT NULL DEFAULT ''
);
