#!/usr/bin/env bash
# Replace the live Phoenix database with a backup produced by scripts/backup.sh
# (or by the automatic /data/backups snapshots).
set -euo pipefail
cd "$(dirname "$0")/.."

if [ "$#" -ne 1 ]; then
  echo "usage: $0 <path-to-backup.db>" >&2
  exit 1
fi

backup=$(realpath "$1")
if [ ! -f "$backup" ]; then
  echo "backup not found: $backup" >&2
  exit 1
fi

echo "This will replace the current Phoenix database with:"
echo "  $backup"
read -r -p "Type 'restore' to continue: " answer
if [ "$answer" != "restore" ]; then
  echo "cancelled"
  exit 1
fi

docker compose stop phoenix
docker run --rm \
  -v phoenix_phoenix-data:/data \
  -v "$backup":/restore.db:ro \
  alpine sh -c '
    cp /restore.db /data/phoenix.db
    rm -f /data/phoenix.db-wal /data/phoenix.db-shm
    chown 10001:10001 /data/phoenix.db
  '
docker compose start phoenix

echo "Restored. Follow the logs with: docker compose logs -f phoenix"
