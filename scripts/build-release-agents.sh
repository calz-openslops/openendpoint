#!/usr/bin/env bash
# Reproducible Docker-based cross-compilation for OpenEndpoint Linux (static musl)
# and Windows (x86_64-pc-windows-gnu + embedded Setup.exe) agent packages.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DIST="$ROOT/agents-dist"
VERSION="${OPENENDPOINT_VERSION:-$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -1)}"
mkdir -p "$DIST"

echo "=== Building OpenEndpoint Agent v$VERSION (Linux static musl + Windows x86_64) ==="

# 1) Static Linux x86_64 (musl) binary via rust:1-alpine
echo "→ [1/4] Building static Linux x86_64 (musl) agent..."
docker run --rm \
  -v "$ROOT:/src" \
  -w /src \
  -e "HOST_UID=$(id -u)" -e "HOST_GID=$(id -g)" \
  rust:1-alpine \
  sh -c 'apk add --no-cache musl-dev >/dev/null && CARGO_TARGET_DIR=/tmp/target-musl cargo build --release -p openendpoint-agent && cp /tmp/target-musl/release/openendpoint-agent /src/agents-dist/openendpoint-agent-linux-x86_64 && chown "$HOST_UID:$HOST_GID" /src/agents-dist/openendpoint-agent-linux-x86_64'

# 2) Windows x86_64 agent + Windows Setup.exe + Windows Enterprise Setup.msi via rust:1-bookworm + mingw-w64 + wixl
echo "→ [2/4] Building Windows x86_64 agent, OpenEndpoint-Agent-Setup.exe & OpenEndpoint-Agent-Setup.msi..."
docker run --rm \
  -v "$ROOT:/src" \
  -w /src \
  -e "OPENENDPOINT_AGENT_VERSION=$VERSION" \
  -e "HOST_UID=$(id -u)" -e "HOST_GID=$(id -g)" \
  rust:1-bookworm \
  bash -c '
    set -euo pipefail
    apt-get update -qq && apt-get install -y -qq --no-install-recommends gcc-mingw-w64-x86-64 binutils-mingw-w64-x86-64 wixl >/dev/null
    rustup target add x86_64-pc-windows-gnu >/dev/null 2>&1 || true
    export CARGO_TARGET_DIR=/tmp/target-win
    export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-gcc
    cargo build --release -p openendpoint-agent --target x86_64-pc-windows-gnu
    cp -f /tmp/target-win/x86_64-pc-windows-gnu/release/openendpoint-agent.exe /src/agents-dist/openendpoint-agent-windows-x86_64.exe
    OPENENDPOINT_AGENT_EXE=/src/agents-dist/openendpoint-agent-windows-x86_64.exe \
      cargo build --release -p openendpoint-installer --target x86_64-pc-windows-gnu
    cp -f /tmp/target-win/x86_64-pc-windows-gnu/release/openendpoint-installer.exe /src/agents-dist/OpenEndpoint-Agent-Setup.exe
    wixl -a x64 \
      -D Version="$OPENENDPOINT_AGENT_VERSION" \
      -D AgentExe="agents-dist/openendpoint-agent-windows-x86_64.exe" \
      -D IconPath="assets/icons/openendpoint.ico" \
      -o agents-dist/OpenEndpoint-Agent-Setup.msi \
      packaging/openendpoint-agent.wxs
    chown "$HOST_UID:$HOST_GID" \
      /src/agents-dist/openendpoint-agent-windows-x86_64.exe \
      /src/agents-dist/OpenEndpoint-Agent-Setup.exe \
      /src/agents-dist/OpenEndpoint-Agent-Setup.msi
  '

# 3) Debian package + universal Linux tarball
echo "→ [3/4] Packaging Linux .deb and .tar.gz..."
chmod +x "$DIST/openendpoint-agent-linux-x86_64"
"$ROOT/scripts/build-deb.sh"

TAR_STAGE="$(mktemp -d)"
trap 'rm -rf "$TAR_STAGE"' EXIT
mkdir -p "$TAR_STAGE/openendpoint-agent-$VERSION"
cp "$DIST/openendpoint-agent-linux-x86_64" "$TAR_STAGE/openendpoint-agent-$VERSION/openendpoint-agent"
cp "$ROOT/packaging/openendpoint-agent.service" "$TAR_STAGE/openendpoint-agent-$VERSION/"
cp "$ROOT/packaging/openendpoint-agent.desktop" "$TAR_STAGE/openendpoint-agent-$VERSION/"
cp "$ROOT/packaging/agent.toml.example" "$TAR_STAGE/openendpoint-agent-$VERSION/"
cp "$ROOT/assets/icons/openendpoint-256.png" "$TAR_STAGE/openendpoint-agent-$VERSION/openendpoint.png"
tar -C "$TAR_STAGE" -czf "$DIST/openendpoint-agent-${VERSION}-linux-x86_64.tar.gz" "openendpoint-agent-$VERSION"

# 4) Update agents-dist/manifest.json
echo "→ [4/4] Writing agents-dist/manifest.json..."
cat > "$DIST/manifest.json" <<EOF
{
  "version": "$VERSION",
  "entries": [
    {"platform":"linux","arch":"x86_64","filename":"openendpoint-agent-linux-x86_64","version":"$VERSION","notes":"Static Linux agent (musl, low-resource)"},
    {"platform":"windows","arch":"x86_64","filename":"openendpoint-agent-windows-x86_64.exe","version":"$VERSION","notes":"Windows x86_64 agent (low-resource, native UI)"}
  ]
}
EOF

echo "=== Built v$VERSION artifacts ==="
ls -lh "$DIST"
