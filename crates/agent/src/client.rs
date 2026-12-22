use anyhow::{Context, Result};
use phoenix_common::{EnrollRequest, EnrollResponse, IngestRequest, IngestResponse};
use reqwest::Client;
use std::time::Duration;

#[derive(Clone)]
pub struct ApiClient {
    pub http: Client,
    pub base: String,
    pub agent_key: String,
}

impl ApiClient {
    pub fn new(server_url: &str, agent_key: &str, insecure_tls: bool) -> Result<Self> {
        let http = Client::builder()
            .user_agent(concat!("PhoenixAgent/", env!("CARGO_PKG_VERSION")))
            .danger_accept_invalid_certs(insecure_tls)
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(40))
            .build()
            .context("building HTTP client")?;
        Ok(Self {
            http,
            base: server_url.trim_end_matches('/').to_string(),
            agent_key: agent_key.to_string(),
        })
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
            .context("connecting to Phoenix server")?;
        let status = res.status();
        if !status.is_success() {
            let body = res.text().await.unwrap_or_default();
            anyhow::bail!("server returned {status}: {}", truncate(&body, 300));
        }
        res.json::<IngestResponse>()
            .await
            .context("decoding ingest response")
    }

    pub async fn download(&self, path: &str) -> Result<Vec<u8>> {
        let res = self
            .http
            .get(self.url(path))
            .header("x-agent-key", &self.agent_key)
            .send()
            .await
            .context("downloading agent update")?;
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
) -> Result<EnrollResponse> {
    let http = Client::builder()
        .user_agent(concat!("PhoenixAgent/", env!("CARGO_PKG_VERSION")))
        .danger_accept_invalid_certs(insecure_tls)
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(30))
        .build()?;
    let payload = EnrollRequest {
        enrollment_key: enrollment_key.to_string(),
        hostname: crate::config::hostname(),
        name: name.to_string(),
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
