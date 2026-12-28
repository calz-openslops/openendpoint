use crate::auth::{create_token, Claims};
use crate::error::AppError;
use crate::state::{get_setting, SharedState};
use argon2::password_hash::rand_core::OsRng;
use argon2::password_hash::SaltString;
use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier};
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::Extension;
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Serialize)]
pub struct Health {
    status: &'static str,
    version: &'static str,
    setup_required: bool,
    uptime_secs: u64,
    site_name: String,
    database: &'static str,
    redis: &'static str,
}

pub async fn health(State(state): State<SharedState>) -> Json<Health> {
    let count: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM users")
        .fetch_one(&state.db)
        .await
        .unwrap_or((0,));
    let redis_status = state.cache.health_status().await;
    Json(Health {
        status: "ok",
        version: env!("CARGO_PKG_VERSION"),
        setup_required: count.0 == 0,
        uptime_secs: state.started.elapsed().as_secs(),
        site_name: get_setting(&state, "site_name")
            .await
            .ok()
            .flatten()
            .unwrap_or_else(|| "OpenEndpoint".into()),
        database: "postgresql",
        redis: redis_status,
    })
}

pub async fn setup_status(State(state): State<SharedState>) -> Json<Value> {
    let count: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM users")
        .fetch_one(&state.db)
        .await
        .unwrap_or((0,));
    Json(json!({ "setup_required": count.0 == 0 }))
}

#[derive(Deserialize)]
pub struct Credentials {
    pub username: String,
    pub password: String,
}

pub(crate) fn hash_password(password: &str) -> Result<String, String> {
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| e.to_string())
}

/// Exposed for the user-management endpoints.
pub(crate) async fn hash_password_blocking(password: String) -> Result<String, AppError> {
    tokio::task::spawn_blocking(move || hash_password(&password))
        .await
        .map_err(AppError::internal)?
        .map_err(AppError::Internal)
}

pub(crate) fn verify_password(password: &str, hash: &str) -> bool {
    PasswordHash::new(hash)
        .map(|parsed| {
            Argon2::default()
                .verify_password(password.as_bytes(), &parsed)
                .is_ok()
        })
        .unwrap_or(false)
}

#[derive(Serialize)]
pub struct LoginResponse {
    id: String,
    token: String,
    username: String,
    role: String,
}

pub async fn setup(
    State(state): State<SharedState>,
    Json(body): Json<Credentials>,
) -> Result<Json<LoginResponse>, AppError> {
    let count: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM users")
        .fetch_one(&state.db)
        .await?;
    if count.0 > 0 {
        return Err(AppError::Conflict("setup already completed".into()));
    }
    let username = body.username.trim().to_string();
    if username.len() < 3 || username.len() > 64 {
        return Err(AppError::bad("username must be 3-64 characters"));
    }
    if body.password.len() < 8 {
        return Err(AppError::bad("password must be at least 8 characters"));
    }
    let pw = body.password.clone();
    let hash = tokio::task::spawn_blocking(move || hash_password(&pw))
        .await
        .map_err(AppError::internal)?
        .map_err(AppError::Internal)?;
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO users (id, username, password_hash, role, created_at, disabled)
         VALUES ($1, $2, $3, $4, $5, FALSE)",
    )
    .bind(&id)
    .bind(&username)
    .bind(&hash)
    .bind("admin")
    .bind(openendpoint_common::now_ms())
    .execute(&state.db)
    .await?;
    let token = create_token(&state.jwt_secret, &id, &username, "admin")?;
    state.broadcast(json!({"type": "user_created", "username": username}));
    Ok(Json(LoginResponse {
        id,
        token,
        username,
        role: "admin".into(),
    }))
}

pub async fn login(
    State(state): State<SharedState>,
    Json(body): Json<Credentials>,
) -> Result<Json<LoginResponse>, AppError> {
    let row: Option<(String, String, String, String)> = sqlx::query_as(
        "SELECT id, username, password_hash, role FROM users WHERE username = $1 AND disabled = FALSE",
    )
    .bind(body.username.trim())
    .fetch_optional(&state.db)
    .await?;
    let Some((id, username, hash, role)) = row else {
        return Err(AppError::Unauthorized("invalid username or password".into()));
    };
    let pw = body.password.clone();
    let ok = tokio::task::spawn_blocking(move || verify_password(&pw, &hash))
        .await
        .map_err(AppError::internal)?;
    if !ok {
        return Err(AppError::Unauthorized("invalid username or password".into()));
    }
    sqlx::query("UPDATE users SET last_login = $1 WHERE id = $2")
        .bind(openendpoint_common::now_ms())
        .bind(&id)
        .execute(&state.db)
        .await?;
    let token = create_token(&state.jwt_secret, &id, &username, &role)?;
    Ok(Json(LoginResponse {
        id,
        token,
        username,
        role,
    }))
}

pub async fn me(Extension(claims): Extension<Claims>) -> Json<Value> {
    Json(json!({
        "id": claims.sub,
        "username": claims.username,
        "role": claims.role,
        "expires_at": claims.exp,
    }))
}

#[derive(Deserialize)]
pub struct ChangePassword {
    pub current_password: String,
    pub new_password: String,
}

pub async fn change_password(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Json(body): Json<ChangePassword>,
) -> Result<impl IntoResponse, AppError> {
    if body.new_password.len() < 8 {
        return Err(AppError::bad("new password must be at least 8 characters"));
    }
    let row: Option<(String,)> =
        sqlx::query_as("SELECT password_hash FROM users WHERE id = $1")
            .bind(&claims.sub)
            .fetch_optional(&state.db)
            .await?;
    let hash = row
        .ok_or_else(|| AppError::NotFound("user not found".into()))?
        .0;
    let pw = body.current_password.clone();
    let ok = tokio::task::spawn_blocking(move || verify_password(&pw, &hash))
        .await
        .map_err(AppError::internal)?;
    if !ok {
        return Err(AppError::Unauthorized("current password is incorrect".into()));
    }
    let new_pw = body.new_password.clone();
    let new_hash = tokio::task::spawn_blocking(move || hash_password(&new_pw))
        .await
        .map_err(AppError::internal)?
        .map_err(AppError::Internal)?;
    sqlx::query("UPDATE users SET password_hash = $1 WHERE id = $2")
        .bind(new_hash)
        .bind(&claims.sub)
        .execute(&state.db)
        .await?;
    Ok((StatusCode::OK, Json(json!({"ok": true}))))
}
