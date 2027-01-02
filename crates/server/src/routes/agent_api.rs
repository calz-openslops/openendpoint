use crate::alerts;
use crate::auth::{authenticate_agent, secret_eq};
use crate::error::{ApiResult, AppError};
use crate::routes::agents::{audit, AgentRow};
use crate::state::{agent_config, get_setting, SharedState};
use axum::body::Body;
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::Json;
use openendpoint_common::{
    normalize_severity, AgentConfig, EnrollRequest, EnrollResponse, IngestRequest, IngestResponse,
    UpdateInfo, UpdateStatus,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::net::SocketAddr;

/// Real client network metadata extracted behind reverse proxies (Caddy / Nginx / Cloudflare).
pub struct ClientNetwork {
    pub ip: String,
    pub proto: String,
    pub from_proxy: bool,
    pub host_ip: Option<std::net::IpAddr>,
}

fn parse_host_ip(headers: &HeaderMap) -> Option<std::net::IpAddr> {
    let raw = headers.get("host").and_then(|v| v.to_str().ok())?.trim();
    if raw.is_empty() {
        return None;
    }
    if let Some(rest) = raw.strip_prefix('[') {
        let host = rest.split(']').next()?;
        return host.parse().ok();
    }
    let host = raw.split(':').next().unwrap_or(raw);
    host.parse().ok()
}

/// Extract the agent's real IP and transport protocol behind reverse proxies (Caddy / Nginx / Cloudflare).
fn extract_client_network(headers: &HeaderMap, peer: SocketAddr) -> ClientNetwork {
    let proxy_ip = headers
        .get("cf-connecting-ip")
        .or_else(|| headers.get("x-real-ip"))
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .or_else(|| {
            headers
                .get("x-forwarded-for")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.split(',').next())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(String::from)
        });

    let from_proxy = proxy_ip.is_some();
    let ip = proxy_ip.unwrap_or_else(|| peer.ip().to_string());

    let proto = headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(',').next())
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| s == "https" || s == "http")
        .or_else(|| {
            headers
                .get("cf-visitor")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| {
                    if v.contains("https") {
                        Some("https".to_string())
                    } else {
                        None
                    }
                })
        })
        .unwrap_or_else(|| "http".to_string());

    ClientNetwork {
        ip,
        proto,
        from_proxy,
        host_ip: parse_host_ip(headers),
    }
}

pub async fn enroll(
    State(state): State<SharedState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<EnrollRequest>,
) -> Result<Json<EnrollResponse>, AppError> {
    let net = extract_client_network(&headers, peer);
    let client_ip = net.ip;
    let connected_via = net.proto;
    let expected = get_setting(&state, "enrollment_key")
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
    let now = openendpoint_common::now_ms();
    let tags = json!(body.tags);
    let incoming_hw_id = body
        .hardware_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("");
    let incoming_serial = body
        .serial_number
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("");
    let incoming_macs: Vec<String> = body
        .mac_addresses
        .iter()
        .map(|m| m.trim().to_ascii_uppercase())
        .filter(|m| !m.is_empty() && m != "00:00:00:00:00:00")
        .collect();

    // 3-tier deduplication:
    // 1) Exact stable hardware_id (survives Windows/Linux wipe, agent reinstall, and hostname rename)
    let mut existing: Option<(String, String, String, String)> = if !incoming_hw_id.is_empty() {
        sqlx::query_as(
            "SELECT id, agent_key_hash, name, hostname FROM agents WHERE hardware_id = $1 LIMIT 1",
        )
        .bind(incoming_hw_id)
        .fetch_optional(&state.db)
        .await?
    } else {
        None
    };

    // 2) Physical MAC overlap against legacy agents that don't have a hardware_id yet
    if existing.is_none() && !incoming_macs.is_empty() {
        let candidates: Vec<(String, String, String, String, Value)> = sqlx::query_as(
            "SELECT id, agent_key_hash, name, hostname, mac_addresses
             FROM agents
             WHERE hardware_id = '' AND mac_addresses <> '[]'::jsonb",
        )
        .fetch_all(&state.db)
        .await?;
        for (cid, chash, cname, chost, cmacs) in candidates {
            let stored_text = cmacs.to_string().to_ascii_uppercase();
            if incoming_macs.iter().any(|m| stored_text.contains(m)) {
                existing = Some((cid, chash, cname, chost));
                break;
            }
        }
    }

    // 3) Legacy hostname fallback (never clobbers a different physical machine that already has a hardware_id)
    if existing.is_none() {
        existing = sqlx::query_as(
            "SELECT id, agent_key_hash, name, hostname
             FROM agents
             WHERE LOWER(hostname) = LOWER($1)
               AND (hardware_id = '' OR $2 = '')
             LIMIT 1",
        )
        .bind(hostname)
        .bind(incoming_hw_id)
        .fetch_optional(&state.db)
        .await?;
    }

    let agent_id = if let Some((id, old_hash, old_name, old_host)) = existing {
        // Keep admin-assigned custom display name unless caller supplied an explicit name or old name matched old hostname
        let next_name = if !body.name.trim().is_empty() {
            body.name.trim().to_string()
        } else if old_name.is_empty() || old_name.eq_ignore_ascii_case(&old_host) {
            hostname.to_string()
        } else {
            old_name
        };
        sqlx::query(
            "UPDATE agents SET name = $1, hostname = $2, os = $3, platform = $4, arch = $5, version = $6,
             agent_key_hash = $7, tags = $8, last_seen = $9, disabled = FALSE,
             last_ip = $10, connected_via = $11,
             hardware_id = COALESCE(NULLIF($12, ''), hardware_id),
             serial_number = COALESCE(NULLIF($13, ''), serial_number)
             WHERE id = $14",
        )
        .bind(&next_name)
        .bind(hostname)
        .bind(&body.os)
        .bind(&body.platform)
        .bind(&body.arch)
        .bind(&body.version)
        .bind(&hash)
        .bind(&tags)
        .bind(now)
        .bind(&client_ip)
        .bind(&connected_via)
        .bind(incoming_hw_id)
        .bind(incoming_serial)
        .bind(&id)
        .execute(&state.db)
        .await?;
        state.cache.del(&format!("oe:agent_auth:{old_hash}")).await;
        tracing::info!(agent_id = %id, %hostname, hw_id = incoming_hw_id, "re-enrolled existing hardware device without duplicating");
        id
    } else {
        let id = uuid::Uuid::new_v4().to_string();
        sqlx::query(
            "INSERT INTO agents (id, name, hostname, os, platform, arch, version, agent_key_hash, tags, last_seen, enrolled_at, last_ip, connected_via, hardware_id, serial_number)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15)",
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
        .bind(&client_ip)
        .bind(&connected_via)
        .bind(incoming_hw_id)
        .bind(incoming_serial)
        .execute(&state.db)
        .await?;
        id
    };

    let _ = crate::routes::inventory::apply_rules_for_agent(&state, &agent_id, false).await;

    state.broadcast(json!({
        "type": "agent_enrolled",
        "agent_id": agent_id,
        "name": name,
        "hostname": hostname
    }));
    tracing::info!(agent = %name, %hostname, platform = %body.platform, "endpoint enrolled");

    Ok(Json(EnrollResponse {
        agent_id,
        agent_key: key,
        config: agent_config(&state).await,
    }))
}

pub async fn agent_get_config(
    State(state): State<SharedState>,
    headers: HeaderMap,
) -> Result<Json<AgentConfig>, AppError> {
    authenticate_agent(&state, &headers).await?;
    Ok(Json(agent_config(&state).await))
}

pub async fn ingest(
    State(state): State<SharedState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<IngestRequest>,
) -> Result<Json<IngestResponse>, AppError> {
    let agent = authenticate_agent(&state, &headers).await?;
    let net = extract_client_network(&headers, peer);
    let client_ip = net.ip;
    let connected_via = net.proto;
    let from_proxy = net.from_proxy;
    let host_ip = net.host_ip;
    let now = openendpoint_common::now_ms();

    // If permanent self-destruct has been triggered (manually or via Trash auto-destruct timer),
    // immediately instruct the agent to self-uninstall without recording any telemetry.
    if agent.self_destruct_requested_at.is_some() {
        return Ok(Json(IngestResponse {
            ok: true,
            server_time: now,
            self_destruct: true,
            message: "self-destruct initiated".into(),
            ..Default::default()
        }));
    }

    // If the device is sitting in the Trash Bin or Disposal Register (Pending / Disposed), stay quiet:
    // do not store metrics/logs or fire alerts, only refresh last_seen so Restore / Return to Inventory work seamlessly.
    if agent.trashed_at.is_some() || agent.disposed_at.is_some() {
        let _ = sqlx::query("UPDATE agents SET last_seen = $1, last_ip = $2, connected_via = $3 WHERE id = $4")
            .bind(now)
            .bind(&client_ip)
            .bind(&connected_via)
            .bind(&agent.id)
            .execute(&state.db)
            .await;
        return Ok(Json(IngestResponse {
            ok: true,
            server_time: now,
            message: if agent.disposed_at.is_some() {
                "endpoint is in disposal register".into()
            } else {
                "endpoint is in trash".into()
            },
            ..Default::default()
        }));
    }

    let mut samples = body.backlog.clone();
    if let Some(m) = body.metrics.clone() {
        samples.push(m);
    }
    if samples.len() > 240 {
        samples.drain(0..samples.len() - 240);
    }

    if !samples.is_empty() {
        let mut tx = state.db.begin().await?;
        for m in &mut samples {
            if m.ts <= 0 || (now - m.ts).abs() > 86_400_000 {
                m.ts = now;
            }
            insert_metric_tx(&mut tx, &agent.id, m).await?;
        }
        tx.commit().await?;

        for m in &samples {
            let mut event = serde_json::to_value(m).unwrap_or_else(|_| json!({}));
            if let Some(obj) = event.as_object_mut() {
                obj.insert("type".into(), json!("metrics"));
                obj.insert("agent_id".into(), json!(agent.id));
                obj.insert("agent_name".into(), json!(agent.name));
            }
            state.broadcast(event);
        }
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
        let suspicious = openendpoint_common::looks_suspicious(&log.message);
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
        let fingerprint = log
            .fingerprint
            .clone()
            .filter(|f| !f.is_empty())
            .unwrap_or_else(|| {
                let mut h = Sha256::new();
                h.update(log.source.as_bytes());
                h.update(log.category.as_bytes());
                h.update(log.message.as_bytes());
                hex::encode(h.finalize())[..32].to_string()
            });

        // Fast O(1) log deduplication via Redis; falls back to PostgreSQL when Redis is offline.
        let dedup_key = format!("oe:log_dedup:{}:{}", agent.id, fingerprint);
        let is_dup = match state.cache.claim_once(&dedup_key, 300).await {
            Some(claimed) => !claimed,
            None => {
                let dup: Option<(i32,)> = sqlx::query_as(
                    "SELECT 1 FROM logs WHERE agent_id = $1 AND fingerprint = $2 AND ts > $3 LIMIT 1",
                )
                .bind(&agent.id)
                .bind(&fingerprint)
                .bind(now - 300_000)
                .fetch_optional(&state.db)
                .await?;
                dup.is_some()
            }
        };
        if is_dup {
            continue;
        }

        let analysis =
            crate::routes::log_rules::analyze_log(&state, &agent.id, &log.source, &log.message)
                .await
                .unwrap_or(crate::routes::log_rules::LogAnalysis {
                    event_id: None,
                    template: None,
                    threat_level: None,
                    suppressed: false,
                });

        // Elevate severity if an emergency/high template matched an info/warning log
        if let Some(ref tpl) = analysis.template {
            if tpl.threat_level == "emergency" && log.severity != "critical" {
                log.severity = "critical".to_string();
            } else if tpl.threat_level == "high"
                && (log.severity == "info" || log.severity == "warning")
            {
                log.severity = "security".to_string();
            }
        }

        let template_id = analysis.template.as_ref().map(|t| t.id.as_str());
        let threat_level = analysis.threat_level.as_deref();

        sqlx::query(
            "INSERT INTO logs (agent_id, ts, source, severity, category, message, raw, fingerprint, created_at,
                               event_id, template_id, threat_level, alert_suppressed)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)",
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
        .bind(&analysis.event_id)
        .bind(template_id)
        .bind(threat_level)
        .bind(analysis.suppressed)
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
                "event_id": analysis.event_id,
                "threat_level": analysis.threat_level,
                "template_title": analysis.template.as_ref().map(|t| &t.title),
                "alert_suppressed": analysis.suppressed,
            }
        }));

        let should_eval = !analysis.suppressed
            && (analysis.template.as_ref().map(|t| t.alert_enabled).unwrap_or(false)
                || log.severity == "security"
                || log.severity == "critical"
                || log.severity == "error"
                || suspicious);

        if should_eval {
            match alerts::evaluate_log(&state, &agent, &log, &fingerprint, &analysis).await {
                Ok(created) => alerts_created += created.len(),
                Err(e) => tracing::warn!(error = %e, "log alert evaluation failed"),
            }
        }
    }

    if let Some(inv) = body.inventory.as_ref() {
        sqlx::query(
            "UPDATE agents
             SET mac_addresses = $1,
                 computer_model = COALESCE(NULLIF($2, ''), computer_model),
                 cpu_model = COALESCE(NULLIF($3, ''), cpu_model),
                 gpu_model = COALESCE(NULLIF($4, ''), gpu_model),
                 ram_detail = COALESCE(NULLIF($5, ''), ram_detail),
                 storage_drives = $6,
                 monitors = $7,
                 inventory_synced_at = $8
             WHERE id = $9",
        )
        .bind(json!(inv.mac_addresses))
        .bind(inv.computer_model.as_deref().unwrap_or(""))
        .bind(inv.cpu_model.as_deref().unwrap_or(""))
        .bind(inv.gpu_model.as_deref().unwrap_or(""))
        .bind(inv.ram_detail.as_deref().unwrap_or(""))
        .bind(json!(inv.storage_drives))
        .bind(json!(inv.monitors))
        .bind(now)
        .bind(&agent.id)
        .execute(&state.db)
        .await?;
        let _ = crate::routes::inventory::apply_rules_for_agent(&state, &agent.id, false).await;
        let _ = crate::routes::hw_history::sync_agent_hardware_parts(&state, &agent.id, true, now)
            .await;
    }

    // Persist scheduled/on-demand installed software inventory (main apps only; system/drivers filtered)
    if let Some(ref sw) = body.installed_software {
        let _ = sqlx::query(
            "UPDATE agents SET installed_software = $1, software_scanned_at = $2 WHERE id = $3",
        )
        .bind(json!(sw))
        .bind(now)
        .bind(&agent.id)
        .execute(&state.db)
        .await;
        state.broadcast(json!({
            "type": "software_updated",
            "agent_id": agent.id,
            "count": sw.len(),
        }));
    }

    // Persist latest internal motherboard storage drive health (usage, thermal, lifespan, I/O; excludes USB)
    if let Some(drives) = body
        .metrics
        .as_ref()
        .and_then(|m| m.extra.as_ref())
        .and_then(|e| e.get("storage_drives"))
        .filter(|v| v.is_array())
    {
        let _ = sqlx::query("UPDATE agents SET storage_health = $1 WHERE id = $2")
            .bind(drives)
            .bind(&agent.id)
            .execute(&state.db)
            .await;
    }

    // Persist latest per-GPU telemetry (GPU 0 integrated Intel/AMD + discrete GPUs)
    if let Some(gpus) = body
        .metrics
        .as_ref()
        .and_then(|m| m.extra.as_ref())
        .and_then(|e| e.get("gpus"))
        .filter(|v| v.is_array())
    {
        let _ = sqlx::query("UPDATE agents SET gpu_telemetry = $1 WHERE id = $2")
            .bind(gpus)
            .bind(&agent.id)
            .execute(&state.db)
            .await;
    }

    // Backfill gpu_model from metric telemetry extra.gpu_name so existing v0.4.0 agents populate GPU automatically
    if let Some(gpu_name) = body
        .metrics
        .as_ref()
        .and_then(|m| m.extra.as_ref())
        .and_then(|e| e.get("gpu_name"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let res = sqlx::query(
            "UPDATE agents SET gpu_model = $1 WHERE id = $2 AND gpu_model <> $1",
        )
        .bind(gpu_name)
        .bind(&agent.id)
        .execute(&state.db)
        .await;
        if let Ok(r) = res {
            if r.rows_affected() > 0 {
                let _ = crate::routes::hw_history::sync_agent_hardware_parts(
                    &state,
                    &agent.id,
                    false,
                    now,
                )
                .await;
            }
        }
    }

    if let Some(status) = body.update_status.as_ref() {
        handle_update_status(&state, &agent, status).await?;
    }

    if !body.agent_version.is_empty() {
        sqlx::query(
            "UPDATE agents SET last_seen = $1, version = $2, last_ip = $3, connected_via = $4 WHERE id = $5",
        )
        .bind(now)
        .bind(&body.agent_version)
        .bind(&client_ip)
        .bind(&connected_via)
        .bind(&agent.id)
        .execute(&state.db)
        .await?;
    } else {
        sqlx::query(
            "UPDATE agents SET last_seen = $1, last_ip = $2, connected_via = $3 WHERE id = $4",
        )
        .bind(now)
        .bind(&client_ip)
        .bind(&connected_via)
        .bind(&agent.id)
        .execute(&state.db)
        .await?;
    }

    // Sync renamed OS hostname live (and update display name if it matched the old hostname)
    let incoming_host = body.hostname.trim();
    if !incoming_host.is_empty()
        && incoming_host != "unknown-host"
        && incoming_host != agent.hostname
    {
        let next_name = if agent.name.is_empty()
            || agent.name.eq_ignore_ascii_case(&agent.hostname)
        {
            incoming_host.to_string()
        } else {
            agent.name.clone()
        };
        if let Err(e) = sqlx::query("UPDATE agents SET hostname = $1, name = $2 WHERE id = $3")
            .bind(incoming_host)
            .bind(&next_name)
            .bind(&agent.id)
            .execute(&state.db)
            .await
        {
            tracing::warn!(error = %e, "failed to sync renamed hostname");
        } else {
            state
                .cache
                .del(&format!("oe:agent_auth:{}", agent.agent_key_hash))
                .await;
            let _ = crate::routes::inventory::apply_rules_for_agent(&state, &agent.id, false).await;
            state.broadcast(json!({
                "type": "agent_updated",
                "agent_id": agent.id,
                "hostname": incoming_host,
                "name": next_name,
            }));
            tracing::info!(
                agent_id = %agent.id,
                from = %agent.hostname,
                to = %incoming_host,
                "synced renamed endpoint hostname"
            );
        }
    }

    // Backfill stable hardware_id and serial_number for existing upgraded agents
    if let Some(hw_id) = body
        .hardware_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let _ = sqlx::query(
            "UPDATE agents
             SET hardware_id = $1
             WHERE id = $2
               AND hardware_id = ''
               AND NOT EXISTS (SELECT 1 FROM agents WHERE hardware_id = $1 AND id <> $2)",
        )
        .bind(hw_id)
        .bind(&agent.id)
        .execute(&state.db)
        .await;
    }
    if let Some(sn) = body
        .serial_number
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let _ = sqlx::query(
            "UPDATE agents SET serial_number = $1 WHERE id = $2 AND serial_number <> $1",
        )
        .bind(sn)
        .bind(&agent.id)
        .execute(&state.db)
        .await;
    }
    state.broadcast(json!({
        "type": "agent_seen",
        "agent_id": agent.id,
        "agent_name": agent.name,
        "last_seen": now,
        "last_ip": client_ip,
        "connected_via": connected_via,
        "version": body.agent_version,
    }));

    // Update GPS / free IP geolocation & alert immediately if device is flagged Missing
    crate::routes::map::process_ingest_location(
        &state,
        &agent,
        body.location.as_ref(),
        &client_ip,
        &connected_via,
        from_proxy,
        host_ip,
        now,
    )
    .await;

    let version_row: Option<(String, String, String, i64, String)> = sqlx::query_as(
        "SELECT version, sha256, filename, size, notes FROM agent_versions
         WHERE platform = $1 AND arch = $2 AND is_latest = TRUE ORDER BY created_at DESC LIMIT 1",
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
    let auto_update = crate::state::get_bool(&state, "agent_auto_update", false).await;
    let update = version_row.and_then(|(version, sha256, filename, size, notes)| {
        let newer = semver::Version::parse(version.trim_start_matches('v')).ok()
            > semver::Version::parse(current_version.trim_start_matches('v')).ok();
        let should_push = agent.pending_update || (auto_update && newer);
        if !should_push {
            return None;
        }
        Some(UpdateInfo {
            url: format!("/api/agent/download/{}/{}", agent.platform, agent.arch),
            version,
            sha256,
            size: size as u64,
            mandatory: agent.pending_update,
            notes: format!("{notes} ({filename})"),
        })
    });

    // Fetch and claim queued remote actions for this agent
    let action_rows = sqlx::query(
        "UPDATE remote_actions
         SET status = 'running', updated_at = $1
         WHERE id IN (
             SELECT id FROM remote_actions
             WHERE agent_id = $2 AND status = 'queued'
             ORDER BY created_at ASC LIMIT 5
         )
         RETURNING id, kind, command",
    )
    .bind(now)
    .bind(&agent.id)
    .fetch_all(&state.db)
    .await?;
    let pending_actions: Vec<openendpoint_common::AgentRemoteTask> = action_rows
        .iter()
        .map(|r| {
            use sqlx::Row;
            openendpoint_common::AgentRemoteTask {
                id: r.get("id"),
                kind: r.get("kind"),
                command: r.get("command"),
            }
        })
        .collect();

    // Fetch and claim queued software deployments for this agent
    let deploy_rows = sqlx::query(
        "UPDATE deployment_jobs j
         SET status = 'running', updated_at = $1
         FROM software_packages p
         WHERE j.package_id = p.id
           AND j.id IN (
               SELECT id FROM deployment_jobs
               WHERE agent_id = $2 AND status = 'queued'
               ORDER BY created_at ASC LIMIT 2
           )
         RETURNING j.id, j.package_id, j.package_name, p.source_type, p.install_cmd, p.filename, p.sha256, p.silent_args",
    )
    .bind(now)
    .bind(&agent.id)
    .fetch_all(&state.db)
    .await?;
    let pending_deployments: Vec<openendpoint_common::AgentDeployTask> = deploy_rows
        .iter()
        .map(|r| {
            use sqlx::Row;
            let source_type: String = r.get("source_type");
            let pkg_id: String = r.get("package_id");
            let download_url = if source_type == "upload" {
                Some(format!("/api/agent/package/{pkg_id}"))
            } else {
                None
            };
            openendpoint_common::AgentDeployTask {
                id: r.get("id"),
                package_name: r.get("package_name"),
                source_type,
                install_cmd: r.get("install_cmd"),
                download_url,
                filename: r.get("filename"),
                sha256: r.get("sha256"),
                silent_args: r.get("silent_args"),
            }
        })
        .collect();

    // Check active emergency screen broadcast targeting this computer
    let org_loc_dept: Option<(String, String, String)> = sqlx::query_as(
        "SELECT organization, location, department FROM agents WHERE id = $1",
    )
    .bind(&agent.id)
    .fetch_optional(&state.db)
    .await?;
    let (ag_org, ag_loc, ag_dept) = org_loc_dept.unwrap_or_default();

    let emerg_rows = sqlx::query(
        "SELECT id, title, message, severity, scope_type, scope_value, agent_ids,
                fullscreen, play_sound, lock_input, require_ack
         FROM emergency_broadcasts
         WHERE status = 'active'
         ORDER BY created_at DESC LIMIT 5",
    )
    .fetch_all(&state.db)
    .await?;
    let mut active_emergency = None;
    for r in emerg_rows {
        use sqlx::Row;
        let stype: String = r.get("scope_type");
        let sval: String = r.get("scope_value");
        let aids: Value = r.get("agent_ids");
        let targeted = match stype.as_str() {
            "all" => true,
            "organization" => !sval.is_empty() && sval.eq_ignore_ascii_case(&ag_org),
            "location" => !sval.is_empty() && sval.eq_ignore_ascii_case(&ag_loc),
            "department" => !sval.is_empty() && sval.eq_ignore_ascii_case(&ag_dept),
            "agents" => aids
                .as_array()
                .map(|arr| arr.iter().any(|v| v.as_str() == Some(&agent.id)))
                .unwrap_or(false),
            _ => false,
        };
        if targeted {
            active_emergency = Some(openendpoint_common::AgentEmergencyTask {
                id: r.get("id"),
                title: r.get("title"),
                message: r.get("message"),
                severity: r.get("severity"),
                fullscreen: r.get("fullscreen"),
                play_sound: r.get("play_sound"),
                lock_input: r.get("lock_input"),
                require_ack: r.get("require_ack"),
            });
            break;
        }
    }

    Ok(Json(IngestResponse {
        ok: true,
        server_time: now,
        update,
        config: Some(agent_config(&state).await),
        message: if alerts_created > 0 {
            format!("{alerts_created} alerts raised")
        } else {
            String::new()
        },
        pending_actions,
        pending_deployments,
        active_emergency,
        self_destruct: false,
    }))
}

async fn insert_metric_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    agent_id: &str,
    m: &openendpoint_common::MetricsSample,
) -> Result<(), AppError> {
    let extra = m.extra.as_ref().and_then(|v| v.as_object());
    let battery_pct = m
        .battery_pct
        .or_else(|| extra.and_then(|o| o.get("battery_pct")?.as_f64()));
    let battery_health_pct = m
        .battery_health_pct
        .or_else(|| extra.and_then(|o| o.get("battery_health_pct")?.as_f64()));
    let battery_cycles = m.battery_cycles.or_else(|| {
        extra
            .and_then(|o| o.get("battery_cycles")?.as_i64())
            .map(|v| v as i32)
    });
    let battery_state = m.battery_state.clone().or_else(|| {
        extra
            .and_then(|o| o.get("battery_state")?.as_str())
            .map(|s| s.to_string())
    });

    sqlx::query(
        "INSERT INTO metrics (agent_id, ts, cpu_pct, mem_used, mem_total, swap_used, swap_total, load1,
         cpu_temp_c, gpu_temp_c, gpu_pct, cpu_power_w, gpu_power_w, system_power_w, power_source,
         net_rx_bps, net_tx_bps, disk_read_bps, disk_write_bps, disk_used, disk_total, uptime_s,
         process_count, fps_avg, fps_max, fps_low1,
         battery_pct, battery_health_pct, battery_cycles, battery_state, extra)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20,$21,$22,$23,$24,$25,$26,$27,$28,$29,$30,$31)",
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
    .bind(battery_pct)
    .bind(battery_health_pct)
    .bind(battery_cycles)
    .bind(battery_state)
    .bind(&m.extra)
    .execute(&mut **tx)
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
         WHERE platform = $1 AND arch = $2 AND is_latest = TRUE ORDER BY created_at DESC LIMIT 1",
    )
    .bind(&platform)
    .bind(&arch)
    .fetch_optional(&state.db)
    .await?;
    let (path, filename, _size) =
        row.ok_or_else(|| AppError::NotFound("no agent build available".into()))?;
    let bytes = tokio::fs::read(&path)
        .await
        .map_err(|e| AppError::NotFound(format!("agent binary unavailable: {e}")))?;
    let sha: Option<(String,)> = sqlx::query_as(
        "SELECT sha256 FROM agent_versions WHERE path = $1 ORDER BY created_at DESC LIMIT 1",
    )
    .bind(&path)
    .fetch_optional(&state.db)
    .await?;
    let mut res = Response::new(Body::from(bytes));
    let h = res.headers_mut();
    h.insert("content-type", "application/octet-stream".parse().unwrap());
    h.insert(
        "content-disposition",
        format!("attachment; filename=\"{}\"", filename.replace('"', ""))
            .parse()
            .unwrap(),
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

pub async fn agent_latest_version(
    State(state): State<SharedState>,
    headers: HeaderMap,
) -> ApiResult<Value> {
    let agent = authenticate_agent(&state, &headers).await?;
    let row: Option<(String, String, String, i64, String)> = sqlx::query_as(
        "SELECT version, sha256, filename, size, notes FROM agent_versions
         WHERE platform = $1 AND arch = $2 AND is_latest = TRUE ORDER BY created_at DESC LIMIT 1",
    )
    .bind(&agent.platform)
    .bind(&agent.arch)
    .fetch_optional(&state.db)
    .await?;

    let latest = row.map(|(version, sha256, filename, size, notes)| UpdateInfo {
        url: format!("/api/agent/download/{}/{}", agent.platform, agent.arch),
        version,
        sha256,
        size: size as u64,
        mandatory: false,
        notes: format!("{notes} ({filename})"),
    });
    Ok(Json(json!({ "current_latest": latest })))
}

pub async fn download_package(
    State(state): State<SharedState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    let _agent = authenticate_agent(&state, &headers).await?;
    let row: Option<(String, String, String)> = sqlx::query_as(
        "SELECT file_path, filename, sha256 FROM software_packages WHERE id = $1 AND source_type = 'upload'",
    )
    .bind(&id)
    .fetch_optional(&state.db)
    .await?;
    let (path, filename, sha256) =
        row.ok_or_else(|| AppError::NotFound("software package file not found".into()))?;
    let bytes = tokio::fs::read(&path)
        .await
        .map_err(|e| AppError::NotFound(format!("package file unavailable: {e}")))?;
    let mut res = Response::new(Body::from(bytes));
    let h = res.headers_mut();
    h.insert("content-type", "application/octet-stream".parse().unwrap());
    h.insert(
        "content-disposition",
        format!("attachment; filename=\"{}\"", filename.replace('"', ""))
            .parse()
            .unwrap(),
    );
    if !sha256.is_empty() {
        if let Ok(v) = sha256.parse() {
            h.insert("x-checksum-sha256", v);
        }
    }
    *res.status_mut() = StatusCode::OK;
    Ok(res)
}

pub async fn report_task_result(
    State(state): State<SharedState>,
    headers: HeaderMap,
    Json(body): Json<openendpoint_common::TaskResultRequest>,
) -> ApiResult<Value> {
    let agent = authenticate_agent(&state, &headers).await?;
    let now = openendpoint_common::now_ms();
    let status = match body.status.trim().to_ascii_lowercase().as_str() {
        "succeeded" | "ok" | "completed" => "succeeded",
        _ => "failed",
    };
    let output: String = body.output.chars().take(8000).collect();

    if body.kind == "deployment" {
        sqlx::query(
            "UPDATE deployment_jobs SET status = $1, output = $2, updated_at = $3
             WHERE id = $4 AND agent_id = $5",
        )
        .bind(status)
        .bind(&output)
        .bind(now)
        .bind(&body.id)
        .bind(&agent.id)
        .execute(&state.db)
        .await?;
        state.broadcast(json!({ "type": "deployments_changed" }));
    } else {
        let action_meta: Option<(String, String, String)> = sqlx::query_as(
            "UPDATE remote_actions SET status = $1, output = $2, updated_at = $3
             WHERE id = $4 AND agent_id = $5
             RETURNING kind, created_by, detail",
        )
        .bind(status)
        .bind(&output)
        .bind(now)
        .bind(&body.id)
        .bind(&agent.id)
        .fetch_optional(&state.db)
        .await?;

        if let Some((action_kind, actor, detail)) = action_meta {
            if status == "succeeded" && action_kind == "isolate" {
                let _ = sqlx::query(
                    "UPDATE agents
                     SET network_isolated = TRUE, isolated_at = $1, isolated_by = $2, isolated_reason = $3
                     WHERE id = $4",
                )
                .bind(now)
                .bind(&actor)
                .bind(&detail)
                .bind(&agent.id)
                .execute(&state.db)
                .await;
                state.broadcast(json!({
                    "type": "agent_updated",
                    "agent_id": agent.id,
                    "network_isolated": true,
                }));
            } else if status == "succeeded" && action_kind == "unisolate" {
                let _ = sqlx::query(
                    "UPDATE agents
                     SET network_isolated = FALSE, isolated_at = NULL, isolated_by = '', isolated_reason = ''
                     WHERE id = $1",
                )
                .bind(&agent.id)
                .execute(&state.db)
                .await;
                state.broadcast(json!({
                    "type": "agent_updated",
                    "agent_id": agent.id,
                    "network_isolated": false,
                }));
            }
        }
        state.broadcast(json!({ "type": "remote_action", "agent_id": agent.id, "id": body.id }));
    }
    Ok(Json(json!({ "ok": true })))
}

pub async fn ack_emergency(
    State(state): State<SharedState>,
    headers: HeaderMap,
    Json(body): Json<openendpoint_common::EmergencyAckRequest>,
) -> ApiResult<Value> {
    let _agent = authenticate_agent(&state, &headers).await?;
    sqlx::query("UPDATE emergency_broadcasts SET ack_count = ack_count + 1 WHERE id = $1 AND status = 'active'")
        .bind(&body.broadcast_id)
        .execute(&state.db)
        .await?;
    state.broadcast(json!({ "type": "emergency_broadcast", "id": body.broadcast_id }));
    Ok(Json(json!({ "ok": true })))
}

/// Called by the agent right after receiving `self_destruct: true` and right before it deletes itself.
/// Permanently removes the decommissioned agent record and all cascaded data from PostgreSQL.
pub async fn ack_self_destruct(
    State(state): State<SharedState>,
    headers: HeaderMap,
) -> ApiResult<Value> {
    let agent = authenticate_agent(&state, &headers).await?;
    if agent.self_destruct_requested_at.is_none() {
        return Err(AppError::bad("self-destruct was not requested for this agent"));
    }
    state
        .cache
        .del(&format!("oe:agent_auth:{}", agent.agent_key_hash))
        .await;
    sqlx::query("DELETE FROM agents WHERE id = $1")
        .bind(&agent.id)
        .execute(&state.db)
        .await?;
    audit(
        &state,
        "agent",
        "agent.self_destruct.confirmed",
        &format!("{} ({})", agent.name, agent.hostname),
    )
    .await;
    state.broadcast(json!({
        "type": "agent_deleted",
        "agent_id": agent.id,
        "self_destructed": true,
    }));
    tracing::info!(agent_id = %agent.id, name = %agent.name, "agent confirmed self-destruct and was permanently deleted");
    Ok(Json(json!({ "ok": true })))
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
    let status_json = serde_json::to_value(status).unwrap_or(Value::Null);
    sqlx::query("UPDATE agents SET update_status = $1, pending_update = $2 WHERE id = $3")
        .bind(&status_json)
        .bind(!status.success)
        .bind(&agent.id)
        .execute(&state.db)
        .await?;
    if status.success {
        sqlx::query("UPDATE agents SET version = $1 WHERE id = $2")
            .bind(&status.to_version)
            .bind(&agent.id)
            .execute(&state.db)
            .await?;
    }
    state
        .cache
        .del(&format!("oe:agent_auth:{}", agent.agent_key_hash))
        .await;
    state.broadcast(json!({
        "type": "update_status",
        "agent_id": agent.id,
        "status": status,
    }));
    tracing::info!(
        agent = %agent.name,
        from = %status.from_version,
        to = %status.to_version,
        success = status.success,
        "agent update reported"
    );
    let _ = audit(
        state,
        "system",
        "agent.self_update",
        &format!(
            "{} {} -> {}: {}",
            agent.name, status.from_version, status.to_version, status.message
        ),
    )
    .await;
    Ok(())
}
