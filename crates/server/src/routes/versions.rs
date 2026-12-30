use crate::auth::{require_admin, Claims};
use crate::error::{ApiResult, AppError};
use crate::routes::agents::audit;
use crate::state::SharedState;
use axum::extract::{Multipart, Path, State};
use axum::response::IntoResponse;
use axum::{Extension, Json};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

pub async fn list_versions(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
) -> ApiResult<Value> {
    require_admin(&claims)?;
    let rows = sqlx::query(
        "SELECT id, version, platform, arch, filename, sha256, size, notes, is_latest, created_at
         FROM agent_versions ORDER BY created_at DESC",
    )
    .fetch_all(&state.db)
    .await?;
    let versions: Vec<Value> = rows
        .iter()
        .map(|r| {
            use sqlx::Row;
            json!({
                "id": r.get::<String, _>("id"),
                "version": r.get::<String, _>("version"),
                "platform": r.get::<String, _>("platform"),
                "arch": r.get::<String, _>("arch"),
                "filename": r.get::<String, _>("filename"),
                "sha256": r.get::<String, _>("sha256"),
                "size": r.get::<i64, _>("size"),
                "notes": r.get::<String, _>("notes"),
                "is_latest": r.get::<bool, _>("is_latest"),
                "created_at": r.get::<i64, _>("created_at"),
            })
        })
        .collect();
    Ok(Json(json!({"versions": versions})))
}

pub async fn upload_version(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    mut multipart: Multipart,
) -> Result<impl IntoResponse, AppError> {
    require_admin(&claims)?;
    let mut version = String::new();
    let mut platform = String::new();
    let mut arch = "x86_64".to_string();
    let mut notes = String::new();
    let mut is_latest = true;
    let mut file_name = String::new();
    let mut bytes: Option<Vec<u8>> = None;

    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| AppError::bad(format!("invalid upload: {e}")))?
    {
        let name = field.name().unwrap_or("").to_string();
        match name.as_str() {
            "file" => {
                file_name = field.file_name().unwrap_or("agent.bin").to_string();
                let data = field
                    .bytes()
                    .await
                    .map_err(|e| AppError::bad(e.to_string()))?;
                if data.len() > 120 * 1024 * 1024 {
                    return Err(AppError::bad("agent binary exceeds 120 MB limit"));
                }
                bytes = Some(data.to_vec());
            }
            "version" => version = field.text().await.unwrap_or_default(),
            "platform" => platform = field.text().await.unwrap_or_default(),
            "arch" => arch = field.text().await.unwrap_or_default(),
            "notes" => notes = field.text().await.unwrap_or_default(),
            "is_latest" => {
                let t = field.text().await.unwrap_or_default();
                is_latest = !matches!(t.as_str(), "false" | "0" | "off");
            }
            _ => {
                let _ = field.bytes().await;
            }
        }
    }

    let version = version.trim().trim_start_matches('v').to_string();
    semver::Version::parse(&version)
        .map_err(|_| AppError::bad("version must be valid semver, e.g. 1.4.0"))?;
    let platform = platform.trim().to_ascii_lowercase();
    if !matches!(platform.as_str(), "linux" | "windows") {
        return Err(AppError::bad("platform must be linux or windows"));
    }
    let arch = arch.trim().to_ascii_lowercase();
    if arch.is_empty()
        || arch.len() > 24
        || !arch.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return Err(AppError::bad("invalid architecture"));
    }
    let data = bytes.ok_or_else(|| AppError::bad("agent binary file is required"))?;
    let ext = if platform == "windows" { ".exe" } else { "" };
    let filename = format!("openendpoint-agent-{platform}-{arch}-{version}{ext}");
    let dir = state.data_dir.join("agents");
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(AppError::internal)?;
    let path = dir.join(&filename);
    tokio::fs::write(&path, &data)
        .await
        .map_err(AppError::internal)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755));
    }
    let sha256 = hex::encode(Sha256::digest(&data));
    let id = uuid::Uuid::new_v4().to_string();
    let now = openendpoint_common::now_ms();

    let mut tx = state.db.begin().await?;
    if is_latest {
        sqlx::query(
            "UPDATE agent_versions SET is_latest = FALSE WHERE platform = $1 AND arch = $2",
        )
        .bind(&platform)
        .bind(&arch)
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query(
        "INSERT INTO agent_versions (id, version, platform, arch, filename, path, sha256, size, notes, is_latest, created_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
    )
    .bind(&id)
    .bind(&version)
    .bind(&platform)
    .bind(&arch)
    .bind(&filename)
    .bind(path.to_string_lossy().to_string())
    .bind(&sha256)
    .bind(data.len() as i64)
    .bind(&notes)
    .bind(is_latest)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    audit(
        &state,
        &claims.username,
        "version.upload",
        &format!("{filename} {}", &sha256[..12]),
    )
    .await;
    state.broadcast(json!({"type": "versions_changed"}));
    tracing::info!(
        %filename,
        size = data.len(),
        "agent build uploaded, original name {file_name}"
    );

    Ok(Json(json!({
        "ok": true,
        "id": id,
        "filename": filename,
        "sha256": sha256,
        "size": data.len(),
        "is_latest": is_latest,
    })))
}

pub async fn delete_version(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<String>,
) -> Result<impl IntoResponse, AppError> {
    require_admin(&claims)?;
    let row: Option<(String,)> =
        sqlx::query_as("SELECT path FROM agent_versions WHERE id = $1")
            .bind(&id)
            .fetch_optional(&state.db)
            .await?;
    let Some((path,)) = row else {
        return Err(AppError::NotFound("version not found".into()));
    };
    let _ = tokio::fs::remove_file(&path).await;
    sqlx::query("DELETE FROM agent_versions WHERE id = $1")
        .bind(&id)
        .execute(&state.db)
        .await?;
    audit(&state, &claims.username, "version.delete", &id).await;
    state.broadcast(json!({"type": "versions_changed"}));
    Ok(Json(json!({"ok": true})))
}

/// One-click sync of the latest Windows & Linux agent binaries from GitHub Releases.
pub async fn sync_github_release(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
) -> ApiResult<Value> {
    require_admin(&claims)?;

    let repo = std::env::var("OPENENDPOINT_GITHUB_REPO")
        .unwrap_or_else(|_| "calz-openslops/openendpoint".to_string());
    let url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let res = state
        .http
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .timeout(std::time::Duration::from_secs(20))
        .send()
        .await
        .map_err(|e| AppError::bad(format!("GitHub API request failed: {e}")))?;

    if !res.status().is_success() {
        return Err(AppError::bad(format!(
            "GitHub Releases returned HTTP {}",
            res.status()
        )));
    }

    let release: Value = res
        .json()
        .await
        .map_err(|e| AppError::bad(format!("invalid GitHub release JSON: {e}")))?;

    let tag = release
        .get("tag_name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    let version = tag.trim_start_matches('v').to_string();
    if semver::Version::parse(&version).is_err() {
        return Err(AppError::bad(format!("unexpected release tag '{tag}'")));
    }

    let assets = release
        .get("assets")
        .and_then(|v| v.as_array())
        .ok_or_else(|| AppError::bad("GitHub release contains no downloadable assets"))?;

    let dir = state.data_dir.join("agents");
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(AppError::internal)?;

    let targets = [
        ("openendpoint-agent-linux-x86_64", "linux", "x86_64", ""),
        (
            "openendpoint-agent-windows-x86_64.exe",
            "windows",
            "x86_64",
            ".exe",
        ),
    ];

    let mut synced = Vec::new();
    let now = openendpoint_common::now_ms();

    for (asset_name, platform, arch, ext) in targets {
        let Some(dl_url) = assets.iter().find_map(|a| {
            let name = a.get("name")?.as_str()?;
            if name == asset_name {
                a.get("browser_download_url")?.as_str().map(String::from)
            } else {
                None
            }
        }) else {
            continue;
        };

        let resp = state
            .http
            .get(&dl_url)
            .timeout(std::time::Duration::from_secs(90))
            .send()
            .await
            .map_err(|e| AppError::bad(format!("failed downloading {asset_name}: {e}")))?;
        if !resp.status().is_success() {
            continue;
        }
        let data = resp
            .bytes()
            .await
            .map_err(|e| AppError::bad(format!("failed reading {asset_name}: {e}")))?;
        let sha256 = hex::encode(Sha256::digest(&data));
        let filename = format!("openendpoint-agent-{platform}-{arch}-{version}{ext}");
        let path = dir.join(&filename);
        tokio::fs::write(&path, &data)
            .await
            .map_err(AppError::internal)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755));
        }

        let mut tx = state.db.begin().await?;
        sqlx::query(
            "UPDATE agent_versions SET is_latest = FALSE WHERE platform = $1 AND arch = $2",
        )
        .bind(platform)
        .bind(arch)
        .execute(&mut *tx)
        .await?;

        let existing: Option<(String,)> = sqlx::query_as(
            "SELECT id FROM agent_versions WHERE filename = $1 AND platform = $2 AND arch = $3",
        )
        .bind(&filename)
        .bind(platform)
        .bind(arch)
        .fetch_optional(&mut *tx)
        .await?;

        if let Some((eid,)) = existing {
            sqlx::query(
                "UPDATE agent_versions
                 SET version = $1, path = $2, sha256 = $3, size = $4, notes = $5, is_latest = TRUE, created_at = $6
                 WHERE id = $7",
            )
            .bind(&version)
            .bind(path.to_string_lossy().to_string())
            .bind(&sha256)
            .bind(data.len() as i64)
            .bind(format!("Synced from GitHub Release {tag}"))
            .bind(now)
            .bind(&eid)
            .execute(&mut *tx)
            .await?;
        } else {
            let id = uuid::Uuid::new_v4().to_string();
            sqlx::query(
                "INSERT INTO agent_versions (id, version, platform, arch, filename, path, sha256, size, notes, is_latest, created_at)
                 VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,TRUE,$10)",
            )
            .bind(&id)
            .bind(&version)
            .bind(platform)
            .bind(arch)
            .bind(&filename)
            .bind(path.to_string_lossy().to_string())
            .bind(&sha256)
            .bind(data.len() as i64)
            .bind(format!("Synced from GitHub Release {tag}"))
            .bind(now)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        synced.push(format!("{platform}/{arch}"));
    }

    // Also refresh OpenEndpoint-Agent-Setup.exe if present in the GitHub release
    if let Some(setup_url) = assets.iter().find_map(|a| {
        if a.get("name")?.as_str()? == "OpenEndpoint-Agent-Setup.exe" {
            a.get("browser_download_url")?.as_str().map(String::from)
        } else {
            None
        }
    }) {
        if let Ok(resp) = state
            .http
            .get(&setup_url)
            .timeout(std::time::Duration::from_secs(90))
            .send()
            .await
        {
            if resp.status().is_success() {
                if let Ok(bytes) = resp.bytes().await {
                    let _ = tokio::fs::write(dir.join("OpenEndpoint-Agent-Setup.exe"), &bytes).await;
                }
            }
        }
    }

    if synced.is_empty() {
        return Err(AppError::bad(format!(
            "No matching agent binaries found in GitHub release {tag}"
        )));
    }

    audit(
        &state,
        &claims.username,
        "version.sync_github",
        &format!("{tag} ({})", synced.join(", ")),
    )
    .await;
    state.broadcast(json!({"type": "versions_changed"}));
    Ok(Json(json!({
        "ok": true,
        "version": version,
        "tag": tag,
        "synced": synced,
    })))
}
