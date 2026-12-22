use crate::error::{ApiResult, AppError};
use crate::state::{get_f64, get_setting, SharedState};
use axum::extract::{Query, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Deserialize)]
pub struct ReportQuery {
    pub from: Option<i64>,
    pub to: Option<i64>,
    pub hours: Option<f64>,
    pub agent_ids: Option<String>,
    pub agent_id: Option<String>,
    pub bucket: Option<String>,
    pub format: Option<String>,
}

struct ReportParams {
    from: i64,
    to: i64,
    agents: Vec<String>,
    bucket_ms: i64,
    bucket_label: String,
}

fn parse_params(q: &ReportQuery) -> Result<ReportParams, AppError> {
    let now = phoenix_common::now_ms();
    let to = q.to.unwrap_or(now).min(now + 60_000);
    let from = q
        .from
        .unwrap_or(to - (q.hours.unwrap_or(168.0) * 3_600_000.0) as i64);
    if to <= from {
        return Err(AppError::bad("`to` must be after `from`"));
    }
    if to - from > 400 * 86_400_000 {
        return Err(AppError::bad("report range is limited to 400 days"));
    }
    let mut agents: Vec<String> = Vec::new();
    if let Some(ids) = &q.agent_ids {
        agents.extend(ids.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()));
    }
    if let Some(id) = &q.agent_id {
        if !id.is_empty() {
            agents.push(id.clone());
        }
    }
    agents.sort();
    agents.dedup();

    let span = to - from;
    let (bucket_ms, label) = match q.bucket.as_deref() {
        Some("hour") => (3_600_000, "hour"),
        Some("day") => (86_400_000, "day"),
        Some("week") => (7 * 86_400_000, "week"),
        Some("month") => (30 * 86_400_000, "month"),
        _ => {
            if span <= 2 * 86_400_000 {
                (3_600_000, "hour")
            } else if span <= 14 * 86_400_000 {
                (6 * 3_600_000, "6 hours")
            } else if span <= 180 * 86_400_000 {
                (86_400_000, "day")
            } else {
                (7 * 86_400_000, "week")
            }
        }
    };
    Ok(ReportParams {
        from,
        to,
        agents,
        bucket_ms,
        bucket_label: label.into(),
    })
}

fn agent_filter_sql(agents: &[String]) -> String {
    if agents.is_empty() {
        String::new()
    } else {
        format!(
            " AND agent_id IN ({})",
            agents.iter().map(|_| "?").collect::<Vec<_>>().join(",")
        )
    }
}

#[derive(Serialize, Default)]
pub struct AgentTotals {
    pub agent_id: String,
    pub name: String,
    pub hostname: String,
    pub samples: i64,
    pub runtime_seconds: f64,
    pub cpu_pct_mean: Option<f64>,
    pub mem_pct_mean: Option<f64>,
    pub cpu_temp_mean: Option<f64>,
    pub cpu_temp_max: Option<f64>,
    pub gpu_temp_mean: Option<f64>,
    pub gpu_temp_max: Option<f64>,
    pub cpu_power_mean_w: f64,
    pub gpu_power_mean_w: f64,
    pub system_power_mean_w: f64,
    pub system_power_peak_w: Option<f64>,
    pub cpu_kwh: f64,
    pub gpu_kwh: f64,
    pub total_kwh: f64,
    pub cost: f64,
    pub fps_avg_mean: Option<f64>,
    pub fps_max: Option<f64>,
    pub fps_low1: Option<f64>,
}

/// Read a numeric aggregate without assuming whether SQLite stored it as
/// INTEGER or REAL. `SUM()` of zeros and `COALESCE(..., 0)` can return an
/// integer even when the Rust side expects `f64`, which previously panicked.
fn opt_f64(row: &sqlx::sqlite::SqliteRow, column: &str) -> Option<f64> {
    use sqlx::Row;
    if let Ok(value) = row.try_get::<Option<f64>, _>(column) {
        return value;
    }
    if let Ok(value) = row.try_get::<Option<i64>, _>(column) {
        return value.map(|v| v as f64);
    }
    row.try_get::<Option<String>, _>(column)
        .ok()
        .flatten()
        .and_then(|v| v.parse::<f64>().ok())
}

fn f64_val(row: &sqlx::sqlite::SqliteRow, column: &str) -> f64 {
    opt_f64(row, column).unwrap_or(0.0)
}

fn totals_sql(filter: &str) -> String {
    format!(
        "WITH s AS (
            SELECT agent_id, ts, cpu_pct, mem_used, mem_total, cpu_temp_c, gpu_temp_c,
                   cpu_power_w, gpu_power_w, system_power_w, fps_avg, fps_max, fps_low1,
                   LAG(ts) OVER (PARTITION BY agent_id ORDER BY ts) AS prev
            FROM metrics WHERE ts >= ? AND ts <= ?{filter}
         ), d AS (
            SELECT *, CASE WHEN prev IS NULL THEN 0
                      ELSE MIN((ts - prev) / 1000.0, 300.0) END AS dt
            FROM s
         )
         SELECT agent_id,
                COUNT(*) AS samples,
                SUM(dt) AS runtime_seconds,
                AVG(cpu_pct) AS cpu_pct_mean,
                AVG(CASE WHEN mem_total > 0 THEN mem_used * 100.0 / mem_total END) AS mem_pct_mean,
                AVG(cpu_temp_c) AS cpu_temp_mean,
                MAX(cpu_temp_c) AS cpu_temp_max,
                AVG(gpu_temp_c) AS gpu_temp_mean,
                MAX(gpu_temp_c) AS gpu_temp_max,
                COALESCE(SUM(COALESCE(cpu_power_w,0) * dt) / NULLIF(SUM(dt),0), 0) AS cpu_mean_w,
                COALESCE(SUM(COALESCE(gpu_power_w,0) * dt) / NULLIF(SUM(dt),0), 0) AS gpu_mean_w,
                COALESCE(SUM(COALESCE(system_power_w,0) * dt) / NULLIF(SUM(dt),0), 0) AS system_mean_w,
                MAX(system_power_w) AS system_peak_w,
                COALESCE(SUM(COALESCE(cpu_power_w,0) * dt), 0) / 3_600_000.0 AS cpu_kwh,
                COALESCE(SUM(COALESCE(gpu_power_w,0) * dt), 0) / 3_600_000.0 AS gpu_kwh,
                COALESCE(SUM(COALESCE(system_power_w,0) * dt), 0) / 3_600_000.0 AS total_kwh,
                AVG(fps_avg) AS fps_avg_mean,
                MAX(fps_max) AS fps_max,
                MIN(fps_low1) AS fps_low1
         FROM d GROUP BY agent_id ORDER BY total_kwh DESC"
    )
}

async fn fetch_totals(
    state: &SharedState,
    p: &ReportParams,
) -> Result<Vec<AgentTotals>, AppError> {
    let filter = agent_filter_sql(&p.agents);
    let sql = totals_sql(&filter);
    let mut q = sqlx::query(&sql).bind(p.from).bind(p.to);
    for a in &p.agents {
        q = q.bind(a);
    }
    let rows = q.fetch_all(&state.db).await?;
    let rate = get_f64(&state.db, "electricity_rate", 0.87).await;
    let mut out = Vec::new();
    for r in rows {
        use sqlx::Row;
        let agent_id: String = r.get("agent_id");
        let (name, hostname): (String, String) = sqlx::query_as(
            "SELECT name, hostname FROM agents WHERE id = ?",
        )
        .bind(&agent_id)
        .fetch_optional(&state.db)
        .await?
        .unwrap_or_else(|| (agent_id.clone(), String::new()));
        let total_kwh = f64_val(&r, "total_kwh");
        out.push(AgentTotals {
            agent_id,
            name,
            hostname,
            samples: r.get("samples"),
            runtime_seconds: f64_val(&r, "runtime_seconds"),
            cpu_pct_mean: opt_f64(&r, "cpu_pct_mean"),
            mem_pct_mean: opt_f64(&r, "mem_pct_mean"),
            cpu_temp_mean: opt_f64(&r, "cpu_temp_mean"),
            cpu_temp_max: opt_f64(&r, "cpu_temp_max"),
            gpu_temp_mean: opt_f64(&r, "gpu_temp_mean"),
            gpu_temp_max: opt_f64(&r, "gpu_temp_max"),
            cpu_power_mean_w: f64_val(&r, "cpu_mean_w"),
            gpu_power_mean_w: f64_val(&r, "gpu_mean_w"),
            system_power_mean_w: f64_val(&r, "system_mean_w"),
            system_power_peak_w: opt_f64(&r, "system_peak_w"),
            cpu_kwh: f64_val(&r, "cpu_kwh"),
            gpu_kwh: f64_val(&r, "gpu_kwh"),
            total_kwh,
            cost: total_kwh * rate,
            fps_avg_mean: opt_f64(&r, "fps_avg_mean"),
            fps_max: opt_f64(&r, "fps_max"),
            fps_low1: opt_f64(&r, "fps_low1"),
        });
    }
    Ok(out)
}

async fn fetch_series(
    state: &SharedState,
    p: &ReportParams,
    rate: f64,
) -> Result<Vec<Value>, AppError> {
    let filter = agent_filter_sql(&p.agents);
    let sql = format!(
        "WITH s AS (
            SELECT agent_id, ts, cpu_pct, mem_used, mem_total, cpu_temp_c, gpu_temp_c,
                   cpu_power_w, gpu_power_w, system_power_w,
                   LAG(ts) OVER (PARTITION BY agent_id ORDER BY ts) AS prev
            FROM metrics WHERE ts >= ? AND ts <= ?{filter}
         ), d AS (
            SELECT *, CASE WHEN prev IS NULL THEN 0
                      ELSE MIN((ts - prev) / 1000.0, 300.0) END AS dt
            FROM s
         )
         SELECT (ts / ?) * ? AS bucket,
                COALESCE(SUM(COALESCE(system_power_w,0) * dt), 0) / 3_600_000.0 AS kwh,
                COALESCE(SUM(COALESCE(cpu_power_w,0) * dt) / NULLIF(SUM(dt),0), 0) AS cpu_mean_w,
                COALESCE(SUM(COALESCE(gpu_power_w,0) * dt) / NULLIF(SUM(dt),0), 0) AS gpu_mean_w,
                COALESCE(SUM(COALESCE(system_power_w,0) * dt) / NULLIF(SUM(dt),0), 0) AS system_mean_w,
                MAX(system_power_w) AS system_peak_w,
                AVG(cpu_pct) AS cpu_pct,
                AVG(CASE WHEN mem_total > 0 THEN mem_used * 100.0 / mem_total END) AS mem_pct,
                AVG(cpu_temp_c) AS cpu_temp_c,
                AVG(gpu_temp_c) AS gpu_temp_c
         FROM d GROUP BY bucket ORDER BY bucket ASC"
    );
    let mut q = sqlx::query(&sql).bind(p.from).bind(p.to);
    for a in &p.agents {
        q = q.bind(a);
    }
    q = q.bind(p.bucket_ms).bind(p.bucket_ms);
    let rows = q.fetch_all(&state.db).await?;
    Ok(rows
        .iter()
        .map(|r| {
            use sqlx::Row;
            let kwh = f64_val(r, "kwh");
            json!({
                "ts": r.get::<i64,_>("bucket"),
                "kwh": kwh,
                "cost": kwh * rate,
                "cpu_mean_w": opt_f64(r, "cpu_mean_w"),
                "gpu_mean_w": opt_f64(r, "gpu_mean_w"),
                "system_mean_w": opt_f64(r, "system_mean_w"),
                "system_peak_w": opt_f64(r, "system_peak_w"),
                "cpu_pct": opt_f64(r, "cpu_pct"),
                "mem_pct": opt_f64(r, "mem_pct"),
                "cpu_temp_c": opt_f64(r, "cpu_temp_c"),
                "gpu_temp_c": opt_f64(r, "gpu_temp_c"),
            })
        })
        .collect())
}

async fn fetch_overall(
    state: &SharedState,
    p: &ReportParams,
) -> Result<Value, AppError> {
    let filter = agent_filter_sql(&p.agents);
    let sql = format!(
        "WITH s AS (
            SELECT agent_id, ts, cpu_pct, mem_used, mem_total, cpu_temp_c, gpu_temp_c,
                   cpu_power_w, gpu_power_w, system_power_w,
                   LAG(ts) OVER (PARTITION BY agent_id ORDER BY ts) AS prev
            FROM metrics WHERE ts >= ? AND ts <= ?{filter}
         ), d AS (
            SELECT *, CASE WHEN prev IS NULL THEN 0
                      ELSE MIN((ts - prev) / 1000.0, 300.0) END AS dt
            FROM s
         )
         SELECT COUNT(*) samples,
                COALESCE(SUM(dt),0) runtime_seconds,
                AVG(cpu_pct) cpu_pct_mean,
                AVG(CASE WHEN mem_total > 0 THEN mem_used * 100.0 / mem_total END) mem_pct_mean,
                AVG(cpu_temp_c) cpu_temp_mean, MAX(cpu_temp_c) cpu_temp_max,
                AVG(gpu_temp_c) gpu_temp_mean, MAX(gpu_temp_c) gpu_temp_max,
                COALESCE(SUM(COALESCE(cpu_power_w,0) * dt) / NULLIF(SUM(dt),0), 0) cpu_mean_w,
                COALESCE(SUM(COALESCE(gpu_power_w,0) * dt) / NULLIF(SUM(dt),0), 0) gpu_mean_w,
                COALESCE(SUM(COALESCE(system_power_w,0) * dt) / NULLIF(SUM(dt),0), 0) system_mean_w,
                MAX(system_power_w) system_peak_w,
                COALESCE(SUM(COALESCE(cpu_power_w,0) * dt),0)/3_600_000.0 cpu_kwh,
                COALESCE(SUM(COALESCE(gpu_power_w,0) * dt),0)/3_600_000.0 gpu_kwh,
                COALESCE(SUM(COALESCE(system_power_w,0) * dt),0)/3_600_000.0 total_kwh
         FROM d"
    );
    let mut q = sqlx::query(&sql).bind(p.from).bind(p.to);
    for a in &p.agents {
        q = q.bind(a);
    }
    let r = q.fetch_one(&state.db).await?;
    use sqlx::Row;
    Ok(json!({
        "samples": r.get::<i64,_>("samples"),
        "runtime_seconds": f64_val(&r, "runtime_seconds"),
        "cpu_pct_mean": opt_f64(&r, "cpu_pct_mean"),
        "mem_pct_mean": opt_f64(&r, "mem_pct_mean"),
        "cpu_temp_mean": opt_f64(&r, "cpu_temp_mean"),
        "cpu_temp_max": opt_f64(&r, "cpu_temp_max"),
        "gpu_temp_mean": opt_f64(&r, "gpu_temp_mean"),
        "gpu_temp_max": opt_f64(&r, "gpu_temp_max"),
        "cpu_mean_w": f64_val(&r, "cpu_mean_w"),
        "gpu_mean_w": f64_val(&r, "gpu_mean_w"),
        "system_mean_w": f64_val(&r, "system_mean_w"),
        "system_peak_w": opt_f64(&r, "system_peak_w"),
        "cpu_kwh": f64_val(&r, "cpu_kwh"),
        "gpu_kwh": f64_val(&r, "gpu_kwh"),
        "total_kwh": f64_val(&r, "total_kwh"),
    }))
}

pub async fn power_report(
    State(state): State<SharedState>,
    Query(q): Query<ReportQuery>,
) -> ApiResult<Value> {
    let p = parse_params(&q)?;
    let rate = get_f64(&state.db, "electricity_rate", 0.87).await;
    let currency = get_setting(&state.db, "currency")
        .await
        .ok()
        .flatten()
        .unwrap_or_else(|| "USD".into());
    let totals = fetch_totals(&state, &p).await?;
    let overall = fetch_overall(&state, &p).await?;
    let series = fetch_series(&state, &p, rate).await?;
    let total_kwh = totals.iter().map(|t| t.total_kwh).sum::<f64>();
    let total_cost = total_kwh * rate;
    Ok(Json(json!({
        "range": {"from": p.from, "to": p.to},
        "bucket_ms": p.bucket_ms,
        "bucket_label": p.bucket_label,
        "electricity_rate": rate,
        "currency": currency,
        "totals": {
            "kwh": total_kwh,
            "cost": total_cost,
            "cpu_kwh": totals.iter().map(|t| t.cpu_kwh).sum::<f64>(),
            "gpu_kwh": totals.iter().map(|t| t.gpu_kwh).sum::<f64>(),
            "agents": totals.len(),
            "samples": totals.iter().map(|t| t.samples).sum::<i64>(),
        },
        "overall": overall,
        "agents": totals,
        "series": series,
    })))
}

pub async fn export_report(
    State(state): State<SharedState>,
    Query(q): Query<ReportQuery>,
) -> Result<Response, AppError> {
    let p = parse_params(&q)?;
    let rate = get_f64(&state.db, "electricity_rate", 0.87).await;
    let totals = fetch_totals(&state, &p).await?;
    let currency = get_setting(&state.db, "currency")
        .await
        .ok()
        .flatten()
        .unwrap_or_else(|| "USD".into());

    let mut csv = String::from(
        "agent,hostname,samples,runtime_hours,cpu_mean_w,gpu_mean_w,system_mean_w,system_peak_w,cpu_kwh,gpu_kwh,total_kwh,cost,currency,cpu_pct_mean,mem_pct_mean,cpu_temp_mean,cpu_temp_max,gpu_temp_mean,gpu_temp_max\n",
    );
    for t in &totals {
        csv.push_str(&format!(
            "\"{}\",\"{}\",{},{:.3},{:.2},{:.2},{:.2},{},{:.4},{:.4},{:.4},{:.4},{},{},{},{},{},{},{}\n",
            t.name.replace('"', "'"),
            t.hostname.replace('"', "'"),
            t.samples,
            t.runtime_seconds / 3600.0,
            t.cpu_power_mean_w,
            t.gpu_power_mean_w,
            t.system_power_mean_w,
            t.system_power_peak_w.map(|v| format!("{v:.2}")).unwrap_or_default(),
            t.cpu_kwh,
            t.gpu_kwh,
            t.total_kwh,
            t.cost,
            currency,
            opt(t.cpu_pct_mean),
            opt(t.mem_pct_mean),
            opt(t.cpu_temp_mean),
            opt(t.cpu_temp_max),
            opt(t.gpu_temp_mean),
            opt(t.gpu_temp_max),
        ));
    }
    let total_kwh: f64 = totals.iter().map(|t| t.total_kwh).sum();
    csv.push_str(&format!(
        "\"TOTAL\",\"\",{},{:.3},{:.2},{:.2},{:.2},,{:.4},{:.4},{:.4},{:.4},{},,,,,,,\n",
        totals.iter().map(|t| t.samples).sum::<i64>(),
        totals.iter().map(|t| t.runtime_seconds).sum::<f64>() / 3600.0,
        totals.iter().map(|t| t.cpu_power_mean_w).sum::<f64>() / totals.len().max(1) as f64,
        totals.iter().map(|t| t.gpu_power_mean_w).sum::<f64>() / totals.len().max(1) as f64,
        totals.iter().map(|t| t.system_power_mean_w).sum::<f64>() / totals.len().max(1) as f64,
        totals.iter().map(|t| t.cpu_kwh).sum::<f64>(),
        totals.iter().map(|t| t.gpu_kwh).sum::<f64>(),
        total_kwh,
        total_kwh * rate,
        currency,
    ));
    let filename = format!(
        "phoenix-power-report-{}-{}.csv",
        chrono::DateTime::from_timestamp_millis(p.from)
            .map(|d| d.format("%Y%m%d").to_string())
            .unwrap_or_default(),
        chrono::DateTime::from_timestamp_millis(p.to)
            .map(|d| d.format("%Y%m%d").to_string())
            .unwrap_or_default(),
    );
    Ok((
        [
            (header::CONTENT_TYPE, "text/csv; charset=utf-8"),
            (
                header::CONTENT_DISPOSITION,
                Box::leak(format!("attachment; filename=\"{filename}\"").into_boxed_str()) as &str,
            ),
        ],
        csv,
    )
        .into_response())
}

fn opt(v: Option<f64>) -> String {
    v.map(|x| format!("{x:.1}")).unwrap_or_default()
}
