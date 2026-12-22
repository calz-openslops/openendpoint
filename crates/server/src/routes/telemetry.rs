use crate::error::{ApiResult, AppError};
use crate::state::{get_f64, get_setting, SharedState};
use axum::extract::{Path, Query, State};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::FromRow;

fn clamp_range(from: Option<i64>, to: Option<i64>, hours: Option<f64>) -> (i64, i64) {
    let now = phoenix_common::now_ms();
    let to = to.unwrap_or(now).min(now + 60_000);
    let from = from.unwrap_or(to - (hours.unwrap_or(24.0) * 3_600_000.0) as i64);
    let from = from.max(to - 370 * 86_400_000);
    (from.min(to - 1000), to)
}

#[derive(Deserialize)]
pub struct DashboardQuery {
    pub hours: Option<f64>,
    pub agent_id: Option<String>,
    pub from: Option<i64>,
    pub to: Option<i64>,
}

#[derive(FromRow)]
struct MetricSummary {
    cpu_mean: Option<f64>,
    mem_mean: Option<f64>,
    sys_mean: Option<f64>,
    cpu_temp_max: Option<f64>,
    gpu_temp_max: Option<f64>,
    samples: i64,
}

pub async fn dashboard(
    State(state): State<SharedState>,
    Query(q): Query<DashboardQuery>,
) -> ApiResult<Value> {
    let (from, to) = clamp_range(q.from, q.to, q.hours);
    let agent = q.agent_id.filter(|a| !a.is_empty());
    let now = phoenix_common::now_ms();
    let rate = get_f64(&state.db, "electricity_rate", 0.87).await;
    let currency = get_setting(&state.db, "currency")
        .await
        .ok()
        .flatten()
        .unwrap_or_else(|| "USD".into());

    let summary = sqlx::query_as::<_, MetricSummary>(
        "SELECT AVG(cpu_pct) cpu_mean,
                AVG(CASE WHEN mem_total > 0 THEN mem_used * 100.0 / mem_total END) mem_mean,
                AVG(system_power_w) sys_mean,
                MAX(cpu_temp_c) cpu_temp_max,
                MAX(gpu_temp_c) gpu_temp_max,
                COUNT(*) samples
         FROM metrics WHERE ts >= ? AND ts <= ? AND (? IS NULL OR agent_id = ?)",
    )
    .bind(from)
    .bind(to)
    .bind(&agent)
    .bind(&agent)
    .fetch_one(&state.db)
    .await?;

    let energy: (Option<f64>,) = sqlx::query_as(
        "WITH s AS (
            SELECT agent_id, ts, system_power_w,
                   LAG(ts) OVER (PARTITION BY agent_id ORDER BY ts) AS prev
            FROM metrics WHERE ts >= ? AND ts <= ? AND (? IS NULL OR agent_id = ?)
         )
         SELECT SUM(system_power_w * CASE WHEN prev IS NULL THEN 0
                   ELSE MIN((ts - prev) / 1000.0, 300.0) END) / 3_600_000.0
         FROM s",
    )
    .bind(from)
    .bind(to)
    .bind(&agent)
    .bind(&agent)
    .fetch_one(&state.db)
    .await?;
    let kwh = energy.0.unwrap_or(0.0);

    let online: (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM agents WHERE disabled = 0 AND last_seen >= ?",
    )
    .bind(now - 120_000)
    .fetch_one(&state.db)
    .await?;
    let total_agents: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM agents")
        .fetch_one(&state.db)
        .await?;
    let open_alerts: (i64,) =
        sqlx::query_as("SELECT COUNT(*) FROM alerts WHERE status = 'open'")
            .fetch_one(&state.db)
            .await?;
    let security_events: (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM logs WHERE ts >= ? AND ts <= ? AND severity IN ('security','critical')",
    )
    .bind(from)
    .bind(to)
    .fetch_one(&state.db)
    .await?;

    let bucket = ((to - from) / 140).clamp(60_000, 3_600_000);
    let series: Vec<Value> = sqlx::query(
        "SELECT (ts / ?) * ? AS bucket,
                AVG(cpu_pct) cpu_pct,
                AVG(CASE WHEN mem_total > 0 THEN mem_used * 100.0 / mem_total END) mem_pct,
                AVG(cpu_temp_c) cpu_temp_c,
                AVG(gpu_temp_c) gpu_temp_c,
                AVG(gpu_pct) gpu_pct,
                AVG(cpu_power_w) cpu_power_w,
                AVG(gpu_power_w) gpu_power_w,
                AVG(system_power_w) system_power_w,
                AVG(net_rx_bps) net_rx_bps,
                AVG(net_tx_bps) net_tx_bps,
                AVG(fps_avg) fps_avg
         FROM metrics WHERE ts >= ? AND ts <= ? AND (? IS NULL OR agent_id = ?)
         GROUP BY bucket ORDER BY bucket ASC",
    )
    .bind(bucket)
    .bind(bucket)
    .bind(from)
    .bind(to)
    .bind(&agent)
    .bind(&agent)
    .fetch_all(&state.db)
    .await?
    .iter()
    .map(|row| {
        use sqlx::Row;
        json!({
            "ts": row.get::<i64, _>("bucket"),
            "cpu_pct": row.get::<Option<f64>, _>("cpu_pct"),
            "mem_pct": row.get::<Option<f64>, _>("mem_pct"),
            "cpu_temp_c": row.get::<Option<f64>, _>("cpu_temp_c"),
            "gpu_temp_c": row.get::<Option<f64>, _>("gpu_temp_c"),
            "gpu_pct": row.get::<Option<f64>, _>("gpu_pct"),
            "cpu_power_w": row.get::<Option<f64>, _>("cpu_power_w"),
            "gpu_power_w": row.get::<Option<f64>, _>("gpu_power_w"),
            "system_power_w": row.get::<Option<f64>, _>("system_power_w"),
            "net_rx_bps": row.get::<Option<f64>, _>("net_rx_bps"),
            "net_tx_bps": row.get::<Option<f64>, _>("net_tx_bps"),
            "fps_avg": row.get::<Option<f64>, _>("fps_avg"),
        })
    })
    .collect();

    let alerts: Vec<Value> = sqlx::query(
        "SELECT al.id, al.severity, al.title, al.message, al.status, al.created_at, al.agent_id, a.name agent_name
         FROM alerts al LEFT JOIN agents a ON a.id = al.agent_id
         ORDER BY al.created_at DESC LIMIT 8",
    )
    .fetch_all(&state.db)
    .await?
    .iter()
    .map(|r| {
        use sqlx::Row;
        json!({
            "id": r.get::<String,_>("id"),
            "severity": r.get::<String,_>("severity"),
            "title": r.get::<String,_>("title"),
            "message": r.get::<String,_>("message"),
            "status": r.get::<String,_>("status"),
            "created_at": r.get::<i64,_>("created_at"),
            "agent_id": r.get::<Option<String>,_>("agent_id"),
            "agent_name": r.get::<Option<String>,_>("agent_name"),
        })
    })
    .collect();

    let threats: Vec<Value> = sqlx::query(
        "SELECT l.id, l.ts, l.severity, l.category, l.source, l.message, l.agent_id, a.name agent_name
         FROM logs l LEFT JOIN agents a ON a.id = l.agent_id
         WHERE l.severity IN ('security','critical') ORDER BY l.ts DESC LIMIT 10",
    )
    .fetch_all(&state.db)
    .await?
    .iter()
    .map(|r| {
        use sqlx::Row;
        json!({
            "id": r.get::<i64,_>("id"),
            "ts": r.get::<i64,_>("ts"),
            "severity": r.get::<String,_>("severity"),
            "category": r.get::<String,_>("category"),
            "source": r.get::<String,_>("source"),
            "message": r.get::<String,_>("message"),
            "agent_id": r.get::<Option<String>,_>("agent_id"),
            "agent_name": r.get::<Option<String>,_>("agent_name"),
        })
    })
    .collect();

    let top_agents: Vec<Value> = sqlx::query(
        "SELECT a.id, a.name, a.hostname, a.os, a.last_seen, a.disabled,
                m.cpu_pct, m.system_power_w,
                CASE WHEN m.mem_total > 0 THEN m.mem_used * 100.0 / m.mem_total ELSE 0 END mem_pct,
                m.cpu_temp_c, m.gpu_temp_c
         FROM agents a LEFT JOIN metrics m ON m.id = (
            SELECT id FROM metrics WHERE agent_id = a.id ORDER BY ts DESC LIMIT 1)
         ORDER BY COALESCE(m.system_power_w, 0) DESC LIMIT 10",
    )
    .fetch_all(&state.db)
    .await?
    .iter()
    .map(|r| {
        use sqlx::Row;
        let last_seen: Option<i64> = r.get("last_seen");
        let disabled: i64 = r.get("disabled");
        json!({
            "id": r.get::<String,_>("id"),
            "name": r.get::<String,_>("name"),
            "hostname": r.get::<String,_>("hostname"),
            "os": r.get::<String,_>("os"),
            "online": last_seen.map(|t| now - t < 120_000).unwrap_or(false) && disabled == 0,
            "cpu_pct": r.get::<Option<f64>,_>("cpu_pct"),
            "mem_pct": r.get::<Option<f64>,_>("mem_pct"),
            "cpu_temp_c": r.get::<Option<f64>,_>("cpu_temp_c"),
            "gpu_temp_c": r.get::<Option<f64>,_>("gpu_temp_c"),
            "system_power_w": r.get::<Option<f64>,_>("system_power_w"),
        })
    })
    .collect();

    Ok(Json(json!({
        "range": {"from": from, "to": to},
        "summary": {
            "cpu_pct": summary.cpu_mean,
            "mem_pct": summary.mem_mean,
            "system_power_w": summary.sys_mean,
            "cpu_temp_max": summary.cpu_temp_max,
            "gpu_temp_max": summary.gpu_temp_max,
            "samples": summary.samples,
            "energy_kwh": kwh,
            "cost": kwh * rate,
            "currency": currency,
            "electricity_rate": rate,
            "agents_online": online.0,
            "agents_total": total_agents.0,
            "open_alerts": open_alerts.0,
            "security_events": security_events.0,
        },
        "series": series,
        "alerts": alerts,
        "threats": threats,
        "top_agents": top_agents,
    })))
}

#[derive(Deserialize)]
pub struct MetricQuery {
    pub from: Option<i64>,
    pub to: Option<i64>,
    pub hours: Option<f64>,
    pub bucket_ms: Option<i64>,
    pub limit: Option<i64>,
}

pub async fn agent_metrics(
    State(state): State<SharedState>,
    Path(agent_id): Path<String>,
    Query(q): Query<MetricQuery>,
) -> ApiResult<Value> {
    let (from, to) = clamp_range(q.from, q.to, q.hours.or(Some(1.0)));
    let bucket = q.bucket_ms.unwrap_or(0).max(0);
    let limit = q.limit.unwrap_or(2000).clamp(1, 20_000);
    let mut points: Vec<Value>;

    if bucket > 0 {
        let rows = sqlx::query(
            "SELECT (ts / ?) * ? AS ts,
                    AVG(cpu_pct) cpu_pct,
                    AVG(CASE WHEN mem_total > 0 THEN mem_used * 100.0 / mem_total END) mem_pct,
                    AVG(cpu_temp_c) cpu_temp_c,
                    AVG(gpu_temp_c) gpu_temp_c,
                    AVG(gpu_pct) gpu_pct,
                    AVG(cpu_power_w) cpu_power_w,
                    AVG(gpu_power_w) gpu_power_w,
                    AVG(system_power_w) system_power_w,
                    AVG(net_rx_bps) net_rx_bps,
                    AVG(net_tx_bps) net_tx_bps,
                    AVG(disk_read_bps) disk_read_bps,
                    AVG(disk_write_bps) disk_write_bps,
                    AVG(CASE WHEN disk_total > 0 THEN disk_used * 100.0 / disk_total END) disk_pct,
                    AVG(fps_avg) fps_avg,
                    MAX(fps_max) fps_max,
                    MIN(fps_low1) fps_low1,
                    COUNT(*) n
             FROM metrics WHERE agent_id = ? AND ts >= ? AND ts <= ?
             GROUP BY ts / ? ORDER BY ts ASC LIMIT ?",
        )
        .bind(bucket)
        .bind(bucket)
        .bind(&agent_id)
        .bind(from)
        .bind(to)
        .bind(bucket)
        .bind(limit)
        .fetch_all(&state.db)
        .await?;
        points = rows.iter().map(metric_row_to_json).collect();
    } else {
        let rows = sqlx::query(
            "SELECT ts, cpu_pct,
                    CASE WHEN mem_total > 0 THEN mem_used * 100.0 / mem_total END mem_pct,
                    cpu_temp_c, gpu_temp_c, gpu_pct, cpu_power_w, gpu_power_w, system_power_w,
                    net_rx_bps, net_tx_bps, disk_read_bps, disk_write_bps,
                    CASE WHEN disk_total > 0 THEN disk_used * 100.0 / disk_total END disk_pct,
                    fps_avg, fps_max, fps_low1, 1 n
             FROM metrics WHERE agent_id = ? AND ts >= ? AND ts <= ?
             ORDER BY ts DESC LIMIT ?",
        )
        .bind(&agent_id)
        .bind(from)
        .bind(to)
        .bind(limit)
        .fetch_all(&state.db)
        .await?;
        points = rows.iter().map(metric_row_to_json).collect();
        points.reverse();
    }

    let latest = sqlx::query(
        "SELECT cpu_pct, system_power_w, cpu_temp_c, gpu_temp_c FROM metrics
         WHERE agent_id = ? ORDER BY ts DESC LIMIT 1",
    )
    .bind(&agent_id)
    .fetch_optional(&state.db)
    .await?;
    let latest_json = latest
        .map(|r| {
            use sqlx::Row;
            json!({
                "cpu_pct": r.get::<f64,_>("cpu_pct"),
                "system_power_w": r.get::<Option<f64>,_>("system_power_w"),
                "cpu_temp_c": r.get::<Option<f64>,_>("cpu_temp_c"),
                "gpu_temp_c": r.get::<Option<f64>,_>("gpu_temp_c"),
            })
        })
        .unwrap_or(Value::Null);

    Ok(Json(json!({
        "agent_id": agent_id,
        "range": {"from": from, "to": to},
        "bucket_ms": bucket,
        "points": points,
        "latest": latest_json,
    })))
}

fn metric_row_to_json(row: &sqlx::sqlite::SqliteRow) -> Value {
    use sqlx::Row;
    // Grouped queries do not carry a power_source, so fall back to null.
    json!({
        "ts": row.get::<i64,_>("ts"),
        "cpu_pct": row.get::<Option<f64>,_>("cpu_pct"),
        "mem_pct": row.get::<Option<f64>,_>("mem_pct"),
        "cpu_temp_c": row.get::<Option<f64>,_>("cpu_temp_c"),
        "gpu_temp_c": row.get::<Option<f64>,_>("gpu_temp_c"),
        "gpu_pct": row.get::<Option<f64>,_>("gpu_pct"),
        "cpu_power_w": row.get::<Option<f64>,_>("cpu_power_w"),
        "gpu_power_w": row.get::<Option<f64>,_>("gpu_power_w"),
        "system_power_w": row.get::<Option<f64>,_>("system_power_w"),
        "net_rx_bps": row.get::<Option<f64>,_>("net_rx_bps"),
        "net_tx_bps": row.get::<Option<f64>,_>("net_tx_bps"),
        "disk_read_bps": row.get::<Option<f64>,_>("disk_read_bps"),
        "disk_write_bps": row.get::<Option<f64>,_>("disk_write_bps"),
        "disk_pct": row.get::<Option<f64>,_>("disk_pct"),
        "fps_avg": row.get::<Option<f64>,_>("fps_avg"),
        "fps_max": row.get::<Option<f64>,_>("fps_max"),
        "fps_low1": row.get::<Option<f64>,_>("fps_low1"),
    })
}

#[derive(Deserialize)]
pub struct LogQuery {
    pub agent_id: Option<String>,
    pub severity: Option<String>,
    pub category: Option<String>,
    pub q: Option<String>,
    pub from: Option<i64>,
    pub to: Option<i64>,
    pub page: Option<i64>,
    pub page_size: Option<i64>,
}

struct LogFilters {
    agent: Option<String>,
    severity: String,
    category: String,
    q: String,
    from: i64,
    to: i64,
}

impl LogFilters {
    fn from_query(q: LogQuery) -> Self {
        let now = phoenix_common::now_ms();
        Self {
            agent: q.agent_id.filter(|s| !s.is_empty()),
            severity: q.severity.unwrap_or_default().trim().to_string(),
            category: q.category.unwrap_or_default().trim().to_string(),
            q: q.q.unwrap_or_default().trim().to_string(),
            from: q.from.unwrap_or(now - 7 * 86_400_000),
            to: q.to.unwrap_or(now + 60_000),
        }
    }
}

async fn query_logs(
    state: &SharedState,
    f: &LogFilters,
    page: i64,
    page_size: i64,
) -> Result<(Vec<Value>, i64), AppError> {
    let total: (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM logs l
         WHERE l.ts >= ? AND l.ts <= ?
           AND (? IS NULL OR l.agent_id = ?)
           AND (? = '' OR l.severity = ?)
           AND (? = '' OR l.category = ?)
           AND (? = '' OR l.message LIKE '%' || ? || '%' OR l.source LIKE '%' || ? || '%')",
    )
    .bind(f.from)
    .bind(f.to)
    .bind(&f.agent)
    .bind(&f.agent)
    .bind(&f.severity)
    .bind(&f.severity)
    .bind(&f.category)
    .bind(&f.category)
    .bind(&f.q)
    .bind(&f.q)
    .bind(&f.q)
    .fetch_one(&state.db)
    .await?;

    let rows = sqlx::query(
        "SELECT l.id, l.agent_id, a.name agent_name, l.ts, l.source, l.severity, l.category, l.message
         FROM logs l LEFT JOIN agents a ON a.id = l.agent_id
         WHERE l.ts >= ? AND l.ts <= ?
           AND (? IS NULL OR l.agent_id = ?)
           AND (? = '' OR l.severity = ?)
           AND (? = '' OR l.category = ?)
           AND (? = '' OR l.message LIKE '%' || ? || '%' OR l.source LIKE '%' || ? || '%')
         ORDER BY l.ts DESC LIMIT ? OFFSET ?",
    )
    .bind(f.from)
    .bind(f.to)
    .bind(&f.agent)
    .bind(&f.agent)
    .bind(&f.severity)
    .bind(&f.severity)
    .bind(&f.category)
    .bind(&f.category)
    .bind(&f.q)
    .bind(&f.q)
    .bind(&f.q)
    .bind(page_size)
    .bind((page - 1) * page_size)
    .fetch_all(&state.db)
    .await?;

    let logs = rows
        .iter()
        .map(|r| {
            use sqlx::Row;
            json!({
                "id": r.get::<i64,_>("id"),
                "agent_id": r.get::<Option<String>,_>("agent_id"),
                "agent_name": r.get::<Option<String>,_>("agent_name"),
                "ts": r.get::<i64,_>("ts"),
                "source": r.get::<String,_>("source"),
                "severity": r.get::<String,_>("severity"),
                "category": r.get::<String,_>("category"),
                "message": r.get::<String,_>("message"),
            })
        })
        .collect();
    Ok((logs, total.0))
}

pub async fn list_logs(
    State(state): State<SharedState>,
    Query(q): Query<LogQuery>,
) -> ApiResult<Value> {
    let page = q.page.unwrap_or(1).max(1);
    let page_size = q.page_size.unwrap_or(50).clamp(1, 200);
    let f = LogFilters::from_query(q);
    let (logs, total) = query_logs(&state, &f, page, page_size).await?;
    let counts = sqlx::query(
        "SELECT severity, COUNT(*) n FROM logs WHERE ts >= ? AND ts <= ? GROUP BY severity",
    )
    .bind(f.from)
    .bind(f.to)
    .fetch_all(&state.db)
    .await?
    .iter()
    .map(|r| {
        use sqlx::Row;
        (r.get::<String, _>("severity"), r.get::<i64, _>("n"))
    })
    .collect::<std::collections::HashMap<String, i64>>();
    Ok(Json(json!({
        "logs": logs,
        "total": total,
        "page": page,
        "page_size": page_size,
        "counts": counts,
    })))
}

pub async fn agent_logs(
    State(state): State<SharedState>,
    Path(agent_id): Path<String>,
    Query(q): Query<LogQuery>,
) -> ApiResult<Value> {
    let page = q.page.unwrap_or(1).max(1);
    let page_size = q.page_size.unwrap_or(50).clamp(1, 200);
    let mut f = LogFilters::from_query(q);
    f.agent = Some(agent_id);
    let (logs, total) = query_logs(&state, &f, page, page_size).await?;
    Ok(Json(json!({"logs": logs, "total": total, "page": page, "page_size": page_size})))
}
