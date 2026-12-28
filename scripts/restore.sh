#!/usr/bin/env bash
# Restore the OpenEndpoint PostgreSQL database from a backup produced by scripts/backup.sh.
set -euo pipefail
cd "$(dirname "$0")/.."

if [ "$#" -ne 1 ]; then
  echo "usage: $0 <path-to-backup.sql.gz|backup.sql>" >&2
  exit 1
fi

backup=$(realpath "$1")
if [ ! -f "$backup" ]; then
  echo "backup not found: $backup" >&2
  exit 1
fi

if ! docker compose ps --status running --services | grep -qx postgres; then
  echo "PostgreSQL container is not running. Start it with: docker compose up -d postgres" >&2
  exit 1
fi

echo "This will replace the current OpenEndpoint PostgreSQL database with:"
echo "  $backup"
read -r -p "Type 'restore' to continue: " answer
if [ "$answer" != "restore" ]; then
  echo "cancelled"
  exit 1
fi

PG_USER="${POSTGRES_USER:-openendpoint}"
PG_DB="${POSTGRES_DB:-openendpoint}"

docker compose stop openendpoint || true
if [[ "$backup" == *.gz ]]; then
  gunzip -c "$backup" | docker compose exec -T postgres psql -v ON_ERROR_STOP=1 -U "$PG_USER" -d "$PG_DB"
else
  docker compose exec -T postgres psql -v ON_ERROR_STOP=1 -U "$PG_USER" -d "$PG_DB" < "$backup"
fi
docker compose exec -T redis redis-cli FLUSHDB >/dev/null 2>&1 || true
docker compose start openendpoint

echo "Restored. Follow the logs with: docker compose logs -f openendpoint"
