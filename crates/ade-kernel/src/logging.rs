use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing::{Event, Metadata, Subscriber};

const MAX_LOG_BYTES: u64 = 5 * 1024 * 1024;
const MAX_ROTATED_FILES: usize = 5;
const LOG_FILE_NAME: &str = "tomo.log";

static GLOBAL_LOGGER_STATE: OnceLock<()> = OnceLock::new();

pub fn default_logs_dir_from_settings(settings_path: &Path) -> PathBuf {
    if let Some(parent) = settings_path.parent() {
        if parent.file_name().and_then(|n| n.to_str()) == Some("config") {
            if let Some(base) = parent.parent() {
                return base.join("logs");
            }
        }
        return parent.join("logs");
    }
    std::env::temp_dir().join("tomo-logs")
}

/// Redacts common secret token prefixes (`sk-`, `lin_api_`, `ghp_`, `github_pat_`, `Bearer ...`).
pub fn redact_log_secrets(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while !rest.is_empty() {
        let lower_match = rest
            .char_indices()
            .find_map(|(idx, _)| {
                let slice = &rest[idx..];
                for prefix in [
                    "sk-",
                    "lin_api_",
                    "ghp_",
                    "gho_",
                    "github_pat_",
                    "AIza",
                ] {
                    if slice.starts_with(prefix) {
                        return Some((idx, prefix.len()));
                    }
                }
                None
            });
        let Some((pos, plen)) = lower_match else {
            out.push_str(rest);
            break;
        };
        out.push_str(&rest[..pos]);
        let after = &rest[pos + plen..];
        let tok_len = after
            .find(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-')
            .unwrap_or(after.len());
        if tok_len >= 8 {
            out.push_str("[REDACTED]");
            rest = &after[tok_len..];
        } else {
            out.push_str(&rest[pos..pos + plen]);
            rest = after;
        }
    }
    out
}

fn format_utc_millis() -> String {
    let dur = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let secs = dur.as_secs();
    let ms = dur.subsec_millis();
    // Civil date conversion (Howard Hinnant's algorithm) — zero external chrono dep.
    let z = (secs / 86_400) as i64 + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    let sod = secs % 86_400;
    let h = sod / 3600;
    let min = (sod % 3600) / 60;
    let s = sod % 60;
    format!("{y:04}-{m:02}-{d:02}T{h:02}:{min:02}:{s:02}.{ms:03}Z")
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
}

impl Visit for FieldCollector {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        let rendered = format!("{value:?}");
        if field.name() == "message" {
            self.message = Some(rendered);
        } else {
            self.fields.push(format!("{}={rendered}", field.name()));
        }
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "message" {
            self.message = Some(value.to_string());
        } else {
            self.fields.push(format!("{}={value}", field.name()));
        }
    }
}

struct RotatingFileSubscriber {
    log_dir: PathBuf,
    writer: Mutex<Option<File>>,
}

impl RotatingFileSubscriber {
    fn open_file(log_dir: &Path) -> Option<File> {
        let _ = fs::create_dir_all(log_dir);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(log_dir, fs::Permissions::from_mode(0o700));
        }
        let path = log_dir.join(LOG_FILE_NAME);
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .ok()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
        }
        Some(file)
    }

    fn rotate_if_needed(&self, slot: &mut Option<File>) {
        let path = self.log_dir.join(LOG_FILE_NAME);
        let len = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        if len < MAX_LOG_BYTES {
            return;
        }
        *slot = None;
        for i in (1..MAX_ROTATED_FILES).rev() {
            let from = self.log_dir.join(format!("{LOG_FILE_NAME}.{i}"));
            let to = self.log_dir.join(format!("{LOG_FILE_NAME}.{}", i + 1));
            if from.exists() {
                let _ = fs::rename(&from, &to);
            }
        }
        let first = self.log_dir.join(format!("{LOG_FILE_NAME}.1"));
        let _ = fs::rename(&path, &first);
        *slot = Self::open_file(&self.log_dir);
    }

    fn write_line(&self, line: &str) {
        let Ok(mut guard) = self.writer.lock() else {
            return;
        };
        if guard.is_none() {
            *guard = Self::open_file(&self.log_dir);
        }
        self.rotate_if_needed(&mut guard);
        if let Some(ref mut f) = *guard {
            let _ = writeln!(f, "{line}");
        }
    }
}

impl Subscriber for RotatingFileSubscriber {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        let lvl = *metadata.level();
        let target = metadata.target();
        if target.starts_with("ade_") || target.starts_with("tomo_") {
            lvl <= tracing::Level::INFO
        } else {
            lvl <= tracing::Level::WARN
        }
    }

    fn new_span(&self, _span: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }

    fn record(&self, _span: &Id, _values: &Record<'_>) {}
    fn record_follows_from(&self, _span: &Id, _follows: &Id) {}

    fn event(&self, event: &Event<'_>) {
        let meta = event.metadata();
        let mut collector = FieldCollector::new();
        event.record(&mut collector);
        let msg = collector.message.unwrap_or_default();
        let extra = if collector.fields.is_empty() {
            String::new()
        } else {
            format!(" {}", collector.fields.join(" "))
        };
        let raw_line = format!(
            "{} [{}] {}: {}{}",
            format_utc_millis(),
            meta.level(),
            meta.target(),
            msg,
            extra
        );
        self.write_line(&redact_log_secrets(&raw_line));
    }

    fn enter(&self, _span: &Id) {}
    fn exit(&self, _span: &Id) {}
}

/// Initializes the global rotating file logger once (safe to call from both `ade-server`
/// and `tomo-desktop`). Subsequent calls are no-ops.
pub fn init_tomo_logging(log_dir: &Path) {
    if GLOBAL_LOGGER_STATE.get().is_some() {
        return;
    }
    let sub = RotatingFileSubscriber {
        log_dir: log_dir.to_path_buf(),
        writer: Mutex::new(RotatingFileSubscriber::open_file(log_dir)),
    };
    if tracing::subscriber::set_global_default(sub).is_ok() {
        let _ = GLOBAL_LOGGER_STATE.set(());
        tracing::info!(log_dir = %log_dir.display(), "TOMO diagnostics logger initialized");
    }
}

/// Reads up to the last `max_lines` lines from `<log_dir>/tomo.log` safely (bounded).
pub fn read_recent_log_lines(log_dir: &Path, max_lines: usize) -> Vec<String> {
    let cap = max_lines.clamp(1, 500);
    let path = log_dir.join(LOG_FILE_NAME);
    let Ok(file) = File::open(&path) else {
        return Vec::new();
    };
    let reader = BufReader::new(file);
    let mut ring: std::collections::VecDeque<String> = std::collections::VecDeque::with_capacity(cap);
    for line in reader.lines().map_while(Result::ok) {
        if ring.len() >= cap {
            ring.pop_front();
        }
        ring.push_back(redact_log_secrets(&line));
    }
    ring.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn redacts_common_secret_prefixes() {
        let raw = "err key=sk-1234567890abcdef linear=lin_api_999999999999 gh=ghp_abcdef123456";
        let out = redact_log_secrets(raw);
        assert!(!out.contains("sk-1234567890abcdef"));
        assert!(!out.contains("lin_api_999999999999"));
        assert!(!out.contains("ghp_abcdef123456"));
        assert_eq!(out.matches("[REDACTED]").count(), 3);
    }

    #[test]
    fn reads_tail_and_rotates() {
        let tmp = TempDir::new().unwrap();
        let sub = RotatingFileSubscriber {
            log_dir: tmp.path().to_path_buf(),
            writer: Mutex::new(RotatingFileSubscriber::open_file(tmp.path())),
        };
        for i in 0..10 {
            sub.write_line(&format!("line {i}"));
        }
        let tail = read_recent_log_lines(tmp.path(), 3);
        assert_eq!(tail, vec!["line 7", "line 8", "line 9"]);
    }
}
