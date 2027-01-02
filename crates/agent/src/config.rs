use anyhow::Context;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentSettings {
    pub server_url: String,
    /// Optional local LAN URL (e.g. `http://192.168.1.50:10084`). When reachable, the agent
    /// uses LAN directly; if offline/away from LAN, it fails over seamlessly to `server_url`.
    #[serde(default)]
    pub local_server_url: Option<String>,
    pub agent_key: String,
    pub agent_id: String,
    pub name: String,
    pub hostname: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub insecure_tls: bool,
    #[serde(default)]
    pub ca_cert_path: Option<String>,
    #[serde(default = "default_interval")]
    pub interval_secs: u64,
    #[serde(default = "default_log_interval")]
    pub log_interval_secs: u64,
    #[serde(default = "default_heartbeat")]
    pub heartbeat_secs: u64,
    #[serde(default = "default_cpu_tdp")]
    pub cpu_tdp_w: f64,
    #[serde(default = "default_gpu_tdp")]
    pub gpu_tdp_w: f64,
    #[serde(default = "default_base")]
    pub system_base_w: f64,
    #[serde(default)]
    pub fps_file: Option<String>,
    #[serde(default = "default_software_scan_mins")]
    pub software_scan_interval_mins: u64,
    #[serde(default = "default_state_dir_string")]
    pub state_dir: String,
}

fn default_interval() -> u64 { 10 }
fn default_log_interval() -> u64 { 60 }
fn default_heartbeat() -> u64 { 30 }
fn default_cpu_tdp() -> f64 { 125.0 }
fn default_gpu_tdp() -> f64 { 250.0 }
fn default_base() -> f64 { 45.0 }
fn default_software_scan_mins() -> u64 { 360 }
fn default_state_dir_string() -> String { default_state_dir().to_string_lossy().to_string() }

impl AgentSettings {
    pub fn masked_key(&self) -> String {
        if self.agent_key.len() <= 12 {
            return "****".into();
        }
        format!("{}…{}", &self.agent_key[..10], &self.agent_key[self.agent_key.len() - 4..])
    }
}

pub fn default_config_path() -> PathBuf {
    if let Ok(p) = std::env::var("OPENENDPOINT_CONFIG") {
        return PathBuf::from(p);
    }
    #[cfg(windows)]
    {
        PathBuf::from(r"C:\ProgramData\OpenEndpoint\agent.toml")
    }
    #[cfg(not(windows))]
    {
        if is_root() {
            PathBuf::from("/etc/openendpoint/agent.toml")
        } else {
            let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
            PathBuf::from(home).join(".config/openendpoint/agent.toml")
        }
    }
}

#[cfg(unix)]
fn is_root() -> bool {
    extern "C" {
        fn geteuid() -> u32;
    }
    unsafe { geteuid() == 0 }
}

#[cfg(not(unix))]
fn is_root() -> bool {
    true
}

pub fn default_state_dir() -> PathBuf {
    if let Ok(p) = std::env::var("OPENENDPOINT_STATE_DIR") {
        return PathBuf::from(p);
    }
    #[cfg(windows)]
    {
        PathBuf::from(r"C:\ProgramData\OpenEndpoint")
    }
    #[cfg(not(windows))]
    {
        if is_root() {
            PathBuf::from("/var/lib/openendpoint")
        } else {
            // Non-root CLI use (for example enrollment before `sudo
            // install-service`) must not require write access to /var/lib.
            let base = std::env::var("XDG_STATE_HOME")
                .ok()
                .filter(|value| !value.trim().is_empty())
                .map(PathBuf::from)
                .or_else(|| {
                    std::env::var("HOME")
                        .ok()
                        .filter(|value| !value.trim().is_empty())
                        .map(|home| PathBuf::from(home).join(".local/state"))
                })
                .unwrap_or_else(|| PathBuf::from("."));
            base.join("openendpoint")
        }
    }
}

impl AgentSettings {
    pub fn load(path: &PathBuf) -> anyhow::Result<Self> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("cannot read agent config {}", path.display()))?;
        let cfg: AgentSettings = toml::from_str(&text).context("invalid agent config")?;
        Ok(cfg)
    }

    pub fn save(&self, path: &PathBuf) -> anyhow::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let text = toml::to_string_pretty(self)?;
        std::fs::write(path, text)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        }
        Ok(())
    }

    pub fn state_path(&self) -> PathBuf {
        PathBuf::from(&self.state_dir)
    }
}

pub fn hostname() -> String {
    sysinfo::System::host_name().unwrap_or_else(|| "unknown-host".into())
}

impl AgentSettings {
    pub fn apply_server_config(&mut self, cfg: &openendpoint_common::AgentConfig) {
        self.interval_secs = cfg.interval_secs.clamp(2, 3600);
        self.log_interval_secs = cfg.log_interval_secs.clamp(10, 3600);
        self.heartbeat_secs = cfg.heartbeat_secs.clamp(10, 600);
        self.cpu_tdp_w = cfg.cpu_tdp_w;
        self.gpu_tdp_w = cfg.gpu_tdp_w;
        self.system_base_w = cfg.system_base_w;
        if cfg.fps_file.is_some() {
            self.fps_file = cfg.fps_file.clone();
        }
        self.software_scan_interval_mins = cfg.software_scan_interval_mins.min(10_080);
        if let Some(ref local) = cfg.local_server_url {
            let trimmed = local.trim().trim_end_matches('/');
            if trimmed.is_empty() {
                self.local_server_url = None;
            } else {
                self.local_server_url = Some(trimmed.to_string());
            }
        }
    }
}

