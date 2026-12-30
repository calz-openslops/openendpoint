#!/bin/sh
# OpenEndpoint Linux Agent Installer (CLI)
# Downloads the static musl agent from your server or GitHub Releases, enrolls, and starts systemd.
# Usage:
#   curl -fsSL https://github.com/calz-openslops/openendpoint/releases/latest/download/install.sh | sudo sh -s -- --server http://SERVER:10084 --key oe_enroll_...
set -eu

SERVER=""
KEY=""
NAME="$(hostname 2>/dev/null || echo unknown)"
TAGS=""
INSECURE=""
CA_CERT=""
RELEASE_URL="https://github.com/calz-openslops/openendpoint/releases/latest/download/openendpoint-agent-linux-x86_64"

while [ $# -gt 0 ]; do
  case "$1" in
    --server) SERVER="$2"; shift 2 ;;
    --key) KEY="$2"; shift 2 ;;
    --name) NAME="$2"; shift 2 ;;
    --tags) TAGS="$2"; shift 2 ;;
    --ca-cert) CA_CERT="$2"; shift 2 ;;
    --insecure) INSECURE="--insecure"; shift ;;
    *) echo "Unknown option: $1" >&2; exit 1 ;;
  esac
done

if [ -z "$SERVER" ] || [ -z "$KEY" ]; then
  echo "Usage: install.sh --server <URL> --key <enrollment-key> [--name NAME] [--tags a,b] [--ca-cert PATH] [--insecure]" >&2
  exit 1
fi
if [ "$(id -u)" -ne 0 ]; then
  echo "Run as root (use sudo)." >&2
  exit 1
fi

BIN="/usr/local/bin/openendpoint-agent"
CONFIG="/etc/openendpoint/agent.toml"
mkdir -p /etc/openendpoint /var/lib/openendpoint

CURL_FLAGS="-fsSL"
if [ -n "$INSECURE" ]; then CURL_FLAGS="$CURL_FLAGS -k"; fi
if [ -n "$CA_CERT" ]; then CURL_FLAGS="$CURL_FLAGS --cacert $CA_CERT"; fi

echo "→ Downloading OpenEndpoint Linux agent"
if ! curl $CURL_FLAGS "${SERVER%/}/download/agent/linux/x86_64" -o "$BIN" 2>/dev/null; then
  echo "→ Falling back to GitHub Release download"
  curl -fsSL "$RELEASE_URL" -o "$BIN"
fi
chmod 0755 "$BIN"

echo "→ Enrolling with $SERVER"
set -- --config "$CONFIG" enroll --server "$SERVER" --key "$KEY" --name "$NAME"
if [ -n "$TAGS" ]; then set -- "$@" --tags "$TAGS"; fi
if [ -n "$CA_CERT" ]; then set -- "$@" --ca-cert "$CA_CERT"; fi
if [ -n "$INSECURE" ]; then set -- "$@" --insecure; fi
"$BIN" "$@"

echo "→ Installing root systemd service"
"$BIN" install-service --config "$CONFIG"
echo "✅ OpenEndpoint agent installed and running. Launch UI anytime with: openendpoint-agent ui"
