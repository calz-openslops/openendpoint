use crate::cache::RedisCache;
use crate::log_buffer::ServerLogBuffer;
use sqlx::PgPool;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::broadcast;

pub struct AppState {
    pub db: PgPool,
    pub cache: RedisCache,
    pub jwt_secret: String,
    pub data_dir: PathBuf,
    pub web_dir: PathBuf,
    pub http: reqwest::Client,
    pub tx: broadcast::Sender<String>,
    pub logs: ServerLogBuffer,
    pub started: Instant,
}

pub type SharedState = Arc<AppState>;

impl AppState {
    pub fn broadcast(&self, value: serde_json::Value) {
        let text = value.to_string();
        let _ = self.tx.send(text.clone());
        self.cache.publish_event(text);
    }
}

const SETTING_TTL_SECS: u64 = 60;

/// Read a settings row (Redis-cached, backed by PostgreSQL), returning None when unset.
pub async fn get_setting(state: &AppState, key: &str) -> Result<Option<String>, sqlx::Error> {
    let cache_key = format!("oe:setting:{key}");
    if let Some(val) = state.cache.get_string(&cache_key).await {
        return Ok(Some(val));
    }
    let row: Option<(String,)> = sqlx::query_as("SELECT value FROM settings WHERE key = $1")
        .bind(key)
        .fetch_optional(&state.db)
        .await?;
    if let Some((ref v,)) = row {
        state.cache.set_string(&cache_key, v, SETTING_TTL_SECS).await;
    }
    Ok(row.map(|r| r.0))
}

pub async fn set_setting(state: &AppState, key: &str, value: &str) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO settings (key, value, updated_at) VALUES ($1, $2, $3)
         ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value, updated_at = EXCLUDED.updated_at",
    )
    .bind(key)
    .bind(value)
    .bind(openendpoint_common::now_ms())
    .execute(&state.db)
    .await?;
    state
        .cache
        .set_string(&format!("oe:setting:{key}"), value, SETTING_TTL_SECS)
        .await;
    state.cache.del("oe:agent_config").await;
    Ok(())
}

pub async fn get_f64(state: &AppState, key: &str, default: f64) -> f64 {
    get_setting(state, key)
        .await
        .ok()
        .flatten()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

pub async fn get_u64(state: &AppState, key: &str, default: u64) -> u64 {
    get_setting(state, key)
        .await
        .ok()
        .flatten()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

pub async fn get_bool(state: &AppState, key: &str, default: bool) -> bool {
    match get_setting(state, key).await.ok().flatten() {
        Some(v) => matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"),
        None => default,
    }
}

/// Resolve configured public HTTPS/HTTP endpoint URL (DB setting or OPENENDPOINT_PUBLIC_URL env).
pub async fn public_url(state: &AppState) -> Option<String> {
    if let Ok(Some(val)) = get_setting(state, "public_url").await {
        let trimmed = val.trim().trim_end_matches('/');
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    std::env::var("OPENENDPOINT_PUBLIC_URL")
        .ok()
        .map(|v| v.trim().trim_end_matches('/').to_string())
        .filter(|v| !v.is_empty())
}

/// Build the runtime agent config from server settings (cached in Redis).
pub async fn agent_config(state: &AppState) -> openendpoint_common::AgentConfig {
    if let Some(cached) = state
        .cache
        .get_json::<openendpoint_common::AgentConfig>("oe:agent_config")
        .await
    {
        return cached;
    }
    let mut c = openendpoint_common::AgentConfig::default();
    c.interval_secs = get_u64(state, "agent_interval_secs", c.interval_secs)
        .await
        .clamp(2, 3600);
    c.log_interval_secs = get_u64(state, "agent_log_interval_secs", c.log_interval_secs)
        .await
        .clamp(10, 3600);
    c.cpu_tdp_w = get_f64(state, "default_cpu_tdp_w", c.cpu_tdp_w).await;
    c.gpu_tdp_w = get_f64(state, "default_gpu_tdp_w", c.gpu_tdp_w).await;
    c.system_base_w = get_f64(state, "default_system_base_w", c.system_base_w).await;
    c.collect_security_logs = get_bool(state, "collect_security_logs", true).await;
    c.collect_error_logs = get_bool(state, "collect_error_logs", true).await;
    c.log_tail_lines = get_u64(state, "log_tail_lines", 400)
        .await
        .clamp(50, 5000);
    c.fps_file = get_setting(state, "fps_file")
        .await
        .ok()
        .flatten()
        .filter(|s| !s.is_empty());
    if get_bool(state, "auto_migrate_agents", false).await {
        c.server_url = public_url(state).await;
    }
    c.local_server_url = get_setting(state, "local_server_url")
        .await
        .ok()
        .flatten()
        .map(|s| s.trim().trim_end_matches('/').to_string());
    c.software_scan_interval_mins =
        get_u64(state, "software_scan_interval_mins", c.software_scan_interval_mins)
            .await
            .min(10_080);
    state.cache.set_json("oe:agent_config", &c, SETTING_TTL_SECS).await;
    c
}
