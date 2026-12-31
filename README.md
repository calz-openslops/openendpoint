# openendpoint (`v0.4.5`)

**openendpoint** (`endpoint cybersecurity`) is a lightweight, self-hosted **IT security endpoint reporting and management platform** for Windows and Linux fleets — built for hardware/storage/energy monitoring, security logs, inventory, remote administration, silent software deployment, network quarantine, and device location tracking without intrusive antivirus overhead.

---

## Included Tools

| Tool | What it does |
| --- | --- |
| **Tool 1 · Hardware & Energy** | Live fleet table (CPU, RAM, GPU, Internal Storage, Power, Laptop Battery Lifespan) + per-computer performance graphs (`Live / 1H / 3H / 8H / 24H / 1W / 1M / Custom`, `Min / Avg / Peak`, `Area / Line / Bar / Step / Gauge`) + motherboard-attached internal drive usage, thermal, lifespan, and read/write I/O (excludes USB/external drives). |
| **Tool 2 · Logs** | Centralized endpoint log explorer with built-in Windows Security & Critical event templates, plain-English explanations, `Low / High / Emergency` threat levels, and per-machine or global ignore rules. |
| **Tool 3 · Computer Inventory** | Spreadsheet-style inventory with auto-synced hardware (Hostname, MAC, CPU, GPU, RAM, Drives, HDMI/DP/VGA Monitors), inline editing, per-column filters, drag-and-drop column reordering, custom columns, live totals, and 24-hour hardware/monitor replacement history. |
| **Tool 4 · Remote & Software** | PowerShell / Linux Shell remote console, Display Portal, silent `.exe` / `.msi` / `.deb` / script software deployment (up to 250 MB, auto-detected silent flags), one-click **Block Internet** quarantine failsafe (keeps OpenEndpoint HTTPS/HTTP channel alive + auto-rollback), and **Emergency Screen Broadcast** alerts. |
| **Tool 5 · Alerting** | Unified alert inbox, global pause switch, per-tool alert rules, and Telegram notification delivery. |
| **Tool 6 · Reporting** | Custom multi-tool reports, **Monthly Organization Energy** billing reports (CSV/PDF), and custom dashboards. |
| **Tool 7 · Device Map** | 100% free OpenStreetMap / Leaflet device location map (OS GPS / Wi-Fi + free IP fallback, reverse-geocoded city labels, movement trails, and **Missing Watch** instant alerts). |

**Security & Agent Highlights**
- **Optional 2FA (Google Authenticator)** — Per-user RFC 6238 TOTP under **Settings → Account** with locally generated QR codes, 8 single-use recovery backup codes, and admin 2FA reset.
- **Low-Resource Agent** — Single-threaded Rust binary (~3.5–4.2 MB), native Windows CPU thermals & AMD/Intel RAPL wattage via Microsoft-signed PawnIO, native NVMe & ATA SMART storage thermal/lifespan sensors (Windows & Linux, zero `smartctl` required), auto-detected computer/motherboard model, SMBIOS hardware-ID deduplication, live hostname sync, 1-click silent fleet updates, and **Device Trash Bin + Remote Agent Self-Destruct** (manual or automatic timer).
- **Multi-Currency Energy Billing** — Supports `USD ($)`, `KHR (៛ Khmer Riel)`, `EUR (€)`, `GBP (£)`, `JPY (¥)`, `CAD`, and `AUD`.

---

## Quick Start: Deploy the Server (Linux / Docker)

> **Prerequisites:** Docker Engine + Docker Compose (`docker compose version`) on a Linux server (Debian, Ubuntu, Proxmox VM/LXC, etc.).

### Option A — Fastest (Prebuilt Docker Image, No Compiling Needed)

1. Create a folder and download the Compose file and environment template:

   ```bash
   mkdir -p openendpoint && cd openendpoint
   curl -fsSLO https://raw.githubusercontent.com/calz-openslops/openendpoint/main/.env.example
   cp .env.example .env
   ```

2. Create `docker-compose.yml` using the official GHCR image:

   ```yaml
   name: openendpoint

   services:
     postgres:
       image: postgres:16-alpine
       container_name: openendpoint-postgres
       restart: unless-stopped
       environment:
         POSTGRES_DB: ${POSTGRES_DB:-openendpoint}
         POSTGRES_USER: ${POSTGRES_USER:-openendpoint}
         POSTGRES_PASSWORD: ${POSTGRES_PASSWORD:-openendpoint}
       volumes:
         - openendpoint-pgdata:/var/lib/postgresql/data
       healthcheck:
         test: ["CMD-SHELL", "pg_isready -U ${POSTGRES_USER:-openendpoint} -d ${POSTGRES_DB:-openendpoint}"]
         interval: 10s
         timeout: 5s
         retries: 5
         start_period: 10s

     redis:
       image: redis:7-alpine
       container_name: openendpoint-redis
       restart: unless-stopped
       command: ["redis-server", "--appendonly", "yes", "--maxmemory", "256mb", "--maxmemory-policy", "allkeys-lru"]
       volumes:
         - openendpoint-redis:/data
       healthcheck:
         test: ["CMD", "redis-cli", "ping"]
         interval: 10s
         timeout: 5s
         retries: 5
         start_period: 5s

     openendpoint:
       image: ghcr.io/calz-openslops/openendpoint:latest
       container_name: openendpoint
       restart: unless-stopped
       depends_on:
         postgres:
           condition: service_healthy
         redis:
           condition: service_healthy
       ports:
         - "${OPENENDPOINT_PORT:-5555}:5555"
       environment:
         OPENENDPOINT_BIND: 0.0.0.0:5555
         OPENENDPOINT_DATA_DIR: /data
         OPENENDPOINT_WEB_DIR: /app/web-dist
         OPENENDPOINT_AGENT_DIR: /app/agents-dist
         OPENENDPOINT_PGHOST: postgres
         OPENENDPOINT_PGPORT: 5432
         OPENENDPOINT_PGUSER: ${POSTGRES_USER:-openendpoint}
         OPENENDPOINT_PGPASSWORD: ${POSTGRES_PASSWORD:-openendpoint}
         OPENENDPOINT_PGDATABASE: ${POSTGRES_DB:-openendpoint}
         OPENENDPOINT_REDIS_URL: redis://redis:6379/0
         OPENENDPOINT_PUBLIC_URL: ${OPENENDPOINT_PUBLIC_URL:-}
         OPENENDPOINT_ADMIN_USERNAME: ${OPENENDPOINT_ADMIN_USERNAME:-admin}
         OPENENDPOINT_ADMIN_PASSWORD: ${OPENENDPOINT_ADMIN_PASSWORD:-}
         OPENENDPOINT_ADMIN_SYNC: ${OPENENDPOINT_ADMIN_SYNC:-false}
         OPENENDPOINT_JWT_SECRET: ${OPENENDPOINT_JWT_SECRET:-}
         RUST_LOG: openendpoint_server=info,tower_http=warn
       volumes:
         - openendpoint-data:/data
       healthcheck:
         test: ["CMD", "curl", "-fsS", "http://127.0.0.1:5555/api/health"]
         interval: 30s
         timeout: 5s
         retries: 3
         start_period: 15s

   volumes:
     openendpoint-pgdata:
     openendpoint-redis:
     openendpoint-data:
   ```

3. **Important — Edit `.env` BEFORE starting Docker the first time:**

   ```bash
   nano .env
   chmod 600 .env
   ```

   Set strong values for:
   - `POSTGRES_PASSWORD` *(must be set before the first `docker compose up`, because PostgreSQL initializes its password once on first volume creation)*
   - `OPENENDPOINT_ADMIN_PASSWORD` *(at least 8 characters)*
   - `OPENENDPOINT_PORT` *(default `5555`, change if you want a different host port)*

4. Start the stack:

   ```bash
   docker compose up -d
   ```

5. Open `http://<YOUR_SERVER_IP>:5555` in your browser and sign in with your admin account.

### Option B — Build from Source

```bash
git clone https://github.com/calz-openslops/openendpoint.git
cd openendpoint
cp .env.example .env
nano .env        # set POSTGRES_PASSWORD and OPENENDPOINT_ADMIN_PASSWORD
chmod 600 .env
docker compose up -d --build
```

### Updating the Server Later

```bash
docker compose pull
docker compose up -d
```

---

## Optional: Expose Over HTTPS (Recommended for Remote Laptops & Tool 7 Map)

If you want devices outside your office/home network to report in over the Internet:

1. Point a subdomain (e.g. `endpoint.yourdomain.com`) to your server through **Caddy**, **Nginx**, or **Cloudflare Tunnel**.
   - **Caddy example (`Caddyfile`)**:
     ```caddyfile
     endpoint.yourdomain.com {
         reverse_proxy 127.0.0.1:5555
     }
     ```
2. In the web UI, go to **Settings → Deployment**, enter `https://endpoint.yourdomain.com` as the **Public Endpoint URL**, click **Test HTTPS**, and save.
   - You can also enable automatic migration so existing LAN agents safely verify `/api/health` over HTTPS and switch over with zero downtime.

---

## Deploying the Endpoint Agent

First, copy your **Enrollment Key** from the web UI under **Settings → Deployment** (it starts with `oe_enroll_...`).

Replace `YOUR_SERVER_URL` below with your server address (for example `http://192.168.1.50:5555` on a LAN or `https://endpoint.yourdomain.com` over HTTPS).

### Windows (Windows 10 / 11 / Server)

#### Method 1 — GUI Installer (Easiest)
1. Download **`OpenEndpoint-Agent-Setup.exe`** directly from your server (`YOUR_SERVER_URL/download/OpenEndpoint-Agent-Setup.exe`) or from [GitHub Releases](https://github.com/calz-openslops/openendpoint/releases/latest).
2. Double-click `OpenEndpoint-Agent-Setup.exe`, approve Administrator (UAC), and enter your **Server URL** and **Enrollment Key**.

#### Method 2 — Administrator PowerShell (Unattended)
```powershell
Invoke-WebRequest "YOUR_SERVER_URL/download/OpenEndpoint-Agent-Setup.exe" -OutFile "$env:TEMP\OpenEndpoint-Setup.exe"
Start-Process "$env:TEMP\OpenEndpoint-Setup.exe" -ArgumentList '--server "YOUR_SERVER_URL" --key "oe_enroll_YOUR_KEY"' -Verb RunAs
```

> **Reinstalling or moving to a new server:** You do **not** need to uninstall first. Simply run `OpenEndpoint-Agent-Setup.exe` again with the new server URL and enrollment key — it automatically stops the old task, replaces the binary, re-enrolls, and restarts cleanly.

### Linux (Ubuntu, Debian, Fedora, Arch, etc.)

#### Method 1 — One-Line Installer (Served by Your OpenEndpoint Server)
```bash
curl -fsSL YOUR_SERVER_URL/download/install.sh | sudo sh -s -- --server YOUR_SERVER_URL --key oe_enroll_YOUR_KEY
```

#### Method 2 — Debian / Ubuntu `.deb` Package (from GitHub Releases)
```bash
curl -fsSLO https://github.com/calz-openslops/openendpoint/releases/download/v0.4.5/openendpoint-agent_0.4.5_amd64.deb
sudo dpkg -i openendpoint-agent_0.4.5_amd64.deb
sudo openendpoint-agent enroll --server YOUR_SERVER_URL --key oe_enroll_YOUR_KEY
sudo openendpoint-agent install-service
```

---

## Managing & Updating Agents

- **1-Click Silent Fleet Updates**: Go to **Settings → Agent updates**, click **Sync Latest from GitHub**, then click **Update All Outdated** (or update individual computers). Agents download, verify SHA-256, and update silently in the background.
- **Native Agent UI**: Open **Start Menu → OpenEndpoint Agent** (Windows) or run `openendpoint-agent ui` (Windows/Linux) to view local status or update manually.
- **Point an existing agent to a new URL** (same database):
  ```bash
  openendpoint-agent set-server https://endpoint.yourdomain.com
  ```
- **Local emergency unisolate** (if a machine was quarantined with Tool 4 Block Internet):
  ```bash
  openendpoint-agent unisolate
  ```

---

## Security & Account Recovery

- **Enable Optional 2FA**: Go to **Settings → Account → Two-Factor Authentication (2FA)**, scan the QR code in **Google Authenticator** (or Authy / 1Password), verify with a 6-digit code, and save your 8 backup recovery codes.
- **Forgot Admin Password**: In `.env`, set a new `OPENENDPOINT_ADMIN_PASSWORD` and `OPENENDPOINT_ADMIN_SYNC=true`, then run `docker compose up -d`. After signing in, set `OPENENDPOINT_ADMIN_SYNC=false` again.
- **Changed `POSTGRES_PASSWORD` after first start?** PostgreSQL only reads `POSTGRES_PASSWORD` when creating a fresh volume. Either run `docker exec openendpoint-postgres psql -U openendpoint -c "ALTER USER openendpoint WITH PASSWORD 'newpass';"` or reset the volume (`docker compose down -v && docker compose up -d`, which erases existing data).

---

## Building Release Artifacts Locally (Developers)

```bash
./scripts/build-release-agents.sh
```
