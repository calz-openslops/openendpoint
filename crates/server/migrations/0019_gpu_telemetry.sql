-- Per-GPU telemetry snapshot (auto-detected GPU 0 integrated Intel/AMD + discrete GPUs)
ALTER TABLE agents
    ADD COLUMN IF NOT EXISTS gpu_telemetry JSONB NOT NULL DEFAULT '[]'::jsonb;
