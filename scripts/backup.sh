#!/usr/bin/env bash
# Create a consistent snapshot of the live Phoenix SQLite database.
# The server keeps running; SQLite's online backup API handles WAL safely.
set -euo pipefail
cd "$(dirname "$0")/.."

if ! docker compose ps --status running --services | grep -qx phoenix; then
  echo "Phoenix is not running. Start it with: docker compose up -d" >&2
  exit 1
fi

if ! docker compose exec -T phoenix sh -c 'command -v sqlite3 >/dev/null 2>&1'; then
  echo "sqlite3 is missing from the running image." >&2
  echo "Rebuild once with: docker compose up -d --build" >&2
  exit 1
fi

mkdir -p backups
stamp=$(date +%Y%m%d-%H%M%S)
tmp="/tmp/phoenix-backup-$stamp.db"

docker compose exec -T phoenix sqlite3 /data/phoenix.db ".backup '$tmp'"
docker cp "phoenix:$tmp" "backups/phoenix-$stamp.db"
docker compose exec -T phoenix rm -f "$tmp"

echo "Backup written to backups/phoenix-$stamp.db"
