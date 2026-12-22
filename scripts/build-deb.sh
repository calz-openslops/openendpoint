#!/usr/bin/env bash
# Build a self-contained Debian package for the Phoenix agent.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DIST="${PHOENIX_DIST:-$ROOT/agents-dist}"
VERSION="${PHOENIX_VERSION:-$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -1)}"
ARCH="${PHOENIX_DEB_ARCH:-amd64}"
BIN="$DIST/phoenix-agent-linux-x86_64"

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

install -Dm755 "$BIN" "$WORK/usr/local/bin/phoenix-agent"
install -Dm644 "$ROOT/packaging/phoenix-agent.service" "$WORK/lib/systemd/system/phoenix-agent.service"
install -Dm644 "$ROOT/packaging/agent.toml.example" "$WORK/usr/share/doc/phoenix-agent/agent.toml.example"
mkdir -p "$WORK/DEBIAN"

cat > "$WORK/DEBIAN/control" <<EOF
Package: phoenix-agent
Version: $VERSION
Section: admin
Priority: optional
Architecture: $ARCH
Maintainer: Phoenix <ops@phoenix-monitor.local>
Depends: ca-certificates
Recommends: systemd
Installed-Size: $(du -sk "$WORK" | cut -f1)
Homepage: https://github.com/phoenix-monitor
Description: Phoenix telemetry and security agent
 Collects hardware usage, temperatures, power draw, network throughput,
 security/error logs and optional gaming telemetry, then ships it to a Phoenix
 server. The binary is statically linked against musl and runs on any modern
 Linux distribution.
EOF

cat > "$WORK/DEBIAN/postinst" <<'EOF'
#!/bin/sh
set -e
if command -v systemctl >/dev/null 2>&1; then
  systemctl daemon-reload || true
fi
cat <<'MSG'

Phoenix agent installed.

Enroll this machine:
  sudo phoenix-agent enroll --server https://your-phoenix-server --key phx_enroll_...

Then start it at boot:
  sudo phoenix-agent install-service
  # or: sudo systemctl enable --now phoenix-agent

MSG
exit 0
EOF

cat > "$WORK/DEBIAN/prerm" <<'EOF'
#!/bin/sh
set -e
if [ "$1" = remove ] && command -v systemctl >/dev/null 2>&1; then
  systemctl disable --now phoenix-agent >/dev/null 2>&1 || true
fi
exit 0
EOF

chmod 755 "$WORK/DEBIAN/postinst" "$WORK/DEBIAN/prerm"

OUT="$DIST/phoenix-agent_${VERSION}_${ARCH}.deb"
dpkg-deb --build --root-owner-group "$WORK" "$OUT" >/dev/null
cp -f "$OUT" "$DIST/phoenix-agent.deb"

echo "built $OUT"
echo "alias $DIST/phoenix-agent.deb"
