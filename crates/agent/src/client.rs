use anyhow::{Context, Result};
use openendpoint_common::{
    EmergencyAckRequest, EnrollRequest, EnrollResponse, IngestRequest, IngestResponse,
    LatestVersionResponse, TaskResultRequest, UpdateInfo,
};
use reqwest::Client;
use std::path::Path;
use std::time::Duration;

#[derive(Clone)]
pub struct ApiClient {
    pub http: Client,
    pub base: String,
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
            agent_key: agent_key.to_string(),
        })
    }

    /// Verify that the target server URL responds cleanly on `/api/health`.
    pub async fn check_health(&self) -> Result<()> {
        let res = self
            .http
            .get(self.url("/api/health"))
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
        if path.starts_with("http://") || path.starts_with("https://") {
            path.to_string()
        } else {
            format!("{}/{}", self.base, path.trim_start_matches('/'))
        }
    }

    pub async fn ingest(&self, payload: &IngestRequest) -> Result<IngestResponse> {
        let res = self
            .http
            .post(self.url("/api/agent/ingest"))
            .header("x-agent-key", &self.agent_key)
            .json(payload)
            .send()
            .await
            .context("connecting to OpenEndpoint server")?;
        let status = res.status();
        if !status.is_success() {
            let body = res.text().await.unwrap_or_default();
            anyhow::bail!("server returned {status}: {}", truncate(&body, 300));
        }
        res.json::<IngestResponse>()
            .await
            .context("decoding ingest response")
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
