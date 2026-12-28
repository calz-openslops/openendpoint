use crate::auth::{require_operator, Claims};
use crate::error::{ApiResult, AppError};
use crate::routes::agents::audit;
use crate::state::{get_f64, get_setting, SharedState};
use axum::extract::{Path, State};
use axum::response::IntoResponse;
use axum::{Extension, Json};
use serde::Deserialize;
use serde_json::{json, Value};

// ---------------------------------------------------------------------------
// Custom Reports CRUD
// ---------------------------------------------------------------------------

pub async fn list_reports(State(state): State<SharedState>) -> ApiResult<Value> {
    let rows = sqlx::query(
        "SELECT id, name, description, config, created_by, created_at, updated_at
         FROM custom_reports ORDER BY updated_at DESC",
    )
    .fetch_all(&state.db)
    .await?;

    let reports: Vec<Value> = rows
        .iter()
        .map(|r| {
            use sqlx::Row;
            json!({
                "id": r.get::<String, _>("id"),
                "name": r.get::<String, _>("name"),
                "description": r.get::<String, _>("description"),
                "config": r.get::<Value, _>("config"),
                "created_by": r.get::<String, _>("created_by"),
                "created_at": r.get::<i64, _>("created_at"),
                "updated_at": r.get::<i64, _>("updated_at"),
            })
        })
        .collect();
    Ok(Json(json!({ "reports": reports })))
}

#[derive(Deserialize)]
pub struct ReportTemplateInput {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub config: Value,
}

pub async fn create_report(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Json(body): Json<ReportTemplateInput>,
) -> Result<impl IntoResponse, AppError> {
    require_operator(&claims)?;
    let name = body.name.trim();
    if name.is_empty() || name.len() > 120 {
        return Err(AppError::bad("report name must be 1-120 characters"));
    }
    let id = uuid::Uuid::new_v4().to_string();
    let now = openendpoint_common::now_ms();
    sqlx::query(
        "INSERT INTO custom_reports (id, name, description, config, created_by, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6, $6)",
    )
    .bind(&id)
    .bind(name)
    .bind(body.description.trim())
    .bind(&body.config)
    .bind(&claims.username)
    .bind(now)
    .execute(&state.db)
    .await?;

    audit(&state, &claims.username, "report.create", name).await;
    Ok((axum::http::StatusCode::CREATED, Json(json!({ "id": id }))))
}

pub async fn update_report(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<String>,
    Json(body): Json<ReportTemplateInput>,
) -> ApiResult<Value> {
    require_operator(&claims)?;
    let name = body.name.trim();
    if name.is_empty() || name.len() > 120 {
        return Err(AppError::bad("report name must be 1-120 characters"));
    }
    let res = sqlx::query(
        "UPDATE custom_reports SET name = $1, description = $2, config = $3, updated_at = $4 WHERE id = $5",
    )
    .bind(name)
    .bind(body.description.trim())
    .bind(&body.config)
    .bind(openendpoint_common::now_ms())
    .bind(&id)
    .execute(&state.db)
    .await?;
    if res.rows_affected() == 0 {
        return Err(AppError::NotFound("report not found".into()));
    }
    audit(&state, &claims.username, "report.update", &id).await;
    Ok(Json(json!({ "ok": true })))
}

pub async fn delete_report(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<String>,
) -> Result<impl IntoResponse, AppError> {
    require_operator(&claims)?;
    sqlx::query("DELETE FROM custom_reports WHERE id = $1")
        .bind(&id)
        .execute(&state.db)
        .await?;
    audit(&state, &claims.username, "report.delete", &id).await;
    Ok(Json(json!({ "ok": true })))
}

// ---------------------------------------------------------------------------
// Multi-Tool Report Runner (aggregates live data from Tools 1-5)
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct RunReportInput {
    #[serde(default = "default_sources")]
    pub sources: Vec<String>,
    #[serde(default = "default_hours")]
    pub hours: i64,
    #[serde(default)]
    pub agent_ids: Vec<String>,
}

fn default_sources() -> Vec<String> {
    vec![
        "tool1".into(),
        "tool2".into(),
        "tool3".into(),
        "tool4".into(),
        "tool5".into(),
    ]
}
fn default_hours() -> i64 {
    168
}

pub async fn run_report(
    State(state): State<SharedState>,
    Json(body): Json<RunReportInput>,
) -> ApiResult<Value> {
    let hours = body.hours.clamp(1, 24 * 365);
    let now = openendpoint_common::now_ms();
    let from = now - hours * 3_600_000;
    let agents: Option<Vec<String>> = if body.agent_ids.is_empty() {
        None
    } else {
        Some(body.agent_ids.clone())
    };
    let has = |k: &str| body.sources.iter().any(|s| s == k);

    let mut sections = serde_json::Map::new();

    // Tool 1: Hardware & Energy
    if has("tool1") {
        let rate = get_f64(&state, "electricity_rate", 0.87).await;
        let currency = get_setting(&state, "currency")
            .await
            .ok()
            .flatten()
            .unwrap_or_else(|| "USD".into());

        let row = sqlx::query(
            "WITH s AS (
                SELECT agent_id, ts, cpu_pct, mem_used, mem_total, cpu_temp_c, gpu_temp_c, system_power_w,
                       LAG(ts) OVER (PARTITION BY agent_id ORDER BY ts) AS prev
                FROM metrics
                WHERE ts >= $1 AND ts <= $2
                  AND ($3::text[] IS NULL OR agent_id = ANY($3))
             ), d AS (
                SELECT *, CASE WHEN prev IS NULL THEN 0.0::double precision
                          ELSE LEAST((ts - prev)::double precision / 1000.0, 300.0) END AS dt
                FROM s
             )
             SELECT COUNT(*)::bigint AS samples,
                    AVG(cpu_pct)::double precision AS cpu_mean,
                    AVG(CASE WHEN mem_total > 0 THEN mem_used::double precision * 100.0 / mem_total::double precision END)::double precision AS mem_mean,
                    MAX(cpu_temp_c)::double precision AS cpu_temp_max,
                    MAX(gpu_temp_c)::double precision AS gpu_temp_max,
                    AVG(system_power_w)::double precision AS power_mean_w,
                    (COALESCE(SUM(COALESCE(system_power_w, 0.0) * dt), 0.0) / 3600000.0)::double precision AS total_kwh
             FROM d",
        )
        .bind(from)
        .bind(now)
        .bind(&agents)
        .fetch_one(&state.db)
        .await?;

        let per_computer_rows = sqlx::query(
            "WITH s AS (
                SELECT agent_id, ts, system_power_w,
                       LAG(ts) OVER (PARTITION BY agent_id ORDER BY ts) AS prev
                FROM metrics
                WHERE ts >= $1 AND ts <= $2
                  AND ($3::text[] IS NULL OR agent_id = ANY($3))
             ), d AS (
                SELECT *, CASE WHEN prev IS NULL THEN 0.0::double precision
                          ELSE LEAST((ts - prev)::double precision / 1000.0, 300.0) END AS dt
                FROM s
             )
             SELECT d.agent_id,
                    COALESCE(a.name, d.agent_id) AS name,
                    COALESCE(a.hostname, '') AS hostname,
                    COALESCE(SUM(dt), 0.0)::double precision AS runtime_seconds,
                    COALESCE(SUM(COALESCE(system_power_w, 0.0) * dt) / NULLIF(SUM(dt), 0.0), 0.0)::double precision AS power_mean_w,
                    (COALESCE(SUM(COALESCE(system_power_w, 0.0) * dt), 0.0) / 3600000.0)::double precision AS total_kwh
             FROM d
             LEFT JOIN agents a ON a.id = d.agent_id
             GROUP BY d.agent_id, a.name, a.hostname
             ORDER BY total_kwh DESC",
        )
        .bind(from)
        .bind(now)
        .bind(&agents)
        .fetch_all(&state.db)
        .await?;

        use sqlx::Row;
        let total_kwh: f64 = row.try_get("total_kwh").unwrap_or(0.0);
        let per_computer: Vec<Value> = per_computer_rows
            .iter()
            .map(|r| {
                let kwh: f64 = r.try_get("total_kwh").unwrap_or(0.0);
                json!({
                    "agent_id": r.get::<String, _>("agent_id"),
                    "name": r.get::<String, _>("name"),
                    "hostname": r.get::<String, _>("hostname"),
                    "runtime_seconds": r.try_get::<f64, _>("runtime_seconds").unwrap_or(0.0),
                    "power_mean_w": r.try_get::<f64, _>("power_mean_w").unwrap_or(0.0),
                    "total_kwh": kwh,
                    "cost": kwh * rate,
                })
            })
            .collect();

        sections.insert(
            "tool1".into(),
            json!({
                "samples": row.get::<i64, _>("samples"),
                "cpu_mean": row.get::<Option<f64>, _>("cpu_mean"),
                "mem_mean": row.get::<Option<f64>, _>("mem_mean"),
                "cpu_temp_max": row.get::<Option<f64>, _>("cpu_temp_max"),
                "gpu_temp_max": row.get::<Option<f64>, _>("gpu_temp_max"),
                "power_mean_w": row.get::<Option<f64>, _>("power_mean_w"),
                "total_kwh": total_kwh,
                "cost": total_kwh * rate,
                "currency": currency,
                "electricity_rate": rate,
                "computers_count": per_computer.len(),
                "per_computer": per_computer,
            }),
        );
    }

    // Tool 2: Computer Logs
    if has("tool2") {
        let counts_rows = sqlx::query(
            "SELECT severity, COUNT(*)::bigint AS n FROM logs
             WHERE ts >= $1 AND ts <= $2 AND ($3::text[] IS NULL OR agent_id = ANY($3))
             GROUP BY severity",
        )
        .bind(from)
        .bind(now)
        .bind(&agents)
        .fetch_all(&state.db)
        .await?;

        let mut by_severity = serde_json::Map::new();
        let mut total_logs = 0i64;
        for r in &counts_rows {
            use sqlx::Row;
            let sev: String = r.get("severity");
            let n: i64 = r.get("n");
            total_logs += n;
            by_severity.insert(sev, json!(n));
        }

        let recent_rows = sqlx::query(
            "SELECT l.id, l.ts, l.severity, l.category, l.source, l.message, a.name AS agent_name
             FROM logs l LEFT JOIN agents a ON a.id = l.agent_id
             WHERE l.ts >= $1 AND l.ts <= $2
               AND ($3::text[] IS NULL OR l.agent_id = ANY($3))
               AND l.severity IN ('security', 'critical', 'error')
             ORDER BY l.ts DESC LIMIT 20",
        )
        .bind(from)
        .bind(now)
        .bind(&agents)
        .fetch_all(&state.db)
        .await?;

        let highlights: Vec<Value> = recent_rows
            .iter()
            .map(|r| {
                use sqlx::Row;
                json!({
                    "id": r.get::<i64, _>("id"),
                    "ts": r.get::<i64, _>("ts"),
                    "severity": r.get::<String, _>("severity"),
                    "category": r.get::<String, _>("category"),
                    "source": r.get::<String, _>("source"),
                    "message": r.get::<String, _>("message"),
                    "agent_name": r.get::<Option<String>, _>("agent_name"),
                })
            })
            .collect();

        sections.insert(
            "tool2".into(),
            json!({
                "total_logs": total_logs,
                "by_severity": by_severity,
                "highlights": highlights,
            }),
        );
    }

    // Tool 3: Computer Inventory
    if has("tool3") {
        let rows = sqlx::query(
            "SELECT a.id, a.name, a.hostname, a.os, a.arch, a.version, a.last_seen, a.disabled, a.tags, a.notes,
                    a.organization, a.location, a.department, a.cpu_model, a.mac_addresses,
                    m.mem_total, m.disk_total
             FROM agents a
             LEFT JOIN LATERAL (
                 SELECT mem_total, disk_total FROM metrics WHERE agent_id = a.id ORDER BY ts DESC LIMIT 1
             ) m ON TRUE
             WHERE ($1::text[] IS NULL OR a.id = ANY($1))
             ORDER BY LOWER(a.name)",
        )
        .bind(&agents)
        .fetch_all(&state.db)
        .await?;

        let mut online = 0usize;
        let mut linux = 0usize;
        let mut windows = 0usize;
        let mut total_ram = 0i64;
        let mut total_disk = 0i64;
        let mut items = Vec::with_capacity(rows.len());
        for r in &rows {
            use sqlx::Row;
            let last_seen: Option<i64> = r.get("last_seen");
            let disabled: bool = r.get("disabled");
            let is_online = last_seen.map(|t| now - t < 120_000).unwrap_or(false) && !disabled;
            if is_online {
                online += 1;
            }
            let os: String = r.get("os");
            if os.eq_ignore_ascii_case("linux") {
                linux += 1;
            } else if os.eq_ignore_ascii_case("windows") {
                windows += 1;
            }
            let ram: Option<i64> = r.get("mem_total");
            let disk: Option<i64> = r.get("disk_total");
            total_ram += ram.unwrap_or(0);
            total_disk += disk.unwrap_or(0);
            items.push(json!({
                "id": r.get::<String, _>("id"),
                "name": r.get::<String, _>("name"),
                "hostname": r.get::<String, _>("hostname"),
                "os": os,
                "arch": r.get::<String, _>("arch"),
                "version": r.get::<String, _>("version"),
                "online": is_online,
                "mem_total": ram,
                "disk_total": disk,
                "tags": r.get::<Value, _>("tags"),
                "notes": r.get::<String, _>("notes"),
                "organization": r.get::<String, _>("organization"),
                "location": r.get::<String, _>("location"),
                "department": r.get::<String, _>("department"),
                "cpu_model": r.get::<String, _>("cpu_model"),
                "mac_addresses": r.get::<Value, _>("mac_addresses"),
            }));
        }

        sections.insert(
            "tool3".into(),
            json!({
                "total": items.len(),
                "online": online,
                "linux": linux,
                "windows": windows,
                "total_ram_bytes": total_ram,
                "total_disk_bytes": total_disk,
                "computers": items,
            }),
        );
    }

    // Tool 4: Remote & Software Deployment
    if has("tool4") {
        let pkg_count: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM software_packages")
            .fetch_one(&state.db)
            .await?;
        let jobs_rows = sqlx::query(
            "SELECT status, COUNT(*)::bigint AS n FROM deployment_jobs
             WHERE created_at >= $1 AND ($2::text[] IS NULL OR agent_id = ANY($2))
             GROUP BY status",
        )
        .bind(from)
        .bind(&agents)
        .fetch_all(&state.db)
        .await?;
        let mut jobs_by_status = serde_json::Map::new();
        let mut total_jobs = 0i64;
        for r in &jobs_rows {
            use sqlx::Row;
            let st: String = r.get("status");
            let n: i64 = r.get("n");
            total_jobs += n;
            jobs_by_status.insert(st, json!(n));
        }
        let remote_count: (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM remote_actions WHERE created_at >= $1 AND ($2::text[] IS NULL OR agent_id = ANY($2))",
        )
        .bind(from)
        .bind(&agents)
        .fetch_one(&state.db)
        .await?;

        sections.insert(
            "tool4".into(),
            json!({
                "packages": pkg_count.0,
                "deployments_total": total_jobs,
                "deployments_by_status": jobs_by_status,
                "remote_actions": remote_count.0,
            }),
        );
    }

    // Tool 5: Alerting
    if has("tool5") {
        let alert_rows = sqlx::query(
            "SELECT status, COUNT(*)::bigint AS n FROM alerts
             WHERE created_at >= $1 AND ($2::text[] IS NULL OR agent_id = ANY($2))
             GROUP BY status",
        )
        .bind(from)
        .bind(&agents)
        .fetch_all(&state.db)
        .await?;
        let mut by_status = serde_json::Map::new();
        let mut total_alerts = 0i64;
        for r in &alert_rows {
            use sqlx::Row;
            let st: String = r.get("status");
            let n: i64 = r.get("n");
            total_alerts += n;
            by_status.insert(st, json!(n));
        }
        let rules_enabled: (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM alert_rules WHERE enabled = TRUE")
                .fetch_one(&state.db)
                .await?;
        let rules_total: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM alert_rules")
            .fetch_one(&state.db)
            .await?;

        sections.insert(
            "tool5".into(),
            json!({
                "total_alerts": total_alerts,
                "by_status": by_status,
                "rules_enabled": rules_enabled.0,
                "rules_total": rules_total.0,
            }),
        );
    }

    Ok(Json(json!({
        "generated_at": now,
        "range": { "from": from, "to": now, "hours": hours },
        "sources": body.sources,
        "sections": sections,
    })))
}

// ---------------------------------------------------------------------------
// Custom Dashboards CRUD
// ---------------------------------------------------------------------------

pub async fn list_dashboards(State(state): State<SharedState>) -> ApiResult<Value> {
    let rows = sqlx::query(
        "SELECT id, name, description, widgets, hours, created_by, created_at, updated_at
         FROM custom_dashboards ORDER BY updated_at DESC",
    )
    .fetch_all(&state.db)
    .await?;

    let dashboards: Vec<Value> = rows
        .iter()
        .map(|r| {
            use sqlx::Row;
            json!({
                "id": r.get::<String, _>("id"),
                "name": r.get::<String, _>("name"),
                "description": r.get::<String, _>("description"),
                "widgets": r.get::<Value, _>("widgets"),
                "hours": r.get::<i32, _>("hours"),
                "created_by": r.get::<String, _>("created_by"),
                "created_at": r.get::<i64, _>("created_at"),
                "updated_at": r.get::<i64, _>("updated_at"),
            })
        })
        .collect();
    Ok(Json(json!({ "dashboards": dashboards })))
}

#[derive(Deserialize)]
pub struct DashboardTemplateInput {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub widgets: Value,
    #[serde(default = "default_dash_hours")]
    pub hours: i32,
}
fn default_dash_hours() -> i32 {
    24
}

pub async fn create_dashboard(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Json(body): Json<DashboardTemplateInput>,
) -> Result<impl IntoResponse, AppError> {
    require_operator(&claims)?;
    let name = body.name.trim();
    if name.is_empty() || name.len() > 120 {
        return Err(AppError::bad("dashboard name must be 1-120 characters"));
    }
    let id = uuid::Uuid::new_v4().to_string();
    let now = openendpoint_common::now_ms();
    sqlx::query(
        "INSERT INTO custom_dashboards (id, name, description, widgets, hours, created_by, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $7)",
    )
    .bind(&id)
    .bind(name)
    .bind(body.description.trim())
    .bind(&body.widgets)
    .bind(body.hours.clamp(1, 720))
    .bind(&claims.username)
    .bind(now)
    .execute(&state.db)
    .await?;

    audit(&state, &claims.username, "dashboard.create", name).await;
    Ok((axum::http::StatusCode::CREATED, Json(json!({ "id": id }))))
}

pub async fn update_dashboard(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<String>,
    Json(body): Json<DashboardTemplateInput>,
) -> ApiResult<Value> {
    require_operator(&claims)?;
    let name = body.name.trim();
    if name.is_empty() || name.len() > 120 {
        return Err(AppError::bad("dashboard name must be 1-120 characters"));
    }
    let res = sqlx::query(
        "UPDATE custom_dashboards SET name = $1, description = $2, widgets = $3, hours = $4, updated_at = $5 WHERE id = $6",
    )
    .bind(name)
    .bind(body.description.trim())
    .bind(&body.widgets)
    .bind(body.hours.clamp(1, 720))
    .bind(openendpoint_common::now_ms())
    .bind(&id)
    .execute(&state.db)
    .await?;
    if res.rows_affected() == 0 {
        return Err(AppError::NotFound("dashboard not found".into()));
    }
    audit(&state, &claims.username, "dashboard.update", &id).await;
    Ok(Json(json!({ "ok": true })))
}

pub async fn delete_dashboard(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<String>,
) -> Result<impl IntoResponse, AppError> {
    require_operator(&claims)?;
    sqlx::query("DELETE FROM custom_dashboards WHERE id = $1")
        .bind(&id)
        .execute(&state.db)
        .await?;
    audit(&state, &claims.username, "dashboard.delete", &id).await;
    Ok(Json(json!({ "ok": true })))
}
