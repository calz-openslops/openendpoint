# openendpoint (`v0.4.8`)

**openendpoint** (`endpoint cybersecurity`) is a lightweight, self-hosted **IT security endpoint reporting and management platform** for Windows and Linux fleets — built for hardware/storage/energy monitoring, security logs, spreadsheet inventory & disposal tracking, remote administration, silent software deployment & uninstall, task tracking, network quarantine, and device location mapping without intrusive antivirus overhead.

---

## Included Tools & System Modules

| Tool / Section | What it does |
| --- | --- |
| **Tool 1 · Hardware & Energy** | Live fleet table (CPU, RAM with manufacturer/DDR/speed, GPU0/GPU1 auto-detected integrated & discrete GPUs, zero-overlay Windows ETW Gaming FPS, Internal Storage, Power, Laptop Battery Lifespan) + per-computer performance graphs (`Live / 1H / 3H / 8H / 24H / 1W / 1M / Custom`, `Min / Avg / Peak`, `Area / Line / Bar / Step / Gauge`) with hardware model names on charts + motherboard-attached internal drive usage, thermal, lifespan, and read/write I/O (excludes USB/external drives). |
| **Tool 2 · Logs** | Centralized endpoint log explorer with built-in Windows Security & Critical event templates, plain-English explanations, `Low / High / Emergency` threat levels, and per-machine or global ignore rules. |
| **Tool 3 · Computer Inventory** | Spreadsheet-style inventory with auto-synced hardware (Model, Hostname, MAC, CPU, GPU, RAM Manufacturer/Speed, Drives, HDMI/DP/VGA Monitors), inline editing, per-column filters, drag-and-drop column reordering, custom columns, USD-only device pricing, row checkboxes + `Action ▾` menu, **Disposal Register** (`Pending Approval` → `Disposed` + `Return to Inventory`), integrated **Trash** tab with remote self-destruct, and 24-hour hardware/monitor replacement history. |
| **Tool 4 · Remote & Software** | **Remote PowerShell** (Windows) & **Remote SSH** (Linux), **Native Quick Fixes** (Empty Recycle Bin, Clean Temp, Check Disk / Schedule Bad-Sector Repair, Flush DNS, Repair OS Files, SSD TRIM), **Installed Apps & Silent Remote Uninstall** (low-resource native scheduled scan, filtered to main apps, gaming-aware), **Display Portal**, silent `.exe` / `.msi` / `.deb` / script **Software Deployment** (up to 250 MB, auto-detected silent flags), one-click **Block Internet** quarantine failsafe (keeps OpenEndpoint HTTPS/HTTP channel alive + auto-rollback), and **Emergency Screen Broadcast** alerts. |
| **Tool 5 · Alerting** | Unified alert inbox, global pause switch, per-tool alert rules, and Telegram notification delivery. |
| **Tool 6 · Reporting** | Custom multi-tool reports, **Monthly Organization Energy** billing reports (CSV/PDF) with separate electricity currency (`USD`, `KHR ៛`, `EUR`, `GBP`, `JPY`, `CAD`, `AUD`), and custom dashboards. |
| **Tool 7 · Device Map** | 100% free OpenStreetMap / Leaflet device location map (OS GPS / Wi-Fi + free IP fallback, reverse-geocoded city labels, movement trails, and **Missing Watch** instant alerts). |
| **Tasks (Sidebar)** | Live **Task Notifications** feed right below **Endpoints** showing `Pending` (including offline devices queued for next check-in), `In Progress`, `Done`, and `Failed` tasks across software deployments, silent uninstalls, quick fixes, remote commands, and agent updates — with **Retry**, **Retry All Failed**, **Cancel**, and full output inspection. |
| **System Logs & Settings** | Real-time **OpenEndpoint Server System Logs** (`Settings → System Logs`), optional RFC 6238 **2FA (Google Authenticator)** with backup recovery codes, dual-route **Local LAN + HTTPS** failover config, and **1-Click Silent Agent Updates**. |

**Agent Engineering Highlights**
- **Ultra-Low Resource Footprint (~15–25 MB RAM on Windows)** — Single native Rust binary using Win32 APIs directly (`pdh.dll`, `wevtapi.dll`, `advapi32.dll`, `GetSystemPowerStatus`, `GetDiskFreeSpaceExW`, ETW) with zero periodic PowerShell spawns so games and old hardware never stutter.
- **Smart Local LAN + HTTPS Dual-Route Failover** — Agents automatically prefer your fast local LAN server when on-site and seamlessly fail over to your public HTTPS domain when off-site (zero extra overhead).
- **Enterprise Rollout Ready** — Ships with Windows GUI installer (`.exe`), Windows Enterprise Installer (`.msi`), **Active Directory GPO Startup Script** (`ad-deploy-openendpoint.ps1`), and Linux `.deb` + one-line installer.
- **Hardware-ID Deduplication & Safe Lifecycle** — SMBIOS hardware-ID prevents duplicate records after OS reinstalls; **Trash Bin** supports manual or timed **Agent Self-Destruct** so decommissioned machines cleanly uninstall themselves.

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

## Optional: HTTPS + Smart Local LAN Failover

If you want laptops and remote devices to stay connected outside the office while still using fast local LAN traffic on-site:

1. Point a subdomain (e.g. `endpoint.yourdomain.com`) to your server through **Caddy**, **Nginx**, or **Cloudflare Tunnel**.
   - **Caddy example (`Caddyfile`)**:
     ```caddyfile
     endpoint.yourdomain.com {
         reverse_proxy 127.0.0.1:5555
     }
     ```
2. In the web UI, go to **Settings → Deployment**:
   - Set **Public Endpoint URL** to `https://endpoint.yourdomain.com` and click **Test HTTPS**.
   - Optionally set **Local LAN Server URL** (e.g. `http://192.168.1.50:5555`) — agents automatically use the local route when reachable and switch to HTTPS when off-network.

---

## Deploying the Endpoint Agent

First, copy your **Enrollment Key** from the web UI under **Settings → Deployment** (it starts with `oe_enroll_...`).

Replace `YOUR_SERVER_URL` below with your server address (for example `http://192.168.1.50:5555` on a LAN or `https://endpoint.yourdomain.com` over HTTPS).

### Windows (Windows 10 / 11 / Server)

#### Method 1 — GUI Installer (Easiest)
1. Download **`OpenEndpoint-Agent-Setup.exe`** directly from your server (`YOUR_SERVER_URL/download/OpenEndpoint-Agent-Setup.exe`) or from [GitHub Releases](https://github.com/calz-openslops/openendpoint/releases/latest).
2. Double-click `OpenEndpoint-Agent-Setup.exe`, approve Administrator (UAC), and enter your **Server URL** and **Enrollment Key**.

#### Method 2 — Enterprise MSI Installer (Silent / SCCM / Intune / GPO)
Download **`OpenEndpoint-Agent-Setup.msi`** from [GitHub Releases](https://github.com/calz-openslops/openendpoint/releases/latest) or `YOUR_SERVER_URL/download/OpenEndpoint-Agent-Setup.msi`:
```cmd
msiexec /i OpenEndpoint-Agent-Setup.msi /qn SERVER_URL="YOUR_SERVER_URL" ENROLL_KEY="oe_enroll_YOUR_KEY"
```

#### Method 3 — Active Directory GPO Startup Script
Download the turnkey GPO deployment script from `YOUR_SERVER_URL/download/ad-deploy.ps1` (or `packaging/ad-deploy-openendpoint.ps1`) to your Domain Controller `SYSVOL\NETLOGON` share and assign it under **Computer Configuration → Policies → Windows Settings → Scripts → Startup → PowerShell Scripts**:
```powershell
-Server "https://endpoint.yourdomain.com" -LocalServer "http://192.168.1.50:5555" -Key "oe_enroll_YOUR_KEY" -TagFromOU
```

#### Method 4 — Administrator PowerShell (Unattended)
```powershell
Invoke-WebRequest "YOUR_SERVER_URL/download/OpenEndpoint-Agent-Setup.exe" -OutFile "$env:TEMP\OpenEndpoint-Setup.exe"
Start-Process "$env:TEMP\OpenEndpoint-Setup.exe" -ArgumentList '--server "YOUR_SERVER_URL" --key "oe_enroll_YOUR_KEY"' -Verb RunAs
```

> **Reinstalling or moving to a new server:** You do **not** need to uninstall first. Simply run `OpenEndpoint-Agent-Setup.exe` or `.msi` again with the new server URL and enrollment key — it automatically stops the old task, replaces the binary, re-enrolls, and restarts cleanly.

### Linux (Ubuntu, Debian, Fedora, Arch, etc.)

#### Method 1 — One-Line Installer (Served by Your OpenEndpoint Server)
```bash
curl -fsSL YOUR_SERVER_URL/download/install.sh | sudo sh -s -- --server YOUR_SERVER_URL --key oe_enroll_YOUR_KEY
```

#### Method 2 — Debian / Ubuntu `.deb` Package (from GitHub Releases)
```bash
curl -fsSLO https://github.com/calz-openslops/openendpoint/releases/download/v0.4.8/openendpoint-agent_0.4.8_amd64.deb
sudo dpkg -i openendpoint-agent_0.4.8_amd64.deb
sudo openendpoint-agent enroll --server YOUR_SERVER_URL --key oe_enroll_YOUR_KEY
sudo openendpoint-agent install-service
```

---

## Managing & Updating Agents

- **1-Click Silent Fleet Updates**: Go to **Settings → Agent updates**, click **Sync Latest from GitHub**, then click **Update All Outdated** (or update individual computers). Agents download, verify SHA-256, and update silently in the background.
- **Native Agent UI**: Open **Start Menu → OpenEndpoint Agent** (Windows) or run `openendpoint-agent ui` (Windows/Linux) to view local status or update manually.
- **Point an existing agent to a new URL** (with optional Local LAN failover):
  ```bash
  openendpoint-agent set-server https://endpoint.yourdomain.com --local-server http://192.168.1.50:5555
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
