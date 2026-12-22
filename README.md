# Phoenix

Phoenix is a self-hosted monitoring, security and power-analysis engine for PCs
and servers. A lightweight agent runs on each machine and streams telemetry to a
single Rust server with a Vue dashboard, a SQLite datastore, Telegram alerting
and self-updating agents.

It is designed for small fleets and homelabs: one `docker compose up`, a static
Linux agent for every distro, and a one-time Windows installer.

## Highlights

- **Live telemetry** — CPU, memory, swap, load, disk, network, uptime and
  process count, sampled at a configurable interval.
- **Power analytics** — CPU/GPU/system wattage from Linux RAPL, NVIDIA
  `nvidia-smi`, AMD `hwmon` and Windows `nvidia-smi`, with TDP estimates when
  hardware counters are unavailable.
- **Temperatures** — CPU and GPU sensors via `sysinfo` and vendor tooling.
- **Security and error logs** — Linux `auth.log`/`secure`/`syslog`/`messages`,
  Windows Security/System/Application/Defender event logs, suspicious-event
  heuristics and de-duplication.
- **Alerts** — threshold rules for resources, temperatures, power, disk, FPS
  and offline agents, plus security/error log rules. Per-rule cooldowns and
  Telegram delivery.
- **Custom charts** — line, area, column, bar, pie and mixed column + line,
  across one or all computers. The Analysis Studio remembers the selected
  computer, time range, chart type and metrics in the browser, so leaving the
  tab and coming back restores the same view.
- **Power reports** — weekly, monthly, yearly or custom ranges, per-computer
  and fleet totals, mean CPU/GPU/system wattage, kWh and electricity cost with
  a configurable rate (for example `0.87` per kWh).
- **Self-updating agents** — upload a new build in the UI, let agents pick it
  up on the next check-in, or force it with **Push update**. Downloads are
  verified with SHA-256.
- **Zero-reinstall deployment** — generated Linux installer, `.deb`, `.rpm`,
  Arch PKGBUILD and a Windows `.exe` installer with an embedded agent.
- **Low resource use** — Rust/tokio server, single static agent binary, SQLite
  WAL, bounded in-memory queues and automatic retention.

## Architecture

```
┌────────────────────┐        HTTPS         ┌──────────────────────────────┐
│  Phoenix agent     │  enroll / ingest     │  Phoenix server (Axum)       │
│  Linux / Windows   │ ───────────────────► │  · JWT auth + Argon2         │
│  · sysinfo         │                      │  · metrics/log ingestion     │
│  · RAPL / nvidia   │ ◄─────────────────── │  · alert engine + Telegram   │
│  · log tails       │  config / updates    │  · reports + CSV             │
│  · offline buffer  │                      │  · agent version store       │
└────────────────────┘                      │  · WebSocket live events     │
                                            └──────────────┬───────────────┘
                                                           │
                                              ┌────────────▼────────────┐
                                              │ SQLite (WAL) + web UI   │
                                              │ volume: phoenix-data    │
                                              └─────────────────────────┘
```

Workspace crates:

| Crate | Purpose |
| --- | --- |
| `crates/common` | Shared wire types, severity helpers, suspicious-log heuristics |
| `crates/server` | HTTP API, auth, ingestion, alerts, reports, static UI, downloads |
| `crates/agent` | Collection, log tailing, enrollment, buffering, self-update, service install |
| `crates/installer` | One-time Windows setup executable with an embedded agent |

## Quick start with Docker

Requirements: Docker with the Compose plugin.

```bash
cp .env.example .env
# edit .env and set PHOENIX_ADMIN_PASSWORD
chmod 600 .env
docker compose up -d --build
```

Open <http://localhost:5555>. Phoenix creates the administrator account from
`.env` on first start. If `PHOENIX_ADMIN_PASSWORD` is empty it falls back to the
first-run setup page. The enrollment key is shown under **Settings →
Deployment**; it is also printed in the server log the first time it is
generated.

### Administrator credentials and password recovery

Phoenix can bootstrap and recover the administrator account from `.env`:

```dotenv
PHOENIX_ADMIN_USERNAME=admin
PHOENIX_ADMIN_PASSWORD=choose-a-long-password
PHOENIX_ADMIN_SYNC=true
```

- On a fresh database the account is created automatically, so the first-run
  setup page is skipped.
- `PHOENIX_ADMIN_SYNC=true` makes `.env` authoritative: every restart resets
  that account's password, promotes it to `admin`, and re-enables it. This is
  the recovery path if you forget the password. Change the value in `.env` and
  run `docker compose up -d` (no rebuild needed).
- Set `PHOENIX_ADMIN_SYNC=false` after signing in if you prefer to manage the
  password from **Settings → Account**. The account is then only created on a
  fresh database; an existing password is left alone.
- Keep `.env` private (`chmod 600 .env`). Docker Compose reads it
  automatically.

### Accessing Phoenix from another machine

`localhost` only works on the machine running Docker. When you install an agent
on another PC or server, point it at the host's LAN address instead:

```bash
# on the Phoenix host
hostname -I        # e.g. 192.168.1.20
```

Then use that address for both the web UI and the agent:

```bash
curl -fsSL http://192.168.1.20:5555/download/install.sh \
  | sudo sh -s -- --key phx_enroll_...
```

The server already listens on `0.0.0.0:5555`; only the host firewall has to
allow TCP 5555. For internet-facing deployments put Phoenix behind HTTPS
(Caddy/nginx/Traefik) and use the public domain name in the agent's
`--server` flag instead of an IP address.

```bash
docker compose logs -f phoenix
```

Useful commands:

```bash
docker compose ps
docker compose logs -f
docker compose down          # keep data
docker compose down -v       # delete the SQLite volume as well
```

To expose a different host port, set `PHOENIX_PORT` in `.env`, or override it
for one run:

```bash
PHOENIX_PORT=9090 docker compose up -d
```

### Updating without losing data

The SQLite database lives in the named Docker volume `phoenix_phoenix-data`.
Rebuilding or recreating the container does **not** touch it:

```bash
# replace the source with the new version first
docker compose up -d --build
```

Never run `docker compose down -v` unless you intend to delete every metric,
log, alert and user. `docker compose down` (without `-v`) is safe.

Phoenix also writes an automatic snapshot before migrations run, at most once
per day, to `/data/backups` (the last 5 are kept). Make an on-demand backup or
restore one with:

```bash
./scripts/backup.sh
./scripts/restore.sh backups/phoenix-20261126-213000.db
```

To copy the whole data directory to another machine:

```bash
docker compose stop phoenix
docker run --rm -v phoenix_phoenix-data:/data -v "$PWD/backups":/backup alpine \
  tar czf /backup/phoenix-data.tgz -C /data .
docker compose start phoenix
```

### Docker image contents

The multi-stage `Dockerfile` builds:

1. the Vue web UI (`node`),
2. the Rust server (`rust` bookworm),
3. a static musl Linux agent (`rust` alpine),
4. a slim runtime with `ca-certificates`, `curl`, `sqlite3` and `tzdata`.

If `agents-dist/` contains Windows binaries and packages, they are copied into
the image and served at `/download/*`. The image always ships its own Linux
agent, so install scripts work even on a clean checkout.

## Local development

### Server

```bash
cargo run -p phoenix-server
```

The server listens on `0.0.0.0:5555` by default. For a separate UI dev server:

```bash
cd web
npm ci
npm run dev
```

Vite proxies `/api` and `/download` to the backend. Build the production UI
with:

```bash
cd web && npm run build     # writes web/dist
```

Then point the server at it:

```bash
PHOENIX_WEB_DIR=./web/dist PHOENIX_DATA_DIR=./data cargo run -p phoenix-server
```

### Agent

```bash
cargo build -p phoenix-agent
./target/debug/phoenix-agent enroll \
  --server http://127.0.0.1:5555 \
  --key phx_enroll_... \
  --name my-laptop \
  --tags home,linux

./target/debug/phoenix-agent run --once   # one sample, useful for smoke tests
./target/debug/phoenix-agent run          # foreground loop
```

The agent writes logs to its state directory:

- Linux root: `/var/lib/phoenix/agent.log`
- Linux non-root: `~/.local/state/phoenix/agent.log`
- Windows: `C:\ProgramData\Phoenix\agent.log`

## Configuration

Server environment variables:

| Variable | Default | Description |
| --- | --- | --- |
| `PHOENIX_BIND` | `0.0.0.0:5555` | Listen address |
| `PHOENIX_DATA_DIR` | `./data` | SQLite database and uploaded agent files |
| `PHOENIX_WEB_DIR` | `./web-dist` | Built web UI |
| `PHOENIX_AGENT_DIR` | `agents-dist` | Bundled downloads (`:` separated list) |
| `PHOENIX_DB` | `<data>/phoenix.db` | Override the SQLite path/URL |
| `PHOENIX_ADMIN_USERNAME` | `admin` | Bootstrap/recovery administrator username |
| `PHOENIX_ADMIN_PASSWORD` | unset | Create or reset the administrator password |
| `PHOENIX_ADMIN_SYNC` | `false` | Keep the env administrator's password, role and enabled state in sync on every start |
| `PHOENIX_BACKUP_ENABLED` | `true` | Write a pre-migration snapshot once per day |
| `PHOENIX_BACKUP_KEEP` | `5` | Number of automatic snapshots to keep |
| `PHOENIX_JWT_SECRET` | generated | JWT signing secret (≥16 chars) |
| `RUST_LOG` | `phoenix_server=info,…` | Log filter |

Runtime settings live in **Settings** and apply without restarting the server:

- Site name, currency and electricity rate (`0.87` means 0.87 currency units
  per kWh).
- Metric retention (days), default alert cooldown.
- Agent sampling intervals and TDP/base-wattage estimates.
- Security/error log collection, log tail length and FPS overlay path.
- Telegram bot token, chat id, minimum severity and integration state.
- Enrollment key rotation (existing agents keep working).

### Default detection rules

A fresh database seeds rules for high CPU/memory, critical CPU/GPU
temperatures, power spikes, disk pressure, suspicious security events and
offline agents. Rules can be fleet-wide or scoped to one agent, and each has
its own cooldown and Telegram toggle.

## Deploying agents

### Linux one-liner

The server generates an installer from its own public URL:

```bash
curl -fsSL https://phoenix.example.com/download/install.sh \
  | sudo sh -s -- --key phx_enroll_...
```

Optional flags: `--server URL`, `--name NAME`, `--tags a,b`, `--insecure`.
The script downloads the static agent, enrolls, installs a hardened systemd
unit and starts it. Use `--insecure` only for lab servers with self-signed
certificates.

### Linux packages

Build artifacts are published at:

- `/download/phoenix-agent.deb`
- `/download/phoenix-agent.rpm`
- `/download/agent/linux/x86_64` (raw static binary)

Debian/Ubuntu:

```bash
sudo dpkg -i phoenix-agent.deb
sudo phoenix-agent enroll --server https://phoenix.example.com --key phx_enroll_...
sudo phoenix-agent install-service
```

RHEL/Fedora/Rocky:

```bash
sudo rpm -i phoenix-agent.rpm
sudo phoenix-agent enroll --server https://phoenix.example.com --key phx_enroll_...
sudo phoenix-agent install-service
```

Arch: use `packaging/arch/PKGBUILD` (`scripts/build-arch.sh` stages it) or run
the one-liner.

The packaged binary is static (`musl`), so the same file runs on glibc and
musl distributions.

### Windows

The one-time installer embeds the agent:

```powershell
Invoke-WebRequest "https://phoenix.example.com/download/Phoenix-Agent-Setup.exe" -OutFile "$env:TEMP\Phoenix-Setup.exe"
Start-Process "$env:TEMP\Phoenix-Setup.exe" -ArgumentList '--server "https://phoenix.example.com" --key "phx_enroll_..."' -Verb RunAs
```

Or run it from an elevated PowerShell:

```powershell
& .\Phoenix-Agent-Setup.exe --server https://phoenix.example.com --key phx_enroll_...
```

Double-clicking without arguments prompts for the server URL and key. The
installer:

1. stops an existing agent,
2. writes `C:\Program Files\Phoenix\phoenix-agent.exe`,
3. enrolls and stores `C:\ProgramData\Phoenix\agent.toml`,
4. registers the `PhoenixAgent` scheduled task (SYSTEM, at startup, restart on
   failure),
5. adds an Add/Remove Programs entry.

Uninstall:

```powershell
& "C:\Program Files\Phoenix\phoenix-setup.exe" --uninstall --purge
```

The agent also supports manual enrollment if you prefer:

```powershell
& "C:\Program Files\Phoenix\phoenix-agent.exe" --config "C:\ProgramData\Phoenix\agent.toml" enroll --server https://phoenix.example.com --key phx_enroll_...
& "C:\Program Files\Phoenix\phoenix-agent.exe" --config "C:\ProgramData\Phoenix\agent.toml" install-service
```

### Agent CLI

| Command | Description |
| --- | --- |
| `enroll --server URL --key KEY [--name N] [--tags a,b] [--insecure]` | Enroll and write `agent.toml` |
| `run [--once]` | Collection loop, or one sample then exit |
| `status` | Print configuration and state paths |
| `install-service` | systemd unit (Linux) or scheduled task (Windows) |
| `uninstall-service` | Remove the service, keep config and data |

All commands accept a global `--config PATH`.

## Self-updating agents

1. Build a new agent and upload it under **Settings → Agent updates**.
2. Mark it latest for `platform/arch`.
3. Agents compare versions on every ingest and download the newer build.
4. The agent verifies the SHA-256, stages the binary and launches a detached
   updater (`systemd-run` on Linux, a scheduled task on Windows), then restarts.
5. The result is reported back and appears in the audit log and agent detail.

Use **Push update** on an agent to force an update even if the version did not
change. Windows self-update replaces the installed `.exe`; the scheduled task
is restarted by the updater script.

## Power monitoring

Phoenix reports `cpu_power_w`, `gpu_power_w` and `system_power_w` plus a
`power_source` label (`rapl`, `nvidia`, `hwmon`, `estimate`, …).

| Platform | CPU | GPU | System |
| --- | --- | --- | --- |
| Linux | Intel/AMD RAPL (`/sys/class/powercap`) | NVIDIA `nvidia-smi`, AMD `hwmon` | RAPL package + GPU + base or estimate |
| Windows | TDP estimate | NVIDIA `nvidia-smi` | GPU + base/estimate |

CPU temperature is read from `hwmon` on Linux (`coretemp`, `k10temp`,
`zenpower`, `cpu_thermal`, Super-I/O `CPUTIN`) with thermal zones and sysinfo
components as fallbacks. On Windows the agent uses sysinfo components and falls
back to ACPI thermal zones through WMI.

Caveats:

- RAPL counters need root (or readable `powercap` files). The systemd unit runs
  the agent as root. Virtual machines and WSL often expose no RAPL counters,
  so Phoenix falls back to TDP estimates and labels them accordingly.
- Windows CPU package power is not exposed by a stable public API; the agent
  uses CPU load × configured TDP. Set realistic TDP values in **Settings →
  Monitoring**.
- NVIDIA power requires the driver's `nvidia-smi` on `PATH`. AMD GPU power is
  read from `hwmon` when the driver exposes `power1_average`.
- The system value is the sum of measured CPU/GPU power plus the configured
  system base (motherboard, RAM, disks, fans) unless the platform provides a
  true whole-system sensor.

### Energy and cost reports

Samples are integrated over time using the elapsed interval between readings,
capping gaps at 5 minutes so agent downtime does not inflate totals:

```
kWh = Σ (system_power_w × Δt_seconds) / 3 600 000
cost = kWh × electricity_rate
```

The **Reports** view supports weekly/monthly/yearly/custom ranges, hourly to
monthly buckets, per-computer selection, fleet totals, mean CPU/GPU/system
wattage, peak power, runtime, FPS means and CSV export/print-to-PDF.

## FPS overlay (optional)

The agent can read gaming telemetry from a small JSON file written by RTSS,
PresentMon or a custom overlay:

```json
{ "avg": 144.2, "max": 165.0, "low1": 98.4 }
```

Accepted aliases: `1pct_low`, `one_percent_low`, `low_1` for the 1% low.
Set the path in **Settings → Monitoring → FPS overlay file**, for example:

- Windows: `C:\ProgramData\Phoenix\fps.json`
- Linux: `/var/lib/phoenix/fps.json`

When the file is missing or unreadable, FPS columns are simply empty.

## Users and roles

Phoenix ships with three access levels, managed under **Settings → Users** by an
administrator:

| Role | Capabilities |
| --- | --- |
| **Admin** | Everything: settings, users, detection rules, agent builds, enrollment key, alert triage |
| **Operator** (`normal`) | Read dashboards/logs/reports, acknowledge and resolve alerts with notes, edit agent names/tags/notes |
| **Guest** | Read-only dashboards, agents, logs, alerts, analysis and reports |

Administrators create accounts, reset passwords, suspend or delete users. The
last active administrator cannot be demoted, suspended or deleted, so the
instance can never be locked out. Each user can change their own password from
**Settings → Account**, which also shows their profile and role.

When resolving an alert, operators can write a **resolution note** describing
the cause and the fix. The note, resolver and timestamp are stored with the
alert and shown in the alert inbox and the agent's alert history.

## Security model

- Passwords are hashed with Argon2; web sessions use 7-day JWTs.
- Agent keys are random and stored as SHA-256 hashes; the enrollment key is
  compared in constant time.
- Enrollment is a separate one-time secret that can be rotated without
  disturbing existing agents.
- Agent binaries are verified with SHA-256 before self-update.
- Uploaded agent files are stored under the data directory; public downloads
  are restricted to a strict filename allow-list with path-traversal checks.
- Run Phoenix behind HTTPS (Caddy, nginx, Traefik). Agents support
  `--insecure` only for lab certificates.
- The Linux service uses `ProtectSystem=strict`, `ProtectHome`,
  `PrivateTmp` and a restricted write path. The Windows agent runs as SYSTEM
  because it reads the Security event log.
- Set a long `PHOENIX_JWT_SECRET` and keep the data volume private.

## Data, backup and retention

- SQLite database: `<data>/phoenix.db` (`/data/phoenix.db` in Docker).
- Uploaded agent builds: `<data>/agents/`.
- Retention default: 90 days for metrics and logs, 1 year for alerts and
  notification history. Change it in **Settings → General**.
- Backup: stop the container and copy the `phoenix-data` volume (or run
  `sqlite3 phoenix.db ".backup ..."` while running).
- Restore: place the database back into the volume and start the container.

## Building release artifacts

```bash
./scripts/build-agents.sh
```

Outputs to `agents-dist/`:

| File | Notes |
| --- | --- |
| `phoenix-agent-linux-x86_64` | Static musl, distro agnostic |
| `phoenix-agent-linux-x86_64-gnu` | glibc build |
| `phoenix-agent-windows-x86_64.exe` | Windows agent |
| `Phoenix-Agent-Setup.exe` | Windows installer with embedded agent |
| `phoenix-agent.deb` | Debian/Ubuntu package |
| `phoenix-agent.rpm` | RHEL/Fedora/Rocky package |
| `phoenix-agent.pkg.tar.zst` | Arch package when `makepkg` is present |
| `manifest.json` | Auto-registration manifest |

Requirements and notes:

- Rust with `rustup`; the script adds the GNU, musl and Windows targets as
  needed.
- A musl toolchain. On Debian/Ubuntu the script downloads `musl-tools` into
  `.cache/musl` without root; elsewhere install `musl-gcc`.
- `x86_64-w64-mingw32-gcc` for Windows cross-compilation (Ubuntu:
  `mingw-w64`).
- `.deb` uses `dpkg-deb`. `.rpm` uses `rpmbuild` when available, otherwise a
  disposable Rocky Linux 9 Docker container. Arch uses `makepkg`.
- Set `PHOENIX_VERSION` to override the version, `PHOENIX_DIST` to change the
  output directory, `PHOENIX_BUILD_PACKAGES=0` to skip packages, or
  `PHOENIX_BUILD_AARCH64=1` to build the ARM agent when a cross toolchain is
  installed.
- To embed a specific Windows agent in the installer:
  `PHOENIX_AGENT_EXE=/path/to/agent.exe cargo build --release -p phoenix-installer --target x86_64-pc-windows-gnu`.

## Project layout

```
crates/common      shared types and heuristics
crates/server      API, database, alerts, reports, downloads
crates/agent       collector, logs, power, update, service
crates/installer   Windows setup executable
web                Vue 3 + TypeScript + Vite + ECharts UI
packaging          systemd unit, example config, rpm spec, PKGBUILD
scripts            agent/package build helpers
agents-dist        generated downloads served by the server
Dockerfile         multi-stage server + UI + agent image
docker-compose.yml single-service deployment
```

## Troubleshooting

**Agents show offline** — check that the agent can reach `PHOENIX_BIND` over
HTTP(S), that the enrollment key is current, and read the agent log. The agent
buffers up to 360 samples while the server is unreachable.

**No CPU temperature** — check that `/sys/class/hwmon` exists and that a CPU
driver such as `coretemp` or `k10temp` is loaded (`sensors` should print a
package/Tctl reading). Virtual machines, WSL and some containers do not expose
host sensors at all; in that case the field stays empty rather than inventing a
value. On Windows, ACPI thermal zones are used when the driver exposes them;
some desktop boards do not publish CPU temperature through WMI.

**No CPU wattage** — RAPL may be unavailable (VM/WSL) or unreadable. Verify
`/sys/class/powercap/intel-rapl:0/energy_uj` exists and is readable by root.
Estimates are used otherwise and labelled `estimate`.

**No GPU wattage** — install the NVIDIA driver and ensure `nvidia-smi` is on
`PATH`; for AMD check `hwmon` exposes `power1_average`.

**Telegram test fails** — verify the bot token and chat id, and that the bot
has received a message from the chat. Check `<data>` logs; notification
failures never block ingestion.

**Windows installer says no embedded agent** — rebuild the installer with an
agent present in `agents-dist/` or set `PHOENIX_AGENT_EXE`.

**Linux installer fails on an unusual distro** — the agent is static, but the
installer expects `curl`, `systemd` and a writable `/usr/local/bin`. Install
the `.deb`/`.rpm` or copy `phoenix-agent-linux-x86_64` manually and run
`phoenix-agent install-service`.

## License

MIT.
