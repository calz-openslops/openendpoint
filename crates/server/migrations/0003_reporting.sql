-- Tool 6: Custom Reports & Custom Dashboards persistence

CREATE TABLE IF NOT EXISTS custom_reports (
    id          TEXT PRIMARY KEY,
    name        TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    config      JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_by  TEXT NOT NULL,
    created_at  BIGINT NOT NULL,
    updated_at  BIGINT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_custom_reports_updated ON custom_reports (updated_at DESC);

CREATE TABLE IF NOT EXISTS custom_dashboards (
    id          TEXT PRIMARY KEY,
    name        TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    widgets     JSONB NOT NULL DEFAULT '[]'::jsonb,
    hours       INTEGER NOT NULL DEFAULT 24,
    created_by  TEXT NOT NULL,
    created_at  BIGINT NOT NULL,
    updated_at  BIGINT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_custom_dashboards_updated ON custom_dashboards (updated_at DESC);
