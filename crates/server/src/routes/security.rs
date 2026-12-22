use crate::auth::{require_admin, require_operator, Claims};
use crate::error::{ApiResult, AppError};
use crate::routes::agents::audit;
use crate::alerts::RuleRow;
use crate::state::SharedState;
use axum::extract::{Path, Query, State};
use axum::response::IntoResponse;
use axum::{Extension, Json};
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Deserialize)]
pub struct AlertQuery {
    pub status: Option<String>,
    pub severity: Option<String>,
    pub agent_id: Option<String>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

pub async fn list_alerts(
    State(state): State<SharedState>,
    Query(q): Query<AlertQuery>,
) -> ApiResult<Value> {
    let status = q.status.unwrap_or_default();
    let severity = q.severity.unwrap_or_default();
    let agent = q.agent_id.filter(|s| !s.is_empty());
    let limit = q.limit.unwrap_or(50).clamp(1, 500);
    let offset = q.offset.unwrap_or(0).max(0);

    let total: (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM alerts al WHERE (? = '' OR al.status = ?)
         AND (? = '' OR al.severity = ?) AND (? IS NULL OR al.agent_id = ?)",
    )
    .bind(&status)
    .bind(&status)
    .bind(&severity)
    .bind(&severity)
    .bind(&agent)
    .bind(&agent)
    .fetch_one(&state.db)
    .await?;

    let rows = sqlx::query(
        "SELECT al.*, a.name agent_name, a.hostname agent_hostname
         FROM alerts al LEFT JOIN agents a ON a.id = al.agent_id
         WHERE (? = '' OR al.status = ?) AND (? = '' OR al.severity = ?)
           AND (? IS NULL OR al.agent_id = ?)
         ORDER BY al.created_at DESC LIMIT ? OFFSET ?",
    )
    .bind(&status)
    .bind(&status)
    .bind(&severity)
    .bind(&severity)
    .bind(&agent)
    .bind(&agent)
    .bind(limit)
    .bind(offset)
    .fetch_all(&state.db)
    .await?;

    let alerts: Vec<Value> = rows
        .iter()
        .map(|r| {
            use sqlx::Row;
            json!({
                "id": r.get::<String,_>("id"),
                "agent_id": r.get::<Option<String>,_>("agent_id"),
                "agent_name": r.get::<Option<String>,_>("agent_name"),
                "agent_hostname": r.get::<Option<String>,_>("agent_hostname"),
                "rule_id": r.get::<Option<String>,_>("rule_id"),
                "severity": r.get::<String,_>("severity"),
                "title": r.get::<String,_>("title"),
                "message": r.get::<String,_>("message"),
                "status": r.get::<String,_>("status"),
                "created_at": r.get::<i64,_>("created_at"),
                "acknowledged_at": r.get::<Option<i64>,_>("acknowledged_at"),
                "resolved_at": r.get::<Option<i64>,_>("resolved_at"),
                "resolved_by": r.get::<Option<String>,_>("resolved_by"),
                "resolution_note": r.get::<Option<String>,_>("resolution_note"),
                "meta": r.get::<Option<String>,_>("meta").and_then(|m| serde_json::from_str::<Value>(&m).ok()),
            })
        })
        .collect();

    let counts = sqlx::query(
        "SELECT severity, COUNT(*) n FROM alerts WHERE status = 'open' GROUP BY severity",
    )
    .fetch_all(&state.db)
    .await?
    .iter()
    .map(|r| {
        use sqlx::Row;
        (r.get::<String, _>("severity"), r.get::<i64, _>("n"))
    })
    .collect::<std::collections::HashMap<String, i64>>();

    Ok(Json(json!({"alerts": alerts, "total": total.0, "open_counts": counts})))
}

async fn set_status(
    state: &SharedState,
    id: &str,
    status: &str,
    column: &str,
) -> Result<(), AppError> {
    let sql = format!("UPDATE alerts SET status = ?, {column} = ? WHERE id = ?");
    let res = sqlx::query(&sql)
        .bind(status)
        .bind(phoenix_common::now_ms())
        .bind(id)
        .execute(&state.db)
        .await?;
    if res.rows_affected() == 0 {
        return Err(AppError::NotFound("alert not found".into()));
    }
    state.broadcast(json!({"type":"alert_updated","alert_id":id,"status":status}));
    Ok(())
}

pub async fn ack_alert(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<String>,
) -> Result<impl IntoResponse, AppError> {
    require_operator(&claims)?;
    set_status(&state, &id, "acknowledged", "acknowledged_at").await?;
    audit(&state, &claims.username, "alert.ack", &id).await;
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize, Default)]
pub struct ResolveInput {
    #[serde(default)]
    pub note: String,
}

pub async fn resolve_alert(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<String>,
    payload: Option<Json<ResolveInput>>,
) -> Result<impl IntoResponse, AppError> {
    require_operator(&claims)?;
    let note = payload
        .map(|Json(body)| body.note.trim().to_string())
        .unwrap_or_default();
    if note.len() > 4000 {
        return Err(AppError::bad("resolution note is limited to 4000 characters"));
    }
    let res = sqlx::query(
        "UPDATE alerts SET status = 'resolved', resolved_at = ?, resolved_by = ?, resolution_note = ?
         WHERE id = ?",
    )
    .bind(phoenix_common::now_ms())
    .bind(&claims.username)
    .bind(&note)
    .bind(&id)
    .execute(&state.db)
    .await?;
    if res.rows_affected() == 0 {
        return Err(AppError::NotFound("alert not found".into()));
    }
    audit(
        &state,
        &claims.username,
        "alert.resolve",
        &format!("{id} note={note}"),
    )
    .await;
    state.broadcast(json!({"type":"alert_updated","alert_id":id,"status":"resolved"}));
    Ok(Json(json!({"ok": true})))
}

const RULE_KINDS: &[&str] = &[
    "cpu", "memory", "cpu_temp", "gpu_temp", "gpu_pct", "cpu_power", "gpu_power",
    "system_power", "disk", "fps_low1", "security_log", "error_log", "agent_offline",
];
const OPERATORS: &[&str] = &["gt", "gte", "lt", "lte"];
const SEVERITIES: &[&str] = &["info", "warning", "error", "critical", "security"];

pub async fn list_rules(State(state): State<SharedState>) -> ApiResult<Value> {
    let rules = sqlx::query_as::<_, RuleRow>("SELECT * FROM alert_rules ORDER BY kind, name")
        .fetch_all(&state.db)
        .await?;
    Ok(Json(json!({"rules": rules})))
}

#[derive(Deserialize)]
pub struct RuleInput {
    pub name: String,
    pub kind: String,
    #[serde(default = "default_op")]
    pub operator: String,
    pub threshold: f64,
    #[serde(default = "default_sev")]
    pub severity: String,
    #[serde(default = "default_cooldown")]
    pub cooldown_secs: i64,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    pub agent_id: Option<String>,
    #[serde(default = "default_enabled")]
    pub telegram: bool,
}
fn default_op() -> String { "gt".into() }
fn default_sev() -> String { "warning".into() }
fn default_cooldown() -> i64 { 600 }
fn default_enabled() -> bool { true }

fn validate_rule(r: &RuleInput) -> Result<(), AppError> {
    if r.name.trim().is_empty() {
        return Err(AppError::bad("rule name is required"));
    }
    if !RULE_KINDS.contains(&r.kind.as_str()) {
        return Err(AppError::bad(format!("unknown rule kind: {}", r.kind)));
    }
    if !OPERATORS.contains(&r.operator.as_str()) {
        return Err(AppError::bad("operator must be gt, gte, lt or lte"));
    }
    if !SEVERITIES.contains(&r.severity.as_str()) {
        return Err(AppError::bad("invalid severity"));
    }
    if !r.threshold.is_finite() {
        return Err(AppError::bad("threshold must be a finite number"));
    }
    Ok(())
}

pub async fn create_rule(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Json(body): Json<RuleInput>,
) -> Result<impl IntoResponse, AppError> {
    require_admin(&claims)?;
    validate_rule(&body)?;
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO alert_rules (id,name,kind,operator,threshold,severity,cooldown_secs,enabled,agent_id,telegram,created_at)
         VALUES (?,?,?,?,?,?,?,?,?,?,?)",
    )
    .bind(&id)
    .bind(body.name.trim())
    .bind(&body.kind)
    .bind(&body.operator)
    .bind(body.threshold)
    .bind(&body.severity)
    .bind(body.cooldown_secs.clamp(10, 86_400))
    .bind(if body.enabled { 1 } else { 0 })
    .bind(&body.agent_id)
    .bind(if body.telegram { 1 } else { 0 })
    .bind(phoenix_common::now_ms())
    .execute(&state.db)
    .await?;
    audit(&state, &claims.username, "rule.create", &id).await;
    state.broadcast(json!({"type":"rules_changed"}));
    Ok((axum::http::StatusCode::CREATED, Json(json!({"id": id}))))
}

#[derive(Deserialize)]
pub struct RulePatch {
    pub name: Option<String>,
    pub operator: Option<String>,
    pub threshold: Option<f64>,
    pub severity: Option<String>,
    pub cooldown_secs: Option<i64>,
    pub enabled: Option<bool>,
    pub telegram: Option<bool>,
    pub agent_id: Option<String>,
}

pub async fn update_rule(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<String>,
    Json(body): Json<RulePatch>,
) -> ApiResult<Value> {
    require_admin(&claims)?;
    if let Some(op) = &body.operator {
        if !OPERATORS.contains(&op.as_str()) {
            return Err(AppError::bad("invalid operator"));
        }
    }
    if let Some(sev) = &body.severity {
        if !SEVERITIES.contains(&sev.as_str()) {
            return Err(AppError::bad("invalid severity"));
        }
    }
    let res = sqlx::query(
        "UPDATE alert_rules SET
            name = COALESCE(?, name),
            operator = COALESCE(?, operator),
            threshold = COALESCE(?, threshold),
            severity = COALESCE(?, severity),
            cooldown_secs = COALESCE(?, cooldown_secs),
            enabled = COALESCE(?, enabled),
            telegram = COALESCE(?, telegram),
            agent_id = COALESCE(?, agent_id)
         WHERE id = ?",
    )
    .bind(&body.name)
    .bind(&body.operator)
    .bind(body.threshold)
    .bind(&body.severity)
    .bind(body.cooldown_secs.map(|c| c.clamp(10, 86_400)))
    .bind(body.enabled.map(|b| if b { 1 } else { 0 }))
    .bind(body.telegram.map(|b| if b { 1 } else { 0 }))
    .bind(&body.agent_id)
    .bind(&id)
    .execute(&state.db)
    .await?;
    if res.rows_affected() == 0 {
        return Err(AppError::NotFound("rule not found".into()));
    }
    audit(&state, &claims.username, "rule.update", &id).await;
    state.broadcast(json!({"type":"rules_changed"}));
    Ok(Json(json!({"ok": true})))
}

pub async fn delete_rule(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<String>,
) -> Result<impl IntoResponse, AppError> {
    require_admin(&claims)?;
    sqlx::query("DELETE FROM alert_rules WHERE id = ?")
        .bind(&id)
        .execute(&state.db)
        .await?;
    audit(&state, &claims.username, "rule.delete", &id).await;
    state.broadcast(json!({"type":"rules_changed"}));
    Ok(Json(json!({"ok": true})))
}
