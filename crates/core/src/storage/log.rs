use std::collections::VecDeque;
use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Level, Metadata, Subscriber};

use crate::engine::failure::Private;
use crate::storage::now_utc_rfc3339;

pub const DEFAULT_MAX_LOG_ENTRIES: usize = 512;
pub const DEFAULT_MAX_LOG_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    Error,
    Warn,
    Info,
    Debug,
}

impl LogLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Error => "ERROR",
            Self::Warn => "WARN",
            Self::Info => "INFO",
            Self::Debug => "DEBUG",
        }
    }
}

impl From<&Level> for LogLevel {
    fn from(level: &Level) -> Self {
        match *level {
            Level::ERROR => Self::Error,
            Level::WARN => Self::Warn,
            Level::INFO => Self::Info,
            Level::DEBUG | Level::TRACE => Self::Debug,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogEntry {
    pub timestamp: String,
    pub level: LogLevel,
    pub target: String,
    pub correlation_id: Option<String>,
    pub message: String,
    pub repeat_count: u64,
}

impl LogEntry {
    fn approx_bytes(&self) -> usize {
        self.timestamp.len()
            + self.target.len()
            + self.correlation_id.as_deref().map_or(0, str::len)
            + self.message.len()
            + 32
    }
}

#[derive(Debug, Clone, Default)]
pub struct RedactionConfig {
    pub home: Option<PathBuf>,
    pub cookies: Option<PathBuf>,
}

impl RedactionConfig {
    pub fn redact(&self, text: &str) -> String {
        let private = Private {
            home: self.home.as_deref(),
            cookies: self.cookies.as_deref(),
        };
        redact_secrets(&private.redact(text))
    }
}

#[derive(Debug)]
struct RingState {
    entries: VecDeque<LogEntry>,
    bytes: usize,
    max_entries: usize,
    max_bytes: usize,
    redaction: RedactionConfig,
}

#[derive(Debug, Clone)]
pub struct LogRing {
    state: Arc<Mutex<RingState>>,
}

impl LogRing {
    pub fn new(redaction: RedactionConfig) -> Self {
        Self::with_limits(redaction, DEFAULT_MAX_LOG_ENTRIES, DEFAULT_MAX_LOG_BYTES)
    }

    pub fn with_limits(redaction: RedactionConfig, max_entries: usize, max_bytes: usize) -> Self {
        Self {
            state: Arc::new(Mutex::new(RingState {
                entries: VecDeque::new(),
                bytes: 0,
                max_entries: max_entries.max(1),
                max_bytes: max_bytes.max(128),
                redaction,
            })),
        }
    }

    pub fn record(
        &self,
        level: LogLevel,
        target: &str,
        correlation_id: Option<&str>,
        message: &str,
    ) {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let redacted = guard.redaction.redact(message);
        let correlation = correlation_id.map(|id| guard.redaction.redact(id));
        if let Some(last) = guard.entries.back_mut()
            && last.level == level
            && last.target == target
            && last.correlation_id == correlation
            && last.message == redacted
        {
            last.repeat_count = last.repeat_count.saturating_add(1);
            last.timestamp = now_utc_rfc3339();
            return;
        }
        let entry = LogEntry {
            timestamp: now_utc_rfc3339(),
            level,
            target: target.to_owned(),
            correlation_id: correlation,
            message: redacted,
            repeat_count: 1,
        };
        let size = entry.approx_bytes();
        guard.bytes = guard.bytes.saturating_add(size);
        guard.entries.push_back(entry);
        while guard.entries.len() > guard.max_entries
            || (guard.bytes > guard.max_bytes && guard.entries.len() > 1)
        {
            if let Some(dropped) = guard.entries.pop_front() {
                guard.bytes = guard.bytes.saturating_sub(dropped.approx_bytes());
            }
        }
    }

    pub fn snapshot(&self) -> Vec<LogEntry> {
        let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.entries.iter().cloned().collect()
    }

    pub fn export_redacted(&self) -> String {
        let entries = self.snapshot();
        let mut out = String::new();
        for entry in entries {
            let corr = entry.correlation_id.as_deref().unwrap_or("-");
            if entry.repeat_count > 1 {
                out.push_str(&format!(
                    "{} [{}] [{}] [{}] {} (x{})\n",
                    entry.timestamp,
                    entry.level.as_str(),
                    entry.target,
                    corr,
                    entry.message,
                    entry.repeat_count
                ));
            } else {
                out.push_str(&format!(
                    "{} [{}] [{}] [{}] {}\n",
                    entry.timestamp,
                    entry.level.as_str(),
                    entry.target,
                    corr,
                    entry.message
                ));
            }
        }
        out
    }

    pub fn subscriber(&self) -> RingSubscriber {
        RingSubscriber { ring: self.clone() }
    }
}

pub struct RingSubscriber {
    ring: LogRing,
}

impl Subscriber for RingSubscriber {
    fn enabled(&self, _metadata: &Metadata<'_>) -> bool {
        true
    }

    fn new_span(&self, _span: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }

    fn record(&self, _span: &Id, _values: &Record<'_>) {}

    fn record_follows_from(&self, _span: &Id, _follows: &Id) {}

    fn event(&self, event: &Event<'_>) {
        let mut visitor = EventVisitor::default();
        event.record(&mut visitor);
        let correlation = visitor.job_id.or(visitor.request_id);
        let message = if visitor.extras.is_empty() {
            visitor.message
        } else if visitor.message.is_empty() {
            visitor.extras.join(" ")
        } else {
            format!("{} {}", visitor.message, visitor.extras.join(" "))
        };
        let meta = event.metadata();
        self.ring.record(
            LogLevel::from(meta.level()),
            meta.target(),
            correlation.as_deref(),
            &message,
        );
    }

    fn enter(&self, _span: &Id) {}

    fn exit(&self, _span: &Id) {}
}

#[derive(Default)]
struct EventVisitor {
    message: String,
    job_id: Option<String>,
    request_id: Option<String>,
    extras: Vec<String>,
}

impl Visit for EventVisitor {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        let rendered = format!("{value:?}");
        match field.name() {
            "message" => self.message = rendered,
            "job_id" => self.job_id = Some(rendered.trim_matches('"').to_owned()),
            "request_id" => self.request_id = Some(rendered.trim_matches('"').to_owned()),
            name => self.extras.push(format!("{name}={rendered}")),
        }
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        match field.name() {
            "message" => self.message = value.to_owned(),
            "job_id" => self.job_id = Some(value.to_owned()),
            "request_id" => self.request_id = Some(value.to_owned()),
            name => self.extras.push(format!("{name}={value}")),
        }
    }
}

fn redact_secrets(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while !rest.is_empty() {
        if let Some(after) = strip_secret_token(rest) {
            out.push_str("[REDACTED]");
            rest = after;
        } else if let Some((prefix, after)) = strip_labeled_secret(rest) {
            out.push_str(prefix);
            out.push_str("[REDACTED]");
            rest = after;
        } else if let Some(ch) = rest.chars().next() {
            out.push(ch);
            rest = &rest[ch.len_utf8()..];
        }
    }
    out
}

fn strip_secret_token(text: &str) -> Option<&str> {
    if text.starts_with("-----BEGIN ")
        && let Some(end_marker) = text.find("PRIVATE KEY-----")
    {
        return Some(&text[end_marker + "PRIVATE KEY-----".len()..]);
    }
    for (prefix, min_tail) in [
        ("sk-", 16),
        ("AKIA", 16),
        ("ghp_", 20),
        ("gho_", 20),
        ("github_pat_", 20),
        ("AIza", 25),
        ("npm_", 20),
        ("eyJ", 20),
    ] {
        if let Some(tail) = text.strip_prefix(prefix) {
            let len = tail
                .bytes()
                .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
                .count();
            if len >= min_tail {
                return Some(&tail[len..]);
            }
        }
    }
    None
}

fn strip_labeled_secret(text: &str) -> Option<(&str, &str)> {
    let lower = text.to_ascii_lowercase();
    for label in [
        "bearer ",
        "authorization: ",
        "api_key=",
        "token=",
        "secret=",
        "password=",
    ] {
        if lower.starts_with(label) {
            let prefix = &text[..label.len()];
            let tail = &text[label.len()..];
            let len = tail
                .bytes()
                .take_while(|b| {
                    !b.is_ascii_whitespace() && !matches!(b, b',' | b';' | b'"' | b'\'')
                })
                .count();
            if len > 0 {
                return Some((prefix, &tail[len..]));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_paths_urls_secrets_and_deduplicates_repeats() {
        let ring = LogRing::new(RedactionConfig {
            home: Some(PathBuf::from("/srv/alice")),
            cookies: Some(PathBuf::from("/srv/alice/jar/c.txt")),
        });
        let raw = "failed /srv/alice/a.mp4 using /srv/alice/jar/c.txt https://example.com/p?sig=1 Bearer mysecret123";
        ring.record(LogLevel::Warn, "jobs", Some("01JTEST"), raw);
        ring.record(LogLevel::Warn, "jobs", Some("01JTEST"), raw);
        ring.record(LogLevel::Warn, "jobs", Some("01JTEST"), raw);

        let entries = ring.snapshot();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].repeat_count, 3);
        assert!(!entries[0].message.contains("/srv/alice"));
        assert!(!entries[0].message.contains("mysecret123"));
        assert!(!entries[0].message.contains("sig=1"));
        assert!(entries[0].message.contains("<cookies>"));
        assert!(entries[0].message.contains("[REDACTED]"));
        assert!(ring.export_redacted().contains("(x3)"));
    }

    #[test]
    fn tracing_subscriber_records_correlated_events() {
        let ring = LogRing::new(RedactionConfig::default());
        let subscriber = ring.subscriber();
        tracing::subscriber::with_default(subscriber, || {
            tracing::warn!(job_id = "01JJOB", "disk space low");
        });
        let entries = ring.snapshot();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].correlation_id.as_deref(), Some("01JJOB"));
        assert!(entries[0].message.contains("disk space low"));
    }
}
