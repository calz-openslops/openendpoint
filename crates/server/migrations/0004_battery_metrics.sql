-- Laptop battery charge, lifespan (health %), cycle count and state
ALTER TABLE metrics ADD COLUMN IF NOT EXISTS battery_pct DOUBLE PRECISION;
ALTER TABLE metrics ADD COLUMN IF NOT EXISTS battery_health_pct DOUBLE PRECISION;
ALTER TABLE metrics ADD COLUMN IF NOT EXISTS battery_cycles INTEGER;
ALTER TABLE metrics ADD COLUMN IF NOT EXISTS battery_state TEXT;
