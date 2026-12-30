-- Phase 3.0: Track agent real client IP (reverse-proxy aware) and transport protocol (https/http).

ALTER TABLE agents ADD COLUMN IF NOT EXISTS last_ip TEXT NOT NULL DEFAULT '';
ALTER TABLE agents ADD COLUMN IF NOT EXISTS connected_via TEXT NOT NULL DEFAULT '';
