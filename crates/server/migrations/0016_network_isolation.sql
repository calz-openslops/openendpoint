-- Tool 4: One-click Endpoint Network Isolation (Block Internet failsafe while preserving OpenEndpoint HTTPS/HTTP channel)
ALTER TABLE agents
    ADD COLUMN IF NOT EXISTS network_isolated BOOLEAN NOT NULL DEFAULT FALSE,
    ADD COLUMN IF NOT EXISTS isolated_at BIGINT,
    ADD COLUMN IF NOT EXISTS isolated_by TEXT NOT NULL DEFAULT '',
    ADD COLUMN IF NOT EXISTS isolated_reason TEXT NOT NULL DEFAULT '';
