use crate::error::AppError;
use crate::state::SharedState;
use axum::extract::{Request, State};
use axum::http::header::AUTHORIZATION;
use axum::middleware::Next;
use axum::response::Response;
use jsonwebtoken::{decode, encode, DecodingKey, EncodingKey, Header, Validation};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Claims {
    pub sub: String,
    pub username: String,
    pub role: String,
    pub iat: i64,
    pub exp: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedUserState {
    username: String,
    role: String,
    disabled: bool,
}

/// Role hierarchy. Guests can read, operators can triage, admins configure.
pub const ROLES: &[&str] = &["guest", "normal", "admin"];

pub fn role_rank(role: &str) -> u8 {
    match role.trim().to_ascii_lowercase().as_str() {
        "admin" => 2,
        "normal" | "operator" => 1,
        _ => 0,
    }
}

/// Require at least `minimum` (guest, normal or admin).
pub fn require_role(claims: &Claims, minimum: &str) -> Result<(), AppError> {
    if role_rank(&claims.role) >= role_rank(minimum) {
        Ok(())
    } else {
        Err(AppError::Forbidden(format!(
            "this action requires the {minimum} role"
        )))
    }
}

/// Admin-only shortcut used by settings, updates and user management.
pub fn require_admin(claims: &Claims) -> Result<(), AppError> {
    require_role(claims, "admin")
}

/// Normal/operator shortcut used by triage and agent metadata changes.
pub fn require_operator(claims: &Claims) -> Result<(), AppError> {
    require_role(claims, "normal")
}

pub fn create_token(
    secret: &str,
    user_id: &str,
    username: &str,
    role: &str,
) -> Result<String, AppError> {
    let now = chrono::Utc::now().timestamp();
    let claims = Claims {
        sub: user_id.to_string(),
        username: username.to_string(),
        role: role.to_string(),
        iat: now,
        exp: now + 60 * 60 * 24 * 7,
    };
    encode(
        &Header::default(),
        &claims,
        &EncodingKey::from_secret(secret.as_bytes()),
    )
    .map_err(|e| AppError::Internal(e.to_string()))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TwoFaChallengeClaims {
    pub sub: String,
    pub username: String,
    pub iat: i64,
    pub exp: i64,
}

/// Issue a short-lived (5 minute) challenge token signed with a distinct derived secret
/// so it can ONLY be redeemed at `/api/auth/login/2fa` and never used as a session JWT.
pub fn create_2fa_challenge(
    secret: &str,
    user_id: &str,
    username: &str,
) -> Result<String, AppError> {
    let now = chrono::Utc::now().timestamp();
    let claims = TwoFaChallengeClaims {
        sub: user_id.to_string(),
        username: username.to_string(),
        iat: now,
        exp: now + 300,
    };
    let derived = format!("{secret}:2fa-challenge");
    encode(
        &Header::default(),
        &claims,
        &EncodingKey::from_secret(derived.as_bytes()),
    )
    .map_err(|e| AppError::Internal(e.to_string()))
}

pub fn verify_2fa_challenge(secret: &str, token: &str) -> Result<TwoFaChallengeClaims, AppError> {
    let derived = format!("{secret}:2fa-challenge");
    let mut validation = Validation::default();
    validation.validate_exp = true;
    decode::<TwoFaChallengeClaims>(
        token,
        &DecodingKey::from_secret(derived.as_bytes()),
        &validation,
    )
    .map(|d| d.claims)
    .map_err(|_| AppError::Unauthorized("2FA challenge expired — please sign in again".into()))
}

pub fn verify_token(secret: &str, token: &str) -> Result<Claims, AppError> {
    let mut validation = Validation::default();
    validation.validate_exp = true;
    decode::<Claims>(
        token,
        &DecodingKey::from_secret(secret.as_bytes()),
        &validation,
    )
    .map(|d| d.claims)
    .map_err(|_| AppError::Unauthorized("invalid or expired session".into()))
}

pub fn bearer(req: &Request) -> Option<String> {
    req.headers()
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(|s| s.trim().to_string())
}

/// Middleware for dashboard/API endpoints.
pub async fn require_auth(
    State(state): State<SharedState>,
    mut req: Request,
    next: Next,
) -> Result<Response, AppError> {
    let token = bearer(&req)
        .or_else(|| {
            req.uri().query().and_then(|q| {
                q.split('&')
                    .find_map(|p| p.strip_prefix("token=").map(|v| v.to_string()))
            })
        })
        .ok_or_else(|| AppError::Unauthorized("missing bearer token".into()))?;
    let mut claims = verify_token(&state.jwt_secret, &token)?;

    let cache_key = format!("oe:user:{}", claims.sub);
    let user_state = if let Some(cached) = state.cache.get_json::<CachedUserState>(&cache_key).await {
        Some(cached)
    } else {
        let row: Option<(String, String, bool)> = sqlx::query_as(
            "SELECT username, role, disabled FROM users WHERE id = $1",
        )
        .bind(&claims.sub)
        .fetch_optional(&state.db)
        .await?;
        if let Some((username, role, disabled)) = row {
            let entry = CachedUserState {
                username,
                role,
                disabled,
            };
            state.cache.set_json(&cache_key, &entry, 15).await;
            Some(entry)
        } else {
            None
        }
    };

    let Some(user) = user_state else {
        return Err(AppError::Unauthorized("account no longer exists".into()));
    };
    if user.disabled {
        return Err(AppError::Unauthorized("account is suspended".into()));
    }
    claims.username = user.username;
    claims.role = user.role;

    req.extensions_mut().insert(claims);
    Ok(next.run(req).await)
}

/// Constant-time-ish comparison for shared secrets.
pub fn secret_eq(a: &str, b: &str) -> bool {
    use sha2::{Digest, Sha256};
    let ha = Sha256::digest(a.as_bytes());
    let hb = Sha256::digest(b.as_bytes());
    ha == hb
}

/// Authenticate an agent request by its X-Agent-Key header (Redis-cached).
pub async fn authenticate_agent(
    state: &SharedState,
    headers: &axum::http::HeaderMap,
) -> Result<crate::routes::agents::AgentRow, AppError> {
    let key = headers
        .get("x-agent-key")
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| AppError::Unauthorized("missing agent key".into()))?;
    let hash = crate::routes::agents::hash_key(key);
    let cache_key = format!("oe:agent_auth:{hash}");

    if let Some(cached) = state
        .cache
        .get_json::<crate::routes::agents::AgentRow>(&cache_key)
        .await
    {
        if !cached.disabled || cached.trashed_at.is_some() || cached.disposed_at.is_some() {
            return Ok(cached);
        }
    }

    let row = sqlx::query_as::<_, crate::routes::agents::AgentRow>(
        "SELECT * FROM agents WHERE agent_key_hash = $1 AND (disabled = FALSE OR trashed_at IS NOT NULL OR disposed_at IS NOT NULL)",
    )
    .bind(&hash)
    .fetch_optional(&state.db)
    .await?;

    let agent = row.ok_or_else(|| AppError::Unauthorized("unknown agent key".into()))?;
    state.cache.set_json(&cache_key, &agent, 30).await;
    Ok(agent)
}
