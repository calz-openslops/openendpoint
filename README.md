# openendpoint (`v0.4.3`)

**openendpoint** (`endpoint cybersecurity`) is a modular, self-hosted **IT security endpoint reporting and management platform** for Windows and Linux fleets — focused on clean visibility, telemetry, logs, inventory, remote administration, and reporting without intrusive antivirus overhead.

## Multi-Tool Architecture

- **Tool 1 · Hardware & Energy** — Enterprise live spreadsheet table across all computers (CPU, RAM, GPU, Power, Laptop Battery Lifespan) with per-computer live performance graphs (`Live / 1H / 3H / 8H / 24H / 1W / 1M / Custom`), exact `Min / Avg / Peak` readouts, and selectable chart types (`Area / Line / Bar / Step / Gauge`).
- **Tool 2 · Logs** — Endpoint log explorer with 24 pre-loaded Windows Security & Critical event templates, plain-English explanations, `Low / High / Emergency` threat levels, and per-machine or global alert ignore rules to prevent Telegram spam.
- **Tool 3 · Computer Inventory** — Google-Sheets-style hardware inventory with auto-synced fields (Hostname, MAC Address, CPU, GPU, RAM, HDD/SSD/M.2 drives, HDMI/DP/VGA monitors), inline cell editing, per-column dropdown filtering, insert/delete/drag-and-drop column reordering, live totals (Computers, Monitors, Laptops & Categories), and auto-assign rules.
- **Tool 4 · Remote & Software** — PowerShell & Shell Remote Portal, Display Portal screen access, direct software deployment (upload `.msi/.exe/.deb/.ps1/.sh` installers or silent CLI commands), and **Emergency Screen Broadcast** takeover for fires or building emergencies.
- **Tool 5 · Alerting** — Unified alert inbox, global pause switch, per-tool alert rules, and notification channels (Telegram + extensible channels).
- **Tool 6 · Reporting** — Multi-tool custom report builder, **Monthly Organization Energy** billing report (CSV/PDF), and customizable live dashboards.
- **Tool 7 · Device Map** — 100% free OpenStreetMap / Leaflet last-known device location map combining OS GPS / Wi-Fi Location Services + free public IP geolocation, movement trails, and **Missing Watch** instant alerts when unreturned devices come online.
- **Low-Resource Endpoint Agent (`v0.4.3`)** — Optimized for old hardware (single-threaded Tokio runtime, targeted sysinfo refreshes, ~3.4–4.2 MB stripped binaries), HTTPS reverse-proxy pointing (`Caddy` / `Nginx` / `Cloudflare`), SMBIOS hardware-ID deduplication, live hostname sync, 24-hour hardware & monitor replacement history, native Microsoft-signed PawnIO Intel/AMD CPU thermals & RAPL power on Windows, 1-click silent fleet updates, and a native OS **Agent Updater UI** (`openendpoint-agent ui`).

## Quick Start with Docker

Pull the prebuilt image from GitHub Container Registry:

```bash
docker pull ghcr.io/calz-openslops/openendpoint:0.4.3
```

Or run the full stack (PostgreSQL 16 + Redis 7 + openendpoint) with Docker Compose:

```bash
cp .env.example .env
# edit .env and set POSTGRES_PASSWORD and OPENENDPOINT_ADMIN_PASSWORD
chmod 600 .env
docker compose up -d --build
```

## Deploying the Endpoint Agent (`v0.4.3`)

### Windows (PowerShell or Setup Installer)
- **Download `OpenEndpoint-Agent-Setup.exe`** from [GitHub Releases](https://github.com/calz-openslops/openendpoint/releases/latest) or your server's `/download/OpenEndpoint-Agent-Setup.exe`, or run from an Administrator PowerShell window:
  ```powershell
  Invoke-WebRequest "https://github.com/calz-openslops/openendpoint/releases/download/v0.4.3/OpenEndpoint-Agent-Setup.exe" -OutFile "$env:TEMP\OpenEndpoint-Agent-Setup.exe"
  Start-Process "$env:TEMP\OpenEndpoint-Agent-Setup.exe" -ArgumentList '--server "https://endpoint.yourdomain.com" --key "oe_enroll_..."' -Verb RunAs
  ```
- Open the native Windows Agent Updater UI anytime from **Start Menu → OpenEndpoint Agent** or `openendpoint-agent.exe ui`.

### Linux (CLI, `.deb` Package, or `.tar.gz`)
- **One-liner CLI**:
  ```bash
  curl -fsSL https://github.com/calz-openslops/openendpoint/releases/download/v0.4.3/install.sh | sudo sh -s -- --server https://endpoint.yourdomain.com --key oe_enroll_...
  ```
- **Debian / Ubuntu `.deb` package**:
  ```bash
  curl -fsSLO https://github.com/calz-openslops/openendpoint/releases/download/v0.4.3/openendpoint-agent_0.4.3_amd64.deb
  sudo dpkg -i openendpoint-agent_0.4.3_amd64.deb
  sudo openendpoint-agent enroll --server http://YOUR_SERVER:10084 --key oe_enroll_...
  sudo openendpoint-agent install-service
  ```
- Open the native Linux Agent Updater UI anytime from your Applications menu (**openendpoint Agent**) or `openendpoint-agent ui`.

## Rebuilding Agents Locally

```bash
./scripts/build-release-agents.sh
```
