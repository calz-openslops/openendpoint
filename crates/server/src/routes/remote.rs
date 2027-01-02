use crate::alerts::send_telegram_text;
use crate::auth::{require_admin, require_operator, Claims};
use crate::error::{ApiResult, AppError};
use crate::routes::agents::audit;
use crate::state::SharedState;
use axum::extract::{Multipart, Path, Query, State};
use axum::response::IntoResponse;
use axum::{Extension, Json};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const VALID_OS: &[&str] = &["linux", "windows", "any"];
const VALID_ACTIONS: &[&str] = &[
    "powershell",
    "display_portal",
    "shell",
    "desktop",
    "restart_service",
    "reboot",
    "lock",
    "isolate",
    "unisolate",
    "quick_fix",
    "scan_software",
    "uninstall_software",
];

// ---------------------------------------------------------------------------
// Software Packages (Commands + Direct Uploaded Installers)
// ---------------------------------------------------------------------------

pub async fn list_packages(State(state): State<SharedState>) -> ApiResult<Value> {
    let rows = sqlx::query(
        "SELECT id, name, version, os, install_cmd, notes, created_by, created_at,
                source_type, filename, file_size, sha256, silent_args
         FROM software_packages ORDER BY created_at DESC",
    )
    .fetch_all(&state.db)
    .await?;

    let packages: Vec<Value> = rows
        .iter()
        .map(|r| {
            use sqlx::Row;
            json!({
                "id": r.get::<String, _>("id"),
                "name": r.get::<String, _>("name"),
                "version": r.get::<String, _>("version"),
                "os": r.get::<String, _>("os"),
                "install_cmd": r.get::<String, _>("install_cmd"),
                "notes": r.get::<String, _>("notes"),
                "created_by": r.get::<String, _>("created_by"),
                "created_at": r.get::<i64, _>("created_at"),
                "source_type": r.get::<String, _>("source_type"),
                "filename": r.get::<String, _>("filename"),
                "file_size": r.get::<i64, _>("file_size"),
                "sha256": r.get::<String, _>("sha256"),
                "silent_args": r.get::<String, _>("silent_args"),
            })
        })
        .collect();
    Ok(Json(json!({ "packages": packages })))
}

#[derive(Deserialize)]
pub struct PackageInput {
    pub name: String,
    #[serde(default = "default_version")]
    pub version: String,
    #[serde(default = "default_os")]
    pub os: String,
    pub install_cmd: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub silent_args: String,
}
fn default_version() -> String {
    "1.0.0".into()
}
fn default_os() -> String {
    "windows".into()
}

pub async fn create_package(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Json(body): Json<PackageInput>,
) -> Result<impl IntoResponse, AppError> {
    require_admin(&claims)?;
    let name = body.name.trim();
    if name.is_empty() || name.len() > 120 {
        return Err(AppError::bad("package name must be 1-120 characters"));
    }
    let cmd = body.install_cmd.trim();
    if cmd.is_empty() || cmd.len() > 2000 {
        return Err(AppError::bad("install command or URL is required"));
    }
    let os = body.os.trim().to_ascii_lowercase();
    if !VALID_OS.contains(&os.as_str()) {
        return Err(AppError::bad("os must be linux, windows, or any"));
    }
    let version = if body.version.trim().is_empty() {
        "1.0.0"
    } else {
        body.version.trim()
    };
    let source_type = if cmd.starts_with("http://") || cmd.starts_with("https://") {
        "url"
    } else {
        "command"
    };

    let id = uuid::Uuid::new_v4().to_string();
    let now = openendpoint_common::now_ms();
    sqlx::query(
        "INSERT INTO software_packages
         (id, name, version, os, install_cmd, notes, created_by, created_at, source_type, silent_args)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
    )
    .bind(&id)
    .bind(name)
    .bind(version)
    .bind(&os)
    .bind(cmd)
    .bind(body.notes.trim())
    .bind(&claims.username)
    .bind(now)
    .bind(source_type)
    .bind(body.silent_args.trim())
    .execute(&state.db)
    .await?;

    audit(&state, &claims.username, "software.package.create", name).await;
    state.broadcast(json!({ "type": "deployments_changed" }));
    Ok((axum::http::StatusCode::CREATED, Json(json!({ "id": id }))))
}

/// Upload an installer file (.msi, .exe, .deb, .rpm, .sh, .ps1, .zip) directly to OpenEndpoint
/// for distribution to endpoints via the agent.
pub async fn upload_package(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    mut multipart: Multipart,
) -> Result<impl IntoResponse, AppError> {
    require_admin(&claims)?;
    let mut name = String::new();
    let mut version = "1.0.0".to_string();
    let mut os = "windows".to_string();
    let mut silent_args = String::new();
    let mut notes = String::new();
    let mut file_name = String::new();
    let mut bytes: Option<Vec<u8>> = None;

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| AppError::bad(format!("invalid upload: {e}")))?
    {
        let fname = field.name().unwrap_or("").to_string();
        match fname.as_str() {
            "file" => {
                file_name = field.file_name().unwrap_or("installer.bin").to_string();
                let data = field
                    .bytes()
                    .await
                    .map_err(|e| AppError::bad(e.to_string()))?;
                if data.len() > 250 * 1024 * 1024 {
                    return Err(AppError::bad("installer exceeds 250 MB limit"));
                }
                bytes = Some(data.to_vec());
            }
            "name" => name = field.text().await.unwrap_or_default(),
            "version" => version = field.text().await.unwrap_or_default(),
            "os" => os = field.text().await.unwrap_or_default(),
            "silent_args" => silent_args = field.text().await.unwrap_or_default(),
            "notes" => notes = field.text().await.unwrap_or_default(),
            _ => {
                let _ = field.bytes().await;
            }
        }
    }

    let data = bytes.ok_or_else(|| AppError::bad("installer file is required"))?;
    let safe_orig: String = file_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .take(96)
        .collect();
    let safe_orig = if safe_orig.is_empty() {
        "installer.bin".to_string()
    } else {
        safe_orig
    };

    let name = if name.trim().is_empty() {
        safe_orig.clone()
    } else {
        name.trim().to_string()
    };
    let version = if version.trim().is_empty() {
        "1.0.0".to_string()
    } else {
        version.trim().to_string()
    };
    let os = os.trim().to_ascii_lowercase();
    if !VALID_OS.contains(&os.as_str()) {
        return Err(AppError::bad("os must be linux, windows, or any"));
    }

    let id = uuid::Uuid::new_v4().to_string();
    let dir = state.data_dir.join("packages");
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(AppError::internal)?;
    let stored_name = format!("{id}-{safe_orig}");
    let path = dir.join(&stored_name);
    tokio::fs::write(&path, &data)
        .await
        .map_err(AppError::internal)?;

    let sha256 = hex::encode(Sha256::digest(&data));
    let silent = silent_args.trim().to_string();
    let lower = safe_orig.to_ascii_lowercase();
    let default_cmd = if lower.ends_with(".msi") {
        format!(
            "msiexec /i \"{safe_orig}\" {}",
            if silent.is_empty() || silent.eq_ignore_ascii_case("auto") {
                "/qn /norestart"
            } else {
                &silent
            }
        )
    } else if lower.ends_with(".exe") {
        let display_flags = if silent.is_empty() || silent.eq_ignore_ascii_case("auto") {
            "(auto-detect silent flags)"
        } else {
            &silent
        };
        format!("\"{safe_orig}\" {display_flags}").trim().to_string()
    } else if lower.ends_with(".ps1") {
        format!("powershell -ExecutionPolicy Bypass -File \"{safe_orig}\" {silent}")
            .trim()
            .to_string()
    } else if lower.ends_with(".deb") {
        format!("dpkg -i \"{safe_orig}\"")
    } else if lower.ends_with(".rpm") {
        format!("rpm -Uvh \"{safe_orig}\"")
    } else if lower.ends_with(".sh") {
        format!("bash \"{safe_orig}\" {silent}").trim().to_string()
    } else {
        format!("\"{safe_orig}\" {silent}").trim().to_string()
    };

    let now = openendpoint_common::now_ms();
    sqlx::query(
        "INSERT INTO software_packages
         (id, name, version, os, install_cmd, notes, created_by, created_at,
          source_type, filename, file_path, file_size, sha256, silent_args)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,'upload',$9,$10,$11,$12,$13)",
    )
    .bind(&id)
    .bind(&name)
    .bind(&version)
    .bind(&os)
    .bind(&default_cmd)
    .bind(notes.trim())
    .bind(&claims.username)
    .bind(now)
    .bind(&safe_orig)
    .bind(path.to_string_lossy().to_string())
    .bind(data.len() as i64)
    .bind(&sha256)
    .bind(&silent)
    .execute(&state.db)
    .await?;

    audit(&state, &claims.username, "software.package.upload", &name).await;
    state.broadcast(json!({ "type": "deployments_changed" }));
    Ok((
        axum::http::StatusCode::CREATED,
        Json(json!({ "id": id, "filename": safe_orig, "size": data.len(), "sha256": sha256 })),
    ))
}

pub async fn delete_package(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<String>,
) -> Result<impl IntoResponse, AppError> {
    require_admin(&claims)?;
    let existing: Option<(String,)> =
        sqlx::query_as("SELECT file_path FROM software_packages WHERE id = $1")
            .bind(&id)
            .fetch_optional(&state.db)
            .await?;
    sqlx::query("DELETE FROM software_packages WHERE id = $1")
        .bind(&id)
        .execute(&state.db)
        .await?;
    if let Some((path,)) = existing {
        if !path.is_empty() {
            let _ = tokio::fs::remove_file(path).await;
        }
    }
    audit(&state, &claims.username, "software.package.delete", &id).await;
    state.broadcast(json!({ "type": "deployments_changed" }));
    Ok(Json(json!({ "ok": true })))
}

// ---------------------------------------------------------------------------
// Deployment Jobs
// ---------------------------------------------------------------------------

pub async fn list_deployments(State(state): State<SharedState>) -> ApiResult<Value> {
    let rows = sqlx::query(
        "SELECT j.id, j.package_id, j.package_name, j.agent_id, j.status, j.output,
                j.created_by, j.created_at, j.updated_at,
                a.name AS agent_name, a.hostname AS agent_hostname
         FROM deployment_jobs j
         LEFT JOIN agents a ON a.id = j.agent_id
         ORDER BY j.created_at DESC
         LIMIT 100",
    )
    .fetch_all(&state.db)
    .await?;

    let jobs: Vec<Value> = rows
        .iter()
        .map(|r| {
            use sqlx::Row;
            json!({
                "id": r.get::<String, _>("id"),
                "package_id": r.get::<Option<String>, _>("package_id"),
                "package_name": r.get::<String, _>("package_name"),
                "agent_id": r.get::<Option<String>, _>("agent_id"),
                "agent_name": r.get::<Option<String>, _>("agent_name"),
                "agent_hostname": r.get::<Option<String>, _>("agent_hostname"),
                "status": r.get::<String, _>("status"),
                "output": r.get::<String, _>("output"),
                "created_by": r.get::<String, _>("created_by"),
                "created_at": r.get::<i64, _>("created_at"),
                "updated_at": r.get::<i64, _>("updated_at"),
            })
        })
        .collect();
    Ok(Json(json!({ "jobs": jobs })))
}

#[derive(Deserialize)]
pub struct DeployInput {
    pub package_id: String,
    pub agent_ids: Vec<String>,
}

pub async fn create_deployment(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Json(body): Json<DeployInput>,
) -> Result<impl IntoResponse, AppError> {
    require_operator(&claims)?;
    if body.agent_ids.is_empty() {
        return Err(AppError::bad("select at least one computer"));
    }
    let pkg: Option<(String, String)> =
        sqlx::query_as("SELECT name, version FROM software_packages WHERE id = $1")
            .bind(&body.package_id)
            .fetch_optional(&state.db)
            .await?;
    let Some((pkg_name, pkg_ver)) = pkg else {
        return Err(AppError::NotFound("software package not found".into()));
    };
    let label = format!("{pkg_name} v{pkg_ver}");
    let now = openendpoint_common::now_ms();

    let mut tx = state.db.begin().await?;
    let mut created = 0usize;
    for agent_id in body.agent_ids.iter().take(200) {
        let id = uuid::Uuid::new_v4().to_string();
        sqlx::query(
            "INSERT INTO deployment_jobs (id, package_id, package_name, agent_id, status, output, created_by, created_at, updated_at)
             VALUES ($1, $2, $3, $4, 'queued', 'Queued — awaiting agent deployment runner', $5, $6, $6)",
        )
        .bind(&id)
        .bind(&body.package_id)
        .bind(&label)
        .bind(agent_id)
        .bind(&claims.username)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        created += 1;
    }
    tx.commit().await?;

    audit(
        &state,
        &claims.username,
        "software.deploy",
        &format!("{label} -> {created} endpoints"),
    )
    .await;
    state.broadcast(json!({ "type": "deployments_changed" }));
    Ok((
        axum::http::StatusCode::CREATED,
        Json(json!({ "ok": true, "queued": created })),
    ))
}

pub async fn cancel_deployment(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<String>,
) -> Result<impl IntoResponse, AppError> {
    require_operator(&claims)?;
    let res = sqlx::query(
        "UPDATE deployment_jobs SET status = 'cancelled', updated_at = $1
         WHERE id = $2 AND status = 'queued'",
    )
    .bind(openendpoint_common::now_ms())
    .bind(&id)
    .execute(&state.db)
    .await?;
    if res.rows_affected() == 0 {
        return Err(AppError::bad("only queued jobs can be cancelled"));
    }
    audit(&state, &claims.username, "software.deploy.cancel", &id).await;
    state.broadcast(json!({ "type": "deployments_changed" }));
    Ok(Json(json!({ "ok": true })))
}

// ---------------------------------------------------------------------------
// Remote Portal Actions (PowerShell, Display Portal, Lock, Reboot)
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct ActionsQuery {
    pub agent_id: Option<String>,
    pub kind: Option<String>,
}

pub async fn list_actions(
    State(state): State<SharedState>,
    Query(q): Query<ActionsQuery>,
) -> ApiResult<Value> {
    let agent = q.agent_id.filter(|s| !s.trim().is_empty());
    let kind = q.kind.filter(|s| !s.trim().is_empty());
    let rows = sqlx::query(
        "SELECT r.id, r.agent_id, r.kind, r.status, r.detail, r.command, r.output, r.created_by, r.created_at,
                a.name AS agent_name, a.hostname AS agent_hostname
         FROM remote_actions r
         LEFT JOIN agents a ON a.id = r.agent_id
         WHERE ($1::text IS NULL OR r.agent_id = $1)
           AND ($2::text IS NULL OR r.kind = $2)
         ORDER BY r.created_at DESC
         LIMIT 60",
    )
    .bind(&agent)
    .bind(&kind)
    .fetch_all(&state.db)
    .await?;

    let actions: Vec<Value> = rows
        .iter()
        .map(|r| {
            use sqlx::Row;
            json!({
                "id": r.get::<String, _>("id"),
                "agent_id": r.get::<Option<String>, _>("agent_id"),
                "agent_name": r.get::<Option<String>, _>("agent_name"),
                "agent_hostname": r.get::<Option<String>, _>("agent_hostname"),
                "kind": r.get::<String, _>("kind"),
                "status": r.get::<String, _>("status"),
                "detail": r.get::<String, _>("detail"),
                "command": r.get::<String, _>("command"),
                "output": r.get::<String, _>("output"),
                "created_by": r.get::<String, _>("created_by"),
                "created_at": r.get::<i64, _>("created_at"),
            })
        })
        .collect();
    Ok(Json(json!({ "actions": actions })))
}

#[derive(Deserialize)]
pub struct RemoteActionInput {
    pub agent_id: String,
    pub kind: String,
    #[serde(default)]
    pub detail: String,
    #[serde(default)]
    pub command: String,
}

pub async fn create_action(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Json(body): Json<RemoteActionInput>,
) -> Result<impl IntoResponse, AppError> {
    require_operator(&claims)?;
    let kind = body.kind.trim().to_ascii_lowercase();
    if !VALID_ACTIONS.contains(&kind.as_str()) {
        return Err(AppError::bad("unsupported remote action"));
    }
    let id = uuid::Uuid::new_v4().to_string();
    let now = openendpoint_common::now_ms();
    let command: String = body.command.trim().chars().take(2000).collect();
    let detail = if !body.detail.trim().is_empty() {
        body.detail.trim().chars().take(500).collect()
    } else if !command.is_empty() {
        command.chars().take(180).collect()
    } else {
        "Queued — awaiting remote agent module".to_string()
    };

    sqlx::query(
        "INSERT INTO remote_actions (id, agent_id, kind, status, detail, command, output, created_by, created_at, updated_at)
         VALUES ($1, $2, $3, 'queued', $4, $5, '', $6, $7, $7)",
    )
    .bind(&id)
    .bind(&body.agent_id)
    .bind(&kind)
    .bind(&detail)
    .bind(&command)
    .bind(&claims.username)
    .bind(now)
    .execute(&state.db)
    .await?;

    audit(
        &state,
        &claims.username,
        &format!("remote.{kind}"),
        &format!("{} {}", body.agent_id, detail),
    )
    .await;
    state.broadcast(json!({
        "type": "remote_action",
        "id": id,
        "agent_id": body.agent_id,
        "kind": kind,
        "command": command,
    }));
    Ok((axum::http::StatusCode::CREATED, Json(json!({ "id": id }))))
}

#[derive(Deserialize)]
pub struct IsolateInput {
    pub agent_id: String,
    #[serde(default)]
    pub reason: String,
}

/// Queue a failsafe network isolation command: blocks all Internet/LAN traffic on the endpoint
/// while preserving the OpenEndpoint HTTPS/HTTP management channel so admins can inspect & restore.
pub async fn isolate_agent(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Json(body): Json<IsolateInput>,
) -> Result<impl IntoResponse, AppError> {
    require_operator(&claims)?;
    let agent: Option<(String,)> = sqlx::query_as("SELECT name FROM agents WHERE id = $1")
        .bind(&body.agent_id)
        .fetch_optional(&state.db)
        .await?;
    let Some((agent_name,)) = agent else {
        return Err(AppError::NotFound("endpoint not found".into()));
    };

    let reason = if body.reason.trim().is_empty() {
        "Suspected compromise — Internet blocked via Tool 4 failsafe".to_string()
    } else {
        body.reason.trim().chars().take(300).collect()
    };
    let id = uuid::Uuid::new_v4().to_string();
    let now = openendpoint_common::now_ms();
    sqlx::query(
        "INSERT INTO remote_actions (id, agent_id, kind, status, detail, command, output, created_by, created_at, updated_at)
         VALUES ($1, $2, 'isolate', 'queued', $3, '', '', $4, $5, $5)",
    )
    .bind(&id)
    .bind(&body.agent_id)
    .bind(&reason)
    .bind(&claims.username)
    .bind(now)
    .execute(&state.db)
    .await?;

    audit(
        &state,
        &claims.username,
        "remote.isolate",
        &format!("{agent_name}: {reason}"),
    )
    .await;
    state.broadcast(json!({
        "type": "remote_action",
        "id": id,
        "agent_id": body.agent_id,
        "kind": "isolate",
    }));
    Ok((axum::http::StatusCode::CREATED, Json(json!({ "id": id, "ok": true }))))
}

/// Queue a network restoration command to re-enable normal Internet/LAN traffic on an isolated endpoint.
pub async fn unisolate_agent(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Json(body): Json<IsolateInput>,
) -> Result<impl IntoResponse, AppError> {
    require_operator(&claims)?;
    let agent: Option<(String,)> = sqlx::query_as("SELECT name FROM agents WHERE id = $1")
        .bind(&body.agent_id)
        .fetch_optional(&state.db)
        .await?;
    let Some((agent_name,)) = agent else {
        return Err(AppError::NotFound("endpoint not found".into()));
    };

    let detail = if body.reason.trim().is_empty() {
        "Restore Internet access after incident check".to_string()
    } else {
        body.reason.trim().chars().take(300).collect()
    };
    let id = uuid::Uuid::new_v4().to_string();
    let now = openendpoint_common::now_ms();
    sqlx::query(
        "INSERT INTO remote_actions (id, agent_id, kind, status, detail, command, output, created_by, created_at, updated_at)
         VALUES ($1, $2, 'unisolate', 'queued', $3, '', '', $4, $5, $5)",
    )
    .bind(&id)
    .bind(&body.agent_id)
    .bind(&detail)
    .bind(&claims.username)
    .bind(now)
    .execute(&state.db)
    .await?;

    audit(&state, &claims.username, "remote.unisolate", &agent_name).await;
    state.broadcast(json!({
        "type": "remote_action",
        "id": id,
        "agent_id": body.agent_id,
        "kind": "unisolate",
    }));
    Ok((axum::http::StatusCode::CREATED, Json(json!({ "id": id, "ok": true }))))
}

// ---------------------------------------------------------------------------
// Emergency Full-Screen Take-Control Alert Broadcast
// ---------------------------------------------------------------------------

pub async fn list_emergencies(State(state): State<SharedState>) -> ApiResult<Value> {
    let rows = sqlx::query(
        "SELECT id, preset, title, message, severity, scope_type, scope_value, agent_ids,
                fullscreen, play_sound, lock_input, require_ack, status, ack_count, target_count,
                triggered_by, cleared_by, created_at, cleared_at
         FROM emergency_broadcasts
         ORDER BY created_at DESC
         LIMIT 50",
    )
    .fetch_all(&state.db)
    .await?;

    let broadcasts: Vec<Value> = rows
        .iter()
        .map(|r| {
            use sqlx::Row;
            json!({
                "id": r.get::<String, _>("id"),
                "preset": r.get::<String, _>("preset"),
                "title": r.get::<String, _>("title"),
                "message": r.get::<String, _>("message"),
                "severity": r.get::<String, _>("severity"),
                "scope_type": r.get::<String, _>("scope_type"),
                "scope_value": r.get::<String, _>("scope_value"),
                "agent_ids": r.get::<Value, _>("agent_ids"),
                "fullscreen": r.get::<bool, _>("fullscreen"),
                "play_sound": r.get::<bool, _>("play_sound"),
                "lock_input": r.get::<bool, _>("lock_input"),
                "require_ack": r.get::<bool, _>("require_ack"),
                "status": r.get::<String, _>("status"),
                "ack_count": r.get::<i32, _>("ack_count"),
                "target_count": r.get::<i32, _>("target_count"),
                "triggered_by": r.get::<String, _>("triggered_by"),
                "cleared_by": r.get::<Option<String>, _>("cleared_by"),
                "created_at": r.get::<i64, _>("created_at"),
                "cleared_at": r.get::<Option<i64>, _>("cleared_at"),
            })
        })
        .collect();
    Ok(Json(json!({ "broadcasts": broadcasts })))
}

#[derive(Deserialize)]
pub struct EmergencyInput {
    #[serde(default = "default_preset")]
    pub preset: String,
    pub title: String,
    pub message: String,
    #[serde(default = "default_emerg_sev")]
    pub severity: String,
    #[serde(default = "default_scope")]
    pub scope_type: String,
    #[serde(default)]
    pub scope_value: String,
    #[serde(default)]
    pub agent_ids: Vec<String>,
    #[serde(default = "default_true")]
    pub fullscreen: bool,
    #[serde(default = "default_true")]
    pub play_sound: bool,
    #[serde(default)]
    pub lock_input: bool,
    #[serde(default = "default_true")]
    pub require_ack: bool,
}

fn default_preset() -> String {
    "custom".into()
}
fn default_emerg_sev() -> String {
    "emergency".into()
}
fn default_scope() -> String {
    "all".into()
}
fn default_true() -> bool {
    true
}

pub async fn trigger_emergency(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Json(body): Json<EmergencyInput>,
) -> Result<impl IntoResponse, AppError> {
    require_admin(&claims)?;
    let title = body.title.trim();
    let message = body.message.trim();
    if title.is_empty() || message.is_empty() {
        return Err(AppError::bad("emergency title and message are required"));
    }

    let scope_type = match body.scope_type.trim().to_ascii_lowercase().as_str() {
        "organization" => "organization",
        "location" => "location",
        "department" => "department",
        "agents" => "agents",
        _ => "all",
    };
    let scope_value = body.scope_value.trim().to_string();

    // Calculate target computer count
    let target_count: i32 = match scope_type {
        "all" => {
            let (n,): (i64,) =
                sqlx::query_as("SELECT COUNT(*) FROM agents WHERE disabled = FALSE")
                    .fetch_one(&state.db)
                    .await?;
            n as i32
        }
        "organization" => {
            let (n,): (i64,) = sqlx::query_as(
                "SELECT COUNT(*) FROM agents WHERE disabled = FALSE AND organization = $1",
            )
            .bind(&scope_value)
            .fetch_one(&state.db)
            .await?;
            n as i32
        }
        "location" => {
            let (n,): (i64,) = sqlx::query_as(
                "SELECT COUNT(*) FROM agents WHERE disabled = FALSE AND location = $1",
            )
            .bind(&scope_value)
            .fetch_one(&state.db)
            .await?;
            n as i32
        }
        "department" => {
            let (n,): (i64,) = sqlx::query_as(
                "SELECT COUNT(*) FROM agents WHERE disabled = FALSE AND department = $1",
            )
            .bind(&scope_value)
            .fetch_one(&state.db)
            .await?;
            n as i32
        }
        "agents" => body.agent_ids.len() as i32,
        _ => 0,
    };

    let id = uuid::Uuid::new_v4().to_string();
    let now = openendpoint_common::now_ms();
    sqlx::query(
        "INSERT INTO emergency_broadcasts
         (id, preset, title, message, severity, scope_type, scope_value, agent_ids,
          fullscreen, play_sound, lock_input, require_ack, status, ack_count, target_count,
          triggered_by, created_at)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,'active',0,$13,$14,$15)",
    )
    .bind(&id)
    .bind(body.preset.trim())
    .bind(title)
    .bind(message)
    .bind(body.severity.trim())
    .bind(scope_type)
    .bind(&scope_value)
    .bind(json!(body.agent_ids))
    .bind(body.fullscreen)
    .bind(body.play_sound)
    .bind(body.lock_input)
    .bind(body.require_ack)
    .bind(target_count)
    .bind(&claims.username)
    .bind(now)
    .execute(&state.db)
    .await?;

    audit(
        &state,
        &claims.username,
        "emergency.broadcast",
        &format!("{title} (scope: {scope_type} {scope_value}, targets: {target_count})"),
    )
    .await;

    state.broadcast(json!({
        "type": "emergency_broadcast",
        "id": id,
        "title": title,
        "message": message,
        "scope_type": scope_type,
        "scope_value": scope_value,
        "target_count": target_count,
        "triggered_by": claims.username,
    }));

    // Also mirror emergency broadcast to Telegram if enabled
    let tg_text = format!(
        "🔴 EMERGENCY SCREEN BROADCAST TRIGGERED\n{}\n{}\nScope: {} {}\nTriggered by: {}",
        title,
        message,
        scope_type,
        if scope_value.is_empty() {
            "(all endpoints)"
        } else {
            &scope_value
        },
        claims.username
    );
    let st = state.clone();
    tokio::spawn(async move {
        let _ = send_telegram_text(&st, &tg_text).await;
    });

    Ok((
        axum::http::StatusCode::CREATED,
        Json(json!({ "id": id, "target_count": target_count })),
    ))
}

pub async fn clear_emergency(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<String>,
) -> ApiResult<Value> {
    require_admin(&claims)?;
    let now = openendpoint_common::now_ms();
    let res = sqlx::query(
        "UPDATE emergency_broadcasts
         SET status = 'cleared', cleared_by = $1, cleared_at = $2
         WHERE id = $3 AND status = 'active'",
    )
    .bind(&claims.username)
    .bind(now)
    .bind(&id)
    .execute(&state.db)
    .await?;
    if res.rows_affected() == 0 {
        return Err(AppError::bad("broadcast is already cleared or not found"));
    }

    audit(&state, &claims.username, "emergency.all_clear", &id).await;
    state.broadcast(json!({
        "type": "emergency_cleared",
        "id": id,
        "cleared_by": claims.username,
    }));

    let tg_text = format!(
        "🟢 EMERGENCY ALL CLEAR\nScreen takeover broadcast ended by {}. Endpoints released.",
        claims.username
    );
    let st = state.clone();
    tokio::spawn(async move {
        let _ = send_telegram_text(&st, &tg_text).await;
    });

    Ok(Json(json!({ "ok": true })))
}

// ---------------------------------------------------------------------------
// Installed Software Inventory & Silent Remote Uninstall (Phase 5.3)
// ---------------------------------------------------------------------------

pub async fn get_installed_software(
    State(state): State<SharedState>,
    Path(agent_id): Path<String>,
) -> ApiResult<Value> {
    use sqlx::Row;
    let row = sqlx::query(
        "SELECT id, name, hostname, os, installed_software, software_scanned_at
         FROM agents WHERE id = $1",
    )
    .bind(&agent_id)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| AppError::NotFound("endpoint not found".into()))?;

    let software: Value = row.get("installed_software");
    let count = software.as_array().map(|a| a.len()).unwrap_or(0);
    let scan_interval_mins = crate::state::get_u64(&state, "software_scan_interval_mins", 360).await;

    Ok(Json(json!({
        "agent_id": row.get::<String, _>("id"),
        "name": row.get::<String, _>("name"),
        "hostname": row.get::<String, _>("hostname"),
        "os": row.get::<String, _>("os"),
        "software": software,
        "count": count,
        "scanned_at": row.get::<Option<i64>, _>("software_scanned_at"),
        "scan_interval_mins": scan_interval_mins,
    })))
}

pub async fn trigger_software_scan(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Path(agent_id): Path<String>,
) -> Result<impl IntoResponse, AppError> {
    require_operator(&claims)?;
    let exists: Option<(String,)> = sqlx::query_as("SELECT name FROM agents WHERE id = $1")
        .bind(&agent_id)
        .fetch_optional(&state.db)
        .await?;
    let Some((agent_name,)) = exists else {
        return Err(AppError::NotFound("endpoint not found".into()));
    };

    let id = uuid::Uuid::new_v4().to_string();
    let now = openendpoint_common::now_ms();
    sqlx::query(
        "INSERT INTO remote_actions (id, agent_id, kind, status, detail, command, output, created_by, created_at, updated_at)
         VALUES ($1, $2, 'scan_software', 'queued', 'On-demand installed software scan', '', '', $3, $4, $4)",
    )
    .bind(&id)
    .bind(&agent_id)
    .bind(&claims.username)
    .bind(now)
    .execute(&state.db)
    .await?;

    audit(&state, &claims.username, "remote.scan_software", &agent_name).await;
    state.broadcast(json!({ "type": "remote_action", "id": id, "agent_id": agent_id, "kind": "scan_software" }));
    Ok(Json(json!({ "ok": true, "action_id": id })))
}

#[derive(Deserialize)]
pub struct UninstallSoftwareInput {
    pub name: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub uninstall_cmd: String,
    #[serde(default)]
    pub product_code: String,
}

pub async fn uninstall_software(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Path(agent_id): Path<String>,
    Json(body): Json<UninstallSoftwareInput>,
) -> Result<impl IntoResponse, AppError> {
    require_operator(&claims)?;
    let name = body.name.trim();
    if name.is_empty() || name.len() > 240 {
        return Err(AppError::bad("software name is required"));
    }
    let low_name = name.to_ascii_lowercase();
    let low_cmd = body.uninstall_cmd.to_ascii_lowercase();
    if low_name.contains("openendpoint") || low_cmd.contains("openendpoint") {
        return Err(AppError::bad(
            "OpenEndpoint Agent cannot be removed here; use Trash -> Delete Forever instead",
        ));
    }
    if body.uninstall_cmd.trim().is_empty() && body.product_code.trim().is_empty() {
        return Err(AppError::bad("missing uninstall command or product code"));
    }

    let exists: Option<(String,)> = sqlx::query_as("SELECT name FROM agents WHERE id = $1")
        .bind(&agent_id)
        .fetch_optional(&state.db)
        .await?;
    let Some((agent_name,)) = exists else {
        return Err(AppError::NotFound("endpoint not found".into()));
    };

    let cmd_json = json!({
        "name": name,
        "source": body.source.trim(),
        "uninstall_cmd": body.uninstall_cmd.trim(),
        "product_code": body.product_code.trim(),
    })
    .to_string();

    let id = uuid::Uuid::new_v4().to_string();
    let now = openendpoint_common::now_ms();
    let detail = format!("Silent uninstall: {name}");
    sqlx::query(
        "INSERT INTO remote_actions (id, agent_id, kind, status, detail, command, output, created_by, created_at, updated_at)
         VALUES ($1, $2, 'uninstall_software', 'queued', $3, $4, '', $5, $6, $6)",
    )
    .bind(&id)
    .bind(&agent_id)
    .bind(&detail)
    .bind(&cmd_json)
    .bind(&claims.username)
    .bind(now)
    .execute(&state.db)
    .await?;

    audit(
        &state,
        &claims.username,
        "remote.uninstall_software",
        &format!("{agent_name}: {name}"),
    )
    .await;
    state.broadcast(json!({
        "type": "remote_action",
        "id": id,
        "agent_id": agent_id,
        "kind": "uninstall_software",
    }));
    Ok(Json(json!({ "ok": true, "action_id": id })))
}

// ---------------------------------------------------------------------------
// Unified Task Notifications Center (Phase 5.4)
// Aggregates Software Deployments, Silent Uninstalls, Remote Actions & Updates
// ---------------------------------------------------------------------------

fn normalize_task_status(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "queued" | "pending" => "pending",
        "running" | "in_progress" | "progress" => "progress",
        "succeeded" | "completed" | "done" | "ok" => "done",
        "failed" | "error" => "failed",
        "cancelled" | "canceled" => "cancelled",
        _ => "pending",
    }
}

fn action_category_and_label(kind: &str) -> (&'static str, &'static str) {
    match kind {
        "uninstall_software" => ("uninstall", "Silent Uninstall"),
        "scan_software" => ("scan", "Software Scan"),
        "quick_fix" => ("quick_fix", "Quick Fix"),
        "isolate" => ("security", "Block Internet"),
        "unisolate" => ("security", "Restore Internet"),
        "powershell" => ("remote", "Remote PowerShell"),
        "shell" => ("remote", "Remote SSH"),
        "display_portal" => ("remote", "Display Portal"),
        "reboot" => ("remote", "Reboot"),
        "lock" => ("remote", "Lock Screen"),
        _ => ("remote", "Remote Task"),
    }
}

pub async fn tasks_summary(State(state): State<SharedState>) -> ApiResult<Value> {
    let (dep_pending, dep_progress, dep_done, dep_failed): (i64, i64, i64, i64) = sqlx::query_as(
        "SELECT
            COUNT(*) FILTER (WHERE status = 'queued'),
            COUNT(*) FILTER (WHERE status = 'running'),
            COUNT(*) FILTER (WHERE status IN ('succeeded', 'completed', 'done')),
            COUNT(*) FILTER (WHERE status IN ('failed', 'error'))
         FROM deployment_jobs",
    )
    .fetch_one(&state.db)
    .await?;

    let (act_pending, act_progress, act_done, act_failed): (i64, i64, i64, i64) = sqlx::query_as(
        "SELECT
            COUNT(*) FILTER (WHERE status = 'queued'),
            COUNT(*) FILTER (WHERE status = 'running'),
            COUNT(*) FILTER (WHERE status IN ('succeeded', 'completed', 'done')),
            COUNT(*) FILTER (WHERE status IN ('failed', 'error'))
         FROM remote_actions",
    )
    .fetch_one(&state.db)
    .await?;

    let (upd_pending,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM agents WHERE pending_update = TRUE AND trashed_at IS NULL AND disposed_at IS NULL",
    )
    .fetch_one(&state.db)
    .await?;

    let pending = dep_pending + act_pending + upd_pending;
    let progress = dep_progress + act_progress;
    let done = dep_done + act_done;
    let failed = dep_failed + act_failed;
    let active = pending + progress;

    Ok(Json(json!({
        "pending": pending,
        "progress": progress,
        "done": done,
        "failed": failed,
        "active": active,
    })))
}

#[derive(Deserialize)]
pub struct TasksQuery {
    pub status: Option<String>,
    pub category: Option<String>,
    pub limit: Option<i64>,
}

pub async fn list_tasks(
    State(state): State<SharedState>,
    Query(q): Query<TasksQuery>,
) -> ApiResult<Value> {
    use sqlx::Row;
    let now = openendpoint_common::now_ms();
    let interval_secs = crate::state::get_u64(&state, "agent_interval_secs", 10).await;
    let online_window_ms = ((interval_secs.max(10) * 3).max(45) * 1000) as i64;
    let limit = q.limit.unwrap_or(150).clamp(10, 400) as usize;

    let dep_rows = sqlx::query(
        "SELECT j.id, j.package_id, j.package_name, j.agent_id, j.status, j.output,
                j.created_by, j.created_at, j.updated_at,
                a.name AS agent_name, a.hostname AS agent_hostname, a.os AS agent_os,
                a.last_seen AS agent_last_seen, a.disabled AS agent_disabled,
                (p.id IS NOT NULL) AS package_exists
         FROM deployment_jobs j
         LEFT JOIN agents a ON a.id = j.agent_id
         LEFT JOIN software_packages p ON p.id = j.package_id
         ORDER BY j.updated_at DESC
         LIMIT 200",
    )
    .fetch_all(&state.db)
    .await?;

    let act_rows = sqlx::query(
        "SELECT r.id, r.agent_id, r.kind, r.status, r.detail, r.command, r.output,
                r.created_by, r.created_at, r.updated_at,
                a.name AS agent_name, a.hostname AS agent_hostname, a.os AS agent_os,
                a.last_seen AS agent_last_seen, a.disabled AS agent_disabled
         FROM remote_actions r
         LEFT JOIN agents a ON a.id = r.agent_id
         ORDER BY r.updated_at DESC
         LIMIT 200",
    )
    .fetch_all(&state.db)
    .await?;

    let upd_rows = sqlx::query(
        "SELECT id, name, hostname, os, version, last_seen, disabled
         FROM agents
         WHERE pending_update = TRUE AND trashed_at IS NULL AND disposed_at IS NULL
         ORDER BY LOWER(name)",
    )
    .fetch_all(&state.db)
    .await?;

    let mut all_tasks: Vec<Value> = Vec::with_capacity(dep_rows.len() + act_rows.len() + upd_rows.len());

    for r in dep_rows {
        let raw_status: String = r.get("status");
        let status = normalize_task_status(&raw_status);
        let last_seen: Option<i64> = r.get("agent_last_seen");
        let disabled: bool = r.get::<Option<bool>, _>("agent_disabled").unwrap_or(false);
        let agent_online = !disabled && last_seen.map(|ts| now - ts < online_window_ms).unwrap_or(false);
        let package_exists: bool = r.get("package_exists");
        let pkg_name: String = r.get("package_name");
        let output: String = r.get("output");
        all_tasks.push(json!({
            "id": r.get::<String, _>("id"),
            "source": "deployment",
            "category": "deploy",
            "kind_label": "Software Deploy",
            "title": pkg_name,
            "detail": if status == "pending" && !agent_online {
                "Waiting for offline endpoint to check in".to_string()
            } else {
                "Silent background software deployment".to_string()
            },
            "status": status,
            "raw_status": raw_status,
            "agent_id": r.get::<Option<String>, _>("agent_id"),
            "agent_name": r.get::<Option<String>, _>("agent_name"),
            "agent_hostname": r.get::<Option<String>, _>("agent_hostname"),
            "agent_os": r.get::<Option<String>, _>("agent_os"),
            "agent_online": agent_online,
            "output": output,
            "created_by": r.get::<String, _>("created_by"),
            "created_at": r.get::<i64, _>("created_at"),
            "updated_at": r.get::<i64, _>("updated_at"),
            "can_retry": (status == "failed" || status == "cancelled") && package_exists,
            "can_cancel": status == "pending",
        }));
    }

    for r in act_rows {
        let kind: String = r.get("kind");
        let raw_status: String = r.get("status");
        let status = normalize_task_status(&raw_status);
        let (category, kind_label) = action_category_and_label(&kind);
        let detail: String = r.get("detail");
        let command: String = r.get("command");
        let output: String = r.get("output");
        let last_seen: Option<i64> = r.get("agent_last_seen");
        let disabled: bool = r.get::<Option<bool>, _>("agent_disabled").unwrap_or(false);
        let agent_online = !disabled && last_seen.map(|ts| now - ts < online_window_ms).unwrap_or(false);
        let title = if !detail.trim().is_empty() {
            detail.clone()
        } else if !command.trim().is_empty() {
            command.clone()
        } else {
            kind_label.to_string()
        };
        all_tasks.push(json!({
            "id": r.get::<String, _>("id"),
            "source": "remote_action",
            "category": category,
            "kind_label": kind_label,
            "kind": kind,
            "title": title,
            "detail": if status == "pending" && !agent_online {
                "Waiting for offline endpoint to check in".to_string()
            } else {
                command.clone()
            },
            "status": status,
            "raw_status": raw_status,
            "agent_id": r.get::<Option<String>, _>("agent_id"),
            "agent_name": r.get::<Option<String>, _>("agent_name"),
            "agent_hostname": r.get::<Option<String>, _>("agent_hostname"),
            "agent_os": r.get::<Option<String>, _>("agent_os"),
            "agent_online": agent_online,
            "output": output,
            "created_by": r.get::<String, _>("created_by"),
            "created_at": r.get::<i64, _>("created_at"),
            "updated_at": r.get::<i64, _>("updated_at"),
            "can_retry": status == "failed" || status == "cancelled",
            "can_cancel": status == "pending",
        }));
    }

    for r in upd_rows {
        let agent_id: String = r.get("id");
        let name: String = r.get("name");
        let hostname: String = r.get("hostname");
        let os: String = r.get("os");
        let version: String = r.get("version");
        let last_seen: Option<i64> = r.get("last_seen");
        let disabled: bool = r.get("disabled");
        let agent_online = !disabled && last_seen.map(|ts| now - ts < online_window_ms).unwrap_or(false);
        all_tasks.push(json!({
            "id": agent_id,
            "source": "agent_update",
            "category": "update",
            "kind_label": "Agent Update",
            "title": format!("Silent agent update (current v{version})"),
            "detail": if agent_online {
                "Queued — installing on next agent check-in".to_string()
            } else {
                "Waiting for offline endpoint to check in".to_string()
            },
            "status": "pending",
            "raw_status": "queued",
            "agent_id": agent_id,
            "agent_name": name,
            "agent_hostname": hostname,
            "agent_os": os,
            "agent_online": agent_online,
            "output": "",
            "created_by": "system",
            "created_at": last_seen.unwrap_or(now),
            "updated_at": now,
            "can_retry": false,
            "can_cancel": true,
        }));
    }

    // Compute unfiltered counts across the fleet task list
    let mut pending = 0usize;
    let mut progress = 0usize;
    let mut done = 0usize;
    let mut failed = 0usize;
    let mut cancelled = 0usize;
    for t in &all_tasks {
        match t["status"].as_str().unwrap_or("") {
            "pending" => pending += 1,
            "progress" => progress += 1,
            "done" => done += 1,
            "failed" => failed += 1,
            "cancelled" => cancelled += 1,
            _ => {}
        }
    }

    // Sort active tasks (progress, pending) first by recency, then finished tasks by updated_at DESC
    all_tasks.sort_by(|a, b| {
        let rank = |s: &str| match s {
            "progress" => 0,
            "pending" => 1,
            "failed" => 2,
            _ => 3,
        };
        let ra = rank(a["status"].as_str().unwrap_or(""));
        let rb = rank(b["status"].as_str().unwrap_or(""));
        let ta = a["updated_at"].as_i64().unwrap_or(0);
        let tb = b["updated_at"].as_i64().unwrap_or(0);
        ra.cmp(&rb).then_with(|| tb.cmp(&ta))
    });

    let status_filter = q
        .status
        .as_deref()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty() && s != "all");
    let cat_filter = q
        .category
        .as_deref()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty() && s != "all");

    let filtered: Vec<Value> = all_tasks
        .into_iter()
        .filter(|t| {
            let s_ok = status_filter
                .as_deref()
                .map(|sf| t["status"].as_str() == Some(sf))
                .unwrap_or(true);
            let c_ok = cat_filter
                .as_deref()
                .map(|cf| t["category"].as_str() == Some(cf))
                .unwrap_or(true);
            s_ok && c_ok
        })
        .take(limit)
        .collect();

    Ok(Json(json!({
        "counts": {
            "pending": pending,
            "progress": progress,
            "done": done,
            "failed": failed,
            "cancelled": cancelled,
            "active": pending + progress,
            "total": pending + progress + done + failed + cancelled,
        },
        "tasks": filtered,
    })))
}

#[derive(Deserialize)]
pub struct TaskActionInput {
    pub source: String,
    pub id: String,
}

pub async fn retry_task(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Json(body): Json<TaskActionInput>,
) -> Result<impl IntoResponse, AppError> {
    require_operator(&claims)?;
    let now = openendpoint_common::now_ms();
    let msg = format!("Retried by {} — queued for agent", claims.username);
    match body.source.trim() {
        "deployment" => {
            let row: Option<(Option<String>, String)> = sqlx::query_as(
                "SELECT j.package_id, j.package_name
                 FROM deployment_jobs j
                 JOIN software_packages p ON p.id = j.package_id
                 WHERE j.id = $1 AND j.status IN ('failed', 'error', 'cancelled')",
            )
            .bind(&body.id)
            .fetch_optional(&state.db)
            .await?;
            let Some((_, pkg_name)) = row else {
                return Err(AppError::bad(
                    "only failed or cancelled deployments whose package still exists can be retried",
                ));
            };
            sqlx::query(
                "UPDATE deployment_jobs
                 SET status = 'queued', output = $1, updated_at = $2
                 WHERE id = $3",
            )
            .bind(&msg)
            .bind(now)
            .bind(&body.id)
            .execute(&state.db)
            .await?;
            audit(&state, &claims.username, "task.retry.deployment", &pkg_name).await;
            state.broadcast(json!({ "type": "deployments_changed" }));
        }
        "remote_action" => {
            let row: Option<(String, String)> = sqlx::query_as(
                "UPDATE remote_actions
                 SET status = 'queued', output = $1, updated_at = $2
                 WHERE id = $3 AND status IN ('failed', 'error', 'cancelled')
                 RETURNING kind, detail",
            )
            .bind(&msg)
            .bind(now)
            .bind(&body.id)
            .fetch_optional(&state.db)
            .await?;
            let Some((kind, detail)) = row else {
                return Err(AppError::bad("only failed or cancelled tasks can be retried"));
            };
            audit(
                &state,
                &claims.username,
                "task.retry.remote",
                &format!("{kind}: {detail}"),
            )
            .await;
            state.broadcast(json!({ "type": "remote_action", "id": body.id, "kind": kind }));
        }
        _ => return Err(AppError::bad("unsupported task source for retry")),
    }
    Ok(Json(json!({ "ok": true })))
}

pub async fn retry_all_failed_tasks(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
) -> Result<impl IntoResponse, AppError> {
    require_operator(&claims)?;
    let now = openendpoint_common::now_ms();
    let msg = format!("Retried by {} — queued for agent", claims.username);

    let dep_res = sqlx::query(
        "UPDATE deployment_jobs j
         SET status = 'queued', output = $1, updated_at = $2
         FROM software_packages p
         WHERE j.package_id = p.id AND j.status IN ('failed', 'error')",
    )
    .bind(&msg)
    .bind(now)
    .execute(&state.db)
    .await?;

    let act_res = sqlx::query(
        "UPDATE remote_actions
         SET status = 'queued', output = $1, updated_at = $2
         WHERE status IN ('failed', 'error')",
    )
    .bind(&msg)
    .bind(now)
    .execute(&state.db)
    .await?;

    let total = dep_res.rows_affected() + act_res.rows_affected();
    audit(
        &state,
        &claims.username,
        "task.retry_all_failed",
        &format!("{total} tasks re-queued"),
    )
    .await;
    state.broadcast(json!({ "type": "deployments_changed" }));
    state.broadcast(json!({ "type": "remote_action" }));
    Ok(Json(json!({ "ok": true, "retried": total })))
}

pub async fn cancel_task(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Json(body): Json<TaskActionInput>,
) -> Result<impl IntoResponse, AppError> {
    require_operator(&claims)?;
    let now = openendpoint_common::now_ms();
    match body.source.trim() {
        "deployment" => {
            let res = sqlx::query(
                "UPDATE deployment_jobs
                 SET status = 'cancelled', output = 'Cancelled by operator', updated_at = $1
                 WHERE id = $2 AND status = 'queued'",
            )
            .bind(now)
            .bind(&body.id)
            .execute(&state.db)
            .await?;
            if res.rows_affected() == 0 {
                return Err(AppError::bad("only pending deployments can be cancelled"));
            }
            audit(&state, &claims.username, "task.cancel.deployment", &body.id).await;
            state.broadcast(json!({ "type": "deployments_changed" }));
        }
        "remote_action" => {
            let res = sqlx::query(
                "UPDATE remote_actions
                 SET status = 'cancelled', output = 'Cancelled by operator', updated_at = $1
                 WHERE id = $2 AND status = 'queued'",
            )
            .bind(now)
            .bind(&body.id)
            .execute(&state.db)
            .await?;
            if res.rows_affected() == 0 {
                return Err(AppError::bad("only pending tasks can be cancelled"));
            }
            audit(&state, &claims.username, "task.cancel.remote", &body.id).await;
            state.broadcast(json!({ "type": "remote_action", "id": body.id }));
        }
        "agent_update" => {
            let res = sqlx::query(
                "UPDATE agents SET pending_update = FALSE WHERE id = $1 AND pending_update = TRUE",
            )
            .bind(&body.id)
            .execute(&state.db)
            .await?;
            if res.rows_affected() == 0 {
                return Err(AppError::bad("no pending update for this endpoint"));
            }
            audit(&state, &claims.username, "task.cancel.agent_update", &body.id).await;
            state.broadcast(json!({ "type": "agent_updated", "agent_id": body.id }));
        }
        _ => return Err(AppError::bad("unsupported task source")),
    }
    Ok(Json(json!({ "ok": true })))
}
