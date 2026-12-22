use crate::auth::{require_admin, require_operator, Claims};
use crate::error::{ApiResult, AppError};
use crate::state::SharedState;
use axum::extract::{Path, State};
use axum::response::IntoResponse;
use axum::{Extension, Json};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::FromRow;

#[derive(Debug, Clone, FromRow)]
pub struct AgentRow {
    pub id: String,
    pub name: String,
    pub hostname: String,
    pub os: String,
    pub platform: String,
    pub arch: String,
    pub version: String,
    pub agent_key_hash: String,
    pub tags: String,
    pub last_seen: Option<i64>,
    pub enrolled_at: i64,
    pub pending_update: i64,
    pub update_status: Option<String>,
    pub notes: String,
    pub disabled: i64,
}

#[derive(Debug, FromRow, Serialize)]
pub struct AgentCard {
    pub id: String,
    pub name: String,
    pub hostname: String,
    pub os: String,
    pub platform: String,
    pub arch: String,
    pub version: String,
    pub tags: String,
    pub last_seen: Option<i64>,
    pub enrolled_at: i64,
    pub pending_update: i64,
    pub disabled: i64,
    pub notes: String,
    pub cpu_pct: Option<f64>,
    pub mem_used: Option<u64>,
    pub mem_total: Option<u64>,
    pub cpu_temp_c: Option<f64>,
    pub gpu_temp_c: Option<f64>,
    pub gpu_pct: Option<f64>,
    pub system_power_w: Option<f64>,
    pub cpu_power_w: Option<f64>,
    pub gpu_power_w: Option<f64>,
    pub net_rx_bps: Option<f64>,
    pub net_tx_bps: Option<f64>,
    pub disk_used: Option<u64>,
    pub disk_total: Option<u64>,
    pub uptime_s: Option<u64>,
    pub fps_avg: Option<f64>,
    pub fps_low1: Option<f64>,
}

pub fn hash_key(key: &str) -> String {
    hex::encode(Sha256::digest(key.as_bytes()))
}

fn agent_json(card: &AgentCard, online_window_ms: i64) -> Value {
    let now = phoenix_common::now_ms();
    let online = card
        .last_seen
        .map(|ts| now - ts < online_window_ms)
        .unwrap_or(false);
    let mut v = serde_json::to_value(card).unwrap_or_default();
    if let Some(obj) = v.as_object_mut() {
        obj.insert("online".into(), json!(online && card.disabled == 0));
        obj.insert(
            "tags".into(),
            serde_json::from_str::<Value>(&card.tags).unwrap_or_else(|_| json!([])),
        );
        obj.insert(
            "mem_pct".into(),
            json!(match (card.mem_used, card.mem_total) {
                (Some(u), Some(t)) if t > 0 => u as f64 / t as f64 * 100.0,
                _ => 0.0,
            }),
        );
        obj.insert(
            "disk_pct".into(),
            json!(match (card.disk_used, card.disk_total) {
                (Some(u), Some(t)) if t > 0 => u as f64 / t as f64 * 100.0,
                _ => 0.0,
            }),
        );
    }
    v
}

const AGENT_SELECT: &str = r#"
SELECT a.id, a.name, a.hostname, a.os, a.platform, a.arch, a.version, a.tags,
       a.last_seen, a.enrolled_at, a.pending_update, a.disabled, a.notes,
       m.cpu_pct, m.mem_used, m.mem_total, m.cpu_temp_c, m.gpu_temp_c, m.gpu_pct,
       m.system_power_w, m.cpu_power_w, m.gpu_power_w, m.net_rx_bps, m.net_tx_bps,
       m.disk_used, m.disk_total, m.uptime_s, m.fps_avg, m.fps_low1
FROM agents a
LEFT JOIN metrics m ON m.id = (
    SELECT id FROM metrics WHERE agent_id = a.id ORDER BY ts DESC LIMIT 1
)
"#;

pub async fn list_agents(State(state): State<SharedState>) -> ApiResult<Value> {
    let rows = sqlx::query_as::<_, AgentCard>(&format!("{AGENT_SELECT} ORDER BY a.name COLLATE NOCASE"))
        .fetch_all(&state.db)
        .await?;
    let agents: Vec<Value> = rows.iter().map(|r| agent_json(r, 120_000)).collect();
    let online = agents
        .iter()
        .filter(|a| a["online"].as_bool().unwrap_or(false))
        .count();
    Ok(Json(json!({
        "agents": agents,
        "total": agents.len(),
        "online": online,
    })))
}

pub async fn get_agent(
    State(state): State<SharedState>,
    Path(id): Path<String>,
) -> ApiResult<Value> {
    let row = sqlx::query_as::<_, AgentCard>(&format!("{AGENT_SELECT} WHERE a.id = ?"))
        .bind(&id)
        .fetch_optional(&state.db)
        .await?
        .ok_or_else(|| AppError::NotFound("agent not found".into()))?;
    let mut agent = agent_json(&row, 120_000);
    if let Some(obj) = agent.as_object_mut() {
        let log_count: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM logs WHERE agent_id = ?")
            .bind(&id)
            .fetch_one(&state.db)
            .await?;
        let alert_count: (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM alerts WHERE agent_id = ? AND status != 'resolved'",
        )
        .bind(&id)
        .fetch_one(&state.db)
        .await?;
        let metric_count: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM metrics WHERE agent_id = ?")
            .bind(&id)
            .fetch_one(&state.db)
            .await?;
        obj.insert("stats".into(), json!({
            "logs": log_count.0,
            "open_alerts": alert_count.0,
            "metrics": metric_count.0,
        }));
    }
    Ok(Json(agent))
}

#[derive(Deserialize)]
pub struct AgentPatch {
    pub name: Option<String>,
    pub notes: Option<String>,
    pub tags: Option<Vec<String>>,
    pub disabled: Option<bool>,
}

pub async fn update_agent(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<String>,
    Json(body): Json<AgentPatch>,
) -> ApiResult<Value> {
    require_operator(&claims)?;
    if let Some(name) = &body.name {
        let name = name.trim();
        if name.is_empty() || name.len() > 100 {
            return Err(AppError::bad("invalid agent name"));
        }
        sqlx::query("UPDATE agents SET name = ? WHERE id = ?")
            .bind(name)
            .bind(&id)
            .execute(&state.db)
            .await?;
    }
    if let Some(notes) = &body.notes {
        sqlx::query("UPDATE agents SET notes = ? WHERE id = ?")
            .bind(notes)
            .bind(&id)
            .execute(&state.db)
            .await?;
    }
    if let Some(tags) = &body.tags {
        sqlx::query("UPDATE agents SET tags = ? WHERE id = ?")
            .bind(serde_json::to_string(tags).unwrap_or_else(|_| "[]".into()))
            .bind(&id)
            .execute(&state.db)
            .await?;
    }
    if let Some(disabled) = body.disabled {
        sqlx::query("UPDATE agents SET disabled = ? WHERE id = ?")
            .bind(if disabled { 1 } else { 0 })
            .bind(&id)
            .execute(&state.db)
            .await?;
    }
    audit(&state, &claims.username, "agent.update", &id).await;
    state.broadcast(json!({"type":"agent_updated","agent_id":id}));
    Ok(Json(json!({"ok": true})))
}

pub async fn delete_agent(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<String>,
) -> Result<impl IntoResponse, AppError> {
    require_admin(&claims)?;
    sqlx::query("DELETE FROM agents WHERE id = ?")
        .bind(&id)
        .execute(&state.db)
        .await?;
    audit(&state, &claims.username, "agent.delete", &id).await;
    state.broadcast(json!({"type":"agent_deleted","agent_id":id}));
    Ok(Json(json!({"ok": true})))
}

pub async fn push_update(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<String>,
) -> ApiResult<Value> {
    require_admin(&claims)?;
    let changed = sqlx::query("UPDATE agents SET pending_update = 1 WHERE id = ?")
        .bind(&id)
        .execute(&state.db)
        .await?;
    if changed.rows_affected() == 0 {
        return Err(AppError::NotFound("agent not found".into()));
    }
    audit(&state, &claims.username, "agent.push_update", &id).await;
    Ok(Json(json!({"ok": true, "message": "agent will update on next check-in"})))
}

pub async fn audit(state: &SharedState, user: &str, action: &str, detail: &str) {
    let _ = sqlx::query("INSERT INTO audit_log (ts, user, action, detail) VALUES (?,?,?,?)")
        .bind(phoenix_common::now_ms())
        .bind(user)
        .bind(action)
        .bind(detail)
        .execute(&state.db)
        .await;
}
