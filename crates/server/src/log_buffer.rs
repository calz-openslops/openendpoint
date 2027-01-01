//! Bounded in-memory tracing ring buffer so admins can inspect live OpenEndpoint server logs
//! directly from Settings -> System Logs without SSHing into the host machine.
//! Automatically redacts sensitive field names (`password`, `token`, `secret`, `key`).

use serde::Serialize;
use std::collections::VecDeque;
use std::fmt;
use std::sync::{Arc, Mutex};
use tracing::field::{Field, Visit};
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::layer::Context;
use tracing_subscriber::Layer;

const MAX_LOG_ENTRIES: usize = 2000;

#[derive(Debug, Clone, Serialize)]
pub struct ServerLogEntry {
    pub seq: u64,
    pub ts: i64,
    pub level: String,
    pub target: String,
    pub message: String,
}

#[derive(Default)]
struct Inner {
    next_seq: u64,
    entries: VecDeque<ServerLogEntry>,
    total_captured: u64,
    error_count: u64,
    warn_count: u64,
}

#[derive(Clone, Default)]
pub struct ServerLogBuffer {
    inner: Arc<Mutex<Inner>>,
}

impl ServerLogBuffer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&self, level: &str, target: &str, message: String) {
        let Ok(mut guard) = self.inner.lock() else {
            return;
        };
        guard.next_seq += 1;
        guard.total_captured += 1;
        if level == "ERROR" {
            guard.error_count += 1;
        } else if level == "WARN" {
            guard.warn_count += 1;
        }
        let entry = ServerLogEntry {
            seq: guard.next_seq,
            ts: openendpoint_common::now_ms(),
            level: level.to_string(),
            target: target.to_string(),
            message,
        };
        if guard.entries.len() >= MAX_LOG_ENTRIES {
            guard.entries.pop_front();
        }
        guard.entries.push_back(entry);
    }

    pub fn query(
        &self,
        level_filter: Option<&str>,
        search: Option<&str>,
        limit: usize,
    ) -> ServerLogSnapshot {
        let Ok(guard) = self.inner.lock() else {
            return ServerLogSnapshot::default();
        };
        let lvl = level_filter
            .map(|s| s.trim().to_ascii_uppercase())
            .filter(|s| !s.is_empty() && s != "ALL");
        let q = search
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty());

        let mut error_in_buf = 0usize;
        let mut warn_in_buf = 0usize;
        let mut info_in_buf = 0usize;
        for e in &guard.entries {
            match e.level.as_str() {
                "ERROR" => error_in_buf += 1,
                "WARN" => warn_in_buf += 1,
                _ => info_in_buf += 1,
            }
        }

        // Return newest-first so admins immediately see recent issues at the top
        let items: Vec<ServerLogEntry> = guard
            .entries
            .iter()
            .rev()
            .filter(|e| {
                if let Some(ref want) = lvl {
                    match want.as_str() {
                        "ERROR" => {
                            if e.level != "ERROR" {
                                return false;
                            }
                        }
                        "WARN" => {
                            if e.level != "WARN" && e.level != "ERROR" {
                                return false;
                            }
                        }
                        other => {
                            if e.level != other {
                                return false;
                            }
                        }
                    }
                }
                if let Some(ref needle) = q {
                    let hit = e.message.to_ascii_lowercase().contains(needle)
                        || e.target.to_ascii_lowercase().contains(needle)
                        || e.level.to_ascii_lowercase().contains(needle);
                    if !hit {
                        return false;
                    }
                }
                true
            })
            .take(limit.clamp(1, MAX_LOG_ENTRIES))
            .cloned()
            .collect();

        ServerLogSnapshot {
            entries: items,
            buffered: guard.entries.len(),
            capacity: MAX_LOG_ENTRIES,
            total_captured: guard.total_captured,
            error_count: error_in_buf,
            warn_count: warn_in_buf,
            info_count: info_in_buf,
        }
    }

    pub fn clear(&self) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.entries.clear();
        }
    }
}

#[derive(Debug, Default, Serialize)]
pub struct ServerLogSnapshot {
    pub entries: Vec<ServerLogEntry>,
    pub buffered: usize,
    pub capacity: usize,
    pub total_captured: u64,
    pub error_count: usize,
    pub warn_count: usize,
    pub info_count: usize,
}

pub struct RingBufferLayer {
    buffer: ServerLogBuffer,
}

impl RingBufferLayer {
    pub fn new(buffer: ServerLogBuffer) -> Self {
        Self { buffer }
    }
}

struct FieldCollector {
    message: Option<String>,
    fields: Vec<String>,
}

impl FieldCollector {
    fn new() -> Self {
        Self {
            message: None,
            fields: Vec::new(),
        }
    }

    fn is_sensitive(name: &str) -> bool {
        let low = name.to_ascii_lowercase();
        low.contains("password")
            || low.contains("secret")
            || low.contains("token")
            || low.contains("authorization")
            || low == "agent_key"
            || low == "enrollment_key"
            || low == "totp_secret"
    }

    fn push_field(&mut self, name: &str, value: String) {
        if name == "message" {
            self.message = Some(value);
        } else if Self::is_sensitive(name) {
            self.fields.push(format!("{name}=[redacted]"));
        } else {
            self.fields.push(format!("{name}={value}"));
        }
    }

    fn finish(self) -> String {
        match (self.message, self.fields.is_empty()) {
            (Some(msg), true) => msg,
            (Some(msg), false) => format!("{msg} ({})", self.fields.join(", ")),
            (None, false) => self.fields.join(" "),
            (None, true) => String::new(),
        }
    }
}

impl Visit for FieldCollector {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        self.push_field(field.name(), format!("{value:?}"));
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        self.push_field(field.name(), value.to_string());
    }

    fn record_i64(&mut self, field: &Field, value: i64) {
        self.push_field(field.name(), value.to_string());
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        self.push_field(field.name(), value.to_string());
    }

    fn record_bool(&mut self, field: &Field, value: bool) {
        self.push_field(field.name(), value.to_string());
    }

    fn record_error(&mut self, field: &Field, value: &(dyn std::error::Error + 'static)) {
        self.push_field(field.name(), value.to_string());
    }
}

impl<S: Subscriber> Layer<S> for RingBufferLayer {
    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        let meta = event.metadata();
        let level = match *meta.level() {
            Level::ERROR => "ERROR",
            Level::WARN => "WARN",
            Level::INFO => "INFO",
            Level::DEBUG => "DEBUG",
            Level::TRACE => "TRACE",
        };
        let mut visitor = FieldCollector::new();
        event.record(&mut visitor);
        let msg = visitor.finish();
        if !msg.is_empty() {
            self.buffer.push(level, meta.target(), msg);
        }
    }
}
