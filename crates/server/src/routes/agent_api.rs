use crate::alerts;
use crate::auth::{authenticate_agent, secret_eq};
use crate::error::{ApiResult, AppError};
use crate::routes::agents::{AgentRow, audit};
use crate::state::{agent_config, get_setting, SharedState};
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::Json;
use phoenix_common::{
    normalize_severity, AgentConfig, EnrollRequest, EnrollResponse, IngestRequest, IngestResponse,
    UpdateInfo, UpdateStatus,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

pub async fn enroll(
    State(state): State<SharedState>,
    Json(body): Json<EnrollRequest>,
) -> Result<Json<EnrollResponse>, AppError> {
    let expected = get_setting(&state.db, "enrollment_key")
        .await?
        .unwrap_or_default();
    if expected.is_empty() || !secret_eq(&expected, body.enrollment_key.trim()) {
        return Err(AppError::Unauthorized("invalid enrollment key".into()));
    }
    let hostname = body.hostname.trim();
    if hostname.is_empty() {
        return Err(AppError::bad("hostname is required"));
    }
    let (key, hash) = alerts::generate_agent_key();
    let name = if body.name.trim().is_empty() {
        hostname.to_string()
    } else {
        body.name.trim().to_string()
    };
    let now = phoenix_common::now_ms();
    let tags = serde_json::to_string(&body.tags).unwrap_or_else(|_| "[]".into());

    let existing: Option<(String,)> = sqlx::query_as("SELECT id FROM agents WHERE hostname = ? LIMIT 1")
        .bind(hostname)
        .fetch_optional(&state.db)
        .await?;

    let agent_id = if let Some((id,)) = existing {
        sqlx::query(
            "UPDATE agents SET name=?, os=?, platform=?, arch=?, version=?, agent_key_hash=?,
             tags=?, last_seen=?, disabled=0 WHERE id=?",
        )
        .bind(&name)
        .bind(&body.os)
        .bind(&body.platform)
        .bind(&body.arch)
        .bind(&body.version)
        .bind(&hash)
        .bind(&tags)
        .bind(now)
        .bind(&id)
        .execute(&state.db)
        .await?;
        id
    } else {
        let id = uuid::Uuid::new_v4().to_string();
        sqlx::query(
            "INSERT INTO agents (id,name,hostname,os,platform,arch,version,agent_key_hash,tags,last_seen,enrolled_at)
             VALUES (?,?,?,?,?,?,?,?,?,?,?)",
        )
        .bind(&id)
        .bind(&name)
        .bind(hostname)
        .bind(&body.os)
        .bind(&body.platform)
        .bind(&body.arch)
        .bind(&body.version)
        .bind(&hash)
        .bind(&tags)
        .bind(now)
        .bind(now)
        .execute(&state.db)
        .await?;
        id
    };

    state.broadcast(json!({"type":"agent_enrolled","agent_id":agent_id,"name":name,"hostname":hostname}));
    tracing::info!(agent = %name, %hostname, platform = %body.platform, "agent enrolled");

    Ok(Json(EnrollResponse {
        agent_id,
        agent_key: key,
        config: agent_config(&state.db).await,
    }))
}

pub async fn agent_get_config(
    State(state): State<SharedState>,
    headers: HeaderMap,
) -> Result<Json<AgentConfig>, AppError> {
    authenticate_agent(&state, &headers).await?;
    Ok(Json(agent_config(&state.db).await))
}

pub async fn ingest(
    State(state): State<SharedState>,
    headers: HeaderMap,
    Json(body): Json<IngestRequest>,
) -> Result<Json<IngestResponse>, AppError> {
    let agent = authenticate_agent(&state, &headers).await?;
    let now = phoenix_common::now_ms();

    let mut samples = body.backlog.clone();
    if let Some(m) = body.metrics.clone() {
        samples.push(m);
    }
    // Protect the server from unbounded backfills; keep the newest samples.
    if samples.len() > 240 {
        samples.drain(0..samples.len() - 240);
    }
    for mut m in samples {
        if m.ts <= 0 || (now - m.ts).abs() > 86_400_000 {
            m.ts = now;
        }
        insert_metric(&state, &agent.id, &m).await?;
        let mut event = serde_json::to_value(&m).unwrap_or_else(|_| json!({}));
        if let Some(obj) = event.as_object_mut() {
            obj.insert("type".into(), json!("metrics"));
            obj.insert("agent_id".into(), json!(agent.id));
            obj.insert("agent_name".into(), json!(agent.name));
        }
        state.broadcast(event);
    }
    if let Some(m) = body.metrics.as_ref() {
        if let Err(e) = alerts::evaluate_metrics(&state, &agent, m).await {
            tracing::warn!(error = %e, agent = %agent.id, "metric rule evaluation failed");
        }
    }

    let mut alerts_created = 0usize;
    for log in body.logs.iter().take(500) {
        let mut log = log.clone();
        if log.message.trim().is_empty() {
            continue;
        }
        if log.ts <= 0 || (now - log.ts).abs() > 86_400_000 {
            log.ts = now;
        }
        log.message = alerts::truncate(log.message.trim(), 4000);
        log.raw = log.raw.as_deref().map(|r| alerts::truncate(r, 8000));
        let suspicious = phoenix_common::looks_suspicious(&log.message);
        let sev = normalize_severity(&log.severity);
        log.severity = if suspicious && (sev == "info" || sev == "warning") {
            "security".to_string()
        } else {
            sev.to_string()
        };
        if log.category.trim().is_empty() {
            log.category = "system".into();
        }
        if log.source.trim().is_empty() {
            log.source = "system".into();
        }
        let fingerprint = log.fingerprint.clone().filter(|f| !f.is_empty()).unwrap_or_else(|| {
            let mut h = Sha256::new();
            h.update(log.source.as_bytes());
            h.update(log.category.as_bytes());
            h.update(log.message.as_bytes());
            hex::encode(h.finalize())[..32].to_string()
        });
        let dup: Option<(i64,)> = sqlx::query_as(
            "SELECT 1 FROM logs WHERE agent_id = ? AND fingerprint = ? AND ts > ? LIMIT 1",
        )
        .bind(&agent.id)
        .bind(&fingerprint)
        .bind(now - 300_000)
        .fetch_optional(&state.db)
        .await?;
        if dup.is_some() {
            continue;
        }
        sqlx::query(
            "INSERT INTO logs (agent_id,ts,source,severity,category,message,raw,fingerprint,created_at)
             VALUES (?,?,?,?,?,?,?,?,?)",
        )
        .bind(&agent.id)
        .bind(log.ts)
        .bind(&log.source)
        .bind(&log.severity)
        .bind(&log.category)
        .bind(&log.message)
        .bind(&log.raw)
        .bind(&fingerprint)
        .bind(now)
        .execute(&state.db)
        .await?;

        state.broadcast(json!({
            "type": "log",
            "agent_id": agent.id,
            "agent_name": agent.name,
            "log": {
                "ts": log.ts,
                "source": log.source,
                "severity": log.severity,
                "category": log.category,
                "message": log.message,
            }
        }));

        if log.severity == "security"
            || log.severity == "critical"
            || log.severity == "error"
            || suspicious
        {
            match alerts::evaluate_log(&state, &agent, &log, &fingerprint).await {
                Ok(created) => alerts_created += created.len(),
                Err(e) => tracing::warn!(error = %e, "log alert evaluation failed"),
            }
        }
    }

    if let Some(status) = body.update_status.as_ref() {
        handle_update_status(&state, &agent, status).await?;
    }

    if !body.agent_version.is_empty() {
        sqlx::query("UPDATE agents SET last_seen = ?, version = ? WHERE id = ?")
            .bind(now)
            .bind(&body.agent_version)
            .bind(&agent.id)
            .execute(&state.db)
            .await?;
    } else {
        sqlx::query("UPDATE agents SET last_seen = ? WHERE id = ?")
            .bind(now)
            .bind(&agent.id)
            .execute(&state.db)
            .await?;
    }
    state.broadcast(json!({
        "type": "agent_seen",
        "agent_id": agent.id,
        "agent_name": agent.name,
        "last_seen": now,
        "version": body.agent_version,
    }));

    // Determine whether an update should be offered.
    let version_row: Option<(String, String, String, i64, String)> = sqlx::query_as(
        "SELECT version, sha256, filename, size, notes FROM agent_versions
         WHERE platform = ? AND arch = ? AND is_latest = 1 ORDER BY created_at DESC LIMIT 1",
    )
    .bind(&agent.platform)
    .bind(&agent.arch)
    .fetch_optional(&state.db)
    .await?;

    let current_version = if body.agent_version.is_empty() {
        agent.version.clone()
    } else {
        body.agent_version.clone()
    };
    let update = version_row.and_then(|(version, sha256, filename, size, notes)| {
        let newer = semver::Version::parse(version.trim_start_matches('v')).ok()
            > semver::Version::parse(current_version.trim_start_matches('v')).ok();
        if !newer && agent.pending_update == 0 {
            return None;
        }
        Some(UpdateInfo {
            url: format!("/api/agent/download/{}/{}", agent.platform, agent.arch),
            version,
            sha256,
            size: size as u64,
            mandatory: agent.pending_update == 1,
            notes: format!("{notes} ({filename})"),
        })
    });

    Ok(Json(IngestResponse {
        ok: true,
        server_time: now,
        update,
        config: Some(agent_config(&state.db).await),
        message: if alerts_created > 0 {
            format!("{alerts_created} alerts raised")
        } else {
            String::new()
        },
    }))
}

async fn insert_metric(
    state: &SharedState,
    agent_id: &str,
    m: &phoenix_common::MetricsSample,
) -> Result<(), AppError> {
    sqlx::query(
        "INSERT INTO metrics (agent_id,ts,cpu_pct,mem_used,mem_total,swap_used,swap_total,load1,
         cpu_temp_c,gpu_temp_c,gpu_pct,cpu_power_w,gpu_power_w,system_power_w,power_source,
         net_rx_bps,net_tx_bps,disk_read_bps,disk_write_bps,disk_used,disk_total,uptime_s,
         process_count,fps_avg,fps_max,fps_low1,extra)
         VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
    )
    .bind(agent_id)
    .bind(m.ts)
    .bind(m.cpu_pct)
    .bind(m.mem_used as i64)
    .bind(m.mem_total as i64)
    .bind(m.swap_used as i64)
    .bind(m.swap_total as i64)
    .bind(m.load1)
    .bind(m.cpu_temp_c)
    .bind(m.gpu_temp_c)
    .bind(m.gpu_pct)
    .bind(m.cpu_power_w)
    .bind(m.gpu_power_w)
    .bind(m.system_power_w)
    .bind(&m.power_source)
    .bind(m.net_rx_bps)
    .bind(m.net_tx_bps)
    .bind(m.disk_read_bps)
    .bind(m.disk_write_bps)
    .bind(m.disk_used as i64)
    .bind(m.disk_total as i64)
    .bind(m.uptime_s as i64)
    .bind(m.process_count.map(|v| v as i64))
    .bind(m.fps_avg)
    .bind(m.fps_max)
    .bind(m.fps_low1)
    .bind(m.extra.as_ref().map(|v| v.to_string()))
    .execute(&state.db)
    .await?;
    Ok(())
}

pub async fn download_agent(
    State(state): State<SharedState>,
    headers: HeaderMap,
    Path((platform, arch)): Path<(String, String)>,
) -> Result<Response, AppError> {
    let _agent = authenticate_agent(&state, &headers).await?;
    let row: Option<(String, String, i64)> = sqlx::query_as(
        "SELECT path, filename, size FROM agent_versions
         WHERE platform = ? AND arch = ? AND is_latest = 1 ORDER BY created_at DESC LIMIT 1",
    )
    .bind(&platform)
    .bind(&arch)
    .fetch_optional(&state.db)
    .await?;
    let (path, filename, _size) = row.ok_or_else(|| AppError::NotFound("no agent build available".into()))?;
    let bytes = tokio::fs::read(&path)
        .await
        .map_err(|e| AppError::NotFound(format!("agent binary unavailable: {e}")))?;
    let sha: Option<(String,)> = sqlx::query_as(
        "SELECT sha256 FROM agent_versions WHERE path = ? ORDER BY created_at DESC LIMIT 1",
    )
    .bind(&path)
    .fetch_optional(&state.db)
    .await?;
    let mut res = Response::new(Body::from(bytes));
    let h = res.headers_mut();
    h.insert("content-type", "application/octet-stream".parse().unwrap());
    h.insert(
        "content-disposition",
        format!("attachment; filename=\"{}\"", filename.replace('"', "")).parse().unwrap(),
    );
    if let Some((s,)) = sha {
        if let Ok(v) = s.parse() {
            h.insert("x-checksum-sha256", v);
        }
    }
    *res.status_mut() = StatusCode::OK;
    Ok(res)
}

#[derive(Deserialize)]
pub struct UpdateReport {
    pub from_version: String,
    pub to_version: String,
    pub success: bool,
    #[serde(default)]
    pub message: String,
}

pub async fn update_status(
    State(state): State<SharedState>,
    headers: HeaderMap,
    Json(report): Json<UpdateReport>,
) -> ApiResult<Value> {
    let agent = authenticate_agent(&state, &headers).await?;
    let status = UpdateStatus {
        from_version: report.from_version,
        to_version: report.to_version,
        success: report.success,
        message: report.message,
    };
    handle_update_status(&state, &agent, &status).await?;
    Ok(Json(json!({"ok": true})))
}

async fn handle_update_status(
    state: &SharedState,
    agent: &AgentRow,
    status: &UpdateStatus,
) -> Result<(), AppError> {
    sqlx::query("UPDATE agents SET update_status = ?, pending_update = ? WHERE id = ?")
        .bind(serde_json::to_string(status).unwrap_or_default())
        .bind(if status.success { 0 } else { 1 })
        .bind(&agent.id)
        .execute(&state.db)
        .await?;
    if status.success {
        sqlx::query("UPDATE agents SET version = ? WHERE id = ?")
            .bind(&status.to_version)
            .bind(&agent.id)
            .execute(&state.db)
            .await?;
    }
    state.broadcast(json!({
        "type": "update_status",
        "agent_id": agent.id,
        "status": status,
    }));
    tracing::info!(agent = %agent.name, from = %status.from_version, to = %status.to_version,
        success = status.success, "agent update reported");
    let _ = audit(
        state,
        "system",
        "agent.self_update",
        &format!("{} {} -> {}: {}", agent.name, status.from_version, status.to_version, status.message),
    )
    .await;
    Ok(())
}
