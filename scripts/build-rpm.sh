#!/usr/bin/env bash
# Build an RPM package for the OpenEndpoint agent.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DIST="${OPENENDPOINT_DIST:-$ROOT/agents-dist}"
VERSION="${OPENENDPOINT_VERSION:-$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -1)}"
BIN="$DIST/openendpoint-agent-linux-x86_64"

if [ ! -f "$BIN" ]; then
  echo "error: $BIN not found. Run scripts/build-agents.sh first." >&2
  exit 1
fi

render_spec() {
  local out="$1"
  sed "s/@VERSION@/$VERSION/g" "$ROOT/packaging/rpm/openendpoint-agent.spec" > "$out"
}

if command -v rpmbuild >/dev/null 2>&1; then
  WORK="$(mktemp -d)"
  trap 'rm -rf "$WORK"' EXIT
  mkdir -p "$WORK"/{BUILD,BUILDROOT,RPMS,SOURCES,SPECS,SRPMS}
  cp "$BIN" "$WORK/SOURCES/openendpoint-agent-linux-x86_64"
  cp "$ROOT/packaging/openendpoint-agent.service" "$WORK/SOURCES/openendpoint-agent.service"
  cp "$ROOT/packaging/agent.toml.example" "$WORK/SOURCES/agent.toml.example"
  render_spec "$WORK/SPECS/openendpoint-agent.spec"
  rpmbuild -bb --define "_topdir $WORK" "$WORK/SPECS/openendpoint-agent.spec"
  OUT="$(find "$WORK/RPMS" -name '*.rpm' | head -1)"
  cp "$OUT" "$DIST/openendpoint-agent.rpm"
  echo "built $DIST/openendpoint-agent.rpm"
  exit 0
fi

if ! command -v docker >/dev/null 2>&1; then
  echo "error: rpmbuild is not installed and Docker is unavailable." >&2
  exit 1
fi

echo "rpmbuild not found; building in a Rocky Linux 9 container"
docker run --rm \
  -e HOST_UID="$(id -u)" -e HOST_GID="$(id -g)" -e VERSION="$VERSION" \
  -v "$ROOT:/work" -w /work \
  rockylinux:9 \
  bash -euc '
    dnf -y install rpm-build systemd-rpm-macros >/dev/null
    TOP=/tmp/rpmbuild
    mkdir -p "$TOP"/{BUILD,BUILDROOT,RPMS,SOURCES,SPECS,SRPMS}
    cp agents-dist/openendpoint-agent-linux-x86_64 "$TOP/SOURCES/"
    cp packaging/openendpoint-agent.service "$TOP/SOURCES/"
    cp packaging/agent.toml.example "$TOP/SOURCES/"
    sed "s/@VERSION@/$VERSION/g" packaging/rpm/openendpoint-agent.spec > "$TOP/SPECS/openendpoint-agent.spec"
    rpmbuild -bb --define "_topdir $TOP" "$TOP/SPECS/openendpoint-agent.spec" >/dev/null
    OUT=$(find "$TOP/RPMS" -name "*.rpm" | head -1)
    cp "$OUT" agents-dist/openendpoint-agent.rpm
    cp "$OUT" agents-dist/$(basename "$OUT")
    chown "$HOST_UID:$HOST_GID" agents-dist/*.rpm
    echo "built agents-dist/openendpoint-agent.rpm"
  '
