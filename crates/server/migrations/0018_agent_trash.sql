-- Device Trash Bin, Remote Agent Self-Destruct, and Automatic Trash Auto-Destruct
ALTER TABLE agents
    ADD COLUMN IF NOT EXISTS trashed_at BIGINT,
    ADD COLUMN IF NOT EXISTS trashed_by TEXT NOT NULL DEFAULT '',
    ADD COLUMN IF NOT EXISTS trash_reason TEXT NOT NULL DEFAULT '',
    ADD COLUMN IF NOT EXISTS self_destruct_requested_at BIGINT;

CREATE INDEX IF NOT EXISTS idx_agents_trashed ON agents(trashed_at) WHERE trashed_at IS NOT NULL;
