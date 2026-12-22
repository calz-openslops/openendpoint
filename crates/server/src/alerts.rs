use crate::routes::agents::{AgentRow, hash_key};
use crate::state::{get_bool, get_setting, SharedState};
use phoenix_common::{LogItem, MetricsSample};
use serde::Serialize;
use serde_json::{json, Value};
use sqlx::FromRow;

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct RuleRow {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub operator: String,
    pub threshold: f64,
    pub severity: String,
    pub cooldown_secs: i64,
    pub enabled: i64,
    pub agent_id: Option<String>,
    pub telegram: i64,
    pub created_at: i64,
}

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct AlertRow {
    pub id: String,
    pub agent_id: Option<String>,
    pub rule_id: Option<String>,
    pub severity: String,
    pub title: String,
    pub message: String,
    pub status: String,
    pub created_at: i64,
    pub acknowledged_at: Option<i64>,
    pub resolved_at: Option<i64>,
    pub meta: Option<String>,
}

fn severity_rank(s: &str) -> u8 {
    match s {
        "critical" => 4,
        "security" => 3,
        "warning" => 2,
        "error" => 2,
        _ => 1,
    }
}

fn passes(op: &str, value: f64, threshold: f64) -> bool {
    match op {
        "lt" => value < threshold,
        "lte" => value <= threshold,
        "gte" => value >= threshold,
        _ => value > threshold,
    }
}

pub async fn load_rules(state: &SharedState, kind: &str, agent_id: &str) -> Result<Vec<RuleRow>, sqlx::Error> {
    sqlx::query_as::<_, RuleRow>(
        "SELECT * FROM alert_rules WHERE enabled = 1 AND kind = ? AND (agent_id IS NULL OR agent_id = ?)",
    )
    .bind(kind)
    .bind(agent_id)
    .fetch_all(&state.db)
    .await
}

async fn duplicate_exists(
    state: &SharedState,
    agent_id: &str,
    rule_id: Option<&str>,
    fingerprint: Option<&str>,
    cooldown_secs: i64,
) -> Result<bool, sqlx::Error> {
    let cutoff = phoenix_common::now_ms() - cooldown_secs.max(10) * 1000;
    let count: (i64,) = if let Some(fp) = fingerprint {
        sqlx::query_as(
            "SELECT COUNT(*) FROM alerts WHERE agent_id = ? AND created_at >= ?
             AND json_extract(meta, '$.fingerprint') = ?",
        )
        .bind(agent_id)
        .bind(cutoff)
        .bind(fp)
        .fetch_one(&state.db)
        .await?
    } else {
        sqlx::query_as(
            "SELECT COUNT(*) FROM alerts WHERE agent_id = ? AND created_at >= ?
             AND COALESCE(rule_id,'') = COALESCE(?,'')",
        )
        .bind(agent_id)
        .bind(cutoff)
        .bind(rule_id)
        .fetch_one(&state.db)
        .await?
    };
    Ok(count.0 > 0)
}

#[allow(clippy::too_many_arguments)]
async fn emit_alert(
    state: &SharedState,
    agent: &AgentRow,
    rule: Option<&RuleRow>,
    severity: &str,
    title: &str,
    message: &str,
    fingerprint: Option<&str>,
    meta: Value,
) -> Result<Option<AlertRow>, sqlx::Error> {
    let cooldown = rule.map(|r| r.cooldown_secs).unwrap_or(600);
    let rule_id = rule.map(|r| r.id.as_str());
    if duplicate_exists(state, &agent.id, rule_id, fingerprint, cooldown).await? {
        return Ok(None);
    }
    let id = uuid::Uuid::new_v4().to_string();
    let now = phoenix_common::now_ms();
    let meta_str = meta.to_string();
    sqlx::query(
        "INSERT INTO alerts (id, agent_id, rule_id, severity, title, message, status, created_at, meta)
         VALUES (?,?,?,?,?,?, 'open', ?, ?)",
    )
    .bind(&id)
    .bind(&agent.id)
    .bind(rule_id)
    .bind(severity)
    .bind(title)
    .bind(message)
    .bind(now)
    .bind(&meta_str)
    .execute(&state.db)
    .await?;
    let alert = AlertRow {
        id,
        agent_id: Some(agent.id.clone()),
        rule_id: rule.map(|r| r.id.clone()),
        severity: severity.to_string(),
        title: title.to_string(),
        message: message.to_string(),
        status: "open".into(),
        created_at: now,
        acknowledged_at: None,
        resolved_at: None,
        meta: Some(meta_str),
    };
    state.broadcast(json!({
        "type": "alert",
        "alert": alert,
        "agent_name": agent.name,
    }));
    if rule.map(|r| r.telegram != 0).unwrap_or(true) {
        let text = format!(
            "🚨 PHOENIX ALERT — {}\n{}\nHost: {} ({})\nSeverity: {}\nTime: {}",
            title, message, agent.name, agent.hostname, severity,
            chrono::DateTime::from_timestamp_millis(now)
                .map(|d| d.format("%Y-%m-%d %H:%M:%S UTC").to_string())
                .unwrap_or_default()
        );
        let st = state.clone();
        tokio::spawn(async move {
            if let Err(e) = send_telegram_text(&st, &text).await {
                tracing::warn!(error = %e, "telegram notification failed");
            }
        });
    }
    Ok(Some(alert))
}

/// Evaluate numeric threshold rules against a fresh metrics sample.
pub async fn evaluate_metrics(
    state: &SharedState,
    agent: &AgentRow,
    m: &MetricsSample,
) -> Result<Vec<AlertRow>, sqlx::Error> {
    let rules = sqlx::query_as::<_, RuleRow>(
        "SELECT * FROM alert_rules WHERE enabled = 1
         AND kind NOT IN ('security_log','error_log','agent_offline')
         AND (agent_id IS NULL OR agent_id = ?)",
    )
    .bind(&agent.id)
    .fetch_all(&state.db)
    .await?;

    let mem_pct = if m.mem_total > 0 {
        m.mem_used as f64 / m.mem_total as f64 * 100.0
    } else {
        0.0
    };
    let disk_pct = if m.disk_total > 0 {
        m.disk_used as f64 / m.disk_total as f64 * 100.0
    } else {
        0.0
    };
    let mut out = Vec::new();
    for rule in rules {
        let value = match rule.kind.as_str() {
            "cpu" => Some(m.cpu_pct),
            "memory" => Some(mem_pct),
            "cpu_temp" => m.cpu_temp_c,
            "gpu_temp" => m.gpu_temp_c,
            "gpu_pct" => m.gpu_pct,
            "cpu_power" => m.cpu_power_w,
            "gpu_power" => m.gpu_power_w,
            "system_power" => m.system_power_w,
            "disk" => Some(disk_pct),
            "fps_low1" => m.fps_low1,
            _ => None,
        };
        let Some(value) = value else { continue };
        if !passes(&rule.operator, value, rule.threshold) {
            continue;
        }
        let unit = match rule.kind.as_str() {
            "cpu" | "memory" | "disk" | "gpu_pct" => "%",
            "cpu_temp" | "gpu_temp" => "°C",
            "cpu_power" | "gpu_power" | "system_power" => "W",
            "fps_low1" => " fps",
            _ => "",
        };
        let message = format!(
            "{} is {:.1}{} (threshold {}{}) on {}.",
            rule.name, value, unit, rule.threshold, unit, agent.hostname
        );
        let meta = json!({
            "kind": rule.kind,
            "value": value,
            "threshold": rule.threshold,
            "operator": rule.operator,
        });
        if let Some(alert) = emit_alert(
            state,
            agent,
            Some(&rule),
            &rule.severity,
            &rule.name,
            &message,
            None,
            meta,
        )
        .await?
        {
            out.push(alert);
        }
    }
    Ok(out)
}

/// Evaluate a freshly stored log line against security/error rules.
pub async fn evaluate_log(
    state: &SharedState,
    agent: &AgentRow,
    log: &LogItem,
    fingerprint: &str,
) -> Result<Vec<AlertRow>, sqlx::Error> {
    let suspicious = phoenix_common::looks_suspicious(&log.message);
    let is_security = log.severity == "security" || log.severity == "critical" || suspicious;
    let mut out = Vec::new();

    if is_security {
        let rules = load_rules(state, "security_log", &agent.id).await?;
        if let Some(rule) = rules.first() {
            let title = if suspicious {
                "Suspicious security event detected"
            } else {
                "Security log event"
            };
            let message = format!(
                "{} [{}] {}: {}",
                title, log.category, log.source, truncate(&log.message, 500)
            );
            let meta = json!({
                "fingerprint": fingerprint,
                "source": log.source,
                "category": log.category,
                "severity": log.severity,
                "kind": "security_log",
            });
            if let Some(alert) = emit_alert(
                state, agent, Some(rule), &rule.severity, title, &message,
                Some(fingerprint), meta,
            )
            .await?
            {
                out.push(alert);
            }
        }
    }

    if log.severity == "error" || log.severity == "critical" {
        let rules = load_rules(state, "error_log", &agent.id).await?;
        if let Some(rule) = rules.first() {
            let title = format!("Error log event from {}", log.source);
            let meta = json!({
                "fingerprint": fingerprint,
                "source": log.source,
                "kind": "error_log",
            });
            if let Some(alert) = emit_alert(
                state, agent, Some(rule), &rule.severity, &title,
                &truncate(&log.message, 500), Some(fingerprint), meta,
            )
            .await?
            {
                out.push(alert);
            }
        }
    }
    Ok(out)
}

/// Called by the background loop: raise alerts for agents that stopped reporting.
pub async fn check_offline_agents(state: &SharedState) -> Result<(), sqlx::Error> {
    let rules = sqlx::query_as::<_, RuleRow>(
        "SELECT * FROM alert_rules WHERE enabled = 1 AND kind = 'agent_offline'",
    )
    .fetch_all(&state.db)
    .await?;
    if rules.is_empty() {
        return Ok(());
    }
    let now = phoenix_common::now_ms();
    let agents = sqlx::query_as::<_, AgentRow>("SELECT * FROM agents WHERE disabled = 0")
        .fetch_all(&state.db)
        .await?;
    for agent in agents {
        for rule in &rules {
            if let Some(scope) = &rule.agent_id {
                if scope != &agent.id {
                    continue;
                }
            }
            let last = agent.last_seen.unwrap_or(agent.enrolled_at);
            let age_secs = (now - last) as f64 / 1000.0;
            if age_secs <= rule.threshold.max(30.0) {
                continue;
            }
            // Skip agents that have not yet connected since enrollment for < threshold.
            if agent.last_seen.is_none() && age_secs < rule.threshold.max(300.0) {
                continue;
            }
            let message = format!(
                "Agent {} ({}) has not reported for {} seconds (threshold {}s).",
                agent.name,
                agent.hostname,
                age_secs as i64,
                rule.threshold as i64
            );
            let _ = emit_alert(
                state,
                &agent,
                Some(rule),
                &rule.severity,
                &rule.name,
                &message,
                None,
                json!({"kind":"agent_offline","silence_secs":age_secs as i64}),
            )
            .await?;
        }
    }
    Ok(())
}

pub async fn send_telegram_text(state: &SharedState, text: &str) -> Result<bool, String> {
    if !get_bool(&state.db, "telegram_enabled", false).await {
        return Ok(false);
    }
    let token = get_setting(&state.db, "telegram_bot_token")
        .await
        .map_err(|e| e.to_string())?
        .unwrap_or_default();
    let chat = get_setting(&state.db, "telegram_chat_id")
        .await
        .map_err(|e| e.to_string())?
        .unwrap_or_default();
    if token.is_empty() || chat.is_empty() {
        return Ok(false);
    }
    send_telegram_raw(state, &token, &chat, text).await
}

pub async fn send_telegram_raw(
    state: &SharedState,
    token: &str,
    chat_id: &str,
    text: &str,
) -> Result<bool, String> {
    let url = format!("https://api.telegram.org/bot{token}/sendMessage");
    let res = state
        .http
        .post(url)
        .json(&json!({
            "chat_id": chat_id,
            "text": text,
            "disable_web_page_preview": true,
        }))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let status = res.status();
    let body = res.text().await.unwrap_or_default();
    let ok = status.is_success();
    let _ = sqlx::query("INSERT INTO notification_log (ts, channel, success, detail) VALUES (?,?,?,?)")
        .bind(phoenix_common::now_ms())
        .bind("telegram")
        .bind(if ok { 1 } else { 0 })
        .bind(truncate(&format!("{status} {body}"), 500))
        .execute(&state.db)
        .await;
    if ok {
        Ok(true)
    } else {
        Err(format!("telegram responded {status}: {}", truncate(&body, 200)))
    }
}

pub fn severity_allows(min: &str, severity: &str) -> bool {
    severity_rank(severity) >= severity_rank(min)
}

pub fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        s.chars().take(max).collect::<String>() + "…"
    }
}

/// Used by the enrollment endpoint to make a fresh agent key.
pub fn generate_agent_key() -> (String, String) {
    use rand::RngCore;
    let mut buf = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut buf);
    let key = format!("phx_agent_{}", hex::encode(buf));
    let hash = hash_key(&key);
    (key, hash)
}
