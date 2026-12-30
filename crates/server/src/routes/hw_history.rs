use crate::auth::{require_operator, Claims};
use crate::error::{ApiResult, AppError};
use crate::routes::agents::audit;
use crate::state::SharedState;
use axum::extract::{Path, State};
use axum::{Extension, Json};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::FromRow;

/// Parts must remain absent/changed for 24 continuous hours before archiving into permanent history.
pub const CONFIRM_WINDOW_MS: i64 = 24 * 60 * 60 * 1000;

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct HardwarePartRow {
    pub id: i64,
    pub agent_id: String,
    pub part_type: String,
    pub part_key: String,
    pub part_label: String,
    pub meta: Value,
    pub status: String,
    pub first_seen_at: i64,
    pub last_seen_at: i64,
    pub missing_since: Option<i64>,
}

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct HardwareHistoryRow {
    pub id: i64,
    pub agent_id: String,
    pub part_type: String,
    pub change_type: String,
    pub old_label: String,
    pub new_label: String,
    pub old_meta: Value,
    pub new_meta: Value,
    pub first_seen_at: Option<i64>,
    pub last_seen_at: Option<i64>,
    pub recorded_at: i64,
    pub note: String,
}

struct SnapshotPart {
    part_type: &'static str,
    part_key: String,
    part_label: String,
    meta: Value,
}

fn fmt_size_gb(bytes: u64) -> String {
    if bytes == 0 {
        return String::new();
    }
    let gb = bytes as f64 / (1024.0 * 1024.0 * 1024.0);
    if gb >= 950.0 {
        format!("{:.1} TB", gb / 1024.0)
    } else {
        format!("{:.0} GB", gb.round())
    }
}

fn extract_parts(
    cpu_model: &str,
    gpu_model: &str,
    ram_detail: &str,
    monitors: &Value,
    storage_drives: &Value,
) -> Vec<SnapshotPart> {
    let mut parts = Vec::new();

    if !cpu_model.trim().is_empty() {
        let lbl = cpu_model.trim().to_string();
        parts.push(SnapshotPart {
            part_type: "cpu",
            part_key: lbl.to_ascii_lowercase(),
            part_label: lbl,
            meta: json!({}),
        });
    }

    if !gpu_model.trim().is_empty() {
        let lbl = gpu_model.trim().to_string();
        parts.push(SnapshotPart {
            part_type: "gpu",
            part_key: lbl.to_ascii_lowercase(),
            part_label: lbl,
            meta: json!({}),
        });
    }

    if !ram_detail.trim().is_empty() {
        let lbl = ram_detail.trim().to_string();
        parts.push(SnapshotPart {
            part_type: "ram",
            part_key: lbl.to_ascii_lowercase(),
            part_label: lbl,
            meta: json!({}),
        });
    }

    if let Some(arr) = monitors.as_array() {
        let mut seen_keys = std::collections::HashSet::new();
        for m in arr {
            let name = m
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if name.is_empty() {
                continue;
            }
            let port = m.get("port").and_then(|v| v.as_str()).unwrap_or("").trim();
            let res = m
                .get("resolution")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            // Key by monitor name (not port) so moving HDMI -> DP keeps the same monitor identity
            let mut key = name.to_ascii_lowercase();
            // Support dual identical monitors cleanly by adding a counter suffix if duplicated
            if !seen_keys.insert(key.clone()) {
                let mut n = 2;
                while !seen_keys.insert(format!("{key}#{n}")) {
                    n += 1;
                }
                key = format!("{key}#{n}");
            }
            let mut label = name.to_string();
            if !port.is_empty() {
                label.push_str(&format!(" ({port})"));
            }
            if !res.is_empty() {
                label.push_str(&format!(" · {res}"));
            }
            parts.push(SnapshotPart {
                part_type: "monitor",
                part_key: key,
                part_label: label,
                meta: m.clone(),
            });
        }
    }

    if let Some(arr) = storage_drives.as_array() {
        let mut seen_keys = std::collections::HashSet::new();
        for d in arr {
            // Ignore temporary removable USB sticks so plugging in a thumb drive doesn't spam spare-part history
            let iface = d
                .get("interface")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if iface.eq_ignore_ascii_case("usb") {
                continue;
            }
            let model = d
                .get("model")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            let kind = d
                .get("kind")
                .and_then(|v| v.as_str())
                .unwrap_or("Drive")
                .trim();
            let size_bytes = d.get("size_bytes").and_then(|v| v.as_u64()).unwrap_or(0);
            if model.is_empty() && size_bytes == 0 {
                continue;
            }
            let mut key = format!("{}|{}", model.to_ascii_lowercase(), size_bytes);
            if !seen_keys.insert(key.clone()) {
                let mut n = 2;
                while !seen_keys.insert(format!("{key}#{n}")) {
                    n += 1;
                }
                key = format!("{key}#{n}");
            }
            let size_str = fmt_size_gb(size_bytes);
            let label = match (model.is_empty(), size_str.is_empty()) {
                (false, false) => format!("{kind} · {model} ({size_str})"),
                (false, true) => format!("{kind} · {model}"),
                (true, false) => format!("{kind} ({size_str})"),
                (true, true) => kind.to_string(),
            };
            parts.push(SnapshotPart {
                part_type: "storage",
                part_key: key,
                part_label: label,
                meta: d.clone(),
            });
        }
    }

    parts
}

/// Synchronize an agent's current hardware snapshot against tracked parts and promote any 24h+ changes.
pub async fn sync_agent_hardware_parts(
    state: &SharedState,
    agent_id: &str,
    include_monitor_diff: bool,
    now: i64,
) -> Result<(), sqlx::Error> {
    let row: Option<(String, String, String, Value, Value)> = sqlx::query_as(
        "SELECT cpu_model, gpu_model, ram_detail, monitors, storage_drives FROM agents WHERE id = $1",
    )
    .bind(agent_id)
    .fetch_optional(&state.db)
    .await?;
    let Some((cpu_model, gpu_model, ram_detail, monitors, storage_drives)) = row else {
        return Ok(());
    };

    let current = extract_parts(&cpu_model, &gpu_model, &ram_detail, &monitors, &storage_drives);

    // 1) Upsert all currently present parts as active (cancels pending_removal if reconnected within 24h!)
    for p in &current {
        sqlx::query(
            "INSERT INTO agent_hardware_parts
             (agent_id, part_type, part_key, part_label, meta, status, first_seen_at, last_seen_at, missing_since)
             VALUES ($1,$2,$3,$4,$5,'active',$6,$6,NULL)
             ON CONFLICT (agent_id, part_type, part_key) DO UPDATE
             SET part_label = EXCLUDED.part_label,
                 meta = EXCLUDED.meta,
                 status = 'active',
                 last_seen_at = EXCLUDED.last_seen_at,
                 missing_since = NULL",
        )
        .bind(agent_id)
        .bind(p.part_type)
        .bind(&p.part_key)
        .bind(&p.part_label)
        .bind(&p.meta)
        .bind(now)
        .execute(&state.db)
        .await?;
    }

    // 2) Mark previously active parts missing from this snapshot as pending_removal (starts 24h timer)
    let part_types = ["monitor", "cpu", "gpu", "ram", "storage"];
    for pt in part_types {
        let present_keys: Vec<&str> = current
            .iter()
            .filter(|p| p.part_type == pt)
            .map(|p| p.part_key.as_str())
            .collect();

        // Only evaluate removals for non-monitor types when the snapshot actually reported that type
        // (avoids marking CPU/RAM missing if a partial probe returned empty).
        // Monitors CAN legitimately be 0 (e.g. broken/unplugged monitor) during an inventory sync!
        if present_keys.is_empty() && !(pt == "monitor" && include_monitor_diff) {
            continue;
        }

        let active_rows: Vec<(i64, String)> = sqlx::query_as(
            "SELECT id, part_key FROM agent_hardware_parts
             WHERE agent_id = $1 AND part_type = $2 AND status = 'active'",
        )
        .bind(agent_id)
        .bind(pt)
        .fetch_all(&state.db)
        .await?;

        for (pid, key) in active_rows {
            if !present_keys.iter().any(|k| *k == key.as_str()) {
                sqlx::query(
                    "UPDATE agent_hardware_parts
                     SET status = 'pending_removal', missing_since = COALESCE(missing_since, $1)
                     WHERE id = $2",
                )
                .bind(now)
                .bind(pid)
                .execute(&state.db)
                .await?;
            }
        }
    }

    // 3) Promote any pending removals that have been gone >= 24 hours
    promote_expired_for_agent(state, agent_id, now).await?;
    Ok(())
}

async fn promote_part_to_history(
    state: &SharedState,
    part: &HardwarePartRow,
    now: i64,
) -> Result<i64, sqlx::Error> {
    let missing_ref = part.missing_since.unwrap_or(part.last_seen_at);
    // Detect if a replacement part of the same type appeared around or after disappearance
    let replacement: Option<(String, Value)> = if matches!(part.part_type.as_str(), "cpu" | "gpu" | "ram")
    {
        sqlx::query_as(
            "SELECT part_label, meta FROM agent_hardware_parts
             WHERE agent_id = $1 AND part_type = $2 AND status = 'active' AND id <> $3
             ORDER BY first_seen_at DESC LIMIT 1",
        )
        .bind(&part.agent_id)
        .bind(&part.part_type)
        .bind(part.id)
        .fetch_optional(&state.db)
        .await?
    } else {
        sqlx::query_as(
            "SELECT part_label, meta FROM agent_hardware_parts
             WHERE agent_id = $1 AND part_type = $2 AND status = 'active' AND id <> $3
               AND first_seen_at >= $4
             ORDER BY first_seen_at DESC LIMIT 1",
        )
        .bind(&part.agent_id)
        .bind(&part.part_type)
        .bind(part.id)
        .bind(missing_ref - CONFIRM_WINDOW_MS)
        .fetch_optional(&state.db)
        .await?
    };

    let (change_type, new_label, new_meta) = match replacement {
        Some((nl, nm)) => {
            let kind = if matches!(part.part_type.as_str(), "ram" | "cpu" | "gpu") {
                "upgraded"
            } else {
                "replaced"
            };
            (kind, nl, nm)
        }
        None => ("removed", String::new(), json!({})),
    };

    let mut tx = state.db.begin().await?;
    let (hist_id,): (i64,) = sqlx::query_as(
        "INSERT INTO agent_hardware_history
         (agent_id, part_type, change_type, old_label, new_label, old_meta, new_meta, first_seen_at, last_seen_at, recorded_at, note)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,'')
         RETURNING id",
    )
    .bind(&part.agent_id)
    .bind(&part.part_type)
    .bind(change_type)
    .bind(&part.part_label)
    .bind(&new_label)
    .bind(&part.meta)
    .bind(&new_meta)
    .bind(part.first_seen_at)
    .bind(part.last_seen_at)
    .bind(now)
    .fetch_one(&mut *tx)
    .await?;

    sqlx::query("UPDATE agent_hardware_parts SET status = 'archived' WHERE id = $1")
        .bind(part.id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;

    state.broadcast(json!({
        "type": "hardware_history_updated",
        "agent_id": part.agent_id,
        "part_type": part.part_type,
        "change_type": change_type,
    }));
    Ok(hist_id)
}

pub async fn promote_expired_for_agent(
    state: &SharedState,
    agent_id: &str,
    now: i64,
) -> Result<usize, sqlx::Error> {
    let cutoff = now - CONFIRM_WINDOW_MS;
    let expired = sqlx::query_as::<_, HardwarePartRow>(
        "SELECT * FROM agent_hardware_parts
         WHERE agent_id = $1 AND status = 'pending_removal' AND missing_since IS NOT NULL AND missing_since <= $2",
    )
    .bind(agent_id)
    .bind(cutoff)
    .fetch_all(&state.db)
    .await?;

    let mut count = 0;
    for part in expired {
        promote_part_to_history(state, &part, now).await?;
        count += 1;
    }
    Ok(count)
}

/// Periodic sweeper across all agents to archive parts that have been missing >= 24h.
pub async fn promote_all_expired(state: &SharedState) -> Result<usize, sqlx::Error> {
    let now = openendpoint_common::now_ms();
    let cutoff = now - CONFIRM_WINDOW_MS;
    let expired = sqlx::query_as::<_, HardwarePartRow>(
        "SELECT * FROM agent_hardware_parts
         WHERE status = 'pending_removal' AND missing_since IS NOT NULL AND missing_since <= $1",
    )
    .bind(cutoff)
    .fetch_all(&state.db)
    .await?;

    let mut count = 0;
    for part in expired {
        promote_part_to_history(state, &part, now).await?;
        count += 1;
    }
    Ok(count)
}

/// Seed baseline hardware parts on startup for already-enrolled agents so history tracking starts immediately.
pub async fn seed_initial_hardware_parts(state: &SharedState) -> Result<(), sqlx::Error> {
    let ids: Vec<(String,)> = sqlx::query_as(
        "SELECT a.id FROM agents a
         WHERE NOT EXISTS (SELECT 1 FROM agent_hardware_parts p WHERE p.agent_id = a.id)",
    )
    .fetch_all(&state.db)
    .await?;
    let now = openendpoint_common::now_ms();
    for (id,) in ids {
        let _ = sync_agent_hardware_parts(state, &id, false, now).await;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// HTTP Handlers
// ---------------------------------------------------------------------------

pub async fn get_hardware_history(
    State(state): State<SharedState>,
    Path(id): Path<String>,
) -> ApiResult<Value> {
    // Ensure any 24h-expired pending items are promoted right when viewed
    let _ = promote_expired_for_agent(&state, &id, openendpoint_common::now_ms()).await;

    let active_parts = sqlx::query_as::<_, HardwarePartRow>(
        "SELECT * FROM agent_hardware_parts
         WHERE agent_id = $1 AND status = 'active'
         ORDER BY CASE part_type
             WHEN 'monitor' THEN 1
             WHEN 'cpu' THEN 2
             WHEN 'gpu' THEN 3
             WHEN 'ram' THEN 4
             WHEN 'storage' THEN 5
             ELSE 6
         END, part_label ASC",
    )
    .bind(&id)
    .fetch_all(&state.db)
    .await?;

    let pending_changes = sqlx::query_as::<_, HardwarePartRow>(
        "SELECT * FROM agent_hardware_parts
         WHERE agent_id = $1 AND status = 'pending_removal'
         ORDER BY missing_since ASC",
    )
    .bind(&id)
    .fetch_all(&state.db)
    .await?;

    let history = sqlx::query_as::<_, HardwareHistoryRow>(
        "SELECT * FROM agent_hardware_history
         WHERE agent_id = $1
         ORDER BY recorded_at DESC
         LIMIT 200",
    )
    .bind(&id)
    .fetch_all(&state.db)
    .await?;

    Ok(Json(json!({
        "active_parts": active_parts,
        "pending_changes": pending_changes,
        "history": history,
        "grace_hours": 24,
    })))
}

pub async fn confirm_pending_change(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Path((agent_id, part_id)): Path<(String, i64)>,
) -> ApiResult<Value> {
    require_operator(&claims)?;
    let part = sqlx::query_as::<_, HardwarePartRow>(
        "SELECT * FROM agent_hardware_parts
         WHERE id = $1 AND agent_id = $2 AND status = 'pending_removal'",
    )
    .bind(part_id)
    .bind(&agent_id)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| AppError::NotFound("pending hardware change not found".into()))?;

    let hist_id = promote_part_to_history(&state, &part, openendpoint_common::now_ms()).await?;
    audit(
        &state,
        &claims.username,
        "hardware_history.confirm",
        &format!("{}: {}", part.part_type, part.part_label),
    )
    .await;
    Ok(Json(json!({ "ok": true, "history_id": hist_id })))
}

#[derive(Deserialize)]
pub struct HistoryNoteInput {
    pub note: String,
}

pub async fn update_history_note(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Path((agent_id, history_id)): Path<(String, i64)>,
    Json(body): Json<HistoryNoteInput>,
) -> ApiResult<Value> {
    require_operator(&claims)?;
    let note = body.note.trim();
    if note.len() > 1000 {
        return Err(AppError::bad("note too long"));
    }
    sqlx::query("UPDATE agent_hardware_history SET note = $1 WHERE id = $2 AND agent_id = $3")
        .bind(note)
        .bind(history_id)
        .bind(&agent_id)
        .execute(&state.db)
        .await?;
    audit(
        &state,
        &claims.username,
        "hardware_history.note",
        &format!("{history_id}"),
    )
    .await;
    Ok(Json(json!({ "ok": true })))
}
