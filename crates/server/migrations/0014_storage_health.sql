-- Phase 3.4 (Tool 1): Live per-drive internal storage telemetry (usage, thermal, lifespan, read/write throughput).
-- Excludes USB flash drives and external USB drives.

ALTER TABLE agents ADD COLUMN IF NOT EXISTS storage_health JSONB NOT NULL DEFAULT '[]'::jsonb;
