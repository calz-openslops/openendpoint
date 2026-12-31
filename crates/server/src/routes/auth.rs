use crate::auth::{create_2fa_challenge, create_token, verify_2fa_challenge, Claims};
use crate::error::AppError;
use crate::routes::agents::audit;
use crate::state::{get_setting, SharedState};
use crate::totp;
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
) -> Result<Json<Value>, AppError> {
    let row: Option<(String, String, String, String, bool)> = sqlx::query_as(
        "SELECT id, username, password_hash, role, totp_enabled
         FROM users WHERE username = $1 AND disabled = FALSE",
    )
    .bind(body.username.trim())
    .fetch_optional(&state.db)
    .await?;
    let Some((id, username, hash, role, totp_enabled)) = row else {
        return Err(AppError::Unauthorized("invalid username or password".into()));
    };
    let pw = body.password.clone();
    let ok = tokio::task::spawn_blocking(move || verify_password(&pw, &hash))
        .await
        .map_err(AppError::internal)?;
    if !ok {
        return Err(AppError::Unauthorized("invalid username or password".into()));
    }

    if totp_enabled {
        let challenge_token = create_2fa_challenge(&state.jwt_secret, &id, &username)?;
        return Ok(Json(json!({
            "requires_2fa": true,
            "challenge_token": challenge_token,
            "username": username,
        })));
    }

    sqlx::query("UPDATE users SET last_login = $1 WHERE id = $2")
        .bind(openendpoint_common::now_ms())
        .bind(&id)
        .execute(&state.db)
        .await?;
    let token = create_token(&state.jwt_secret, &id, &username, &role)?;
    Ok(Json(json!({
        "requires_2fa": false,
        "id": id,
        "token": token,
        "username": username,
        "role": role,
        "totp_enabled": false,
    })))
}

#[derive(Deserialize)]
pub struct Login2FaInput {
    pub challenge_token: String,
    pub code: String,
}

/// Complete step-2 login using a 6-digit Google Authenticator TOTP code or a single-use recovery code.
pub async fn login_2fa(
    State(state): State<SharedState>,
    Json(body): Json<Login2FaInput>,
) -> Result<Json<Value>, AppError> {
    let challenge = verify_2fa_challenge(&state.jwt_secret, body.challenge_token.trim())?;
    let row: Option<(String, String, String, bool, String, Value)> = sqlx::query_as(
        "SELECT id, username, role, totp_enabled, totp_secret, totp_recovery_hashes
         FROM users WHERE id = $1 AND disabled = FALSE",
    )
    .bind(&challenge.sub)
    .fetch_optional(&state.db)
    .await?;
    let Some((id, username, role, totp_enabled, totp_secret, recovery_json)) = row else {
        return Err(AppError::Unauthorized("account not available".into()));
    };
    if !totp_enabled || totp_secret.is_empty() {
        return Err(AppError::bad("2FA is not enabled on this account"));
    }

    let now_secs = chrono::Utc::now().timestamp().max(0) as u64;
    let code_input = body.code.trim();
    let mut used_recovery = false;
    let mut remaining_hashes: Vec<String> = serde_json::from_value(recovery_json).unwrap_or_default();

    if let Some(step) = totp::verify_code(&totp_secret, code_input, now_secs) {
        // Prevent replaying the same 6-digit TOTP code within its 90s validity window.
        let replay_key = format!("oe:totp_used:{id}:{step}");
        if state.cache.claim_once(&replay_key, 95).await == Some(false) {
            return Err(AppError::Unauthorized(
                "that authenticator code was already used — wait for the next 6-digit code".into(),
            ));
        }
    } else {
        // Try single-use recovery backup code
        let candidate_hash = totp::hash_recovery_code(&id, code_input);
        if let Some(pos) = remaining_hashes.iter().position(|h| h == &candidate_hash) {
            remaining_hashes.remove(pos);
            used_recovery = true;
            sqlx::query("UPDATE users SET totp_recovery_hashes = $1 WHERE id = $2")
                .bind(json!(&remaining_hashes))
                .bind(&id)
                .execute(&state.db)
                .await?;
        } else {
            return Err(AppError::Unauthorized(
                "invalid authenticator or recovery code".into(),
            ));
        }
    }

    sqlx::query("UPDATE users SET last_login = $1 WHERE id = $2")
        .bind(openendpoint_common::now_ms())
        .bind(&id)
        .execute(&state.db)
        .await?;
    if used_recovery {
        audit(&state, &username, "auth.2fa.recovery_used", &id).await;
    }

    let token = create_token(&state.jwt_secret, &id, &username, &role)?;
    Ok(Json(json!({
        "requires_2fa": false,
        "id": id,
        "token": token,
        "username": username,
        "role": role,
        "totp_enabled": true,
        "used_recovery": used_recovery,
        "recovery_remaining": remaining_hashes.len(),
    })))
}

pub async fn me(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
) -> Json<Value> {
    let row: Option<(bool, Option<i64>, Value)> = sqlx::query_as(
        "SELECT totp_enabled, totp_enabled_at, totp_recovery_hashes FROM users WHERE id = $1",
    )
    .bind(&claims.sub)
    .fetch_optional(&state.db)
    .await
    .ok()
    .flatten();
    let (totp_enabled, totp_enabled_at, recovery_remaining) = match row {
        Some((en, at, hashes)) => {
            let count = hashes.as_array().map(|a| a.len()).unwrap_or(0);
            (en, at, count)
        }
        None => (false, None, 0),
    };
    Json(json!({
        "id": claims.sub,
        "username": claims.username,
        "role": claims.role,
        "expires_at": claims.exp,
        "totp_enabled": totp_enabled,
        "totp_enabled_at": totp_enabled_at,
        "recovery_remaining": recovery_remaining,
    }))
}

/// Begin optional 2FA setup: generates a fresh secret + local SVG QR code for Google Authenticator.
pub async fn setup_2fa(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
) -> Result<Json<Value>, AppError> {
    let existing: Option<(bool,)> =
        sqlx::query_as("SELECT totp_enabled FROM users WHERE id = $1")
            .bind(&claims.sub)
            .fetch_optional(&state.db)
            .await?;
    if existing.map(|(en,)| en).unwrap_or(false) {
        return Err(AppError::bad("2FA is already enabled on this account"));
    }

    let secret = totp::generate_secret();
    let site_name = get_setting(&state, "site_name")
        .await
        .ok()
        .flatten()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "openendpoint".into());
    let uri = totp::otpauth_uri(&site_name, &claims.username, &secret);
    let qr_svg = totp::render_qr_svg(&uri).map_err(AppError::Internal)?;

    sqlx::query("UPDATE users SET totp_pending_secret = $1 WHERE id = $2")
        .bind(&secret)
        .bind(&claims.sub)
        .execute(&state.db)
        .await?;

    Ok(Json(json!({
        "secret": secret,
        "otpauth_uri": uri,
        "qr_svg": qr_svg,
        "issuer": site_name,
    })))
}

#[derive(Deserialize)]
pub struct Verify2FaInput {
    pub code: String,
}

/// Confirm 2FA enrollment with a live 6-digit code from Google Authenticator and return 8 recovery codes once.
pub async fn verify_2fa_setup(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Json(body): Json<Verify2FaInput>,
) -> Result<Json<Value>, AppError> {
    let row: Option<(String,)> =
        sqlx::query_as("SELECT totp_pending_secret FROM users WHERE id = $1")
            .bind(&claims.sub)
            .fetch_optional(&state.db)
            .await?;
    let pending = row.map(|(s,)| s).unwrap_or_default();
    if pending.is_empty() {
        return Err(AppError::bad("no pending 2FA setup found — start setup again"));
    }

    let now_secs = chrono::Utc::now().timestamp().max(0) as u64;
    if totp::verify_code(&pending, body.code.trim(), now_secs).is_none() {
        return Err(AppError::bad(
            "invalid 6-digit code — check your authenticator app time and try again",
        ));
    }

    let recovery_codes = totp::generate_recovery_codes();
    let hashes: Vec<String> = recovery_codes
        .iter()
        .map(|c| totp::hash_recovery_code(&claims.sub, c))
        .collect();
    let now = openendpoint_common::now_ms();

    sqlx::query(
        "UPDATE users
         SET totp_enabled = TRUE,
             totp_secret = $1,
             totp_pending_secret = '',
             totp_recovery_hashes = $2,
             totp_enabled_at = $3
         WHERE id = $4",
    )
    .bind(&pending)
    .bind(json!(&hashes))
    .bind(now)
    .bind(&claims.sub)
    .execute(&state.db)
    .await?;

    audit(&state, &claims.username, "auth.2fa.enable", &claims.username).await;
    state.broadcast(json!({ "type": "users_changed" }));

    Ok(Json(json!({
        "ok": true,
        "totp_enabled": true,
        "totp_enabled_at": now,
        "recovery_codes": recovery_codes,
    })))
}

#[derive(Deserialize)]
pub struct Disable2FaInput {
    pub password: String,
    pub code: String,
}

/// Disable 2FA on the current account (requires password + valid TOTP or recovery code).
pub async fn disable_2fa(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Json(body): Json<Disable2FaInput>,
) -> Result<Json<Value>, AppError> {
    let row: Option<(String, bool, String, Value)> = sqlx::query_as(
        "SELECT password_hash, totp_enabled, totp_secret, totp_recovery_hashes
         FROM users WHERE id = $1",
    )
    .bind(&claims.sub)
    .fetch_optional(&state.db)
    .await?;
    let Some((pw_hash, enabled, secret, recovery_json)) = row else {
        return Err(AppError::NotFound("user not found".into()));
    };
    if !enabled {
        return Err(AppError::bad("2FA is not enabled on this account"));
    }

    let pw = body.password.clone();
    let pw_ok = tokio::task::spawn_blocking(move || verify_password(&pw, &pw_hash))
        .await
        .map_err(AppError::internal)?;
    if !pw_ok {
        return Err(AppError::Unauthorized("current password is incorrect".into()));
    }

    let now_secs = chrono::Utc::now().timestamp().max(0) as u64;
    let totp_ok = totp::verify_code(&secret, body.code.trim(), now_secs).is_some();
    let recovery_hashes: Vec<String> = serde_json::from_value(recovery_json).unwrap_or_default();
    let rec_hash = totp::hash_recovery_code(&claims.sub, body.code.trim());
    let recovery_ok = recovery_hashes.iter().any(|h| h == &rec_hash);
    if !totp_ok && !recovery_ok {
        return Err(AppError::Unauthorized(
            "invalid 6-digit authenticator or recovery code".into(),
        ));
    }

    sqlx::query(
        "UPDATE users
         SET totp_enabled = FALSE,
             totp_secret = '',
             totp_pending_secret = '',
             totp_recovery_hashes = '[]'::jsonb,
             totp_enabled_at = NULL
         WHERE id = $1",
    )
    .bind(&claims.sub)
    .execute(&state.db)
    .await?;

    audit(&state, &claims.username, "auth.2fa.disable", &claims.username).await;
    state.broadcast(json!({ "type": "users_changed" }));
    Ok(Json(json!({ "ok": true, "totp_enabled": false })))
}

/// Regenerate 8 fresh recovery codes (requires a live 6-digit authenticator code).
pub async fn regenerate_recovery_codes(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Json(body): Json<Verify2FaInput>,
) -> Result<Json<Value>, AppError> {
    let row: Option<(bool, String)> =
        sqlx::query_as("SELECT totp_enabled, totp_secret FROM users WHERE id = $1")
            .bind(&claims.sub)
            .fetch_optional(&state.db)
            .await?;
    let Some((enabled, secret)) = row else {
        return Err(AppError::NotFound("user not found".into()));
    };
    if !enabled || secret.is_empty() {
        return Err(AppError::bad("2FA is not enabled on this account"));
    }

    let now_secs = chrono::Utc::now().timestamp().max(0) as u64;
    if totp::verify_code(&secret, body.code.trim(), now_secs).is_none() {
        return Err(AppError::Unauthorized("invalid 6-digit authenticator code".into()));
    }

    let recovery_codes = totp::generate_recovery_codes();
    let hashes: Vec<String> = recovery_codes
        .iter()
        .map(|c| totp::hash_recovery_code(&claims.sub, c))
        .collect();
    sqlx::query("UPDATE users SET totp_recovery_hashes = $1 WHERE id = $2")
        .bind(json!(&hashes))
        .bind(&claims.sub)
        .execute(&state.db)
        .await?;

    audit(&state, &claims.username, "auth.2fa.recovery_regen", &claims.username).await;
    Ok(Json(json!({
        "ok": true,
        "recovery_codes": recovery_codes,
    })))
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
