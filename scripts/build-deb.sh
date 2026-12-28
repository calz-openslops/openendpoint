#!/usr/bin/env bash
# Build a self-contained Debian package for the OpenEndpoint agent.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DIST="${OPENENDPOINT_DIST:-$ROOT/agents-dist}"
VERSION="${OPENENDPOINT_VERSION:-$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -1)}"
ARCH="${OPENENDPOINT_DEB_ARCH:-amd64}"
BIN="$DIST/openendpoint-agent-linux-x86_64"

if [ ! -f "$BIN" ]; then
  echo "error: $BIN not found. Run scripts/build-agents.sh first." >&2
  exit 1
fi
if ! command -v dpkg-deb >/dev/null 2>&1; then
  echo "error: dpkg-deb is required." >&2
  exit 1
fi

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
chmod 755 "$WORK"

install -Dm755 "$BIN" "$WORK/usr/local/bin/openendpoint-agent"
install -Dm644 "$ROOT/packaging/openendpoint-agent.service" "$WORK/lib/systemd/system/openendpoint-agent.service"
install -Dm644 "$ROOT/packaging/agent.toml.example" "$WORK/usr/share/doc/openendpoint-agent/agent.toml.example"
if [ -f "$ROOT/packaging/openendpoint-agent.desktop" ]; then
  install -Dm644 "$ROOT/packaging/openendpoint-agent.desktop" "$WORK/usr/share/applications/openendpoint-agent.desktop"
fi
if [ -f "$ROOT/assets/icons/openendpoint-256.png" ]; then
  install -Dm644 "$ROOT/assets/icons/openendpoint-256.png" "$WORK/usr/share/icons/hicolor/256x256/apps/openendpoint.png"
fi
mkdir -p "$WORK/DEBIAN"

cat > "$WORK/DEBIAN/control" <<EOF
Package: openendpoint-agent
Version: $VERSION
Section: admin
Priority: optional
Architecture: $ARCH
Maintainer: OpenEndpoint <ops@openendpoint.local>
Depends: ca-certificates
Recommends: systemd
Installed-Size: $(du -sk "$WORK" | cut -f1)
Homepage: https://github.com/openendpoint
Description: OpenEndpoint IT security endpoint reporting agent
 Collects hardware usage, temperatures, power draw, network throughput,
 and security/error logs, then ships them to an OpenEndpoint server.
 The binary is statically linked against musl and runs on any modern
 Linux distribution.
EOF

cat > "$WORK/DEBIAN/postinst" <<'EOF'
#!/bin/sh
set -e
if command -v systemctl >/dev/null 2>&1; then
  systemctl daemon-reload || true
fi
cat <<'MSG'

OpenEndpoint agent installed.

Enroll this machine:
  sudo openendpoint-agent enroll --server https://your-openendpoint-server --key oe_enroll_...

Then start it at boot:
  sudo openendpoint-agent install-service
  # or: sudo systemctl enable --now openendpoint-agent

MSG
exit 0
EOF

cat > "$WORK/DEBIAN/prerm" <<'EOF'
#!/bin/sh
set -e
if [ "$1" = remove ] && command -v systemctl >/dev/null 2>&1; then
  systemctl disable --now openendpoint-agent >/dev/null 2>&1 || true
fi
exit 0
EOF

chmod 755 "$WORK/DEBIAN/postinst" "$WORK/DEBIAN/prerm"

OUT="$DIST/openendpoint-agent_${VERSION}_${ARCH}.deb"
dpkg-deb --build --root-owner-group "$WORK" "$OUT" >/dev/null
cp -f "$OUT" "$DIST/openendpoint-agent.deb"

echo "built $OUT"
echo "alias $DIST/openendpoint-agent.deb"
