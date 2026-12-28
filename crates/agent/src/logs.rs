use openendpoint_common::LogItem;
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::path::PathBuf;

const MAX_SEEN: usize = 600;

pub struct LogCollector {
    seen: VecDeque<String>,
    #[cfg(unix)]
    inner: UnixCollector,
    #[cfg(windows)]
    inner: WindowsCollector,
}

impl LogCollector {
    pub fn new(state_dir: &std::path::Path) -> Self {
        let _ = std::fs::create_dir_all(state_dir);
        Self {
            seen: VecDeque::new(),
            #[cfg(unix)]
            inner: UnixCollector::new(state_dir),
            #[cfg(windows)]
            inner: WindowsCollector::new(state_dir),
        }
    }

    pub fn collect(&mut self) -> Vec<LogItem> {
        let mut items = self.inner.collect();
        items.retain(|item| {
            let fp = item.fingerprint.clone().unwrap_or_default();
            if fp.is_empty() || self.seen.contains(&fp) {
                return false;
            }
            self.seen.push_back(fp);
            while self.seen.len() > MAX_SEEN {
                self.seen.pop_front();
            }
            true
        });
        items
    }
}

pub fn fingerprint(parts: &[&str]) -> String {
    let mut h = Sha256::new();
    for p in parts {
        h.update(p.as_bytes());
        h.update([0u8]);
    }
    hex::encode(h.finalize())[..32].to_string()
}

fn classification(source: &str, line: &str) -> (&'static str, &'static str) {
    let lower = line.to_ascii_lowercase();
    let auth = source.contains("auth")
        || source.contains("secure")
        || lower.contains("sshd")
        || lower.contains("sudo")
        || lower.contains("pam_unix")
        || lower.contains("login")
        || lower.contains("su:");
    let mut severity = if openendpoint_common::looks_suspicious(line) {
        "security"
    } else if lower.contains("kernel panic") || lower.contains("out of memory") || lower.contains("oom-kill") {
        "critical"
    } else if lower.contains("error")
        || lower.contains("failed")
        || lower.contains("failure")
        || lower.contains("fatal")
        || lower.contains("segfault")
        || lower.contains("panic")
        || lower.contains("critical")
    {
        "error"
    } else if lower.contains("warn") {
        "warning"
    } else {
        "info"
    };
    if severity == "info" && !auth {
        // Non-auth informational syslog lines are intentionally not stored to
        // keep the endpoint database compact. Errors, warnings and security
        // events are always captured.
        severity = "skip";
    }
    (severity, if auth { "auth" } else { "system" })
}

fn build_item(source: &str, line: &str, ts: i64) -> Option<LogItem> {
    let line = line.trim();
    if line.len() < 4 {
        return None;
    }
    let (severity, category) = classification(source, line);
    if severity == "skip" {
        return None;
    }
    let message = truncate(line, 2000);
    let fp = fingerprint(&[source, &message]);
    Some(LogItem {
        ts,
        source: source.to_string(),
        severity: severity.to_string(),
        category: category.to_string(),
        message,
        raw: None,
        fingerprint: Some(fp),
    })
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        s.chars().take(max).collect()
    }
}

// ---------------------------------------------------------------------------
// Linux / Unix: incremental tailing of common auth and system log files.
// ---------------------------------------------------------------------------
#[cfg(unix)]
struct UnixCollector {
    offsets: std::collections::HashMap<String, u64>,
    offset_path: PathBuf,
    files: Vec<String>,
}

#[cfg(unix)]
impl UnixCollector {
    fn new(state_dir: &std::path::Path) -> Self {
        let offset_path = state_dir.join("log_offsets.json");
        let offsets: std::collections::HashMap<String, u64> = std::fs::read_to_string(&offset_path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        let files = [
            "/var/log/auth.log",
            "/var/log/secure",
            "/var/log/syslog",
            "/var/log/messages",
            "/var/log/kern.log",
            "/var/log/daemon.log",
        ]
        .iter()
        .filter(|p| std::path::Path::new(p).exists())
        .map(|s| s.to_string())
        .collect();
        Self {
            offsets,
            offset_path,
            files,
        }
    }

    fn collect(&mut self) -> Vec<LogItem> {
        use std::io::{Read, Seek, SeekFrom};
        let mut out = Vec::new();
        let now = openendpoint_common::now_ms();
        for path in &self.files {
            let Ok(meta) = std::fs::metadata(path) else {
                continue;
            };
            let len = meta.len();
            let entry = self.offsets.entry(path.clone()).or_insert_with(|| {
                // Start with the last 64 KiB so recent errors are visible after
                // installation without ingesting decades of logs.
                len.saturating_sub(64 * 1024)
            });
            if *entry > len {
                *entry = 0;
            }
            if *entry >= len {
                continue;
            }
            let Ok(mut file) = std::fs::File::open(path) else {
                continue;
            };
            if file.seek(SeekFrom::Start(*entry)).is_err() {
                continue;
            }
            let mut buf = Vec::new();
            let _ = file.take(1024 * 1024).read_to_end(&mut buf);
            if buf.is_empty() {
                continue;
            }
            let consumed = match buf.iter().rposition(|b| *b == b'\n') {
                Some(pos) => pos + 1,
                None => buf.len(),
            };
            let text = String::from_utf8_lossy(&buf[..consumed]);
            let source = std::path::Path::new(path)
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| path.clone());
            for line in text.lines() {
                if let Some(item) = build_item(&source, line, now) {
                    out.push(item);
                }
            }
            *entry += consumed as u64;
        }
        let _ = std::fs::write(
            &self.offset_path,
            serde_json::to_string(&self.offsets).unwrap_or_default(),
        );
        out.truncate(300);
        out
    }
}

// ---------------------------------------------------------------------------
// Windows: query Security/System/Application/Defender event logs via PowerShell.
// ---------------------------------------------------------------------------
#[cfg(windows)]
struct WindowsCollector {
    script_path: PathBuf,
    last: std::time::Instant,
}

#[cfg(windows)]
impl WindowsCollector {
    fn new(state_dir: &std::path::Path) -> Self {
        let script_path = state_dir.join("collect_events.ps1");
        let script = r#"
$ErrorActionPreference = 'SilentlyContinue'
$start = (Get-Date).AddMinutes(-10)
$items = [System.Collections.Generic.List[object]]::new()
function Add-Ev($e, $src) {
  if ($null -eq $e) { return }
  $msg = "$($e.Message)"
  if ($msg.Length -gt 3000) { $msg = $msg.Substring(0,3000) }
  $items.Add([pscustomobject]@{
    ts = $e.TimeCreated.ToUniversalTime().ToString('o')
    id = [int]$e.Id
    level = "$($e.LevelDisplayName)"
    source = $src
    message = $msg
  }) | Out-Null
}
try {
  Get-WinEvent -FilterHashtable @{LogName='Security'; StartTime=$start; Id=1102,4625,4648,4672,4720,4726,4728,4732,4756,7045} -MaxEvents 150 | ForEach-Object { Add-Ev $_ 'Security' }
} catch {}
try {
  Get-WinEvent -FilterHashtable @{LogName='System'; StartTime=$start; Level=@(1,2)} -MaxEvents 100 | ForEach-Object { Add-Ev $_ 'System' }
} catch {}
try {
  Get-WinEvent -FilterHashtable @{LogName='Application'; StartTime=$start; Level=@(1,2)} -MaxEvents 100 | ForEach-Object { Add-Ev $_ 'Application' }
} catch {}
try {
  Get-WinEvent -FilterHashtable @{LogName='Microsoft-Windows-Windows Defender/Operational'; StartTime=$start; Id=1116,1117,5001,5010,5012} -MaxEvents 100 | ForEach-Object { Add-Ev $_ 'Defender' }
} catch {}
if ($items.Count -gt 0) { $items | ConvertTo-Json -Compress -Depth 3 }
"#;
        let _ = std::fs::write(&script_path, script);
        Self {
            script_path,
            last: std::time::Instant::now() - std::time::Duration::from_secs(3600),
        }
    }

    fn collect(&mut self) -> Vec<LogItem> {
        // Avoid querying Windows event logs more than once per 45 seconds.
        if self.last.elapsed() < std::time::Duration::from_secs(45) {
            return Vec::new();
        }
        self.last = std::time::Instant::now();
        use std::os::windows::process::CommandExt;
        let output = std::process::Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-File",
            ])
            .arg(&self.script_path)
            .creation_flags(0x0800_0000)
            .output();
        let Ok(output) = output else {
            return Vec::new();
        };
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stdout = stdout.trim();
        if stdout.is_empty() || !stdout.starts_with('{') && !stdout.starts_with('[') {
            return Vec::new();
        }
        let value: serde_json::Value = match serde_json::from_str(stdout) {
            Ok(v) => v,
            Err(_) => return Vec::new(),
        };
        let events: Vec<serde_json::Value> = match value {
            serde_json::Value::Array(v) => v,
            other => vec![other],
        };
        let now = openendpoint_common::now_ms();
        let mut out = Vec::new();
        for ev in events {
            let id = ev.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
            let source = ev.get("source").and_then(|v| v.as_str()).unwrap_or("Windows");
            let message = ev.get("message").and_then(|v| v.as_str()).unwrap_or("");
            let level = ev.get("level").and_then(|v| v.as_str()).unwrap_or("");
            let ts = ev
                .get("ts")
                .and_then(|v| v.as_str())
                .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                .map(|d| d.timestamp_millis())
                .unwrap_or(now);
            let (mut severity, category) = map_event(id, level, message);
            if openendpoint_common::looks_suspicious(message) {
                severity = "security";
            }
            let message = truncate(message.trim(), 2000);
            if message.is_empty() {
                continue;
            }
            out.push(LogItem {
                ts,
                source: source.to_string(),
                severity: severity.to_string(),
                category: category.to_string(),
                message: message.clone(),
                raw: None,
                fingerprint: Some(fingerprint(&[source, &id.to_string(), &message])),
            });
        }
        out
    }
}

#[cfg(windows)]
fn map_event(id: i64, level: &str, message: &str) -> (&'static str, &'static str) {
    match id {
        1102 => ("critical", "security"),
        4625 => ("security", "auth"),
        4648 | 4672 | 4720 | 4726 | 4728 | 4732 | 4756 => ("security", "auth"),
        7045 => ("security", "system"),
        1116 | 1117 => ("security", "defender"),
        5001 | 5010 | 5012 => ("warning", "defender"),
        _ => {
            let l = level.to_ascii_lowercase();
            if l.contains("critical") || message.to_ascii_lowercase().contains("critical") {
                ("critical", "system")
            } else if l.contains("error") || message.to_ascii_lowercase().contains("error") {
                ("error", "system")
            } else {
                ("warning", "system")
            }
        }
    }
}

