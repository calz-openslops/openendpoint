#!/usr/bin/env bash
# Build an RPM package for the Phoenix agent.
# Uses a local rpmbuild when available, otherwise a disposable Rocky Linux
# container (Docker) so the package can be produced from any Linux host.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DIST="${PHOENIX_DIST:-$ROOT/agents-dist}"
VERSION="${PHOENIX_VERSION:-$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -1)}"
BIN="$DIST/phoenix-agent-linux-x86_64"

if [ ! -f "$BIN" ]; then
  echo "error: $BIN not found. Run scripts/build-agents.sh first." >&2
  exit 1
fi

render_spec() {
  local out="$1"
  sed "s/@VERSION@/$VERSION/g" "$ROOT/packaging/rpm/phoenix-agent.spec" > "$out"
}

if command -v rpmbuild >/dev/null 2>&1; then
  WORK="$(mktemp -d)"
  trap 'rm -rf "$WORK"' EXIT
  mkdir -p "$WORK"/{BUILD,BUILDROOT,RPMS,SOURCES,SPECS,SRPMS}
  cp "$BIN" "$WORK/SOURCES/phoenix-agent-linux-x86_64"
  cp "$ROOT/packaging/phoenix-agent.service" "$WORK/SOURCES/phoenix-agent.service"
  cp "$ROOT/packaging/agent.toml.example" "$WORK/SOURCES/agent.toml.example"
  render_spec "$WORK/SPECS/phoenix-agent.spec"
  rpmbuild -bb --define "_topdir $WORK" "$WORK/SPECS/phoenix-agent.spec"
  OUT="$(find "$WORK/RPMS" -name '*.rpm' | head -1)"
  cp "$OUT" "$DIST/phoenix-agent.rpm"
  echo "built $DIST/phoenix-agent.rpm"
  exit 0
fi

if ! command -v docker >/dev/null 2>&1; then
  echo "error: rpmbuild is not installed and Docker is unavailable." >&2
  echo "Install rpm-build, or build the spec in a Rocky/Fedora container:" >&2
  echo "  packaging/rpm/phoenix-agent.spec" >&2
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
    cp agents-dist/phoenix-agent-linux-x86_64 "$TOP/SOURCES/"
    cp packaging/phoenix-agent.service "$TOP/SOURCES/"
    cp packaging/agent.toml.example "$TOP/SOURCES/"
    sed "s/@VERSION@/$VERSION/g" packaging/rpm/phoenix-agent.spec > "$TOP/SPECS/phoenix-agent.spec"
    rpmbuild -bb --define "_topdir $TOP" "$TOP/SPECS/phoenix-agent.spec" >/dev/null
    OUT=$(find "$TOP/RPMS" -name "*.rpm" | head -1)
    cp "$OUT" agents-dist/phoenix-agent.rpm
    cp "$OUT" agents-dist/$(basename "$OUT")
    chown "$HOST_UID:$HOST_GID" agents-dist/*.rpm
    echo "built agents-dist/phoenix-agent.rpm"
  '
