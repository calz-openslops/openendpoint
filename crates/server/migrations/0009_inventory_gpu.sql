-- Phase 2.6 (Tool 3): GPU hardware model column on agents + backfill from latest telemetry extra.

ALTER TABLE agents ADD COLUMN IF NOT EXISTS gpu_model TEXT NOT NULL DEFAULT '';

UPDATE agents a
SET gpu_model = COALESCE(m.gpu_name, '')
FROM (
    SELECT DISTINCT ON (agent_id)
        agent_id,
        NULLIF(TRIM(extra->>'gpu_name'), '') AS gpu_name
    FROM metrics
    WHERE extra ? 'gpu_name'
    ORDER BY agent_id, ts DESC
) m
WHERE a.id = m.agent_id
  AND a.gpu_model = ''
  AND m.gpu_name IS NOT NULL;
