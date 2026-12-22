#!/usr/bin/env bash
# Build an Arch Linux package from the static agent binary (requires makepkg).
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DIST="${PHOENIX_DIST:-$ROOT/agents-dist}"
VERSION="${PHOENIX_VERSION:-$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -1)}"

if ! command -v makepkg >/dev/null 2>&1; then
  echo "error: makepkg is not installed. Run this on Arch Linux (or in an archlinux container)." >&2
  echo "The PKGBUILD is available at packaging/arch/PKGBUILD." >&2
  exit 1
fi
if [ ! -f "$DIST/phoenix-agent-linux-x86_64" ]; then
  echo "error: $DIST/phoenix-agent-linux-x86_64 not found. Run scripts/build-agents.sh first." >&2
  exit 1
fi

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

cp "$ROOT/packaging/arch/PKGBUILD" "$WORK/PKGBUILD"
cp "$ROOT/packaging/arch/phoenix-agent.install" "$WORK/phoenix-agent.install"
cp "$DIST/phoenix-agent-linux-x86_64" "$WORK/phoenix-agent-linux-x86_64"
cp "$ROOT/packaging/phoenix-agent.service" "$WORK/phoenix-agent.service"
cp "$ROOT/packaging/agent.toml.example" "$WORK/agent.toml.example"
sed -i "s/^pkgver=.*/pkgver=$VERSION/" "$WORK/PKGBUILD"

(
  cd "$WORK"
  makepkg --noconfirm --nodeps --force
)
cp "$WORK"/*.pkg.tar.* "$DIST/phoenix-agent.pkg.tar.zst"

echo "built $DIST/phoenix-agent.pkg.tar.zst"
