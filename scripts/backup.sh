#!/usr/bin/env bash
# Create a consistent PostgreSQL dump of the live OpenEndpoint database.
set -euo pipefail
cd "$(dirname "$0")/.."

if ! docker compose ps --status running --services | grep -qx postgres; then
  echo "OpenEndpoint PostgreSQL is not running. Start it with: docker compose up -d" >&2
  exit 1
fi

mkdir -p backups
stamp=$(date +%Y%m%d-%H%M%S)
out="backups/openendpoint-$stamp.sql.gz"

PG_USER="${POSTGRES_USER:-openendpoint}"
PG_DB="${POSTGRES_DB:-openendpoint}"

docker compose exec -T postgres pg_dump -U "$PG_USER" -d "$PG_DB" --clean --if-exists | gzip > "$out"

echo "Backup written to $out"
