#!/usr/bin/env bash
# Build an Arch Linux package from the static agent binary (requires makepkg).
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DIST="${OPENENDPOINT_DIST:-$ROOT/agents-dist}"
VERSION="${OPENENDPOINT_VERSION:-$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -1)}"

if ! command -v makepkg >/dev/null 2>&1; then
  echo "error: makepkg is not installed. Run this on Arch Linux (or in an archlinux container)." >&2
  echo "The PKGBUILD is available at packaging/arch/PKGBUILD." >&2
  exit 1
fi
if [ ! -f "$DIST/openendpoint-agent-linux-x86_64" ]; then
  echo "error: $DIST/openendpoint-agent-linux-x86_64 not found. Run scripts/build-agents.sh first." >&2
  exit 1
fi

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

cp "$ROOT/packaging/arch/PKGBUILD" "$WORK/PKGBUILD"
cp "$ROOT/packaging/arch/openendpoint-agent.install" "$WORK/openendpoint-agent.install"
cp "$DIST/openendpoint-agent-linux-x86_64" "$WORK/openendpoint-agent-linux-x86_64"
cp "$ROOT/packaging/openendpoint-agent.service" "$WORK/openendpoint-agent.service"
cp "$ROOT/packaging/agent.toml.example" "$WORK/agent.toml.example"
sed -i "s/^pkgver=.*/pkgver=$VERSION/" "$WORK/PKGBUILD"

(
  cd "$WORK"
  makepkg --noconfirm --nodeps --force
)
cp "$WORK"/*.pkg.tar.* "$DIST/openendpoint-agent.pkg.tar.zst"

echo "built $DIST/openendpoint-agent.pkg.tar.zst"
