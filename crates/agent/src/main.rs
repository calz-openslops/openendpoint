mod client;
mod collector;
mod config;
mod fps;
mod gpu;
mod logs;
#[cfg(windows)]
mod pawnio;
mod power;
mod remote_exec;
mod service;
mod smart;
mod software;
mod ui;
mod update;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use config::{default_config_path, default_state_dir, AgentSettings};
use openendpoint_common::{IngestRequest, LogItem, MetricsSample, PROTOCOL_VERSION};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tracing::{info, warn};

#[derive(Parser)]
#[command(
    name = "openendpoint-agent",
    version,
    about = "Lightweight OpenEndpoint telemetry, log, inventory, and remote administration agent"
)]
struct Cli {
    /// Path to agent.toml
    #[arg(long, global = true, value_name = "PATH")]
    config: Option<PathBuf>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Enroll this machine with an OpenEndpoint server.
    Enroll {
        #[arg(long)]
        server: String,
        /// Optional local LAN server URL for automatic LAN-first routing with HTTPS failover.
        #[arg(long)]
        local_server: Option<String>,
        #[arg(long)]
        key: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(long, value_delimiter = ',')]
        tags: Vec<String>,
        #[arg(long)]
        insecure: bool,
        /// Optional path to a custom root CA certificate (PEM) for internal HTTPS proxies.
        #[arg(long, value_name = "PATH")]
        ca_cert: Option<String>,
    },
    /// Point an already-enrolled agent to a new HTTPS/HTTP server URL (e.g. after setting up Caddy/reverse proxy).
    SetServer {
        /// New OpenEndpoint server URL (e.g. https://endpoint.yourdomain.com)
        server: String,
        /// Optional local LAN server URL (e.g. http://192.168.1.50:10084) for LAN-first failover.
        #[arg(long)]
        local_server: Option<String>,
        /// Skip TLS certificate verification (lab/self-signed only).
        #[arg(long)]
        insecure: bool,
        /// Optional path to a custom root CA certificate (PEM).
        #[arg(long, value_name = "PATH")]
        ca_cert: Option<String>,
        /// Save without testing /api/health first.
        #[arg(long)]
        skip_test: bool,
    },
    /// Run the low-resource collection and remote administration loop (default).
    Run {
        /// Collect and send a single sample + hardware inventory, then exit.
        #[arg(long)]
        once: bool,
    },
    /// Open the native OS Endpoint Agent UI (Windows / Linux) for status and updates.
    Ui,
    /// Check for or apply a newer agent version from the server.
    Update {
        /// Only check if a newer version exists without installing.
        #[arg(long)]
        check: bool,
        /// Force reinstall even if the current version matches.
        #[arg(long)]
        force: bool,
    },
    /// Show the current agent configuration.
    Status,
    /// Install and start the system service (root systemd / Windows SYSTEM task).
    InstallService,
    /// Remove the system service (configuration and data are kept).
    UninstallService,
    /// Local failsafe: immediately remove OpenEndpoint network isolation and restore Internet access.
    Unisolate,
}

// Single-threaded runtime keeps memory footprint and context switching minimal on old hardware.
#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let config_path = cli.config.clone().unwrap_or_else(default_config_path);
    let state_dir = AgentSettings::load(&config_path)
        .map(|c| c.state_path())
        .unwrap_or_else(|_| default_state_dir());

    let cmd = cli.command.unwrap_or(Command::Run { once: false });
    if !matches!(cmd, Command::Ui | Command::Status) {
        init_logging(&state_dir);
    }

    match cmd {
        Command::Enroll {
            server,
            local_server,
            key,
            name,
            tags,
            insecure,
            ca_cert,
        } => {
            let server = openendpoint_common::normalize_server_url(&server)
                .map_err(|e| anyhow::anyhow!(e))?;
            if server.is_empty() {
                anyhow::bail!("server URL must start with https:// or http://");
            }
            let local_server_url = match local_server {
                Some(ref raw) => {
                    let norm = openendpoint_common::normalize_server_url(raw)
                        .map_err(|e| anyhow::anyhow!(e))?;
                    if norm.is_empty() { None } else { Some(norm) }
                }
                None => None,
            };
            info!(%server, "enrolling agent");
            let hw = collector::collect_hardware_identity();
            let response = client::enroll(
                &server,
                &key,
                name.as_deref().unwrap_or(""),
                &tags,
                insecure,
                ca_cert.as_deref(),
                hw.hardware_id.clone(),
                hw.serial_number.clone(),
                hw.physical_macs.clone(),
            )
            .await?;
            let host = config::hostname();
            let effective_local = local_server_url.or(response.config.local_server_url);
            let settings = AgentSettings {
                server_url: server,
                local_server_url: effective_local,
                agent_key: response.agent_key,
                agent_id: response.agent_id.clone(),
                name: name.unwrap_or_else(|| host.clone()),
                hostname: host,
                tags,
                insecure_tls: insecure,
                ca_cert_path: ca_cert,
                interval_secs: response.config.interval_secs,
                log_interval_secs: response.config.log_interval_secs,
                heartbeat_secs: response.config.heartbeat_secs,
                cpu_tdp_w: response.config.cpu_tdp_w,
                gpu_tdp_w: response.config.gpu_tdp_w,
                system_base_w: response.config.system_base_w,
                fps_file: response.config.fps_file,
                software_scan_interval_mins: response.config.software_scan_interval_mins,
                state_dir: state_dir.to_string_lossy().to_string(),
            };
            settings.save(&config_path)?;
            println!("✅ Agent enrolled successfully.");
            println!("   server:   {}", settings.server_url);
            println!("   agent id: {}", response.agent_id);
            println!("   config:   {}", config_path.display());
            println!();
            println!("Start the agent:");
            println!("   sudo openendpoint-agent install-service");
            println!("or open the native updater UI:");
            println!("   openendpoint-agent ui");
        }
        Command::SetServer {
            server,
            local_server,
            insecure,
            ca_cert,
            skip_test,
        } => {
            let normalized = openendpoint_common::normalize_server_url(&server)
                .map_err(|e| anyhow::anyhow!(e))?;
            if normalized.is_empty() {
                anyhow::bail!("server URL must start with https:// or http://");
            }
            let mut settings = AgentSettings::load(&config_path)?;
            let next_ca = ca_cert.or_else(|| settings.ca_cert_path.clone());
            if !skip_test {
                println!("→ Testing connection to {normalized}/api/health …");
                let probe = client::ApiClient::new(
                    &normalized,
                    &settings.agent_key,
                    insecure,
                    next_ca.as_deref(),
                )?;
                probe.check_health().await.with_context(|| {
                    format!("could not verify {normalized} (use --skip-test to force)")
                })?;
            }
            let old = settings.server_url.clone();
            settings.server_url = normalized.clone();
            if let Some(raw_local) = local_server {
                let norm_local = openendpoint_common::normalize_server_url(&raw_local)
                    .map_err(|e| anyhow::anyhow!(e))?;
                settings.local_server_url = if norm_local.is_empty() { None } else { Some(norm_local) };
            }
            settings.insecure_tls = insecure;
            settings.ca_cert_path = next_ca;
            settings.save(&config_path)?;
            println!("✅ Updated server endpoint:");
            println!("   from:   {old}");
            println!("   to:     {normalized}");
            if let Some(ref l) = settings.local_server_url {
                println!("   local:  {l} (LAN-first with HTTPS failover)");
            }
            println!("   config: {}", config_path.display());
            println!("Restart the OpenEndpoint service to apply immediately.");
        }
        Command::Run { once } => {
            let settings = AgentSettings::load(&config_path).with_context(|| {
                format!(
                    "no agent configuration at {}. Enroll first: openendpoint-agent enroll --server URL --key KEY",
                    config_path.display()
                )
            })?;
            run_agent(settings, config_path, once).await?;
        }
        Command::Ui => {
            ui::launch_native_ui(&config_path).await?;
        }
        Command::Update { check, force } => {
            ui::cli_update(&config_path, check, force).await?;
        }
        Command::Status => {
            let settings = AgentSettings::load(&config_path)?;
            let transport = if settings.server_url.starts_with("https://") {
                if settings.insecure_tls {
                    "HTTPS (TLS verify disabled)"
                } else if settings.ca_cert_path.is_some() {
                    "HTTPS (custom CA)"
                } else {
                    "HTTPS (verified)"
                }
            } else {
                "HTTP"
            };
            println!("OpenEndpoint agent {}", env!("CARGO_PKG_VERSION"));
            println!("  name:      {}", settings.name);
            println!("  hostname:  {} (live OS: {})", settings.hostname, config::hostname());
            println!("  agent id:  {}", settings.agent_id);
            let hw = collector::collect_hardware_identity();
            if let Some(hid) = hw.hardware_id {
                println!("  device id: {hid}");
            }
            if let Some(sn) = hw.serial_number {
                println!("  serial:    {sn}");
            }
            let mut probe_collector = collector::Collector::new();
            let sample = probe_collector.collect(&settings);
            println!(
                "  thermals:  CPU {} / GPU {}",
                sample
                    .cpu_temp_c
                    .map(|t| format!("{t:.1}°C"))
                    .unwrap_or_else(|| "unavailable".into()),
                sample
                    .gpu_temp_c
                    .map(|t| format!("{t:.1}°C"))
                    .unwrap_or_else(|| "unavailable".into()),
            );
            println!("  server:    {} [{}]", settings.server_url, transport);
            if let Some(ca) = &settings.ca_cert_path {
                println!("  ca cert:   {ca}");
            }
            println!("  key:       {}", settings.masked_key());
            println!(
                "  interval:  {}s metrics / {}s logs",
                settings.interval_secs, settings.log_interval_secs
            );
            println!("  state:     {}", settings.state_dir);
            println!("  config:    {}", config_path.display());
        }
        Command::InstallService => {
            service::install_service(&config_path)?;
        }
        Command::UninstallService => {
            service::uninstall_service()?;
        }
        Command::Unisolate => {
            let (ok, msg) = remote_exec::restore_network_isolation(&state_dir).await;
            println!("{msg}");
            if !ok {
                anyhow::bail!(msg);
            }
        }
    }
    Ok(())
}

fn init_logging(state_dir: &std::path::Path) {
    use tracing_subscriber::layer::SubscriberExt;
    use tracing_subscriber::util::SubscriberInitExt;
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| "openendpoint_agent=info".into());
    let stderr_layer = tracing_subscriber::fmt::layer()
        .with_target(false)
        .with_writer(std::io::stderr);

    let file_layer = match std::fs::create_dir_all(state_dir) {
        Ok(()) => {
            let file_appender = tracing_appender::rolling::daily(state_dir, "agent.log");
            let (non_blocking, guard) = tracing_appender::non_blocking(file_appender);
            Box::leak(Box::new(guard));
            Some(
                tracing_subscriber::fmt::layer()
                    .with_target(false)
                    .with_ansi(false)
                    .with_writer(non_blocking),
            )
        }
        Err(_) => None,
    };

    let _ = tracing_subscriber::registry()
        .with(filter)
        .with(stderr_layer)
        .with(file_layer)
        .try_init();
}

async fn run_agent(mut cfg: AgentSettings, config_path: PathBuf, once: bool) -> Result<()> {
    // Run at BELOW_NORMAL priority on Windows so background monitoring never competes with games or foreground apps.
    set_low_background_priority();
    std::fs::create_dir_all(&cfg.state_dir)?;
    let mut client = client::ApiClient::new(
        &cfg.server_url,
        &cfg.agent_key,
        cfg.insecure_tls,
        cfg.ca_cert_path.as_deref(),
    )?;
    client.set_local_server(cfg.local_server_url.as_deref());

    // Keep Windows Control Panel -> Programs & Features DisplayVersion in sync after silent updates
    sync_windows_uninstall_version();

    // Ensure Microsoft-signed PawnIO driver is installed silently on Windows BEFORE initializing sensors
    #[cfg(windows)]
    pawnio::ensure_pawnio_installed(&cfg.state_path(), &client).await;

    let mut collector = collector::Collector::new();
    let mut log_collector = logs::LogCollector::new(&cfg.state_path());
    let mut emergency = remote_exec::EmergencyController::new();
    let hw_identity = collector::collect_hardware_identity();

    // Sync live OS hostname right at startup so PC renames reflect immediately
    let live_host = config::hostname();
    if !live_host.is_empty() && live_host != "unknown-host" && live_host != cfg.hostname {
        let old_host = cfg.hostname.clone();
        cfg.hostname = live_host.clone();
        if cfg.name == old_host {
            cfg.name = live_host.clone();
        }
        let _ = cfg.save(&config_path);
        info!(from = %old_host, to = %live_host, "detected OS hostname change; updated agent config");
    }

    info!(
        version = env!("CARGO_PKG_VERSION"),
        agent = %cfg.name,
        hostname = %cfg.hostname,
        hardware_id = hw_identity.hardware_id.as_deref().unwrap_or("none"),
        server = %cfg.server_url,
        "OpenEndpoint agent starting (low-resource mode)"
    );

    let mut pending_status = update::take_startup_update_status(&cfg.state_path());
    if let Some(status) = &pending_status {
        info!(
            from = %status.from_version,
            to = %status.to_version,
            success = status.success,
            "reporting previous update result"
        );
    }

    if once {
        let metrics = collector.collect(&cfg);
        let inventory = Some(collector.collect_inventory());
        let location = match collector.collect_location() {
            Some(loc) => Some(loc),
            None => collector::collect_wan_ip_location().await,
        };
        let log_items = log_collector.collect();
        let payload = IngestRequest {
            protocol: PROTOCOL_VERSION,
            agent_version: env!("CARGO_PKG_VERSION").into(),
            hostname: cfg.hostname.clone(),
            hardware_id: hw_identity.hardware_id.clone(),
            serial_number: hw_identity.serial_number.clone(),
            os: std::env::consts::OS.into(),
            platform: std::env::consts::OS.into(),
            arch: std::env::consts::ARCH.into(),
            metrics: Some(metrics),
            backlog: Vec::new(),
            logs: log_items,
            inventory,
            location,
            installed_software: Some(software::scan_installed_software()),
            update_status: pending_status,
        };
        let response = client.ingest(&payload).await?;
        println!(
            "sent sample successfully (server time {}, update offered: {})",
            response.server_time,
            response
                .update
                .as_ref()
                .map(|u| u.version.as_str())
                .unwrap_or("no")
        );
        return Ok(());
    }

    let mut backlog: VecDeque<MetricsSample> = VecDeque::new();
    let mut log_backlog: VecDeque<LogItem> = VecDeque::new();
    let mut next_metrics = Instant::now();
    let mut next_inventory = Instant::now();
    let mut next_software_scan = Instant::now() + Duration::from_secs(45);
    let mut force_software_scan = false;
    let mut next_logs = Instant::now() + Duration::from_secs(3);
    let mut next_heartbeat = Instant::now();
    let mut last_error_log: Option<Instant> = None;
    let mut last_update_attempt: Option<Instant> = None;
    let mut last_migrate_attempt: Option<Instant> = None;
    let mut next_hostname_check = Instant::now() + Duration::from_secs(60);

    loop {
        let now = Instant::now();
        let mut current_metrics: Option<MetricsSample> = None;
        let mut current_inventory = None;
        let mut current_location = None;
        let mut current_software = None;

        if now >= next_hostname_check {
            next_hostname_check = now + Duration::from_secs(60);
            let live_host = config::hostname();
            if !live_host.is_empty() && live_host != "unknown-host" && live_host != cfg.hostname {
                let old_host = cfg.hostname.clone();
                cfg.hostname = live_host.clone();
                if cfg.name == old_host {
                    cfg.name = live_host.clone();
                }
                let _ = cfg.save(&config_path);
                info!(from = %old_host, to = %live_host, "OS hostname changed; syncing new hostname");
            }
        }

        if now >= next_metrics {
            current_metrics = Some(collector.collect(&cfg));
            next_metrics = now + Duration::from_secs(cfg.interval_secs.clamp(5, 3600));
        }
        if now >= next_inventory {
            if collector.is_gaming_active() {
                // Defer periodic 30-min inventory/location probes while a game is actively running
                // so nothing ever causes a frame hitch during gameplay.
                next_inventory = now + Duration::from_secs(300);
            } else {
                current_inventory = Some(collector.collect_inventory());
                current_location = match collector.collect_location() {
                    Some(loc) => Some(loc),
                    None => collector::collect_wan_ip_location().await,
                };
                next_inventory = now + Duration::from_secs(1800); // sync hardware inventory & GPS every 30m
            }
        }
        // Scheduled installed-software scan (default every 6h; deferred during gaming; or on-demand)
        let sw_due = force_software_scan
            || (cfg.software_scan_interval_mins > 0 && now >= next_software_scan);
        if sw_due {
            if !force_software_scan && collector.is_gaming_active() {
                next_software_scan = now + Duration::from_secs(300);
            } else {
                force_software_scan = false;
                current_software = Some(software::scan_installed_software());
                let mins = cfg.software_scan_interval_mins.clamp(15, 10_080);
                next_software_scan = now + Duration::from_secs(mins * 60);
            }
        }
        if now >= next_logs {
            for item in log_collector.collect() {
                log_backlog.push_back(item);
            }
            while log_backlog.len() > 800 {
                log_backlog.pop_front();
            }
            next_logs = now + Duration::from_secs(cfg.log_interval_secs.clamp(15, 3600));
        }

        let due = current_metrics.is_some()
            || current_inventory.is_some()
            || current_location.is_some()
            || current_software.is_some()
            || pending_status.is_some()
            || now >= next_heartbeat;
        if due {
            // Re-probe local LAN at most once every 5 min when currently on remote HTTPS (skipped while gaming)
            client.maybe_recheck_local(collector.is_gaming_active()).await;
            let backlog_send: Vec<MetricsSample> = backlog.iter().take(120).cloned().collect();
            let logs_send: Vec<LogItem> = log_backlog.iter().take(250).cloned().collect();
            let payload = IngestRequest {
                protocol: PROTOCOL_VERSION,
                agent_version: env!("CARGO_PKG_VERSION").into(),
                hostname: cfg.hostname.clone(),
                hardware_id: hw_identity.hardware_id.clone(),
                serial_number: hw_identity.serial_number.clone(),
                os: std::env::consts::OS.into(),
                platform: std::env::consts::OS.into(),
                arch: std::env::consts::ARCH.into(),
                metrics: current_metrics.clone(),
                backlog: backlog_send.clone(),
                logs: logs_send.clone(),
                inventory: current_inventory,
                location: current_location,
                installed_software: current_software,
                update_status: pending_status.clone(),
            };

            match client.ingest(&payload).await {
                Ok(response) => {
                    if response.self_destruct {
                        warn!("server issued self-destruct signal — acknowledging and uninstalling permanently");
                        let _ = client.ack_self_destruct().await;
                        remote_exec::execute_self_destruct(&cfg.state_path(), &config_path).await;
                        return Ok(());
                    }
                    for _ in 0..backlog_send.len() {
                        backlog.pop_front();
                    }
                    for _ in 0..logs_send.len() {
                        log_backlog.pop_front();
                    }
                    if pending_status.is_some() {
                        pending_status = None;
                    }
                    if let Some(server_cfg) = response.config {
                        let prev_local = cfg.local_server_url.clone();
                        cfg.apply_server_config(&server_cfg);
                        if cfg.local_server_url != prev_local {
                            client.set_local_server(cfg.local_server_url.as_deref());
                            let _ = cfg.save(&config_path);
                            info!(
                                local_server = cfg.local_server_url.as_deref().unwrap_or("disabled"),
                                "updated local LAN failover route from server config"
                            );
                        }

                        // Safe zero-downtime migration to a server-configured public HTTPS endpoint URL
                        if let Some(target_url) = server_cfg
                            .server_url
                            .as_deref()
                            .and_then(|u| openendpoint_common::normalize_server_url(u).ok())
                            .filter(|u| !u.is_empty() && u != &cfg.server_url)
                        {
                            let ready = last_migrate_attempt
                                .map(|t| t.elapsed() > Duration::from_secs(300))
                                .unwrap_or(true);
                            if ready {
                                last_migrate_attempt = Some(Instant::now());
                                match client::ApiClient::new(
                                    &target_url,
                                    &cfg.agent_key,
                                    cfg.insecure_tls,
                                    cfg.ca_cert_path.as_deref(),
                                ) {
                                    Ok(mut next_client) => match next_client.check_health().await {
                                        Ok(()) => {
                                            let prev = cfg.server_url.clone();
                                            cfg.server_url = target_url.clone();
                                            next_client.set_local_server(cfg.local_server_url.as_deref());
                                            if let Err(e) = cfg.save(&config_path) {
                                                warn!(error = %e, "failed to save migrated server_url");
                                                cfg.server_url = prev;
                                            } else {
                                                info!(from = %prev, to = %target_url, "migrated agent endpoint to new server URL");
                                                client = next_client;
                                            }
                                        }
                                        Err(e) => {
                                            warn!(target = %target_url, error = %e, "new server URL health check failed; staying on current URL");
                                        }
                                    },
                                    Err(e) => {
                                        warn!(target = %target_url, error = %e, "invalid new server URL; staying on current URL");
                                    }
                                }
                            }
                        }
                    }
                    next_heartbeat =
                        Instant::now() + Duration::from_secs(cfg.heartbeat_secs.clamp(10, 600));

                    // Handle emergency screen takeover broadcast immediately
                    emergency
                        .sync(&client, &cfg.state_path(), response.active_emergency)
                        .await;

                    // Execute queued admin remote actions (PowerShell/Shell/QuickFix/Uninstall/Lock/Reboot/Isolate)
                    for action in response.pending_actions {
                        if remote_exec::run_remote_task(&client, &cfg.state_path(), action).await {
                            force_software_scan = true;
                        }
                    }

                    // Execute queued software deployments
                    for job in response.pending_deployments {
                        remote_exec::run_deploy_task(&client, &cfg.state_path(), job).await;
                        force_software_scan = true;
                    }

                    // Apply push/auto updates from the main UI
                    if let Some(update) = response.update {
                        let ready =
                            update::update_due(env!("CARGO_PKG_VERSION"), &update, update.mandatory);
                        let cooled = last_update_attempt
                            .map(|t| t.elapsed() > Duration::from_secs(900))
                            .unwrap_or(true);
                        if ready && cooled {
                            info!(
                                version = %update.version,
                                mandatory = update.mandatory,
                                "applying agent update"
                            );
                            match update::apply_update(
                                &client,
                                &cfg.state_path(),
                                &config_path,
                                &update,
                            )
                            .await
                            {
                                Ok(()) => {
                                    info!("updater launched; exiting for replacement");
                                    return Ok(());
                                }
                                Err(e) => {
                                    warn!(error = %e, "agent update failed; will retry later");
                                    last_update_attempt = Some(Instant::now());
                                }
                            }
                        }
                    }
                }
                Err(e) => {
                    if let Some(m) = current_metrics {
                        backlog.push_back(m);
                        while backlog.len() > 240 {
                            backlog.pop_front();
                        }
                    }
                    let should_log = last_error_log
                        .map(|t| t.elapsed() > Duration::from_secs(60))
                        .unwrap_or(true);
                    if should_log {
                        warn!(error = %e, "cannot reach OpenEndpoint server; samples buffered");
                        last_error_log = Some(Instant::now());
                    }
                    next_heartbeat = Instant::now() + Duration::from_secs(10);
                }
            }
        }

        // Sleep 1s between checks so idle CPU usage stays near 0.0% on old hardware.
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

#[cfg(windows)]
fn set_low_background_priority() {
    use std::ffi::c_void;
    const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn SetPriorityClass(h_process: *mut c_void, dw_priority_class: u32) -> i32;
    }
    unsafe {
        let _ = SetPriorityClass(GetCurrentProcess(), BELOW_NORMAL_PRIORITY_CLASS);
    }
}

#[cfg(not(windows))]
fn set_low_background_priority() {}

#[cfg(windows)]
fn sync_windows_uninstall_version() {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let ver = env!("CARGO_PKG_VERSION");
    let _ = std::process::Command::new("reg.exe")
        .args([
            "add",
            r"HKLM\Software\Microsoft\Windows\CurrentVersion\Uninstall\OpenEndpointAgent",
            "/v",
            "DisplayVersion",
            "/t",
            "REG_SZ",
            "/d",
            ver,
            "/f",
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .status();
}

#[cfg(not(windows))]
fn sync_windows_uninstall_version() {}
