-- Optional per-user TOTP Two-Factor Authentication (Google Authenticator / RFC 6238)
ALTER TABLE users
    ADD COLUMN IF NOT EXISTS totp_enabled BOOLEAN NOT NULL DEFAULT FALSE,
    ADD COLUMN IF NOT EXISTS totp_secret TEXT NOT NULL DEFAULT '',
    ADD COLUMN IF NOT EXISTS totp_pending_secret TEXT NOT NULL DEFAULT '',
    ADD COLUMN IF NOT EXISTS totp_recovery_hashes JSONB NOT NULL DEFAULT '[]'::jsonb,
    ADD COLUMN IF NOT EXISTS totp_enabled_at BIGINT;
