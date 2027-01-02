use anyhow::{Context, Result};
use openendpoint_common::{
    EmergencyAckRequest, EnrollRequest, EnrollResponse, IngestRequest, IngestResponse,
    LatestVersionResponse, TaskResultRequest, UpdateInfo,
};
use reqwest::Client;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone)]
pub struct ApiClient {
    pub http: Client,
    /// Primary (typically HTTPS public domain) endpoint URL.
    pub base: String,
    /// Optional local LAN endpoint URL for automatic LAN-first routing with zero extra overhead.
    pub local_base: Option<String>,
    /// True when currently routing over `local_base`; flips cleanly on failure without double-pinging.
    using_local: Arc<AtomicBool>,
    /// Tracks last LAN recovery probe when currently on remote HTTPS (probed at most once every 5 min).
    last_local_probe: Arc<Mutex<Option<Instant>>>,
    pub agent_key: String,
}

fn build_http_client(
    insecure_tls: bool,
    ca_cert_path: Option<&str>,
    timeout_secs: u64,
) -> Result<Client> {
    let mut builder = Client::builder()
        .user_agent(concat!("OpenEndpointAgent/", env!("CARGO_PKG_VERSION")))
        .danger_accept_invalid_certs(insecure_tls)
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(timeout_secs))
        .pool_max_idle_per_host(2);

    if let Some(path) = ca_cert_path.map(str::trim).filter(|s| !s.is_empty()) {
        let pem = std::fs::read(Path::new(path))
            .with_context(|| format!("reading custom CA certificate {path}"))?;
        let certs = reqwest::Certificate::from_pem_bundle(&pem)
            .with_context(|| format!("parsing PEM CA certificate {path}"))?;
        for cert in certs {
            builder = builder.add_root_certificate(cert);
        }
    }

    builder.build().context("building HTTP/HTTPS client")
}

impl ApiClient {
    pub fn new(
        server_url: &str,
        agent_key: &str,
        insecure_tls: bool,
        ca_cert_path: Option<&str>,
    ) -> Result<Self> {
        let http = build_http_client(insecure_tls, ca_cert_path, 45)?;
        Ok(Self {
            http,
            base: server_url.trim_end_matches('/').to_string(),
            local_base: None,
            using_local: Arc::new(AtomicBool::new(false)),
            last_local_probe: Arc::new(Mutex::new(None)),
            agent_key: agent_key.to_string(),
        })
    }

    /// Configure an optional local LAN URL for zero-overhead dual-route failover.
    /// Starts in LAN-first mode when distinct from `base`; automatically fails over to `base` (HTTPS)
    /// when local LAN is unreachable and re-probes LAN at most once every 5 minutes when off-LAN.
    pub fn set_local_server(&mut self, local_url: Option<&str>) {
        let clean = local_url
            .map(|s| s.trim().trim_end_matches('/').to_string())
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case(&self.base));
        if clean != self.local_base {
            let has_local = clean.is_some();
            self.local_base = clean;
            self.using_local.store(has_local, Ordering::Relaxed);
            if let Ok(mut g) = self.last_local_probe.lock() {
                *g = None;
            }
        }
    }

    /// Active server base URL currently being used (local LAN if active, otherwise remote HTTPS).
    pub fn active_base(&self) -> &str {
        if self.using_local.load(Ordering::Relaxed) {
            if let Some(ref local) = self.local_base {
                return local.as_str();
            }
        }
        self.base.as_str()
    }

    /// All configured server endpoints (active + fallback) for firewall isolation allowlisting.
    pub fn all_bases(&self) -> Vec<&str> {
        let mut out = vec![self.base.as_str()];
        if let Some(ref local) = self.local_base {
            if !out.contains(&local.as_str()) {
                out.push(local.as_str());
            }
        }
        out
    }

    fn url_for(base: &str, path: &str) -> String {
        if path.starts_with("http://") || path.starts_with("https://") {
            path.to_string()
        } else {
            format!("{}/{}", base, path.trim_start_matches('/'))
        }
    }

    /// When away from LAN (currently on remote HTTPS), probe the local LAN server at most once
    /// every 5 minutes (and never during active gaming) with a tiny 1.5s timeout.
    pub async fn maybe_recheck_local(&self, gaming_active: bool) {
        if gaming_active || self.using_local.load(Ordering::Relaxed) {
            return;
        }
        let Some(ref local) = self.local_base else {
            return;
        };
        let due = {
            let Ok(mut guard) = self.last_local_probe.lock() else {
                return;
            };
            let is_due = guard
                .map(|t| t.elapsed() >= Duration::from_secs(300))
                .unwrap_or(true);
            if is_due {
                *guard = Some(Instant::now());
            }
            is_due
        };
        if !due {
            return;
        }
        if let Ok(res) = self
            .http
            .get(Self::url_for(local, "/api/health"))
            .timeout(Duration::from_millis(1500))
            .send()
            .await
        {
            if res.status().is_success() {
                self.using_local.store(true, Ordering::Relaxed);
                tracing::info!(route = %local, "local LAN server reachable again; switched back to local route");
            }
        }
    }

    /// Verify that the target server URL responds cleanly on `/api/health`.
    pub async fn check_health(&self) -> Result<()> {
        let res = self
            .http
            .get(Self::url_for(&self.base, "/api/health"))
            .timeout(Duration::from_secs(10))
            .send()
            .await
            .with_context(|| format!("reaching {}/api/health", self.base))?;
        let status = res.status();
        if !status.is_success() {
            anyhow::bail!("health check returned HTTP {status}");
        }
        let body: serde_json::Value = res.json().await.context("invalid health JSON")?;
        if body.get("status").and_then(|v| v.as_str()) != Some("ok") {
            anyhow::bail!("unexpected /api/health payload");
        }
        Ok(())
    }

    pub fn url(&self, path: &str) -> String {
        Self::url_for(self.active_base(), path)
    }

    async fn ingest_to(&self, base: &str, payload: &IngestRequest, timeout_secs: u64) -> Result<IngestResponse> {
        let res = self
            .http
            .post(Self::url_for(base, "/api/agent/ingest"))
            .header("x-agent-key", &self.agent_key)
            .timeout(Duration::from_secs(timeout_secs))
            .json(payload)
            .send()
            .await
            .with_context(|| format!("connecting to {base}"))?;
        let status = res.status();
        if !status.is_success() {
            let body = res.text().await.unwrap_or_default();
            anyhow::bail!("server returned {status}: {}", truncate(&body, 300));
        }
        res.json::<IngestResponse>()
            .await
            .context("decoding ingest response")
    }

    pub async fn ingest(&self, payload: &IngestRequest) -> Result<IngestResponse> {
        if let Some(ref local) = self.local_base {
            if self.using_local.load(Ordering::Relaxed) {
                // Fast 3s LAN timeout so failover to HTTPS is instantaneous when off-LAN
                match self.ingest_to(local, payload, 3).await {
                    Ok(resp) => return Ok(resp),
                    Err(local_err) => {
                        tracing::info!(
                            local = %local,
                            fallback = %self.base,
                            error = %local_err,
                            "local LAN route unreachable; failing over to remote HTTPS"
                        );
                        self.using_local.store(false, Ordering::Relaxed);
                        if let Ok(mut g) = self.last_local_probe.lock() {
                            *g = Some(Instant::now());
                        }
                        return self.ingest_to(&self.base, payload, 30).await;
                    }
                }
            } else {
                // Currently on HTTPS; if HTTPS fails, try local LAN as immediate fallback
                match self.ingest_to(&self.base, payload, 30).await {
                    Ok(resp) => return Ok(resp),
                    Err(remote_err) => {
                        if let Ok(resp) = self.ingest_to(local, payload, 3).await {
                            self.using_local.store(true, Ordering::Relaxed);
                            tracing::info!(route = %local, "remote route failed; switched to reachable local LAN route");
                            return Ok(resp);
                        }
                        return Err(remote_err);
                    }
                }
            }
        }
        self.ingest_to(&self.base, payload, 30).await
    }

    pub async fn check_latest(&self) -> Result<Option<UpdateInfo>> {
        let res = self
            .http
            .get(self.url("/api/agent/latest"))
            .header("x-agent-key", &self.agent_key)
            .send()
            .await
            .context("checking for agent updates")?;
        let status = res.status();
        if !status.is_success() {
            let body = res.text().await.unwrap_or_default();
            anyhow::bail!("server returned {status}: {}", truncate(&body, 200));
        }
        let parsed = res
            .json::<LatestVersionResponse>()
            .await
            .context("decoding update check response")?;
        Ok(parsed.current_latest)
    }

    pub async fn report_task_result(&self, req: &TaskResultRequest) -> Result<()> {
        let res = self
            .http
            .post(self.url("/api/agent/task-result"))
            .header("x-agent-key", &self.agent_key)
            .json(req)
            .send()
            .await
            .context("reporting task result")?;
        if !res.status().is_success() {
            anyhow::bail!("task-result failed with {}", res.status());
        }
        Ok(())
    }

    pub async fn ack_emergency(&self, broadcast_id: &str) -> Result<()> {
        let res = self
            .http
            .post(self.url("/api/agent/emergency-ack"))
            .header("x-agent-key", &self.agent_key)
            .json(&EmergencyAckRequest {
                broadcast_id: broadcast_id.to_string(),
            })
            .send()
            .await
            .context("acknowledging emergency broadcast")?;
        if !res.status().is_success() {
            anyhow::bail!("emergency-ack failed with {}", res.status());
        }
        Ok(())
    }

    pub async fn ack_self_destruct(&self) -> Result<()> {
        let res = self
            .http
            .post(self.url("/api/agent/self-destruct-ack"))
            .header("x-agent-key", &self.agent_key)
            .json(&serde_json::json!({ "ok": true }))
            .timeout(Duration::from_secs(10))
            .send()
            .await
            .context("acknowledging self-destruct")?;
        if !res.status().is_success() {
            anyhow::bail!("self-destruct-ack failed with {}", res.status());
        }
        Ok(())
    }

    pub async fn download(&self, path: &str) -> Result<Vec<u8>> {
        let res = self
            .http
            .get(self.url(path))
            .header("x-agent-key", &self.agent_key)
            .send()
            .await
            .context("downloading artifact")?;
        let status = res.status();
        if !status.is_success() {
            anyhow::bail!("download failed with {status}");
        }
        Ok(res.bytes().await?.to_vec())
    }
}

pub async fn enroll(
    server_url: &str,
    enrollment_key: &str,
    name: &str,
    tags: &[String],
    insecure_tls: bool,
    ca_cert_path: Option<&str>,
    hardware_id: Option<String>,
    serial_number: Option<String>,
    mac_addresses: Vec<String>,
) -> Result<EnrollResponse> {
    let http = build_http_client(insecure_tls, ca_cert_path, 30)?;
    let payload = EnrollRequest {
        enrollment_key: enrollment_key.to_string(),
        hostname: crate::config::hostname(),
        name: name.to_string(),
        hardware_id,
        serial_number,
        mac_addresses,
        os: std::env::consts::OS.to_string(),
        platform: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        tags: tags.to_vec(),
    };
    let res = http
        .post(format!(
            "{}/api/agent/enroll",
            server_url.trim_end_matches('/')
        ))
        .json(&payload)
        .send()
        .await
        .with_context(|| format!("connecting to {server_url}"))?;
    let status = res.status();
    if !status.is_success() {
        let body = res.text().await.unwrap_or_default();
        anyhow::bail!("enrollment failed ({status}): {}", truncate(&body, 300));
    }
    res.json::<EnrollResponse>()
        .await
        .context("decoding enrollment response")
}

fn truncate(s: &str, max: usize) -> String {
    if s.len() <= max {
        s.to_string()
    } else {
        format!("{}…", &s[..max])
    }
}
