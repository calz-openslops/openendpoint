use crate::auth::{require_admin, require_operator, Claims};
use crate::error::{ApiResult, AppError};
use crate::state::SharedState;
use axum::extract::{Path, Query, State};
use axum::response::IntoResponse;
use axum::{Extension, Json};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::FromRow;

#[derive(Debug, Clone, FromRow, Serialize, Deserialize)]
pub struct AgentRow {
    pub id: String,
    pub name: String,
    pub hostname: String,
    pub os: String,
    pub platform: String,
    pub arch: String,
    pub version: String,
    pub agent_key_hash: String,
    pub tags: Value,
    pub last_seen: Option<i64>,
    pub enrolled_at: i64,
    pub pending_update: bool,
    pub update_status: Option<Value>,
    pub notes: String,
    pub disabled: bool,
    pub trashed_at: Option<i64>,
    pub trashed_by: String,
    pub trash_reason: String,
    pub self_destruct_requested_at: Option<i64>,
    #[serde(default)]
    pub disposed_at: Option<i64>,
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
    pub tags: Value,
    pub last_seen: Option<i64>,
    pub enrolled_at: i64,
    pub pending_update: bool,
    pub update_status: Option<Value>,
    pub disabled: bool,
    pub notes: String,
    pub organization: String,
    pub location: String,
    pub department: String,
    pub assigned_user: String,
    pub asset_tag: String,
    pub mac_addresses: Value,
    pub computer_model: String,
    pub cpu_model: String,
    pub gpu_model: String,
    pub ram_detail: String,
    pub storage_drives: Value,
    pub storage_health: Value,
    pub gpu_telemetry: Value,
    pub monitors: Value,
    pub inventory_synced_at: Option<i64>,
    pub custom_fields: Value,
    pub last_ip: String,
    pub connected_via: String,
    pub hardware_id: String,
    pub serial_number: String,
    pub network_isolated: bool,
    pub isolated_at: Option<i64>,
    pub isolated_by: String,
    pub isolated_reason: String,
    pub trashed_at: Option<i64>,
    pub trashed_by: String,
    pub trash_reason: String,
    pub self_destruct_requested_at: Option<i64>,
    pub cpu_pct: Option<f64>,
    pub mem_used: Option<i64>,
    pub mem_total: Option<i64>,
    pub cpu_temp_c: Option<f64>,
    pub gpu_temp_c: Option<f64>,
    pub gpu_pct: Option<f64>,
    pub system_power_w: Option<f64>,
    pub cpu_power_w: Option<f64>,
    pub gpu_power_w: Option<f64>,
    pub net_rx_bps: Option<f64>,
    pub net_tx_bps: Option<f64>,
    pub disk_used: Option<i64>,
    pub disk_total: Option<i64>,
    pub uptime_s: Option<i64>,
    pub fps_avg: Option<f64>,
    pub fps_low1: Option<f64>,
    pub battery_pct: Option<f64>,
    pub battery_health_pct: Option<f64>,
    pub battery_cycles: Option<i32>,
    pub battery_state: Option<String>,
}

pub fn hash_key(key: &str) -> String {
    hex::encode(Sha256::digest(key.as_bytes()))
}

fn agent_json(card: &AgentCard, online_window_ms: i64) -> Value {
    let now = openendpoint_common::now_ms();
    let online = card
        .last_seen
        .map(|ts| now - ts < online_window_ms)
        .unwrap_or(false);
    let mut v = serde_json::to_value(card).unwrap_or_default();
    if let Some(obj) = v.as_object_mut() {
        obj.insert("online".into(), json!(online && !card.disabled));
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
       a.last_seen, a.enrolled_at, a.pending_update, a.update_status, a.disabled, a.notes,
       a.organization, a.location, a.department, a.assigned_user, a.asset_tag,
       a.mac_addresses, a.computer_model, a.cpu_model,
       COALESCE(NULLIF(a.gpu_model, ''), NULLIF(m.extra->>'gpu_name', ''), '') AS gpu_model,
       a.ram_detail, a.storage_drives, a.storage_health, a.gpu_telemetry, a.monitors, a.inventory_synced_at, a.custom_fields,
       a.last_ip, a.connected_via, a.hardware_id, a.serial_number,
       a.network_isolated, a.isolated_at, a.isolated_by, a.isolated_reason,
       a.trashed_at, a.trashed_by, a.trash_reason, a.self_destruct_requested_at,
       m.cpu_pct, m.mem_used, m.mem_total, m.cpu_temp_c, m.gpu_temp_c, m.gpu_pct,
       m.system_power_w, m.cpu_power_w, m.gpu_power_w, m.net_rx_bps, m.net_tx_bps,
       m.disk_used, m.disk_total, m.uptime_s, m.fps_avg, m.fps_low1,
       m.battery_pct, m.battery_health_pct, m.battery_cycles, m.battery_state
FROM agents a
LEFT JOIN LATERAL (
    SELECT cpu_pct, mem_used, mem_total, cpu_temp_c, gpu_temp_c, gpu_pct,
           system_power_w, cpu_power_w, gpu_power_w, net_rx_bps, net_tx_bps,
           disk_used, disk_total, uptime_s, fps_avg, fps_low1,
           battery_pct, battery_health_pct, battery_cycles, battery_state, extra
    FROM metrics
    WHERE agent_id = a.id
    ORDER BY ts DESC
    LIMIT 1
) m ON TRUE
"#;

pub async fn list_agents(State(state): State<SharedState>) -> ApiResult<Value> {
    let rows = sqlx::query_as::<_, AgentCard>(&format!(
        "{AGENT_SELECT} WHERE a.trashed_at IS NULL AND a.disposed_at IS NULL ORDER BY LOWER(a.name)"
    ))
    .fetch_all(&state.db)
    .await?;
    let agents: Vec<Value> = rows.iter().map(|r| agent_json(r, 120_000)).collect();
    let online = agents
        .iter()
        .filter(|a| a["online"].as_bool().unwrap_or(false))
        .count();
    let trash_count: (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM agents WHERE trashed_at IS NOT NULL")
            .fetch_one(&state.db)
            .await
            .unwrap_or((0,));
    let public_url = crate::state::public_url(&state).await.unwrap_or_default();
    Ok(Json(json!({
        "agents": agents,
        "total": agents.len(),
        "online": online,
        "trash_count": trash_count.0,
        "public_url": public_url,
    })))
}

pub async fn list_trashed_agents(State(state): State<SharedState>) -> ApiResult<Value> {
    let rows = sqlx::query_as::<_, AgentCard>(&format!(
        "{AGENT_SELECT} WHERE a.trashed_at IS NOT NULL ORDER BY a.trashed_at DESC"
    ))
    .fetch_all(&state.db)
    .await?;
    let agents: Vec<Value> = rows.iter().map(|r| agent_json(r, 120_000)).collect();
    let auto_destruct_days = crate::state::get_u64(&state, "trash_auto_destruct_days", 30).await;
    Ok(Json(json!({
        "agents": agents,
        "total": agents.len(),
        "auto_destruct_days": auto_destruct_days,
    })))
}

pub async fn get_agent(
    State(state): State<SharedState>,
    Path(id): Path<String>,
) -> ApiResult<Value> {
    let row = sqlx::query_as::<_, AgentCard>(&format!("{AGENT_SELECT} WHERE a.id = $1"))
        .bind(&id)
        .fetch_optional(&state.db)
        .await?
        .ok_or_else(|| AppError::NotFound("endpoint not found".into()))?;
    let mut agent = agent_json(&row, 120_000);
    if let Some(obj) = agent.as_object_mut() {
        let log_count: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM logs WHERE agent_id = $1")
            .bind(&id)
            .fetch_one(&state.db)
            .await?;
        let alert_count: (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM alerts WHERE agent_id = $1 AND status != 'resolved'",
        )
        .bind(&id)
        .fetch_one(&state.db)
        .await?;
        let metric_count: (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM metrics WHERE agent_id = $1")
                .bind(&id)
                .fetch_one(&state.db)
                .await?;
        obj.insert(
            "stats".into(),
            json!({
                "logs": log_count.0,
                "open_alerts": alert_count.0,
                "metrics": metric_count.0,
            }),
        );
    }
    Ok(Json(agent))
}

#[derive(Deserialize)]
pub struct AgentPatch {
    pub name: Option<String>,
    pub notes: Option<String>,
    pub tags: Option<Vec<String>>,
    pub disabled: Option<bool>,
    pub organization: Option<String>,
    pub location: Option<String>,
    pub department: Option<String>,
    pub assigned_user: Option<String>,
    pub asset_tag: Option<String>,
}

async fn invalidate_agent_auth_cache(state: &SharedState, id: &str) {
    if let Ok(Some((hash,))) =
        sqlx::query_as::<_, (String,)>("SELECT agent_key_hash FROM agents WHERE id = $1")
            .bind(id)
            .fetch_optional(&state.db)
            .await
    {
        state.cache.del(&format!("oe:agent_auth:{hash}")).await;
    }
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
            return Err(AppError::bad("invalid endpoint name"));
        }
        sqlx::query("UPDATE agents SET name = $1 WHERE id = $2")
            .bind(name)
            .bind(&id)
            .execute(&state.db)
            .await?;
    }
    if let Some(notes) = &body.notes {
        sqlx::query("UPDATE agents SET notes = $1 WHERE id = $2")
            .bind(notes)
            .bind(&id)
            .execute(&state.db)
            .await?;
    }
    if let Some(tags) = &body.tags {
        sqlx::query("UPDATE agents SET tags = $1 WHERE id = $2")
            .bind(json!(tags))
            .bind(&id)
            .execute(&state.db)
            .await?;
    }
    if let Some(disabled) = body.disabled {
        sqlx::query("UPDATE agents SET disabled = $1 WHERE id = $2")
            .bind(disabled)
            .bind(&id)
            .execute(&state.db)
            .await?;
    }
    if let Some(org) = &body.organization {
        sqlx::query("UPDATE agents SET organization = $1 WHERE id = $2")
            .bind(org.trim())
            .bind(&id)
            .execute(&state.db)
            .await?;
    }
    if let Some(loc) = &body.location {
        sqlx::query("UPDATE agents SET location = $1 WHERE id = $2")
            .bind(loc.trim())
            .bind(&id)
            .execute(&state.db)
            .await?;
    }
    if let Some(dept) = &body.department {
        sqlx::query("UPDATE agents SET department = $1 WHERE id = $2")
            .bind(dept.trim())
            .bind(&id)
            .execute(&state.db)
            .await?;
    }
    if let Some(user) = &body.assigned_user {
        sqlx::query("UPDATE agents SET assigned_user = $1 WHERE id = $2")
            .bind(user.trim())
            .bind(&id)
            .execute(&state.db)
            .await?;
    }
    if let Some(tag) = &body.asset_tag {
        sqlx::query("UPDATE agents SET asset_tag = $1 WHERE id = $2")
            .bind(tag.trim())
            .bind(&id)
            .execute(&state.db)
            .await?;
    }
    invalidate_agent_auth_cache(&state, &id).await;
    audit(&state, &claims.username, "agent.update", &id).await;
    state.broadcast(json!({"type": "agent_updated", "agent_id": id}));
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize, Default)]
pub struct TrashInput {
    #[serde(default)]
    pub reason: String,
}

/// Move a device into the Trash Bin (soft delete). Hides it from active fleet tools without
/// destroying data yet, keeping it reachable if you later Restore or trigger Self-Destruct.
pub async fn trash_agent(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<String>,
    body: Option<Json<TrashInput>>,
) -> Result<impl IntoResponse, AppError> {
    require_admin(&claims)?;
    let reason = body
        .map(|Json(b)| b.reason.trim().chars().take(300).collect::<String>())
        .unwrap_or_default();
    let now = openendpoint_common::now_ms();
    let res = sqlx::query(
        "UPDATE agents
         SET trashed_at = $1, trashed_by = $2, trash_reason = $3, disabled = TRUE, self_destruct_requested_at = NULL, disposed_at = NULL
         WHERE id = $4",
    )
    .bind(now)
    .bind(&claims.username)
    .bind(&reason)
    .bind(&id)
    .execute(&state.db)
    .await?;
    if res.rows_affected() == 0 {
        return Err(AppError::NotFound("endpoint not found".into()));
    }
    invalidate_agent_auth_cache(&state, &id).await;
    audit(&state, &claims.username, "agent.trash", &id).await;
    state.broadcast(json!({"type": "agent_deleted", "agent_id": id}));
    Ok(Json(json!({"ok": true})))
}

/// Restore a device from the Trash Bin (also cancels any pending self-destruct that hasn't executed yet).
pub async fn restore_agent(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<String>,
) -> Result<impl IntoResponse, AppError> {
    require_admin(&claims)?;
    let res = sqlx::query(
        "UPDATE agents
         SET trashed_at = NULL, trashed_by = '', trash_reason = '', self_destruct_requested_at = NULL, disposed_at = NULL, disabled = FALSE
         WHERE id = $1",
    )
    .bind(&id)
    .execute(&state.db)
    .await?;
    if res.rows_affected() == 0 {
        return Err(AppError::NotFound("endpoint not found".into()));
    }
    invalidate_agent_auth_cache(&state, &id).await;
    audit(&state, &claims.username, "agent.restore", &id).await;
    state.broadcast(json!({"type": "agent_updated", "agent_id": id}));
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize, Default)]
pub struct DeleteAgentQuery {
    #[serde(default)]
    pub force: bool,
}

/// Permanently decommission a device:
/// - Default (`force=false`): queues remote agent self-destruct; when the agent checks in, it uninstalls
///   itself permanently, confirms back, and the server deletes the DB record.
/// - `force=true`: immediately removes the DB record (for dead/reformatted machines that won't come online).
pub async fn delete_agent(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<String>,
    Query(q): Query<DeleteAgentQuery>,
) -> Result<impl IntoResponse, AppError> {
    require_admin(&claims)?;
    invalidate_agent_auth_cache(&state, &id).await;
    if q.force {
        sqlx::query("DELETE FROM agents WHERE id = $1")
            .bind(&id)
            .execute(&state.db)
            .await?;
        audit(&state, &claims.username, "agent.delete.force", &id).await;
        state.broadcast(json!({"type": "agent_deleted", "agent_id": id}));
        return Ok(Json(json!({"ok": true, "mode": "deleted"})));
    }

    let now = openendpoint_common::now_ms();
    let res = sqlx::query(
        "UPDATE agents
         SET trashed_at = COALESCE(trashed_at, $1),
             trashed_by = CASE WHEN trashed_by = '' THEN $2 ELSE trashed_by END,
             disabled = TRUE,
             self_destruct_requested_at = $1
         WHERE id = $3",
    )
    .bind(now)
    .bind(&claims.username)
    .bind(&id)
    .execute(&state.db)
    .await?;
    if res.rows_affected() == 0 {
        return Err(AppError::NotFound("endpoint not found".into()));
    }
    invalidate_agent_auth_cache(&state, &id).await;
    audit(&state, &claims.username, "agent.self_destruct.requested", &id).await;
    state.broadcast(json!({"type": "agent_updated", "agent_id": id}));
    Ok(Json(json!({
        "ok": true,
        "mode": "self_destruct_pending",
        "message": "Self-destruct signal queued — agent will uninstall itself permanently on next check-in."
    })))
}

/// Background sweeper: automatically issues self-destruct to any trashed device that has stayed
/// in Trash longer than `trash_auto_destruct_days` (when > 0).
pub async fn sweep_trashed_auto_destruct(state: &SharedState) -> Result<u64, sqlx::Error> {
    let days = crate::state::get_u64(state, "trash_auto_destruct_days", 30).await;
    if days == 0 {
        return Ok(0);
    }
    let now = openendpoint_common::now_ms();
    let cutoff = now - (days as i64) * 86_400_000;
    let rows: Vec<(String, String)> = sqlx::query_as(
        "UPDATE agents
         SET self_destruct_requested_at = $1
         WHERE trashed_at IS NOT NULL
           AND trashed_at <= $2
           AND self_destruct_requested_at IS NULL
         RETURNING id, name",
    )
    .bind(now)
    .bind(cutoff)
    .fetch_all(&state.db)
    .await?;

    let count = rows.len() as u64;
    for (id, name) in rows {
        invalidate_agent_auth_cache(state, &id).await;
        audit(
            state,
            "system",
            "agent.self_destruct.auto",
            &format!("{name} (trashed > {days}d)"),
        )
        .await;
        state.broadcast(json!({"type": "agent_updated", "agent_id": id}));
    }
    Ok(count)
}

pub async fn push_update(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<String>,
) -> ApiResult<Value> {
    require_admin(&claims)?;
    let changed = sqlx::query("UPDATE agents SET pending_update = TRUE WHERE id = $1")
        .bind(&id)
        .execute(&state.db)
        .await?;
    if changed.rows_affected() == 0 {
        return Err(AppError::NotFound("endpoint not found".into()));
    }
    invalidate_agent_auth_cache(&state, &id).await;
    state.broadcast(json!({"type": "agent_updated", "agent_id": id}));
    audit(&state, &claims.username, "agent.push_update", &id).await;
    Ok(Json(
        json!({"ok": true, "message": "agent will update silently on next check-in"}),
    ))
}

pub async fn cancel_pending_update(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<String>,
) -> ApiResult<Value> {
    require_admin(&claims)?;
    sqlx::query("UPDATE agents SET pending_update = FALSE WHERE id = $1")
        .bind(&id)
        .execute(&state.db)
        .await?;
    invalidate_agent_auth_cache(&state, &id).await;
    state.broadcast(json!({"type": "agent_updated", "agent_id": id}));
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
pub struct BatchPushUpdateInput {
    #[serde(default)]
    pub agent_ids: Vec<String>,
    #[serde(default)]
    pub all: bool,
    #[serde(default)]
    pub all_outdated: bool,
}

pub async fn push_update_batch(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Json(body): Json<BatchPushUpdateInput>,
) -> ApiResult<Value> {
    require_admin(&claims)?;

    let target_ids: Vec<String> = if !body.agent_ids.is_empty() {
        let rows: Vec<(String,)> = sqlx::query_as(
            "SELECT id FROM agents WHERE id = ANY($1) AND disabled = FALSE",
        )
        .bind(&body.agent_ids)
        .fetch_all(&state.db)
        .await?;
        rows.into_iter().map(|(id,)| id).collect()
    } else if body.all {
        let rows: Vec<(String,)> =
            sqlx::query_as("SELECT id FROM agents WHERE disabled = FALSE")
                .fetch_all(&state.db)
                .await?;
        rows.into_iter().map(|(id,)| id).collect()
    } else if body.all_outdated {
        let rows: Vec<(String,)> = sqlx::query_as(
            "SELECT a.id
             FROM agents a
             JOIN agent_versions v
               ON v.platform = a.platform AND v.arch = a.arch AND v.is_latest = TRUE
             WHERE a.disabled = FALSE AND a.version <> v.version",
        )
        .fetch_all(&state.db)
        .await?;
        rows.into_iter().map(|(id,)| id).collect()
    } else {
        return Err(AppError::bad("select at least one device or choose all / all_outdated"));
    };

    if target_ids.is_empty() {
        return Ok(Json(json!({"ok": true, "queued": 0, "message": "All selected devices are already up to date."})));
    }

    sqlx::query("UPDATE agents SET pending_update = TRUE WHERE id = ANY($1)")
        .bind(&target_ids)
        .execute(&state.db)
        .await?;

    for id in &target_ids {
        invalidate_agent_auth_cache(&state, id).await;
    }

    audit(
        &state,
        &claims.username,
        "agent.push_update_batch",
        &format!("queued {} device(s)", target_ids.len()),
    )
    .await;
    state.broadcast(json!({"type": "agent_updated"}));

    Ok(Json(json!({
        "ok": true,
        "queued": target_ids.len(),
        "message": format!("Silent update queued for {} device(s) — will apply on next check-in.", target_ids.len()),
    })))
}

pub async fn audit(state: &SharedState, actor: &str, action: &str, detail: &str) {
    let _ = sqlx::query(
        "INSERT INTO audit_log (ts, actor, action, detail) VALUES ($1, $2, $3, $4)",
    )
    .bind(openendpoint_common::now_ms())
    .bind(actor)
    .bind(action)
    .bind(detail)
    .execute(&state.db)
    .await;
}
