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
// Windows: native Win32 Event Log API (`wevtapi.dll`) — zero PowerShell, < 1 MB RAM.
// ---------------------------------------------------------------------------
#[cfg(windows)]
struct WindowsCollector {
    last: std::time::Instant,
    /// Highest EventRecordID already processed per channel so we never re-parse old events.
    last_record_id: std::collections::HashMap<&'static str, u64>,
}

#[cfg(windows)]
impl WindowsCollector {
    fn new(_state_dir: &std::path::Path) -> Self {
        Self {
            last: std::time::Instant::now() - std::time::Duration::from_secs(3600),
            last_record_id: std::collections::HashMap::new(),
        }
    }

    fn collect(&mut self) -> Vec<LogItem> {
        // Query Windows Event Log natively at most once per 60 seconds (~2 ms CPU, ~0.5 MB RAM).
        if self.last.elapsed() < std::time::Duration::from_secs(60) {
            return Vec::new();
        }
        self.last = std::time::Instant::now();

        const CHANNELS: &[(&str, &str, &str, usize)] = &[
            (
                "Security",
                "Security",
                "*[System[(EventID=1102 or EventID=4625 or EventID=4648 or EventID=4672 or EventID=4720 or EventID=4726 or EventID=4728 or EventID=4732 or EventID=4756 or EventID=7045) and TimeCreated[timediff(@SystemTime) <= 600000]]]",
                80,
            ),
            (
                "System",
                "System",
                "*[System[(Level=1 or Level=2) and TimeCreated[timediff(@SystemTime) <= 600000]]]",
                60,
            ),
            (
                "Application",
                "Application",
                "*[System[(Level=1 or Level=2) and TimeCreated[timediff(@SystemTime) <= 600000]]]",
                60,
            ),
            (
                "Defender",
                "Microsoft-Windows-Windows Defender/Operational",
                "*[System[(EventID=1116 or EventID=1117 or EventID=5001 or EventID=5010 or EventID=5012) and TimeCreated[timediff(@SystemTime) <= 600000]]]",
                60,
            ),
        ];

        let now = openendpoint_common::now_ms();
        let mut out = Vec::new();

        for &(source, channel, query, max_events) in CHANNELS {
            let prev_max = self.last_record_id.get(source).copied().unwrap_or(0);
            let mut next_max = prev_max;
            for xml in win_evt::query_channel_xml(channel, query, max_events) {
                let rec_id = extract_xml_tag(&xml, "EventRecordID")
                    .and_then(|s| s.parse::<u64>().ok())
                    .unwrap_or(0);
                if rec_id > 0 && rec_id <= prev_max {
                    continue;
                }
                if rec_id > next_max {
                    next_max = rec_id;
                }
                let id = extract_xml_tag(&xml, "EventID")
                    .and_then(|s| s.parse::<i64>().ok())
                    .unwrap_or(0);
                let level_num = extract_xml_tag(&xml, "Level")
                    .and_then(|s| s.parse::<u8>().ok())
                    .unwrap_or(4);
                let level_str = match level_num {
                    1 => "Critical",
                    2 => "Error",
                    3 => "Warning",
                    _ => "Information",
                };
                let provider = extract_xml_attr(&xml, "Provider", "Name").unwrap_or_default();
                let ts = extract_xml_attr(&xml, "TimeCreated", "SystemTime")
                    .and_then(|s| chrono::DateTime::parse_from_rfc3339(&s).ok())
                    .map(|d| d.timestamp_millis())
                    .unwrap_or(now);

                let data_summary = extract_event_data_summary(&xml);
                let message = if !data_summary.is_empty() {
                    format!("EventID {id} [{provider}]: {data_summary}")
                } else if !provider.is_empty() {
                    format!("EventID {id} [{provider}] ({level_str})")
                } else {
                    format!("EventID {id} ({level_str})")
                };
                let message = truncate(message.trim(), 2000);
                let (mut severity, category) = map_event(id, level_str, &message);
                if openendpoint_common::looks_suspicious(&message) {
                    severity = "security";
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
            if next_max > prev_max {
                self.last_record_id.insert(source, next_max);
            }
        }
        out
    }
}

#[cfg(windows)]
mod win_evt {
    use std::ffi::c_void;

    const EVT_QUERY_CHANNEL_PATH: u32 = 0x1;
    const EVT_QUERY_REVERSE_DIRECTION: u32 = 0x200;
    const EVT_RENDER_EVENT_XML: u32 = 1;

    #[link(name = "wevtapi")]
    extern "system" {
        fn EvtQuery(
            session: *mut c_void,
            path: *const u16,
            query: *const u16,
            flags: u32,
        ) -> *mut c_void;
        fn EvtNext(
            result_set: *mut c_void,
            events_size: u32,
            events: *mut *mut c_void,
            timeout: u32,
            flags: u32,
            returned: *mut u32,
        ) -> i32;
        fn EvtRender(
            context: *mut c_void,
            fragment: *mut c_void,
            flags: u32,
            buffer_size: u32,
            buffer: *mut c_void,
            buffer_used: *mut u32,
            property_count: *mut u32,
        ) -> i32;
        fn EvtClose(object: *mut c_void) -> i32;
    }

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn query_channel_xml(channel: &str, xpath: &str, max_events: usize) -> Vec<String> {
        let w_chan = to_wide(channel);
        let w_query = to_wide(xpath);
        let h_res = unsafe {
            EvtQuery(
                std::ptr::null_mut(),
                w_chan.as_ptr(),
                w_query.as_ptr(),
                EVT_QUERY_CHANNEL_PATH | EVT_QUERY_REVERSE_DIRECTION,
            )
        };
        if h_res.is_null() {
            return Vec::new();
        }

        let mut results = Vec::new();
        let mut batch = [std::ptr::null_mut::<c_void>(); 32];
        let mut xml_buf: Vec<u16> = vec![0u16; 8192];

        while results.len() < max_events {
            let want = (max_events - results.len()).min(batch.len()) as u32;
            let mut returned: u32 = 0;
            let ok = unsafe { EvtNext(h_res, want, batch.as_mut_ptr(), 1000, 0, &mut returned) };
            if ok == 0 || returned == 0 {
                break;
            }
            for &h_ev in &batch[..returned as usize] {
                if h_ev.is_null() {
                    continue;
                }
                let mut used_bytes: u32 = 0;
                let mut prop_count: u32 = 0;
                let ok_r = unsafe {
                    EvtRender(
                        std::ptr::null_mut(),
                        h_ev,
                        EVT_RENDER_EVENT_XML,
                        (xml_buf.len() * 2) as u32,
                        xml_buf.as_mut_ptr() as *mut c_void,
                        &mut used_bytes,
                        &mut prop_count,
                    )
                };
                if ok_r != 0 && used_bytes >= 2 {
                    let units = ((used_bytes as usize) / 2).min(xml_buf.len());
                    let s = String::from_utf16_lossy(&xml_buf[..units])
                        .trim_end_matches('\0')
                        .to_string();
                    if !s.is_empty() {
                        results.push(s);
                    }
                }
                unsafe {
                    EvtClose(h_ev);
                }
            }
        }
        unsafe {
            EvtClose(h_res);
        }
        results
    }
}

#[cfg(windows)]
fn extract_xml_tag(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}");
    let start = xml.find(&open)?;
    let gt = xml[start..].find('>')? + start + 1;
    let close = format!("</{tag}>");
    let end = xml[gt..].find(&close)? + gt;
    Some(xml[gt..end].trim().to_string())
}

#[cfg(windows)]
fn extract_xml_attr(xml: &str, tag: &str, attr: &str) -> Option<String> {
    let open = format!("<{tag} ");
    let start = xml.find(&open)?;
    let end = xml[start..].find('>')? + start;
    let slice = &xml[start..end];
    for quote in ['\'', '"'] {
        let needle = format!("{attr}={quote}");
        if let Some(p) = slice.find(&needle) {
            let val_start = p + needle.len();
            if let Some(val_end) = slice[val_start..].find(quote) {
                return Some(slice[val_start..val_start + val_end].to_string());
            }
        }
    }
    None
}

#[cfg(windows)]
fn extract_event_data_summary(xml: &str) -> String {
    let Some(start) = xml.find("<EventData>") else {
        return String::new();
    };
    let Some(end) = xml[start..].find("</EventData>").map(|p| start + p) else {
        return String::new();
    };
    let mut parts = Vec::new();
    let mut rest = &xml[start + 11..end];
    while let Some(d_start) = rest.find("<Data") {
        let after = &rest[d_start..];
        let Some(gt) = after.find('>') else { break };
        if after[..gt].ends_with('/') {
            rest = &after[gt + 1..];
            continue;
        }
        let header = &after[..gt];
        let body = &after[gt + 1..];
        let Some(d_end) = body.find("</Data>") else {
            break;
        };
        let val = body[..d_end].trim();
        if !val.is_empty() && val != "-" && val != "0x0" {
            let name = ["'", "\""].iter().find_map(|q| {
                let needle = format!("Name={q}");
                let p = header.find(&needle)?;
                let vs = p + needle.len();
                let ve = header[vs..].find(q)?;
                Some(&header[vs..vs + ve])
            });
            if let Some(k) = name {
                parts.push(format!("{k}={val}"));
            } else {
                parts.push(val.to_string());
            }
            if parts.len() >= 10 {
                break;
            }
        }
        rest = &body[d_end + 7..];
    }
    parts.join(" · ")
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

