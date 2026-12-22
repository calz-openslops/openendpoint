use sqlx::SqlitePool;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::broadcast;

pub struct AppState {
    pub db: SqlitePool,
    pub jwt_secret: String,
    pub data_dir: PathBuf,
    pub web_dir: PathBuf,
    pub http: reqwest::Client,
    pub tx: broadcast::Sender<String>,
    pub started: Instant,
}

pub type SharedState = Arc<AppState>;

impl AppState {
    pub fn broadcast(&self, value: serde_json::Value) {
        let _ = self.tx.send(value.to_string());
    }
}

/// Read a settings row, returning None when unset.
pub async fn get_setting(db: &SqlitePool, key: &str) -> Result<Option<String>, sqlx::Error> {
    let row: Option<(String,)> = sqlx::query_as("SELECT value FROM settings WHERE key = ?")
        .bind(key)
        .fetch_optional(db)
        .await?;
    Ok(row.map(|r| r.0))
}

pub async fn get_setting_or(db: &SqlitePool, key: &str, default: &str) -> String {
    get_setting(db, key)
        .await
        .ok()
        .flatten()
        .unwrap_or_else(|| default.to_string())
}

pub async fn set_setting(db: &SqlitePool, key: &str, value: &str) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO settings (key, value, updated_at) VALUES (?, ?, ?)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
    )
    .bind(key)
    .bind(value)
    .bind(phoenix_common::now_ms())
    .execute(db)
    .await?;
    Ok(())
}

pub async fn get_f64(db: &SqlitePool, key: &str, default: f64) -> f64 {
    get_setting(db, key)
        .await
        .ok()
        .flatten()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

pub async fn get_u64(db: &SqlitePool, key: &str, default: u64) -> u64 {
    get_setting(db, key)
        .await
        .ok()
        .flatten()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

pub async fn get_bool(db: &SqlitePool, key: &str, default: bool) -> bool {
    match get_setting(db, key).await.ok().flatten() {
        Some(v) => matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"),
        None => default,
    }
}

/// Build the runtime agent config from server settings.
pub async fn agent_config(db: &SqlitePool) -> phoenix_common::AgentConfig {
    let mut c = phoenix_common::AgentConfig::default();
    c.interval_secs = get_u64(db, "agent_interval_secs", c.interval_secs).await.clamp(2, 3600);
    c.log_interval_secs = get_u64(db, "agent_log_interval_secs", c.log_interval_secs).await.clamp(10, 3600);
    c.cpu_tdp_w = get_f64(db, "default_cpu_tdp_w", c.cpu_tdp_w).await;
    c.gpu_tdp_w = get_f64(db, "default_gpu_tdp_w", c.gpu_tdp_w).await;
    c.system_base_w = get_f64(db, "default_system_base_w", c.system_base_w).await;
    c.collect_security_logs = get_bool(db, "collect_security_logs", true).await;
    c.collect_error_logs = get_bool(db, "collect_error_logs", true).await;
    c.log_tail_lines = get_u64(db, "log_tail_lines", 400).await.clamp(50, 5000);
    c.fps_file = get_setting(db, "fps_file").await.ok().flatten().filter(|s| !s.is_empty());
    c
}
