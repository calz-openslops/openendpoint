mod client;
mod collector;
mod config;
mod gpu;
mod logs;
mod power;
mod service;
mod update;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use config::{default_config_path, default_state_dir, AgentSettings};
use phoenix_common::{IngestRequest, LogItem, MetricsSample, PROTOCOL_VERSION};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tracing::{info, warn};

#[derive(Parser)]
#[command(name = "phoenix-agent", version, about = "Phoenix telemetry and security agent")]
struct Cli {
    /// Path to agent.toml
    #[arg(long, global = true, value_name = "PATH")]
    config: Option<PathBuf>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Enroll this machine with a Phoenix server.
    Enroll {
        #[arg(long)]
        server: String,
        #[arg(long)]
        key: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(long, value_delimiter = ',')]
        tags: Vec<String>,
        #[arg(long)]
        insecure: bool,
    },
    /// Run the collection loop (default command).
    Run {
        /// Collect and send a single sample, then exit.
        #[arg(long)]
        once: bool,
    },
    /// Show the current agent configuration.
    Status,
    /// Install and start the system service (systemd / scheduled task).
    InstallService,
    /// Remove the system service (configuration and data are kept).
    UninstallService,
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let config_path = cli.config.clone().unwrap_or_else(default_config_path);
    let state_dir = AgentSettings::load(&config_path)
        .map(|c| c.state_path())
        .unwrap_or_else(|_| default_state_dir());
    init_logging(&state_dir);

    match cli.command.unwrap_or(Command::Run { once: false }) {
        Command::Enroll {
            server,
            key,
            name,
            tags,
            insecure,
        } => {
            if !(server.starts_with("http://") || server.starts_with("https://")) {
                anyhow::bail!("server URL must start with http:// or https://");
            }
            info!(%server, "enrolling agent");
            let response = client::enroll(&server, &key, name.as_deref().unwrap_or(""), &tags, insecure)
                .await?;
            let host = config::hostname();
            let settings = AgentSettings {
                server_url: server.trim_end_matches('/').to_string(),
                agent_key: response.agent_key,
                agent_id: response.agent_id.clone(),
                name: name.unwrap_or_else(|| host.clone()),
                hostname: host,
                tags,
                insecure_tls: insecure,
                interval_secs: response.config.interval_secs,
                log_interval_secs: response.config.log_interval_secs,
                heartbeat_secs: response.config.heartbeat_secs,
                cpu_tdp_w: response.config.cpu_tdp_w,
                gpu_tdp_w: response.config.gpu_tdp_w,
                system_base_w: response.config.system_base_w,
                fps_file: response.config.fps_file,
                state_dir: state_dir.to_string_lossy().to_string(),
            };
            settings.save(&config_path)?;
            println!("✅ Agent enrolled successfully.");
            println!("   agent id: {}", response.agent_id);
            println!("   config:   {}", config_path.display());
            println!();
            println!("Start the agent:");
            println!("   sudo phoenix-agent install-service");
            println!("or run in the foreground:");
            println!("   phoenix-agent run");
        }
        Command::Run { once } => {
            let settings = AgentSettings::load(&config_path).with_context(|| {
                format!(
                    "no agent configuration at {}. Enroll first: phoenix-agent enroll --server URL --key KEY",
                    config_path.display()
                )
            })?;
            run_agent(settings, config_path, once).await?;
        }
        Command::Status => {
            let settings = AgentSettings::load(&config_path)?;
            println!("Phoenix agent {}", env!("CARGO_PKG_VERSION"));
            println!("  name:      {}", settings.name);
            println!("  hostname:  {}", settings.hostname);
            println!("  agent id:  {}", settings.agent_id);
            println!("  server:    {}", settings.server_url);
            println!("  key:       {}", settings.masked_key());
            println!("  interval:  {}s metrics / {}s logs", settings.interval_secs, settings.log_interval_secs);
            println!("  state:     {}", settings.state_dir);
            println!("  config:    {}", config_path.display());
        }
        Command::InstallService => {
            service::install_service(&config_path)?;
        }
        Command::UninstallService => {
            service::uninstall_service()?;
        }
    }
    Ok(())
}

fn init_logging(state_dir: &std::path::Path) {
    use tracing_subscriber::layer::SubscriberExt;
    use tracing_subscriber::util::SubscriberInitExt;
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| "phoenix_agent=info".into());
    let stderr_layer = tracing_subscriber::fmt::layer()
        .with_target(false)
        .with_writer(std::io::stderr);

    // File logging is best effort: enrollment may run as an unprivileged user
    // that cannot create the system state directory yet.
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
    std::fs::create_dir_all(&cfg.state_dir)?;
    let client = client::ApiClient::new(&cfg.server_url, &cfg.agent_key, cfg.insecure_tls)?;
    let mut collector = collector::Collector::new();
    let mut log_collector = logs::LogCollector::new(&cfg.state_path());

    info!(
        version = env!("CARGO_PKG_VERSION"),
        agent = %cfg.name,
        server = %cfg.server_url,
        "Phoenix agent starting"
    );

    let mut pending_status = update::take_startup_update_status(&cfg.state_path());
    if let Some(status) = &pending_status {
        info!(from = %status.from_version, to = %status.to_version, success = status.success, "reporting previous update result");
    }

    if once {
        let metrics = collector.collect(&cfg);
        let log_items = log_collector.collect();
        let payload = IngestRequest {
            protocol: PROTOCOL_VERSION,
            agent_version: env!("CARGO_PKG_VERSION").into(),
            hostname: cfg.hostname.clone(),
            os: std::env::consts::OS.into(),
            platform: std::env::consts::OS.into(),
            arch: std::env::consts::ARCH.into(),
            metrics: Some(metrics),
            backlog: Vec::new(),
            logs: log_items,
            update_status: pending_status,
        };
        let response = client.ingest(&payload).await?;
        println!(
            "sent sample successfully (server time {}, update offered: {})",
            response.server_time,
            response.update.as_ref().map(|u| u.version.as_str()).unwrap_or("no")
        );
        return Ok(());
    }

    let mut backlog: VecDeque<MetricsSample> = VecDeque::new();
    let mut log_backlog: VecDeque<LogItem> = VecDeque::new();
    let mut next_metrics = Instant::now();
    let mut next_logs = Instant::now() + Duration::from_secs(2);
    let mut next_heartbeat = Instant::now();
    let mut last_error_log: Option<Instant> = None;
    let mut last_update_attempt: Option<Instant> = None;

    loop {
        let now = Instant::now();
        let mut current_metrics: Option<MetricsSample> = None;

        if now >= next_metrics {
            current_metrics = Some(collector.collect(&cfg));
            next_metrics = now + Duration::from_secs(cfg.interval_secs.clamp(2, 3600));
        }
        if now >= next_logs {
            for item in log_collector.collect() {
                log_backlog.push_back(item);
            }
            while log_backlog.len() > 1000 {
                log_backlog.pop_front();
            }
            next_logs = now + Duration::from_secs(cfg.log_interval_secs.clamp(10, 3600));
        }

        let due = current_metrics.is_some() || pending_status.is_some() || now >= next_heartbeat;
        if due {
            let backlog_send: Vec<MetricsSample> = backlog.iter().take(120).cloned().collect();
            let logs_send: Vec<LogItem> = log_backlog.iter().take(300).cloned().collect();
            let payload = IngestRequest {
                protocol: PROTOCOL_VERSION,
                agent_version: env!("CARGO_PKG_VERSION").into(),
                hostname: cfg.hostname.clone(),
                os: std::env::consts::OS.into(),
                platform: std::env::consts::OS.into(),
                arch: std::env::consts::ARCH.into(),
                metrics: current_metrics.clone(),
                backlog: backlog_send.clone(),
                logs: logs_send.clone(),
                update_status: pending_status.clone(),
            };

            match client.ingest(&payload).await {
                Ok(response) => {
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
                        cfg.apply_server_config(&server_cfg);
                    }
                    next_heartbeat = Instant::now() + Duration::from_secs(cfg.heartbeat_secs.clamp(10, 600));

                    if let Some(update) = response.update {
                        let ready = update::update_due(env!("CARGO_PKG_VERSION"), &update, update.mandatory);
                        let cooled = last_update_attempt
                            .map(|t| t.elapsed() > Duration::from_secs(900))
                            .unwrap_or(true);
                        if ready && cooled {
                            info!(version = %update.version, mandatory = update.mandatory, "applying agent update");
                            match update::apply_update(&client, &cfg.state_path(), &config_path, &update).await {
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
                        while backlog.len() > 360 {
                            backlog.pop_front();
                        }
                    }
                    let should_log = last_error_log
                        .map(|t| t.elapsed() > Duration::from_secs(60))
                        .unwrap_or(true);
                    if should_log {
                        warn!(error = %e, "cannot reach Phoenix server; samples buffered");
                        last_error_log = Some(Instant::now());
                    }
                    next_heartbeat = Instant::now() + Duration::from_secs(10);
                }
            }
        }

        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}
