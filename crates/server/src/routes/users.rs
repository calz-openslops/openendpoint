use crate::auth::{require_admin, Claims, ROLES};
use crate::error::{ApiResult, AppError};
use crate::routes::agents::audit;
use crate::routes::auth::hash_password_blocking;
use crate::state::SharedState;
use axum::extract::{Path, State};
use axum::response::IntoResponse;
use axum::{Extension, Json};
use serde::Deserialize;
use serde_json::{json, Value};

fn normalise_role(role: &str) -> Option<&'static str> {
    match role.trim().to_ascii_lowercase().as_str() {
        "admin" => Some("admin"),
        "normal" | "operator" => Some("normal"),
        "guest" => Some("guest"),
        _ => None,
    }
}

async fn active_admin_count(state: &SharedState, exclude: Option<&str>) -> Result<i64, AppError> {
    let count: (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM users
         WHERE role = 'admin' AND disabled = FALSE AND ($1::text IS NULL OR id != $1)",
    )
    .bind(exclude)
    .fetch_one(&state.db)
    .await?;
    Ok(count.0)
}

pub async fn list_users(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
) -> ApiResult<Value> {
    require_admin(&claims)?;
    let rows = sqlx::query(
        "SELECT id, username, role, created_at, last_login, disabled, totp_enabled
         FROM users ORDER BY LOWER(username)",
    )
    .fetch_all(&state.db)
    .await?;
    let users: Vec<Value> = rows
        .iter()
        .map(|r| {
            use sqlx::Row;
            json!({
                "id": r.get::<String, _>("id"),
                "username": r.get::<String, _>("username"),
                "role": r.get::<String, _>("role"),
                "created_at": r.get::<i64, _>("created_at"),
                "last_login": r.get::<Option<i64>, _>("last_login"),
                "disabled": r.get::<bool, _>("disabled"),
                "totp_enabled": r.get::<bool, _>("totp_enabled"),
            })
        })
        .collect();
    Ok(Json(json!({ "users": users })))
}

#[derive(Deserialize)]
pub struct NewUser {
    pub username: String,
    pub password: String,
    #[serde(default = "default_role")]
    pub role: String,
}

fn default_role() -> String {
    "normal".into()
}

pub async fn create_user(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Json(body): Json<NewUser>,
) -> Result<impl IntoResponse, AppError> {
    require_admin(&claims)?;
    let username = body.username.trim().to_string();
    if username.len() < 3 || username.len() > 64 {
        return Err(AppError::bad("username must be 3-64 characters"));
    }
    if !username
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    {
        return Err(AppError::bad(
            "username may only contain letters, numbers, dots, dashes and underscores",
        ));
    }
    if body.password.len() < 8 {
        return Err(AppError::bad("password must be at least 8 characters"));
    }
    let role = normalise_role(&body.role)
        .ok_or_else(|| AppError::bad(format!("role must be one of {}", ROLES.join(", "))))?;

    let existing: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM users WHERE username = $1")
        .bind(&username)
        .fetch_one(&state.db)
        .await?;
    if existing.0 > 0 {
        return Err(AppError::Conflict("username already exists".into()));
    }

    let hash = hash_password_blocking(body.password).await?;
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO users (id, username, password_hash, role, created_at, disabled)
         VALUES ($1, $2, $3, $4, $5, FALSE)",
    )
    .bind(&id)
    .bind(&username)
    .bind(&hash)
    .bind(role)
    .bind(openendpoint_common::now_ms())
    .execute(&state.db)
    .await?;

    audit(
        &state,
        &claims.username,
        "user.create",
        &format!("{username} ({role})"),
    )
    .await;
    state.broadcast(json!({"type": "users_changed"}));
    Ok((
        axum::http::StatusCode::CREATED,
        Json(json!({"ok": true, "id": id})),
    ))
}

#[derive(Deserialize)]
pub struct UserPatch {
    pub role: Option<String>,
    pub password: Option<String>,
    pub disabled: Option<bool>,
}

pub async fn update_user(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<String>,
    Json(body): Json<UserPatch>,
) -> ApiResult<Value> {
    require_admin(&claims)?;
    let row: Option<(String, String, bool)> =
        sqlx::query_as("SELECT username, role, disabled FROM users WHERE id = $1")
            .bind(&id)
            .fetch_optional(&state.db)
            .await?;
    let Some((username, current_role, current_disabled)) = row else {
        return Err(AppError::NotFound("user not found".into()));
    };

    let next_role = match body.role.as_deref() {
        Some(role) => normalise_role(role)
            .ok_or_else(|| AppError::bad(format!("role must be one of {}", ROLES.join(", "))))?,
        None => current_role.as_str(),
    };
    let next_disabled = body.disabled.unwrap_or(current_disabled);

    let was_active_admin = current_role == "admin" && !current_disabled;
    let stays_active_admin = next_role == "admin" && !next_disabled;
    if was_active_admin && !stays_active_admin && active_admin_count(&state, Some(&id)).await? == 0
    {
        return Err(AppError::bad(
            "at least one active administrator account is required",
        ));
    }

    if let Some(password) = body.password {
        if password.len() < 8 {
            return Err(AppError::bad("password must be at least 8 characters"));
        }
        let hash = hash_password_blocking(password).await?;
        sqlx::query("UPDATE users SET password_hash = $1 WHERE id = $2")
            .bind(hash)
            .bind(&id)
            .execute(&state.db)
            .await?;
    }

    sqlx::query("UPDATE users SET role = $1, disabled = $2 WHERE id = $3")
        .bind(next_role)
        .bind(next_disabled)
        .bind(&id)
        .execute(&state.db)
        .await?;

    state.cache.del(&format!("oe:user:{id}")).await;
    audit(
        &state,
        &claims.username,
        "user.update",
        &format!("{username} role={next_role} disabled={next_disabled}"),
    )
    .await;
    state.broadcast(json!({"type": "users_changed"}));
    Ok(Json(json!({"ok": true})))
}

pub async fn delete_user(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<String>,
) -> Result<impl IntoResponse, AppError> {
    require_admin(&claims)?;
    if id == claims.sub {
        return Err(AppError::bad("you cannot delete your own account"));
    }
    let row: Option<(String, String, bool)> =
        sqlx::query_as("SELECT username, role, disabled FROM users WHERE id = $1")
            .bind(&id)
            .fetch_optional(&state.db)
            .await?;
    let Some((username, role, disabled)) = row else {
        return Err(AppError::NotFound("user not found".into()));
    };
    if role == "admin" && !disabled && active_admin_count(&state, Some(&id)).await? == 0 {
        return Err(AppError::bad(
            "at least one active administrator account is required",
        ));
    }
    sqlx::query("DELETE FROM users WHERE id = $1")
        .bind(&id)
        .execute(&state.db)
        .await?;
    state.cache.del(&format!("oe:user:{id}")).await;
    audit(&state, &claims.username, "user.delete", &username).await;
    state.broadcast(json!({"type": "users_changed"}));
    Ok(Json(json!({"ok": true})))
}

/// Admin emergency recovery: reset a user's 2FA if they lost their authenticator device.
pub async fn reset_user_2fa(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<String>,
) -> ApiResult<Value> {
    require_admin(&claims)?;
    let row: Option<(String,)> = sqlx::query_as("SELECT username FROM users WHERE id = $1")
        .bind(&id)
        .fetch_optional(&state.db)
        .await?;
    let Some((username,)) = row else {
        return Err(AppError::NotFound("user not found".into()));
    };
    sqlx::query(
        "UPDATE users
         SET totp_enabled = FALSE,
             totp_secret = '',
             totp_pending_secret = '',
             totp_recovery_hashes = '[]'::jsonb,
             totp_enabled_at = NULL
         WHERE id = $1",
    )
    .bind(&id)
    .execute(&state.db)
    .await?;
    audit(&state, &claims.username, "user.reset_2fa", &username).await;
    state.broadcast(json!({"type": "users_changed"}));
    Ok(Json(json!({"ok": true})))
}
