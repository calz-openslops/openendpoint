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
