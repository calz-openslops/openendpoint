-- Tool 4: Computer Remote actions & Software Deployment persistence

CREATE TABLE IF NOT EXISTS software_packages (
    id          TEXT PRIMARY KEY,
    name        TEXT NOT NULL,
    version     TEXT NOT NULL DEFAULT '1.0.0',
    os          TEXT NOT NULL DEFAULT 'any',
    install_cmd TEXT NOT NULL,
    notes       TEXT NOT NULL DEFAULT '',
    created_by  TEXT NOT NULL,
    created_at  BIGINT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_software_packages_created ON software_packages (created_at DESC);

CREATE TABLE IF NOT EXISTS deployment_jobs (
    id           TEXT PRIMARY KEY,
    package_id   TEXT REFERENCES software_packages(id) ON DELETE SET NULL,
    package_name TEXT NOT NULL,
    agent_id     TEXT REFERENCES agents(id) ON DELETE CASCADE,
    status       TEXT NOT NULL DEFAULT 'queued',
    output       TEXT NOT NULL DEFAULT '',
    created_by   TEXT NOT NULL,
    created_at   BIGINT NOT NULL,
    updated_at   BIGINT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_deployment_jobs_created ON deployment_jobs (created_at DESC);
CREATE INDEX IF NOT EXISTS idx_deployment_jobs_agent ON deployment_jobs (agent_id, status);

CREATE TABLE IF NOT EXISTS remote_actions (
    id         TEXT PRIMARY KEY,
    agent_id   TEXT REFERENCES agents(id) ON DELETE CASCADE,
    kind       TEXT NOT NULL,
    status     TEXT NOT NULL DEFAULT 'queued',
    detail     TEXT NOT NULL DEFAULT '',
    created_by TEXT NOT NULL,
    created_at BIGINT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_remote_actions_created ON remote_actions (created_at DESC);
