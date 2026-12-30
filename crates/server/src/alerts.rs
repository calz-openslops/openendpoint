use crate::routes::agents::{hash_key, AgentRow};
use crate::state::{get_bool, get_setting, SharedState};
use openendpoint_common::{LogItem, MetricsSample};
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
    pub enabled: bool,
    pub agent_id: Option<String>,
    pub telegram: bool,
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
    pub meta: Option<Value>,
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

pub async fn emit_missing_device_alert(
    state: &SharedState,
    agent: &AgentRow,
    message: &str,
) -> Result<Option<AlertRow>, sqlx::Error> {
    emit_alert(
        state,
        agent,
        None,
        "critical",
        &format!("🚨 Missing device detected online: {}", agent.name),
        message,
        Some(&format!("missing-device-{}", agent.id)),
        json!({
            "kind": "missing_device",
            "threat_level": "emergency",
            "fingerprint": format!("missing-device-{}", agent.id),
        }),
    )
    .await
}

pub async fn load_rules(
    state: &SharedState,
    kind: &str,
    agent_id: &str,
) -> Result<Vec<RuleRow>, sqlx::Error> {
    sqlx::query_as::<_, RuleRow>(
        "SELECT * FROM alert_rules WHERE enabled = TRUE AND kind = $1 AND (agent_id IS NULL OR agent_id = $2)",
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
    let cooldown = cooldown_secs.max(10) as u64;
    let redis_key = if let Some(fp) = fingerprint {
        format!("oe:alert_cd:{agent_id}:fp:{fp}")
    } else {
        format!("oe:alert_cd:{agent_id}:rule:{}", rule_id.unwrap_or("none"))
    };
    if let Some(claimed) = state.cache.claim_once(&redis_key, cooldown).await {
        return Ok(!claimed);
    }

    let cutoff = openendpoint_common::now_ms() - (cooldown as i64) * 1000;
    let count: (i64,) = if let Some(fp) = fingerprint {
        sqlx::query_as(
            "SELECT COUNT(*) FROM alerts WHERE agent_id = $1 AND created_at >= $2
             AND meta->>'fingerprint' = $3",
        )
        .bind(agent_id)
        .bind(cutoff)
        .bind(fp)
        .fetch_one(&state.db)
        .await?
    } else {
        sqlx::query_as(
            "SELECT COUNT(*) FROM alerts WHERE agent_id = $1 AND created_at >= $2
             AND COALESCE(rule_id, '') = COALESCE($3, '')",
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
    if !get_bool(state, "alerting_enabled", true).await {
        return Ok(None);
    }
    let cooldown = rule.map(|r| r.cooldown_secs).unwrap_or(600);
    let rule_id = rule.map(|r| r.id.as_str());
    if duplicate_exists(state, &agent.id, rule_id, fingerprint, cooldown).await? {
        return Ok(None);
    }
    let id = uuid::Uuid::new_v4().to_string();
    let now = openendpoint_common::now_ms();
    sqlx::query(
        "INSERT INTO alerts (id, agent_id, rule_id, severity, title, message, status, created_at, meta)
         VALUES ($1, $2, $3, $4, $5, $6, 'open', $7, $8)",
    )
    .bind(&id)
    .bind(&agent.id)
    .bind(rule_id)
    .bind(severity)
    .bind(title)
    .bind(message)
    .bind(now)
    .bind(&meta)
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
        meta: Some(meta),
    };
    state.broadcast(json!({
        "type": "alert",
        "alert": alert,
        "agent_name": agent.name,
    }));
    if rule.map(|r| r.telegram).unwrap_or(true) {
        let min_sev = get_setting(state, "telegram_min_severity")
            .await
            .ok()
            .flatten()
            .unwrap_or_else(|| "warning".into());
        if severity_allows(&min_sev, severity) {
            let threat_line = alert
                .meta
                .as_ref()
                .and_then(|m| m.get("threat_level"))
                .and_then(|v| v.as_str())
                .map(|lvl| match lvl {
                    "emergency" => "Threat Level: 🔴 EMERGENCY\n",
                    "high" => "Threat Level: 🟠 HIGH\n",
                    _ => "Threat Level: 🟢 LOW\n",
                })
                .unwrap_or("");
            let text = format!(
                "🚨 OPENENDPOINT ALERT — {}\n{}{}\nHost: {} ({})\nSeverity: {}\nTime: {}",
                title,
                threat_line,
                message,
                agent.name,
                agent.hostname,
                severity,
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
        "SELECT * FROM alert_rules WHERE enabled = TRUE
         AND kind NOT IN ('security_log', 'error_log', 'agent_offline')
         AND (agent_id IS NULL OR agent_id = $1)",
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

/// Evaluate a freshly stored log line against security/error rules, log templates, and ignore rules.
pub async fn evaluate_log(
    state: &SharedState,
    agent: &AgentRow,
    log: &LogItem,
    fingerprint: &str,
    analysis: &crate::routes::log_rules::LogAnalysis,
) -> Result<Vec<AlertRow>, sqlx::Error> {
    if analysis.suppressed {
        return Ok(Vec::new());
    }
    if let Some(ref tpl) = analysis.template {
        if !tpl.alert_enabled {
            return Ok(Vec::new());
        }
    }

    let suspicious = openendpoint_common::looks_suspicious(&log.message);
    let template_triggers = analysis
        .template
        .as_ref()
        .map(|t| t.alert_enabled)
        .unwrap_or(false);
    let is_security =
        template_triggers || log.severity == "security" || log.severity == "critical" || suspicious;
    let mut out = Vec::new();

    if is_security {
        let rules = load_rules(state, "security_log", &agent.id).await?;
        if let Some(rule) = rules.first() {
            let (title, message, alert_sev, threat_lvl) = if let Some(ref tpl) = analysis.template {
                let eid_tag = analysis
                    .event_id
                    .as_deref()
                    .map(|id| format!(" (Event {id})"))
                    .unwrap_or_default();
                let t = format!("{}{}", tpl.title, eid_tag);
                let action_part = if tpl.recommended_action.is_empty() {
                    String::new()
                } else {
                    format!("\nAction: {}", tpl.recommended_action)
                };
                let m = format!(
                    "What this means: {}{}\nLog [{} / {}]: {}",
                    tpl.explanation,
                    action_part,
                    log.category,
                    log.source,
                    truncate(&log.message, 360)
                );
                let sev = match tpl.threat_level.as_str() {
                    "emergency" => "critical",
                    "high" => "security",
                    _ => "warning",
                };
                (t, m, sev.to_string(), Some(tpl.threat_level.clone()))
            } else {
                let t = if suspicious {
                    "Suspicious security event detected".to_string()
                } else {
                    "Security log event".to_string()
                };
                let m = format!(
                    "{} [{}] {}: {}",
                    t,
                    log.category,
                    log.source,
                    truncate(&log.message, 500)
                );
                (t, m, rule.severity.clone(), None)
            };

            let meta = json!({
                "fingerprint": fingerprint,
                "source": log.source,
                "category": log.category,
                "severity": log.severity,
                "kind": "security_log",
                "event_id": analysis.event_id,
                "threat_level": threat_lvl,
                "template_id": analysis.template.as_ref().map(|t| &t.id),
            });
            if let Some(alert) = emit_alert(
                state,
                agent,
                Some(rule),
                &alert_sev,
                &title,
                &message,
                Some(fingerprint),
                meta,
            )
            .await?
            {
                out.push(alert);
            }
        }
    }

    if !template_triggers && (log.severity == "error" || log.severity == "critical") {
        let rules = load_rules(state, "error_log", &agent.id).await?;
        if let Some(rule) = rules.first() {
            let title = format!("Error log event from {}", log.source);
            let meta = json!({
                "fingerprint": fingerprint,
                "source": log.source,
                "kind": "error_log",
                "event_id": analysis.event_id,
            });
            if let Some(alert) = emit_alert(
                state,
                agent,
                Some(rule),
                &rule.severity,
                &title,
                &truncate(&log.message, 500),
                Some(fingerprint),
                meta,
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
        "SELECT * FROM alert_rules WHERE enabled = TRUE AND kind = 'agent_offline'",
    )
    .fetch_all(&state.db)
    .await?;
    if rules.is_empty() {
        return Ok(());
    }
    let now = openendpoint_common::now_ms();
    let agents = sqlx::query_as::<_, AgentRow>("SELECT * FROM agents WHERE disabled = FALSE")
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
            if agent.last_seen.is_none() && age_secs < rule.threshold.max(300.0) {
                continue;
            }
            let message = format!(
                "Endpoint {} ({}) has not reported for {} seconds (threshold {}s).",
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
                json!({"kind": "agent_offline", "silence_secs": age_secs as i64}),
            )
            .await?;
        }
    }
    Ok(())
}

pub async fn send_telegram_text(state: &SharedState, text: &str) -> Result<bool, String> {
    if !get_bool(state, "telegram_enabled", false).await {
        return Ok(false);
    }
    let token = get_setting(state, "telegram_bot_token")
        .await
        .map_err(|e| e.to_string())?
        .unwrap_or_default();
    let chat = get_setting(state, "telegram_chat_id")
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
    let _ = sqlx::query(
        "INSERT INTO notification_log (ts, channel, success, detail) VALUES ($1, $2, $3, $4)",
    )
    .bind(openendpoint_common::now_ms())
    .bind("telegram")
    .bind(ok)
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
    let key = format!("oe_agent_{}", hex::encode(buf));
    let hash = hash_key(&key);
    (key, hash)
}
