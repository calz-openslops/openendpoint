CREATE TABLE IF NOT EXISTS inventory_disposals (
    id TEXT PRIMARY KEY,
    source_agent_id TEXT,
    hostname TEXT NOT NULL DEFAULT '',
    computer_model TEXT NOT NULL DEFAULT '',
    serial_number TEXT NOT NULL DEFAULT '',
    mac_address TEXT NOT NULL DEFAULT '',
    cpu_model TEXT NOT NULL DEFAULT '',
    gpu_model TEXT NOT NULL DEFAULT '',
    ram_detail TEXT NOT NULL DEFAULT '',
    storage_summary TEXT NOT NULL DEFAULT '',
    monitor_summary TEXT NOT NULL DEFAULT '',
    category TEXT NOT NULL DEFAULT '',
    campus TEXT NOT NULL DEFAULT '',
    floor TEXT NOT NULL DEFAULT '',
    location TEXT NOT NULL DEFAULT '',
    purchase_date TEXT NOT NULL DEFAULT '',
    purchase_price_usd DOUBLE PRECISION,
    disposal_method TEXT NOT NULL DEFAULT 'trash',
    disposal_value_usd DOUBLE PRECISION,
    recipient TEXT NOT NULL DEFAULT '',
    reason TEXT NOT NULL DEFAULT '',
    notes TEXT NOT NULL DEFAULT '',
    disposed_by TEXT NOT NULL DEFAULT '',
    disposed_at BIGINT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_inventory_disposals_at
    ON inventory_disposals(disposed_at DESC);
