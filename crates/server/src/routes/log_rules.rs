use crate::auth::{require_operator, Claims};
use crate::error::{ApiResult, AppError};
use crate::routes::agents::audit;
use crate::state::SharedState;
use axum::extract::{Path, State};
use axum::response::IntoResponse;
use axum::{Extension, Json};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::FromRow;

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct LogTemplateRow {
    pub id: String,
    pub event_id: String,
    pub platform: String,
    pub title: String,
    pub match_source: String,
    pub match_pattern: String,
    pub threat_level: String,
    pub explanation: String,
    pub recommended_action: String,
    pub alert_enabled: bool,
    pub builtin: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, FromRow, Serialize)]
pub struct LogIgnoreRuleRow {
    pub id: String,
    pub name: String,
    pub agent_id: Option<String>,
    pub template_id: Option<String>,
    pub event_id: String,
    pub match_source: String,
    pub match_text: String,
    pub reason: String,
    pub enabled: bool,
    pub created_by: String,
    pub created_at: i64,
}

#[derive(Debug, Clone)]
pub struct LogAnalysis {
    pub event_id: Option<String>,
    pub template: Option<LogTemplateRow>,
    pub threat_level: Option<String>,
    pub suppressed: bool,
}

pub fn normalize_threat_level(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "emergency" | "critical" => "emergency",
        "high" | "medium" | "warning" => "high",
        _ => "low",
    }
}

/// Extract a numeric Windows Event ID from common log formats such as:
/// `EventID=4625`, `EventID: 4625`, `Event ID 4625`, `Event 4625`, `[4625]`, `id=4625`.
pub fn extract_event_id(source: &str, message: &str) -> Option<String> {
    for text in [message, source] {
        let lower = text.to_ascii_lowercase();
        for prefix in [
            "eventid=",
            "eventid:",
            "eventid ",
            "event_id=",
            "event_id:",
            "event id=",
            "event id:",
            "event id ",
            "event ",
            "eid=",
            "eid:",
            "id=",
            "id:",
        ] {
            if let Some(pos) = lower.find(prefix) {
                let rest = &text[pos + prefix.len()..];
                let trimmed = rest.trim_start_matches([' ', ':', '=', '#']);
                let digits: String = trimmed.chars().take_while(|c| c.is_ascii_digit()).collect();
                if !digits.is_empty() && digits.len() <= 6 {
                    return Some(digits);
                }
            }
        }
        // Check bracketed numeric ID like `[4625]`
        let bytes = text.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'[' {
                let start = i + 1;
                let mut j = start;
                while j < bytes.len() && bytes[j].is_ascii_digit() {
                    j += 1;
                }
                if j > start && j - start <= 6 && j < bytes.len() && bytes[j] == b']' {
                    return Some(text[start..j].to_string());
                }
            }
            i += 1;
        }
    }
    None
}

fn pattern_matches(pattern: &str, haystack_lower: &str) -> bool {
    let p = pattern.trim();
    if p.is_empty() {
        return true;
    }
    p.split(',')
        .map(|part| part.trim().to_ascii_lowercase())
        .filter(|part| !part.is_empty())
        .any(|part| haystack_lower.contains(&part))
}

fn event_id_matches(template_ids: &str, extracted: Option<&str>) -> bool {
    let ids = template_ids.trim();
    if ids.is_empty() {
        return false;
    }
    let Some(eid) = extracted else {
        return false;
    };
    ids.split(',')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .any(|candidate| candidate == eid)
}

fn threat_rank(level: &str) -> u8 {
    match level {
        "emergency" => 3,
        "high" => 2,
        _ => 1,
    }
}

/// Match an incoming log against stored templates and ignore rules.
pub async fn analyze_log(
    state: &SharedState,
    agent_id: &str,
    source: &str,
    message: &str,
) -> Result<LogAnalysis, sqlx::Error> {
    let extracted_eid = extract_event_id(source, message);
    let source_lower = source.to_ascii_lowercase();
    let msg_lower = message.to_ascii_lowercase();

    let templates = sqlx::query_as::<_, LogTemplateRow>("SELECT * FROM log_templates")
        .fetch_all(&state.db)
        .await?;

    let mut best: Option<(u8, u8, LogTemplateRow)> = None;
    for tpl in templates {
        let has_eid = !tpl.event_id.trim().is_empty();
        let has_src = !tpl.match_source.trim().is_empty();
        let has_pat = !tpl.match_pattern.trim().is_empty();
        if !has_eid && !has_src && !has_pat {
            continue;
        }
        if has_eid && !event_id_matches(&tpl.event_id, extracted_eid.as_deref()) {
            continue;
        }
        if has_src && !pattern_matches(&tpl.match_source, &source_lower) {
            continue;
        }
        if has_pat && !pattern_matches(&tpl.match_pattern, &msg_lower) {
            continue;
        }
        let specificity = (if has_eid { 4 } else { 0 })
            + (if has_pat { 2 } else { 0 })
            + (if has_src { 1 } else { 0 });
        let rank = threat_rank(&tpl.threat_level);
        let better = match &best {
            None => true,
            Some((best_spec, best_rank, _)) => {
                (specificity, rank) > (*best_spec, *best_rank)
            }
        };
        if better {
            best = Some((specificity, rank, tpl));
        }
    }

    let matched_template = best.map(|(_, _, t)| t);
    let matched_tid = matched_template.as_ref().map(|t| t.id.as_str());

    // Check ignore rules scoped to this machine or globally (agent_id IS NULL)
    let ignores = sqlx::query_as::<_, LogIgnoreRuleRow>(
        "SELECT * FROM log_ignore_rules WHERE enabled = TRUE AND (agent_id IS NULL OR agent_id = $1)",
    )
    .bind(agent_id)
    .fetch_all(&state.db)
    .await?;

    let mut suppressed = false;
    for rule in ignores {
        let has_tpl = rule.template_id.is_some();
        let has_eid = !rule.event_id.trim().is_empty();
        let has_src = !rule.match_source.trim().is_empty();
        let has_txt = !rule.match_text.trim().is_empty();
        if !has_tpl && !has_eid && !has_src && !has_txt {
            continue;
        }
        if let Some(tid) = rule.template_id.as_deref() {
            if matched_tid != Some(tid) {
                continue;
            }
        }
        if has_eid && !event_id_matches(&rule.event_id, extracted_eid.as_deref()) {
            continue;
        }
        if has_src && !pattern_matches(&rule.match_source, &source_lower) {
            continue;
        }
        if has_txt && !pattern_matches(&rule.match_text, &msg_lower) {
            continue;
        }
        suppressed = true;
        break;
    }

    let threat_level = matched_template
        .as_ref()
        .map(|t| t.threat_level.clone());

    Ok(LogAnalysis {
        event_id: extracted_eid,
        template: matched_template,
        threat_level,
        suppressed,
    })
}

/// Seed built-in Windows Security & Critical log templates on startup if empty.
pub async fn seed_builtin_templates(state: &SharedState) -> Result<(), sqlx::Error> {
    let existing: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM log_templates")
        .fetch_one(&state.db)
        .await?;
    if existing.0 > 0 {
        return Ok(());
    }

    struct Seed<'a> {
        event_id: &'a str,
        platform: &'a str,
        title: &'a str,
        match_source: &'a str,
        match_pattern: &'a str,
        threat_level: &'a str,
        explanation: &'a str,
        recommended_action: &'a str,
        alert_enabled: bool,
    }

    let seeds = [
        // ---- EMERGENCY ----
        Seed {
            event_id: "1102",
            platform: "windows",
            title: "Security Audit Log Cleared",
            match_source: "",
            match_pattern: "",
            threat_level: "emergency",
            explanation: "The Windows Security Event Log was wiped. Attackers frequently clear audit logs to hide evidence of unauthorized access or lateral movement.",
            recommended_action: "Investigate immediately. Identify which account cleared the log and check the host for compromise.",
            alert_enabled: true,
        },
        Seed {
            event_id: "104",
            platform: "windows",
            title: "System / Event Log Channel Cleared",
            match_source: "",
            match_pattern: "",
            threat_level: "emergency",
            explanation: "A Windows Event Log channel (such as System or PowerShell) was manually cleared, which can indicate anti-forensic tampering.",
            recommended_action: "Verify whether an administrator cleared this log intentionally; if not, treat as an active incident.",
            alert_enabled: true,
        },
        Seed {
            event_id: "1116,1117",
            platform: "windows",
            title: "Windows Defender Malware Detected",
            match_source: "",
            match_pattern: "",
            threat_level: "emergency",
            explanation: "Microsoft Defender detected malicious or unwanted software on this endpoint (1116 = detected, 1117 = action taken).",
            recommended_action: "Confirm quarantine succeeded, check how the file arrived, and inspect related processes or user downloads.",
            alert_enabled: true,
        },
        Seed {
            event_id: "5001,5007,5010",
            platform: "windows",
            title: "Windows Defender Protection Disabled or Altered",
            match_source: "",
            match_pattern: "",
            threat_level: "emergency",
            explanation: "Real-time protection, scanning, or Defender configuration was turned off or tampered with — a common step right before ransomware execution.",
            recommended_action: "Re-enable endpoint protection immediately and inspect who or what process changed Defender settings.",
            alert_enabled: true,
        },
        Seed {
            event_id: "4728,4732,4756",
            platform: "windows",
            title: "User Added to Privileged / Administrators Group",
            match_source: "",
            match_pattern: "",
            threat_level: "emergency",
            explanation: "An account was added to a security-enabled local, global, or universal group (such as Local Administrators or Domain Admins).",
            recommended_action: "Confirm the privilege escalation was approved by IT. If unauthorized, remove the user and reset credentials.",
            alert_enabled: true,
        },
        Seed {
            event_id: "7045",
            platform: "windows",
            title: "New Windows Service Installed",
            match_source: "",
            match_pattern: "",
            threat_level: "emergency",
            explanation: "A new background service was installed on this machine. Attackers often install services for persistence or remote execution (e.g. PsExec).",
            recommended_action: "Check the service binary path. If it points to Temp, AppData, or PowerShell/cmd, isolate the host immediately.",
            alert_enabled: true,
        },
        Seed {
            event_id: "4104",
            platform: "windows",
            title: "Suspicious PowerShell Script Block",
            match_source: "",
            match_pattern: "-enc,encodedcommand,invoke-expression,iex,downloadstring,frombase64string,mimikatz,bypass,hidden",
            threat_level: "emergency",
            explanation: "PowerShell executed an obfuscated, encoded, or download-and-execute script block commonly associated with fileless attacks.",
            recommended_action: "Review the full script block content, identify the parent process/user, and contain the host if unauthorized.",
            alert_enabled: true,
        },
        // ---- HIGH ----
        Seed {
            event_id: "4625",
            platform: "windows",
            title: "Failed Windows Logon Attempt",
            match_source: "",
            match_pattern: "",
            threat_level: "high",
            explanation: "An account failed to sign in to Windows. Repeated failures may indicate password guessing, RDP brute-force, or stale cached credentials.",
            recommended_action: "Check the source IP and username. Block external IPs if brute-forcing, or mute if caused by a known service account.",
            alert_enabled: true,
        },
        Seed {
            event_id: "4740",
            platform: "windows",
            title: "User Account Locked Out",
            match_source: "",
            match_pattern: "",
            threat_level: "high",
            explanation: "A user account was locked out after exceeding failed sign-in attempts — often triggered by brute-force attacks or an expired mobile/mapped-drive password.",
            recommended_action: "Check the caller computer name to distinguish a real attack from an old saved password.",
            alert_enabled: true,
        },
        Seed {
            event_id: "4720",
            platform: "windows",
            title: "New Local User Account Created",
            match_source: "",
            match_pattern: "",
            threat_level: "high",
            explanation: "A new local user account was created on this computer. Attackers create backdoor accounts to maintain persistent access.",
            recommended_action: "Verify with IT whether this user account was intentionally provisioned.",
            alert_enabled: true,
        },
        Seed {
            event_id: "4724",
            platform: "windows",
            title: "Account Password Reset Attempt",
            match_source: "",
            match_pattern: "",
            threat_level: "high",
            explanation: "An account attempted to reset the password of another user account.",
            recommended_action: "Confirm this password reset matches an IT helpdesk ticket or authorized admin action.",
            alert_enabled: true,
        },
        Seed {
            event_id: "4698",
            platform: "windows",
            title: "New Scheduled Task Created",
            match_source: "",
            match_pattern: "",
            threat_level: "high",
            explanation: "A new Windows Scheduled Task was registered. Tasks are used by software updaters, but also heavily abused for persistence.",
            recommended_action: "Inspect the task action/command path to verify it belongs to trusted software.",
            alert_enabled: true,
        },
        Seed {
            event_id: "4697",
            platform: "windows",
            title: "Service Installed (Security Audit)",
            match_source: "",
            match_pattern: "",
            threat_level: "high",
            explanation: "Windows Security auditing recorded a new service installation on this endpoint.",
            recommended_action: "Verify the service executable path and installer account.",
            alert_enabled: true,
        },
        Seed {
            event_id: "4648",
            platform: "windows",
            title: "Logon Using Explicit Credentials (RunAs)",
            match_source: "",
            match_pattern: "",
            threat_level: "high",
            explanation: "A process authenticated using alternate/explicit credentials (such as RunAs, RDP, or lateral movement tools).",
            recommended_action: "Normal for IT admins using RunAs; investigate if seen on standard user machines accessing other servers.",
            alert_enabled: false,
        },
        Seed {
            event_id: "4776",
            platform: "windows",
            title: "NTLM Credential Validation Event",
            match_source: "",
            match_pattern: "failed,0xc000006a,0xc0000064,0xc0000234",
            threat_level: "high",
            explanation: "A workstation or domain controller failed to validate NTLM credentials, which can indicate credential spraying or pass-the-hash.",
            recommended_action: "Check if multiple accounts are failing from the same source host.",
            alert_enabled: true,
        },
        Seed {
            event_id: "2004,2005,2006",
            platform: "windows",
            title: "Windows Firewall Rule Modified",
            match_source: "",
            match_pattern: "",
            threat_level: "high",
            explanation: "A Windows Defender Firewall rule was added, modified, or deleted — potentially opening an unauthorized inbound or outbound port.",
            recommended_action: "Verify the application or port allowed by the new firewall rule.",
            alert_enabled: true,
        },
        Seed {
            event_id: "41",
            platform: "windows",
            title: "Kernel-Power Unexpected Shutdown / Crash",
            match_source: "",
            match_pattern: "",
            threat_level: "high",
            explanation: "Windows rebooted without shutting down cleanly first. Common causes include sudden power loss, overheating, hardware faults, or a Blue Screen crash.",
            recommended_action: "Check Tool 1 thermals/power history and verify UPS or power supply stability.",
            alert_enabled: true,
        },
        Seed {
            event_id: "1001",
            platform: "windows",
            title: "Windows BugCheck (Blue Screen / BSOD)",
            match_source: "bugcheck,wer,windows error reporting",
            match_pattern: "bugcheck,rebooted from a bugcheck",
            threat_level: "high",
            explanation: "The operating system encountered a fatal kernel stop error (Blue Screen of Death) and saved a crash dump.",
            recommended_action: "Check recent driver updates, memory health, or storage errors on this computer.",
            alert_enabled: true,
        },
        Seed {
            event_id: "7,51,55",
            platform: "windows",
            title: "Disk Bad Block / NTFS Filesystem Corruption",
            match_source: "disk,ntfs",
            match_pattern: "",
            threat_level: "high",
            explanation: "Windows reported a hardware bad block, paging I/O failure, or NTFS corruption on a storage drive — an early warning of failing SSD/HDD.",
            recommended_action: "Back up critical data immediately and run SMART diagnostics or replace the drive.",
            alert_enabled: true,
        },
        // ---- LOW (Pre-muted from Telegram spam by default!) ----
        Seed {
            event_id: "4672",
            platform: "windows",
            title: "Special Privileges Assigned to New Logon",
            match_source: "",
            match_pattern: "",
            threat_level: "low",
            explanation: "Windows granted administrative privileges during sign-in. Fires frequently for SYSTEM and normal admin sessions (alerting disabled by default to prevent spam).",
            recommended_action: "No action needed for routine admin/SYSTEM sessions; review only if assigned to an unexpected standard user.",
            alert_enabled: false,
        },
        Seed {
            event_id: "4624",
            platform: "windows",
            title: "Successful Windows Account Logon",
            match_source: "",
            match_pattern: "",
            threat_level: "low",
            explanation: "A user or service signed in to Windows successfully. Recorded for audit trail; muted from alerts by default.",
            recommended_action: "Routine activity. Filter by Logon Type 10 (RDP) during incident investigations.",
            alert_enabled: false,
        },
        Seed {
            event_id: "10016",
            platform: "windows",
            title: "DistributedCOM (DCOM) Permission Noise",
            match_source: "",
            match_pattern: "",
            threat_level: "low",
            explanation: "Standard Windows DCOM permission warning that occurs frequently on healthy Windows machines. Harmless and muted from alerts by default.",
            recommended_action: "Safe to ignore — Microsoft documents Event 10016 as by-design noise.",
            alert_enabled: false,
        },
        Seed {
            event_id: "7036,7040",
            platform: "windows",
            title: "Windows Service Started / Stopped",
            match_source: "",
            match_pattern: "",
            threat_level: "low",
            explanation: "A Windows background service changed running state or startup type. Routine OS activity muted from alerts by default.",
            recommended_action: "No action needed unless a security service was unexpectedly stopped.",
            alert_enabled: false,
        },
        Seed {
            event_id: "",
            platform: "linux",
            title: "Linux SSH Failed Login / Brute-Force",
            match_source: "sshd,auth",
            match_pattern: "failed password,invalid user,authentication failure",
            threat_level: "high",
            explanation: "An SSH or PAM authentication attempt failed on a Linux endpoint. Repeated failures indicate automated SSH scanning or brute-force attempts.",
            recommended_action: "Confirm SSH key-only authentication is enforced and block abusive IPs.",
            alert_enabled: true,
        },
    ];

    let now = openendpoint_common::now_ms();
    for s in seeds {
        sqlx::query(
            "INSERT INTO log_templates
             (id, event_id, platform, title, match_source, match_pattern, threat_level, explanation, recommended_action, alert_enabled, builtin, created_at, updated_at)
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,TRUE,$11,$11)",
        )
        .bind(uuid::Uuid::new_v4().to_string())
        .bind(s.event_id)
        .bind(s.platform)
        .bind(s.title)
        .bind(s.match_source)
        .bind(s.match_pattern)
        .bind(s.threat_level)
        .bind(s.explanation)
        .bind(s.recommended_action)
        .bind(s.alert_enabled)
        .bind(now)
        .execute(&state.db)
        .await?;
    }
    tracing::info!("seeded built-in Windows & Linux security log templates");
    Ok(())
}

// ---------------------------------------------------------------------------
// Log Templates CRUD API
// ---------------------------------------------------------------------------

pub async fn list_templates(State(state): State<SharedState>) -> ApiResult<Value> {
    let templates = sqlx::query_as::<_, LogTemplateRow>(
        "SELECT * FROM log_templates
         ORDER BY CASE threat_level WHEN 'emergency' THEN 1 WHEN 'high' THEN 2 ELSE 3 END, LOWER(title)",
    )
    .fetch_all(&state.db)
    .await?;
    Ok(Json(json!({ "templates": templates })))
}

#[derive(Deserialize)]
pub struct TemplateInput {
    #[serde(default)]
    pub event_id: String,
    #[serde(default = "default_platform")]
    pub platform: String,
    pub title: String,
    #[serde(default)]
    pub match_source: String,
    #[serde(default)]
    pub match_pattern: String,
    #[serde(default = "default_threat")]
    pub threat_level: String,
    pub explanation: String,
    #[serde(default)]
    pub recommended_action: String,
    #[serde(default = "default_true")]
    pub alert_enabled: bool,
}

fn default_platform() -> String {
    "windows".into()
}
fn default_threat() -> String {
    "high".into()
}
fn default_true() -> bool {
    true
}

pub async fn create_template(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Json(body): Json<TemplateInput>,
) -> Result<impl IntoResponse, AppError> {
    require_operator(&claims)?;
    let title = body.title.trim();
    let explanation = body.explanation.trim();
    if title.is_empty() || title.len() > 140 {
        return Err(AppError::bad("title must be 1-140 characters"));
    }
    if explanation.is_empty() {
        return Err(AppError::bad("explanation is required"));
    }
    if body.event_id.trim().is_empty()
        && body.match_source.trim().is_empty()
        && body.match_pattern.trim().is_empty()
    {
        return Err(AppError::bad(
            "provide at least an Event ID, source, or message pattern to match",
        ));
    }
    let id = uuid::Uuid::new_v4().to_string();
    let now = openendpoint_common::now_ms();
    let threat = normalize_threat_level(&body.threat_level);
    sqlx::query(
        "INSERT INTO log_templates
         (id, event_id, platform, title, match_source, match_pattern, threat_level, explanation, recommended_action, alert_enabled, builtin, created_at, updated_at)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,FALSE,$11,$11)",
    )
    .bind(&id)
    .bind(body.event_id.trim())
    .bind(body.platform.trim().to_ascii_lowercase())
    .bind(title)
    .bind(body.match_source.trim())
    .bind(body.match_pattern.trim())
    .bind(threat)
    .bind(explanation)
    .bind(body.recommended_action.trim())
    .bind(body.alert_enabled)
    .bind(now)
    .execute(&state.db)
    .await?;

    audit(&state, &claims.username, "log_template.create", title).await;
    Ok((axum::http::StatusCode::CREATED, Json(json!({ "id": id }))))
}

#[derive(Deserialize)]
pub struct TemplatePatch {
    pub event_id: Option<String>,
    pub platform: Option<String>,
    pub title: Option<String>,
    pub match_source: Option<String>,
    pub match_pattern: Option<String>,
    pub threat_level: Option<String>,
    pub explanation: Option<String>,
    pub recommended_action: Option<String>,
    pub alert_enabled: Option<bool>,
}

pub async fn update_template(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<String>,
    Json(body): Json<TemplatePatch>,
) -> ApiResult<Value> {
    require_operator(&claims)?;
    let existing = sqlx::query_as::<_, LogTemplateRow>("SELECT * FROM log_templates WHERE id = $1")
        .bind(&id)
        .fetch_optional(&state.db)
        .await?
        .ok_or_else(|| AppError::NotFound("log template not found".into()))?;

    let event_id = body
        .event_id
        .map(|s| s.trim().to_string())
        .unwrap_or(existing.event_id);
    let platform = body
        .platform
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or(existing.platform);
    let title = body
        .title
        .map(|s| s.trim().to_string())
        .unwrap_or(existing.title);
    let match_source = body
        .match_source
        .map(|s| s.trim().to_string())
        .unwrap_or(existing.match_source);
    let match_pattern = body
        .match_pattern
        .map(|s| s.trim().to_string())
        .unwrap_or(existing.match_pattern);
    let threat_level = body
        .threat_level
        .map(|s| normalize_threat_level(&s).to_string())
        .unwrap_or(existing.threat_level);
    let explanation = body
        .explanation
        .map(|s| s.trim().to_string())
        .unwrap_or(existing.explanation);
    let recommended_action = body
        .recommended_action
        .map(|s| s.trim().to_string())
        .unwrap_or(existing.recommended_action);
    let alert_enabled = body.alert_enabled.unwrap_or(existing.alert_enabled);

    if title.is_empty() || explanation.is_empty() {
        return Err(AppError::bad("title and explanation are required"));
    }

    sqlx::query(
        "UPDATE log_templates
         SET event_id = $1, platform = $2, title = $3, match_source = $4, match_pattern = $5,
             threat_level = $6, explanation = $7, recommended_action = $8, alert_enabled = $9, updated_at = $10
         WHERE id = $11",
    )
    .bind(&event_id)
    .bind(&platform)
    .bind(&title)
    .bind(&match_source)
    .bind(&match_pattern)
    .bind(&threat_level)
    .bind(&explanation)
    .bind(&recommended_action)
    .bind(alert_enabled)
    .bind(openendpoint_common::now_ms())
    .bind(&id)
    .execute(&state.db)
    .await?;

    audit(&state, &claims.username, "log_template.update", &title).await;
    Ok(Json(json!({ "ok": true })))
}

pub async fn delete_template(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<String>,
) -> Result<impl IntoResponse, AppError> {
    require_operator(&claims)?;
    sqlx::query("DELETE FROM log_templates WHERE id = $1")
        .bind(&id)
        .execute(&state.db)
        .await?;
    audit(&state, &claims.username, "log_template.delete", &id).await;
    Ok(Json(json!({ "ok": true })))
}

// ---------------------------------------------------------------------------
// Log Ignore / Suppression Rules CRUD API (per-machine or global)
// ---------------------------------------------------------------------------

pub async fn list_ignores(State(state): State<SharedState>) -> ApiResult<Value> {
    let rows = sqlx::query(
        "SELECT r.id, r.name, r.agent_id, a.name AS agent_name, r.template_id, t.title AS template_title,
                r.event_id, r.match_source, r.match_text, r.reason, r.enabled, r.created_by, r.created_at
         FROM log_ignore_rules r
         LEFT JOIN agents a ON a.id = r.agent_id
         LEFT JOIN log_templates t ON t.id = r.template_id
         ORDER BY r.created_at DESC",
    )
    .fetch_all(&state.db)
    .await?;

    let ignores: Vec<Value> = rows
        .iter()
        .map(|r| {
            use sqlx::Row;
            json!({
                "id": r.get::<String, _>("id"),
                "name": r.get::<String, _>("name"),
                "agent_id": r.get::<Option<String>, _>("agent_id"),
                "agent_name": r.get::<Option<String>, _>("agent_name"),
                "template_id": r.get::<Option<String>, _>("template_id"),
                "template_title": r.get::<Option<String>, _>("template_title"),
                "event_id": r.get::<String, _>("event_id"),
                "match_source": r.get::<String, _>("match_source"),
                "match_text": r.get::<String, _>("match_text"),
                "reason": r.get::<String, _>("reason"),
                "enabled": r.get::<bool, _>("enabled"),
                "created_by": r.get::<String, _>("created_by"),
                "created_at": r.get::<i64, _>("created_at"),
            })
        })
        .collect();
    Ok(Json(json!({ "ignores": ignores })))
}

#[derive(Deserialize)]
pub struct IgnoreInput {
    pub name: String,
    #[serde(default)]
    pub agent_id: Option<String>,
    #[serde(default)]
    pub template_id: Option<String>,
    #[serde(default)]
    pub event_id: String,
    #[serde(default)]
    pub match_source: String,
    #[serde(default)]
    pub match_text: String,
    #[serde(default)]
    pub reason: String,
}

pub async fn create_ignore(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Json(body): Json<IgnoreInput>,
) -> Result<impl IntoResponse, AppError> {
    require_operator(&claims)?;
    let name = body.name.trim();
    if name.is_empty() || name.len() > 140 {
        return Err(AppError::bad("ignore rule name must be 1-140 characters"));
    }
    let agent_id = body.agent_id.filter(|s| !s.trim().is_empty());
    let template_id = body.template_id.filter(|s| !s.trim().is_empty());
    if template_id.is_none()
        && body.event_id.trim().is_empty()
        && body.match_source.trim().is_empty()
        && body.match_text.trim().is_empty()
    {
        return Err(AppError::bad(
            "specify at least a template, Event ID, source, or text to ignore",
        ));
    }

    let id = uuid::Uuid::new_v4().to_string();
    let now = openendpoint_common::now_ms();
    sqlx::query(
        "INSERT INTO log_ignore_rules
         (id, name, agent_id, template_id, event_id, match_source, match_text, reason, enabled, created_by, created_at)
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,TRUE,$9,$10)",
    )
    .bind(&id)
    .bind(name)
    .bind(&agent_id)
    .bind(&template_id)
    .bind(body.event_id.trim())
    .bind(body.match_source.trim())
    .bind(body.match_text.trim())
    .bind(body.reason.trim())
    .bind(&claims.username)
    .bind(now)
    .execute(&state.db)
    .await?;

    audit(&state, &claims.username, "log_ignore.create", name).await;
    Ok((axum::http::StatusCode::CREATED, Json(json!({ "id": id }))))
}

#[derive(Deserialize)]
pub struct IgnorePatch {
    pub enabled: Option<bool>,
    pub name: Option<String>,
    pub reason: Option<String>,
}

pub async fn update_ignore(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<String>,
    Json(body): Json<IgnorePatch>,
) -> ApiResult<Value> {
    require_operator(&claims)?;
    if let Some(enabled) = body.enabled {
        sqlx::query("UPDATE log_ignore_rules SET enabled = $1 WHERE id = $2")
            .bind(enabled)
            .bind(&id)
            .execute(&state.db)
            .await?;
    }
    if let Some(name) = body.name {
        let name = name.trim();
        if !name.is_empty() {
            sqlx::query("UPDATE log_ignore_rules SET name = $1 WHERE id = $2")
                .bind(name)
                .bind(&id)
                .execute(&state.db)
                .await?;
        }
    }
    if let Some(reason) = body.reason {
        sqlx::query("UPDATE log_ignore_rules SET reason = $1 WHERE id = $2")
            .bind(reason.trim())
            .bind(&id)
            .execute(&state.db)
            .await?;
    }
    audit(&state, &claims.username, "log_ignore.update", &id).await;
    Ok(Json(json!({ "ok": true })))
}

pub async fn delete_ignore(
    State(state): State<SharedState>,
    Extension(claims): Extension<Claims>,
    Path(id): Path<String>,
) -> Result<impl IntoResponse, AppError> {
    require_operator(&claims)?;
    sqlx::query("DELETE FROM log_ignore_rules WHERE id = $1")
        .bind(&id)
        .execute(&state.db)
        .await?;
    audit(&state, &claims.username, "log_ignore.delete", &id).await;
    Ok(Json(json!({ "ok": true })))
}
