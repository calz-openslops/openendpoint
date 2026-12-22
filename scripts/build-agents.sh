#!/usr/bin/env bash
# Build every Phoenix agent artifact used by the server's download page.
#
# Outputs into agents-dist/:
#   phoenix-agent-linux-x86_64          static musl build (distro agnostic)
#   phoenix-agent-linux-x86_64-gnu      glibc build for debugging
#   phoenix-agent-windows-x86_64.exe    Windows agent
#   Phoenix-Agent-Setup.exe             one-time Windows installer
#   phoenix-agent.deb / *.deb           Debian/Ubuntu package
#   phoenix-agent.rpm                   RHEL/Fedora/Rocky package
#   phoenix-agent.pkg.tar.zst           Arch package (when makepkg is present)
#   manifest.json                       auto-registration manifest for the server
#
# Requirements: Rust toolchain, Node is not needed here. Cross compiling to
# Windows needs x86_64-w64-mingw32-gcc. A musl toolchain is downloaded into
# .cache/musl automatically on Debian/Ubuntu hosts; otherwise one is expected
# on PATH (musl-gcc / x86_64-linux-musl-gcc).

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DIST="${PHOENIX_DIST:-$ROOT/agents-dist}"
VERSION="${PHOENIX_VERSION:-$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -1)}"
TARGET_GNU="x86_64-unknown-linux-gnu"
TARGET_MUSL="x86_64-unknown-linux-musl"
TARGET_WIN="x86_64-pc-windows-gnu"

cd "$ROOT"
mkdir -p "$DIST"

echo "Phoenix agent build $VERSION"
echo "────────────────────────────────────────────"

ensure_target() {
  local target="$1"
  if command -v rustup >/dev/null 2>&1; then
    if ! rustup target list --installed | grep -qx "$target"; then
      echo "→ installing Rust target $target"
      rustup target add "$target"
    fi
  fi
}

# Make a musl C toolchain available without root by extracting Debian packages
# into a private cache. Returns non-zero when no toolchain can be prepared.
ensure_musl() {
  if command -v x86_64-linux-musl-gcc >/dev/null 2>&1; then
    export MUSL_CC="x86_64-linux-musl-gcc"
    return 0
  fi
  if command -v musl-gcc >/dev/null 2>&1; then
    export MUSL_CC="musl-gcc"
    return 0
  fi

  local cache="$ROOT/.cache/musl"
  local root="$cache/root"
  local wrapper="$root/bin/x86_64-linux-musl-gcc"
  if [ -x "$wrapper" ]; then
    export PATH="$root/bin:$PATH"
    export MUSL_CC="x86_64-linux-musl-gcc"
    return 0
  fi
  if ! command -v apt-get >/dev/null 2>&1 || ! command -v dpkg >/dev/null 2>&1; then
    return 1
  fi

  echo "→ preparing a private musl toolchain in .cache/musl"
  mkdir -p "$cache/pkgs" "$root"
  if ! (cd "$cache/pkgs" && apt-get download musl musl-dev musl-tools >/dev/null 2>&1); then
    echo "  could not download musl packages"
    return 1
  fi
  for deb in "$cache"/pkgs/*.deb; do
    dpkg -x "$deb" "$root"
  done
  local specs="$root/usr/lib/x86_64-linux-musl/musl-gcc.specs"
  sed -i \
    "s|/usr/include/x86_64-linux-musl|$root/usr/include/x86_64-linux-musl|g; s|/usr/lib/x86_64-linux-musl|$root/usr/lib/x86_64-linux-musl|g" \
    "$specs"
  mkdir -p "$root/bin"
  cat > "$wrapper" <<EOF
#!/bin/sh
exec gcc "\$@" -specs "$specs"
EOF
  chmod +x "$wrapper"
  export PATH="$root/bin:$PATH"
  export MUSL_CC="x86_64-linux-musl-gcc"
  return 0
}

echo "→ building Linux GNU agent"
ensure_target "$TARGET_GNU"
cargo build --release -p phoenix-agent --target "$TARGET_GNU"
cp -f "target/$TARGET_GNU/release/phoenix-agent" "$DIST/phoenix-agent-linux-x86_64-gnu"

MUSL_OK=0
if ensure_musl; then
  echo "→ building static musl agent"
  ensure_target "$TARGET_MUSL"
  if CC_x86_64_unknown_linux_musl="$MUSL_CC" \
     CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER="$MUSL_CC" \
     cargo build --release -p phoenix-agent --target "$TARGET_MUSL"; then
    cp -f "target/$TARGET_MUSL/release/phoenix-agent" "$DIST/phoenix-agent-linux-x86_64"
    MUSL_OK=1
  else
    echo "  static build failed; falling back to the glibc binary"
  fi
fi
if [ "$MUSL_OK" != 1 ]; then
  cp -f "$DIST/phoenix-agent-linux-x86_64-gnu" "$DIST/phoenix-agent-linux-x86_64"
  echo "  warning: primary Linux agent is dynamically linked against glibc"
fi

if [ "${PHOENIX_BUILD_AARCH64:-0}" = 1 ]; then
  TARGET_ARM="aarch64-unknown-linux-musl"
  if command -v aarch64-linux-musl-gcc >/dev/null 2>&1; then
    echo "→ building Linux aarch64 agent"
    ensure_target "$TARGET_ARM"
    CC_aarch64_unknown_linux_musl="aarch64-linux-musl-gcc" \
      CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER="aarch64-linux-musl-gcc" \
      cargo build --release -p phoenix-agent --target "$TARGET_ARM"
    cp -f "target/$TARGET_ARM/release/phoenix-agent" "$DIST/phoenix-agent-linux-aarch64"
  else
    echo "  skipping aarch64 (aarch64-linux-musl-gcc not found)"
  fi
fi

WINDOWS_OK=0
if command -v x86_64-w64-mingw32-gcc >/dev/null 2>&1; then
  echo "→ building Windows agent"
  ensure_target "$TARGET_WIN"
  cargo build --release -p phoenix-agent --target "$TARGET_WIN"
  cp -f "target/$TARGET_WIN/release/phoenix-agent.exe" "$DIST/phoenix-agent-windows-x86_64.exe"
  WINDOWS_OK=1

  if [ "${PHOENIX_SKIP_WINDOWS_INSTALLER:-0}" != 1 ]; then
    echo "→ building Windows installer"
    PHOENIX_AGENT_EXE="$DIST/phoenix-agent-windows-x86_64.exe" \
      PHOENIX_AGENT_VERSION="$VERSION" \
      cargo build --release -p phoenix-installer --target "$TARGET_WIN"
    cp -f "target/$TARGET_WIN/release/phoenix-installer.exe" "$DIST/Phoenix-Agent-Setup.exe"
    cp -f "target/$TARGET_WIN/release/phoenix-installer.exe" "$DIST/phoenix-installer-windows-x86_64.exe"
  fi
else
  echo "  skipping Windows builds (x86_64-w64-mingw32-gcc not found)"
fi

echo "→ writing manifest.json"
entries=()
add_entry() {
  entries+=("{\"platform\":\"$1\",\"arch\":\"$2\",\"filename\":\"$3\",\"version\":\"$VERSION\",\"notes\":\"$4\"}")
}
add_entry linux x86_64 phoenix-agent-linux-x86_64 "Static Linux agent"
if [ -f "$DIST/phoenix-agent-linux-aarch64" ]; then
  add_entry linux aarch64 phoenix-agent-linux-aarch64 "Static Linux agent (aarch64)"
fi
if [ "$WINDOWS_OK" = 1 ]; then
  add_entry windows x86_64 phoenix-agent-windows-x86_64.exe "Windows agent"
fi

{
  echo "{"
  echo "  \"version\": \"$VERSION\","
  echo "  \"entries\": ["
  for i in "${!entries[@]}"; do
    comma=","
    if [ "$i" -eq "$((${#entries[@]} - 1))" ]; then comma=""; fi
    printf '    %s%s\n' "${entries[$i]}" "$comma"
  done
  echo "  ]"
  echo "}"
} > "$DIST/manifest.json"

if [ "${PHOENIX_BUILD_PACKAGES:-1}" = 1 ]; then
  echo "→ building Debian package"
  "$ROOT/scripts/build-deb.sh" || echo "  warning: Debian package failed"
  echo "→ building RPM package"
  "$ROOT/scripts/build-rpm.sh" || echo "  warning: RPM package failed"
  if command -v makepkg >/dev/null 2>&1; then
    echo "→ building Arch package"
    "$ROOT/scripts/build-arch.sh" || echo "  warning: Arch package failed"
  fi
fi

echo
echo "Artifacts in $DIST:"
ls -lh "$DIST"
