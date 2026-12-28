use crate::auth::{require_admin, Claims};
use crate::error::{ApiResult, AppError};
use crate::routes::agents::audit;
use crate::state::{get_setting, set_setting, SharedState};
use axum::extract::State;
use axum::{Extension, Json};
use serde::Deserialize;
use serde_json::{json, Map, Value};

const EDITABLE: &[&str] = &[
    "site_name",
    "electricity_rate",
    "currency",
    "alerting_enabled",
    "telegram_enabled",
    "telegram_bot_token",
    "telegram_chat_id",
    "telegram_min_severity",
    "retention_days",
    "alert_cooldown_secs",
    "agent_interval_secs",
    "agent_log_interval_secs",
    "default_cpu_tdp_w",
    "default_gpu_tdp_w",
    "default_system_base_w",
    "collect_security_logs",
    "collect_error_logs",
    "log_tail_lines",
    "fps_file",
];

pub async fn get_settings(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
) -> ApiResult<Value> {
    require_admin(&claims)?;
    let rows: Vec<(String, String)> =
        sqlx::query_as("SELECT key, value FROM settings ORDER BY key")
            .fetch_all(&state.db)
            .await?;
    let mut map = Map::new();
    for (k, v) in rows {
        if k == "telegram_bot_token" {
            let masked = if v.is_empty() {
                String::new()
            } else {
                let tail: String = v
                    .chars()
                    .rev()
                    .take(4)
                    .collect::<String>()
                    .chars()
                    .rev()
                    .collect();
                format!("••••••••{tail}")
            };
            map.insert(k.clone(), json!(masked));
            map.insert("telegram_configured".into(), json!(!v.is_empty()));
        } else {
            map.insert(k, json!(v));
        }
    }
    map.insert("version".into(), json!(env!("CARGO_PKG_VERSION")));
    Ok(Json(Value::Object(map)))
}

pub async fn patch_settings(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Json(body): Json<Map<String, Value>>,
) -> ApiResult<Value> {
    require_admin(&claims)?;
    let mut changed = Vec::new();
    for (key, value) in body {
        if !EDITABLE.contains(&key.as_str()) {
            continue;
        }
        let mut val = match value {
            Value::String(s) => s,
            Value::Bool(b) => b.to_string(),
            Value::Number(n) => n.to_string(),
            Value::Null => continue,
            other => other.to_string(),
        };
        if key == "telegram_bot_token" && val.contains('•') {
            continue;
        }
        match key.as_str() {
            "electricity_rate" => {
                let rate: f64 = val
                    .parse()
                    .map_err(|_| AppError::bad("invalid electricity rate"))?;
                if !(0.0..=1000.0).contains(&rate) {
                    return Err(AppError::bad("electricity rate must be between 0 and 1000"));
                }
                val = rate.to_string();
            }
            "retention_days" => {
                let days: i64 = val
                    .parse()
                    .map_err(|_| AppError::bad("invalid retention"))?;
                val = days.clamp(1, 3650).to_string();
            }
            "agent_interval_secs" => {
                let n: i64 = val
                    .parse()
                    .map_err(|_| AppError::bad("invalid interval"))?;
                val = n.clamp(2, 3600).to_string();
            }
            "agent_log_interval_secs" => {
                let n: i64 = val
                    .parse()
                    .map_err(|_| AppError::bad("invalid log interval"))?;
                val = n.clamp(10, 3600).to_string();
            }
            "log_tail_lines" => {
                let n: i64 = val
                    .parse()
                    .map_err(|_| AppError::bad("invalid tail lines"))?;
                val = n.clamp(50, 5000).to_string();
            }
            _ => {}
        }
        set_setting(&state, &key, &val).await?;
        changed.push(key);
    }
    audit(&state, &claims.username, "settings.update", &changed.join(",")).await;
    state.broadcast(json!({"type": "settings_changed"}));
    Ok(Json(json!({"ok": true, "changed": changed})))
}

#[derive(Deserialize)]
pub struct TelegramTest {
    pub bot_token: Option<String>,
    pub chat_id: Option<String>,
}

pub async fn test_telegram(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Json(body): Json<TelegramTest>,
) -> ApiResult<Value> {
    require_admin(&claims)?;
    let mut token = body.bot_token.unwrap_or_default();
    if token.is_empty() || token.contains('•') {
        token = get_setting(&state, "telegram_bot_token")
            .await?
            .unwrap_or_default();
    }
    let mut chat = body.chat_id.unwrap_or_default();
    if chat.is_empty() {
        chat = get_setting(&state, "telegram_chat_id")
            .await?
            .unwrap_or_default();
    }
    if token.is_empty() || chat.is_empty() {
        return Err(AppError::bad("bot token and chat id are required"));
    }
    match crate::alerts::send_telegram_raw(
        &state,
        &token,
        &chat,
        "✅ OpenEndpoint Telegram integration test successful.",
    )
    .await
    {
        Ok(_) => Ok(Json(json!({"ok": true}))),
        Err(e) => Err(AppError::bad(format!("Telegram error: {e}"))),
    }
}

pub async fn rotate_enrollment(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
) -> ApiResult<Value> {
    require_admin(&claims)?;
    use rand::RngCore;
    let mut buf = [0u8; 18];
    rand::thread_rng().fill_bytes(&mut buf);
    let key = format!("oe_enroll_{}", hex::encode(buf));
    set_setting(&state, "enrollment_key", &key).await?;
    audit(&state, &claims.username, "settings.rotate_enrollment", "").await;
    Ok(Json(json!({"enrollment_key": key})))
}
