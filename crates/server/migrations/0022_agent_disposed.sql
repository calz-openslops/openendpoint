ALTER TABLE agents
    ADD COLUMN IF NOT EXISTS disposed_at BIGINT;

CREATE INDEX IF NOT EXISTS idx_agents_disposed_at
    ON agents(disposed_at);
