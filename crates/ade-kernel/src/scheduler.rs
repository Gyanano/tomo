use std::collections::HashSet;
use std::fs::File;
#[cfg(not(unix))]
use std::fs::OpenOptions;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::body::{to_bytes, Body, Bytes};
use axum::extract::{Path as AxumPath, Request, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::Json;
use serde::{Deserialize, Deserializer, Serialize};
#[cfg(not(unix))]
use tempfile::NamedTempFile;
use tower::ServiceExt;
use tracing::warn;

use crate::multi_repo::{
    bot_default_repo_path, check_bot_repo_allowed, verify_pool_arbiter_request, RepoEntry, RepoPool,
};
use crate::settings::{ensure_settings_config_dir, settings_path_overlaps_repo};

pub const MAX_SCHEDULE_JOBS: usize = 64;
pub const MAX_SCHEDULES_BYTES: u64 = 128 * 1024;
const MAX_SCHEDULE_NAME_CHARS: usize = 120;
const MAX_SCHEDULE_PROMPT_BYTES: usize = 8 * 1024;
const SCHEDULER_TICK_SECS: u64 = 15;

#[cfg(unix)]
static SCHEDULES_TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

pub use crate::schedule_kind::ScheduleKind;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduledJob {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub prompt: String,
    #[serde(default)]
    pub bot_id: Option<String>,
    #[serde(default)]
    pub repo_path: Option<String>,
    pub schedule_kind: ScheduleKind,
    #[serde(default)]
    pub last_run_at_ms: Option<u64>,
    #[serde(default)]
    pub last_run_status: Option<String>,
    #[serde(default)]
    pub last_run_summary: Option<String>,
    #[serde(default)]
    pub last_work_item_id: Option<u64>,
    /// Canonical repository path where the last scheduled execution ran (F-14).
    #[serde(default)]
    pub last_repo_path: Option<String>,
    #[serde(default)]
    pub next_run_at_ms: Option<u64>,
    pub created_at_ms: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ScheduleStore {
    pub jobs: Vec<ScheduledJob>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SchedulesListResponse {
    pub jobs: Vec<ScheduledJob>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScheduleJobResponse {
    pub job: ScheduledJob,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DeleteScheduleResponse {
    pub deleted: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RunScheduleResponse {
    pub job: ScheduledJob,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub work_item_id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_id: Option<u64>,
    pub status: String,
}

#[derive(Debug, Deserialize)]
pub struct CreateScheduleRequest {
    pub name: String,
    pub prompt: String,
    #[serde(default)]
    pub bot_id: Option<String>,
    #[serde(default)]
    pub repo_path: Option<String>,
    #[serde(default = "default_enabled_true")]
    pub enabled: bool,
    pub schedule_kind: ScheduleKind,
}

fn default_enabled_true() -> bool {
    true
}

fn deserialize_optional_nullable<'de, D>(
    deserializer: D,
) -> Result<Option<Option<String>>, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(Some(Option::<String>::deserialize(deserializer)?))
}

#[derive(Debug, Default, Deserialize)]
pub struct UpdateScheduleRequest {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub prompt: Option<String>,
    #[serde(default, deserialize_with = "deserialize_optional_nullable")]
    pub bot_id: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_optional_nullable")]
    pub repo_path: Option<Option<String>>,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub schedule_kind: Option<ScheduleKind>,
}

#[derive(Debug, Default, Deserialize)]
struct RunNowRequest {
    #[serde(default)]
    force_mock: bool,
}

/// Typed deserialization of `POST /api/v1/chat/channels/{ch}/messages` response (F-13).
#[derive(Debug, Deserialize)]
struct ChatDispatchResponse {
    ok: bool,
    #[serde(default)]
    user_message: Option<ChatDispatchMessage>,
    #[serde(default)]
    reply_messages: Vec<ChatDispatchMessage>,
}

#[derive(Debug, Deserialize)]
struct ChatDispatchMessage {
    id: u64,
    #[serde(default)]
    content: String,
    #[serde(default)]
    linked_work_item_ids: Vec<u64>,
    #[serde(default)]
    dispatch: Option<ChatDispatchPlan>,
}

#[derive(Debug, Deserialize)]
struct ChatDispatchPlan {
    #[serde(default)]
    steps: Vec<ChatDispatchStep>,
}

#[derive(Debug, Deserialize)]
struct ChatDispatchStep {
    #[serde(default)]
    status: String,
    #[serde(default)]
    error: Option<String>,
}

struct InFlightJobGuard {
    set: Arc<tokio::sync::Mutex<HashSet<String>>>,
    job_id: String,
}

impl Drop for InFlightJobGuard {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.set.try_lock() {
            guard.remove(&self.job_id);
        } else {
            let set = self.set.clone();
            let id = self.job_id.clone();
            tokio::spawn(async move {
                set.lock().await.remove(&id);
            });
        }
    }
}

pub fn schedules_path_from_settings(settings_path: &Path) -> PathBuf {
    settings_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("schedules.json")
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn parse_tz_offset_hhmm(raw: &str) -> Option<i64> {
    let s = raw.trim();
    if s.len() != 5 {
        return None;
    }
    let sign = match s.as_bytes()[0] {
        b'+' => 1i64,
        b'-' => -1i64,
        _ => return None,
    };
    let hours: i64 = s[1..3].parse().ok()?;
    let mins: i64 = s[3..5].parse().ok()?;
    if hours > 14 || mins > 59 {
        return None;
    }
    Some(sign * (hours * 3600 + mins * 60))
}

/// Resolves the host local UTC offset in seconds for a specific UTC epoch timestamp (F-12),
/// avoiding stale permanent `OnceLock` caching across DST transitions. Falls back to UTC `0`.
pub fn local_utc_offset_seconds_at(epoch_secs: i64) -> i64 {
    #[cfg(any(
        target_os = "macos",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd"
    ))]
    {
        std::process::Command::new("date")
            .args(["-r", &epoch_secs.to_string(), "+%z"])
            .output()
            .ok()
            .filter(|out| out.status.success())
            .and_then(|out| String::from_utf8(out.stdout).ok())
            .and_then(|s| parse_tz_offset_hhmm(&s))
            .unwrap_or(0)
    }

    #[cfg(all(
        unix,
        not(any(
            target_os = "macos",
            target_os = "freebsd",
            target_os = "openbsd",
            target_os = "netbsd"
        ))
    ))]
    {
        std::process::Command::new("date")
            .args(["-d", &format!("@{epoch_secs}"), "+%z"])
            .output()
            .ok()
            .filter(|out| out.status.success())
            .and_then(|out| String::from_utf8(out.stdout).ok())
            .and_then(|s| parse_tz_offset_hhmm(&s))
            .unwrap_or(0)
    }

    #[cfg(not(unix))]
    {
        let _ = epoch_secs;
        0
    }
}

/// Howard Hinnant's civil-from-days algorithm: days since 1970-01-01 -> `(year, month 1..=12, day 1..=31)`.
pub fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m as u32, d as u32)
}

/// Howard Hinnant's days-from-civil algorithm: `(year, month 1..=12, day 1..=31)` -> days since 1970-01-01.
pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m = m as u64;
    let d = d as u64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe as i64 - 719_468
}

/// Returns weekday `0..=6` (`0` = Sunday .. `6` = Saturday) from days since 1970-01-01 (Thursday).
pub fn weekday_from_days(z: i64) -> u8 {
    (z + 4).rem_euclid(7) as u8
}

/// Resolves a local civil date (`local_days`) + local seconds-of-day (`target_sod`) to UTC epoch
/// seconds using a per-timestamp offset lookup function so DST spring-forward and fall-back
/// transitions are handled accurately without stale cached offsets (F-12).
fn resolve_local_wall_time_utc_secs<F>(
    local_days: i64,
    target_sod: i64,
    initial_offset: i64,
    offset_at: &F,
) -> i64
where
    F: Fn(i64) -> i64,
{
    let local_wall = local_days * 86_400 + target_sod;
    let est_utc = local_wall - initial_offset;
    let off1 = offset_at(est_utc);
    let cand1 = local_wall - off1;
    let off2 = offset_at(cand1);
    if off2 == off1 {
        return cand1;
    }
    // DST boundary (spring-forward nonexistent wall time or fall-back ambiguous fold):
    // Try candidate with off2; if it maps cleanly to the same wall clock (fall-back), use the
    // earlier fold (min) or for spring-forward gap advance to the post-transition instant (cand1).
    let cand2 = local_wall - off2;
    if offset_at(cand2) == off2 {
        cand2
    } else {
        // Nonexistent spring-forward time: resolve to the post-transition instant.
        cand1.max(cand2)
    }
}

/// Computes the next strictly-future run timestamp in UTC epoch milliseconds using an arbitrary
/// per-timestamp UTC offset resolver (F-12, deterministic for DST unit tests).
pub fn compute_next_run_at_ms_with_offset_fn<F>(
    kind: &ScheduleKind,
    now_ms: u64,
    offset_at: F,
) -> u64
where
    F: Fn(i64) -> i64,
{
    match *kind {
        ScheduleKind::IntervalMinutes { every_minutes } => {
            let step_ms = (every_minutes.max(1) as u64).saturating_mul(60_000);
            now_ms.saturating_add(step_ms)
        }
        ScheduleKind::Daily { hour, minute } => {
            let now_secs = (now_ms / 1000) as i64;
            let now_offset = offset_at(now_secs);
            let local_secs = now_secs.saturating_add(now_offset);
            let local_days = local_secs.div_euclid(86_400);
            let (year, month, day) = civil_from_days(local_days);
            let day_epoch = days_from_civil(year, month, day);
            let target_sod = (hour as i64) * 3600 + (minute as i64) * 60;

            let today_utc_ms = (resolve_local_wall_time_utc_secs(
                day_epoch,
                target_sod,
                now_offset,
                &offset_at,
            ) as i128)
                * 1000;
            if today_utc_ms > now_ms as i128 {
                today_utc_ms.max(0) as u64
            } else {
                let tomorrow_utc_ms = (resolve_local_wall_time_utc_secs(
                    day_epoch + 1,
                    target_sod,
                    now_offset,
                    &offset_at,
                ) as i128)
                    * 1000;
                tomorrow_utc_ms.max(0) as u64
            }
        }
        ScheduleKind::Weekly {
            weekday,
            hour,
            minute,
        } => {
            let now_secs = (now_ms / 1000) as i64;
            let now_offset = offset_at(now_secs);
            let local_secs = now_secs.saturating_add(now_offset);
            let local_days = local_secs.div_euclid(86_400);
            let cur_wd = weekday_from_days(local_days) as i64;
            let target_wd = (weekday % 7) as i64;
            let mut delta_days = (target_wd - cur_wd).rem_euclid(7);
            let target_sod = (hour as i64) * 3600 + (minute as i64) * 60;

            let candidate_utc_ms = (resolve_local_wall_time_utc_secs(
                local_days + delta_days,
                target_sod,
                now_offset,
                &offset_at,
            ) as i128)
                * 1000;
            if candidate_utc_ms > now_ms as i128 {
                candidate_utc_ms.max(0) as u64
            } else {
                delta_days += 7;
                let next_utc_ms = (resolve_local_wall_time_utc_secs(
                    local_days + delta_days,
                    target_sod,
                    now_offset,
                    &offset_at,
                ) as i128)
                    * 1000;
                next_utc_ms.max(0) as u64
            }
        }
    }
}

/// Fixed-offset convenience wrapper for deterministic tests.
pub fn compute_next_run_at_ms_with_offset(
    kind: &ScheduleKind,
    now_ms: u64,
    offset_secs: i64,
) -> u64 {
    compute_next_run_at_ms_with_offset_fn(kind, now_ms, |_| offset_secs)
}

/// Computes the next strictly-future run timestamp in UTC epoch milliseconds using DST-aware
/// host local timezone offsets for each target civil timestamp (F-12).
pub fn compute_next_run_at_ms(kind: &ScheduleKind, now_ms: u64) -> u64 {
    compute_next_run_at_ms_with_offset_fn(kind, now_ms, local_utc_offset_seconds_at)
}

pub fn validate_schedule_kind(kind: &ScheduleKind) -> Result<(), String> {
    match *kind {
        ScheduleKind::Daily { hour, minute } => {
            if hour > 23 {
                return Err(format!("daily schedule hour must be 0..=23 (got {hour})"));
            }
            if minute > 59 {
                return Err(format!(
                    "daily schedule minute must be 0..=59 (got {minute})"
                ));
            }
        }
        ScheduleKind::Weekly {
            weekday,
            hour,
            minute,
        } => {
            if weekday > 6 {
                return Err(format!(
                    "weekly schedule weekday must be 0..=6 (0=Sun..6=Sat, got {weekday})"
                ));
            }
            if hour > 23 {
                return Err(format!("weekly schedule hour must be 0..=23 (got {hour})"));
            }
            if minute > 59 {
                return Err(format!(
                    "weekly schedule minute must be 0..=59 (got {minute})"
                ));
            }
        }
        ScheduleKind::IntervalMinutes { every_minutes } => {
            if !(1..=10_080).contains(&every_minutes) {
                return Err(format!(
                    "interval_minutes every_minutes must be in 1..=10080 (got {every_minutes})"
                ));
            }
        }
    }
    Ok(())
}

fn normalize_opt_field(opt: Option<String>) -> Option<String> {
    opt.and_then(|s| {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    })
}

fn is_valid_bot_id(bid: &str) -> bool {
    !bid.is_empty()
        && bid.len() <= 64
        && !bid.starts_with('.')
        && !bid.contains("..")
        && bid
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
}

fn percent_encode_path_segment(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for &b in raw.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub fn validate_job(job: &ScheduledJob) -> Result<(), String> {
    if job.id.is_empty()
        || job.id.len() > 64
        || !job
            .id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(format!("invalid schedule id '{}'", job.id));
    }
    let name = job.name.trim();
    if name.is_empty() || name.chars().count() > MAX_SCHEDULE_NAME_CHARS || name.contains('\0') {
        return Err(format!(
            "schedule name must be 1..={MAX_SCHEDULE_NAME_CHARS} chars without NUL bytes"
        ));
    }
    let prompt = job.prompt.trim();
    if prompt.is_empty() || prompt.len() > MAX_SCHEDULE_PROMPT_BYTES || prompt.contains('\0') {
        return Err(format!(
            "schedule prompt must be 1..={MAX_SCHEDULE_PROMPT_BYTES} bytes without NUL bytes"
        ));
    }
    if let Some(ref bid) = job.bot_id {
        if !is_valid_bot_id(bid) {
            return Err(format!("invalid bot_id '{bid}'"));
        }
    }
    if let Some(ref rp) = job.repo_path {
        if rp.len() > 4096 || rp.contains('\0') {
            return Err("invalid repo_path".to_string());
        }
    }
    validate_schedule_kind(&job.schedule_kind)
}

fn generate_schedule_id() -> String {
    let mut bytes = [0u8; 8];
    getrandom::fill(&mut bytes).expect("OS CSPRNG unavailable");
    format!("sched-{}", hex::encode(bytes))
}

fn is_dedicated_config_dir(dir: &Path) -> bool {
    matches!(
        dir.file_name().and_then(|n| n.to_str()),
        Some("config" | "tomo-config")
    )
}

fn reject_symlinked_dedicated_base(parent: &Path) -> Result<(), String> {
    if is_dedicated_config_dir(parent) {
        if let Some(base) = parent.parent() {
            if base.file_name().and_then(|n| n.to_str()) == Some(".tomo") {
                if let Ok(meta) = std::fs::symlink_metadata(base) {
                    if meta.file_type().is_symlink() {
                        return Err(format!(
                            "refusing to use symbolic link as TOMO home directory '{}'",
                            base.display()
                        ));
                    }
                    if !meta.is_dir() {
                        return Err(format!(
                            "TOMO home path '{}' is not a directory",
                            base.display()
                        ));
                    }
                }
            }
        }
    }
    Ok(())
}

impl ScheduleStore {
    pub fn default_presets(now: u64) -> Self {
        Self {
            jobs: vec![
                ScheduledJob {
                    id: "daily-brief".to_string(),
                    name: "Daily Brief".to_string(),
                    enabled: false,
                    prompt: "Summarize recent repository commits, open tasks, and today's priorities."
                        .to_string(),
                    bot_id: None,
                    repo_path: None,
                    schedule_kind: ScheduleKind::Daily { hour: 9, minute: 0 },
                    last_run_at_ms: None,
                    last_run_status: None,
                    last_run_summary: None,
                    last_work_item_id: None,
                    last_repo_path: None,
                    next_run_at_ms: None,
                    created_at_ms: now,
                },
                ScheduledJob {
                    id: "weekly-review".to_string(),
                    name: "Weekly Review".to_string(),
                    enabled: false,
                    prompt: "Review this week's changes for regressions, test gaps, and technical debt."
                        .to_string(),
                    bot_id: None,
                    repo_path: None,
                    schedule_kind: ScheduleKind::Weekly {
                        weekday: 5,
                        hour: 16,
                        minute: 0,
                    },
                    last_run_at_ms: None,
                    last_run_status: None,
                    last_run_summary: None,
                    last_work_item_id: None,
                    last_repo_path: None,
                    next_run_at_ms: None,
                    created_at_ms: now,
                },
            ],
        }
    }

    pub fn load_or_default(path: &Path) -> Self {
        let now = now_ms();
        let Some(parent) = path.parent() else {
            warn!(path = %path.display(), "schedules path has no parent; using default presets");
            return Self::default_presets(now);
        };
        let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
            warn!(path = %path.display(), "schedules path has invalid filename; using default presets");
            return Self::default_presets(now);
        };

        if let Err(err) = reject_symlinked_dedicated_base(parent) {
            warn!(path = %path.display(), error = %err, "schedules parent base rejected; using defaults");
            return Self::default_presets(now);
        }

        #[cfg(unix)]
        let file = {
            use nix::errno::Errno;
            use nix::fcntl::{openat, OFlag};
            use nix::sys::stat::Mode;

            match std::fs::symlink_metadata(parent) {
                Ok(meta) if meta.file_type().is_symlink() => {
                    warn!(path = %path.display(), "refusing to read schedules from symlinked parent dir");
                    return Self::default_presets(now);
                }
                Ok(meta) if !meta.is_dir() => {
                    warn!(path = %path.display(), "schedules parent path is not a directory");
                    return Self::default_presets(now);
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    return Self::default_presets(now);
                }
                Err(err) => {
                    warn!(path = %path.display(), error = %err, "failed to stat schedules parent dir");
                    return Self::default_presets(now);
                }
                Ok(_) => {}
            }

            let dir_fd = match crate::settings::open_verified_dir_fd(parent) {
                Ok(fd) => fd,
                Err(err) => {
                    warn!(path = %path.display(), error = %err, "schedules dirfd verification failed");
                    return Self::default_presets(now);
                }
            };

            match openat(
                &dir_fd,
                file_name,
                OFlag::O_RDONLY | OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK | OFlag::O_CLOEXEC,
                Mode::empty(),
            ) {
                Ok(fd) => File::from(fd),
                Err(Errno::ENOENT) => return Self::default_presets(now),
                Err(err) => {
                    warn!(path = %path.display(), error = %err, "failed to open schedules file via openat");
                    return Self::default_presets(now);
                }
            }
        };

        #[cfg(not(unix))]
        let file = {
            let _ = file_name;
            match OpenOptions::new().read(true).open(path) {
                Ok(f) => f,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    return Self::default_presets(now);
                }
                Err(err) => {
                    warn!(path = %path.display(), error = %err, "failed to open schedules file");
                    return Self::default_presets(now);
                }
            }
        };

        match file.metadata() {
            Ok(meta) if meta.is_file() => {}
            Ok(_) => {
                warn!(path = %path.display(), "schedules path is not a regular file");
                return Self::default_presets(now);
            }
            Err(err) => {
                warn!(path = %path.display(), error = %err, "failed to stat schedules fd");
                return Self::default_presets(now);
            }
        }

        let mut buf = Vec::new();
        if let Err(err) = file.take(MAX_SCHEDULES_BYTES + 1).read_to_end(&mut buf) {
            warn!(path = %path.display(), error = %err, "failed to read schedules file");
            return Self::default_presets(now);
        }
        if (buf.len() as u64) > MAX_SCHEDULES_BYTES {
            warn!(path = %path.display(), "schedules file exceeds maximum size");
            return Self::default_presets(now);
        }

        let mut store: ScheduleStore = match serde_json::from_slice(&buf) {
            Ok(s) => s,
            Err(err) => {
                warn!(path = %path.display(), error = %err, "failed to parse schedules JSON; using empty store");
                return Self { jobs: Vec::new() };
            }
        };

        let mut seen = HashSet::new();
        store.jobs.retain(|job| {
            validate_job(job).is_ok() && seen.insert(job.id.clone())
        });
        store.jobs.truncate(MAX_SCHEDULE_JOBS);
        for job in &mut store.jobs {
            // Reconcile interrupted "running" status from a prior crash (F-11).
            if job.last_run_status.as_deref() == Some("running") {
                job.last_run_status = Some("interrupted".to_string());
            }
            if job.enabled && job.next_run_at_ms.is_none() {
                job.next_run_at_ms = Some(compute_next_run_at_ms(&job.schedule_kind, now));
            } else if !job.enabled {
                job.next_run_at_ms = None;
            }
        }
        store
    }

    pub fn save_atomic(
        &self,
        path: &Path,
        mounted_repos: &[PathBuf],
    ) -> Result<(), String> {
        if self.jobs.len() > MAX_SCHEDULE_JOBS {
            return Err(format!(
                "too many scheduled jobs ({}; maximum is {MAX_SCHEDULE_JOBS})",
                self.jobs.len()
            ));
        }
        for repo in mounted_repos {
            if settings_path_overlaps_repo(path, repo) {
                return Err(format!(
                    "schedules path '{}' overlaps repository '{}'; refusing write",
                    path.display(),
                    repo.display()
                ));
            }
        }
        for job in &self.jobs {
            validate_job(job)?;
            if let Some(ref rp) = job.repo_path {
                if settings_path_overlaps_repo(path, Path::new(rp)) {
                    return Err(format!(
                        "schedules path '{}' overlaps job repository '{}'; refusing write",
                        path.display(),
                        rp
                    ));
                }
            }
        }

        let parent = path
            .parent()
            .ok_or_else(|| format!("schedules path '{}' has no parent directory", path.display()))?;
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|n| {
                !n.is_empty() && *n != "." && *n != ".." && !n.contains('/') && !n.contains('\\')
            })
            .ok_or_else(|| format!("schedules path '{}' has invalid filename", path.display()))?;

        let mut payload = serde_json::to_string_pretty(self)
            .map_err(|e| format!("failed to serialize schedules: {e}"))?;
        payload.push('\n');
        if (payload.len() as u64) > MAX_SCHEDULES_BYTES {
            return Err(format!(
                "serialized schedules exceed maximum size ({MAX_SCHEDULES_BYTES} bytes)"
            ));
        }

        let canon_dir = ensure_settings_config_dir(path)?;

        #[cfg(unix)]
        {
            use nix::errno::Errno;
            use nix::fcntl::{openat, renameat, AtFlags, OFlag};
            use nix::sys::stat::{fchmod, fstatat, Mode, SFlag};
            use nix::unistd::fsync;

            let dir_fd = crate::settings::open_verified_dir_fd(&canon_dir)?;
            if is_dedicated_config_dir(parent) {
                fchmod(&dir_fd, Mode::from_bits_truncate(0o700)).map_err(|e| {
                    format!(
                        "failed to chmod schedules dir '{}' to 0700: {e}",
                        canon_dir.display()
                    )
                })?;
            }

            match fstatat(&dir_fd, file_name, AtFlags::AT_SYMLINK_NOFOLLOW) {
                Ok(st) => {
                    let kind = SFlag::from_bits_truncate(st.st_mode);
                    if kind.contains(SFlag::S_IFLNK) || !kind.contains(SFlag::S_IFREG) {
                        return Err(format!(
                            "refusing to write schedules through symlink or non-regular file '{}'",
                            path.display()
                        ));
                    }
                }
                Err(Errno::ENOENT) => {}
                Err(e) => {
                    return Err(format!(
                        "failed to inspect existing schedules file '{}': {e}",
                        path.display()
                    ));
                }
            }

            let seq = SCHEDULES_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let tmp_name = format!(".{file_name}.tmp.{}.{seq}", std::process::id());

            let tmp_fd = openat(
                &dir_fd,
                tmp_name.as_str(),
                OFlag::O_WRONLY
                    | OFlag::O_CREAT
                    | OFlag::O_EXCL
                    | OFlag::O_NOFOLLOW
                    | OFlag::O_CLOEXEC,
                Mode::from_bits_truncate(0o600),
            )
            .map_err(|e| format!("failed to create temp schedules file '{tmp_name}': {e}"))?;
            let mut tmp_guard =
                crate::settings::OwnedTempFileGuard::new(&dir_fd, tmp_name.clone());

            fchmod(&tmp_fd, Mode::from_bits_truncate(0o600))
                .map_err(|e| format!("failed to chmod temp schedules file '{tmp_name}': {e}"))?;

            let mut tmp_file = File::from(tmp_fd);
            tmp_file
                .write_all(payload.as_bytes())
                .map_err(|e| format!("failed to write temp schedules file: {e}"))?;
            tmp_file
                .sync_all()
                .map_err(|e| format!("failed to sync temp schedules file: {e}"))?;
            drop(tmp_file);

            renameat(&dir_fd, tmp_name.as_str(), &dir_fd, file_name).map_err(|e| {
                format!(
                    "failed to atomically replace schedules file '{}': {e}",
                    path.display()
                )
            })?;
            tmp_guard.disarm();

            if let Err(e) = fsync(&dir_fd) {
                warn!(
                    path = %canon_dir.display(),
                    error = %e,
                    "schedules persisted on disk but parent dir fsync failed"
                );
            }
            Ok(())
        }

        #[cfg(not(unix))]
        {
            let _ = (parent, file_name);
            if let Ok(meta) = std::fs::symlink_metadata(path) {
                if meta.file_type().is_symlink() {
                    return Err(format!(
                        "refusing to write schedules through symlink '{}'",
                        path.display()
                    ));
                }
            }
            let mut tmp = NamedTempFile::new_in(&canon_dir)
                .map_err(|e| format!("failed to create temp schedules file: {e}"))?;
            tmp.as_file_mut()
                .write_all(payload.as_bytes())
                .map_err(|e| format!("failed to write temp schedules file: {e}"))?;
            tmp.as_file_mut()
                .sync_all()
                .map_err(|e| format!("failed to sync temp schedules file: {e}"))?;
            tmp.persist(path)
                .map_err(|e| format!("failed to persist schedules: {}", e.error))?;
            Ok(())
        }
    }
}

async fn persist_schedules(pool: &RepoPool, store_snapshot: ScheduleStore) -> Result<(), String> {
    let path = pool.schedules_path.clone();
    let mounted = pool.mounted_repo_paths().await;
    tokio::task::spawn_blocking(move || store_snapshot.save_atomic(&path, &mounted))
        .await
        .map_err(|e| format!("schedule save task failed: {e}"))?
}

/// F-01: Strictly resolves target repository. NEVER silently falls back when an explicit
/// `job.repo_path` or `bot.default_repo_path` is configured and unmounted!
async fn resolve_job_target_repo(
    pool: &RepoPool,
    job: &ScheduledJob,
) -> Result<Arc<RepoEntry>, String> {
    // 1) Explicit job repo_path — MUST be mounted if configured.
    if let Some(ref rp) = job.repo_path {
        return pool.get_mounted(rp).await.ok_or_else(|| {
            format!("scheduled job target repository is not mounted: {rp}")
        });
    }

    // 2) Bot's default_repo_path — MUST be mounted if configured on the bot.
    if let Some(ref bid) = job.bot_id {
        let bot_repo = {
            let settings = pool.settings.read().await;
            settings
                .bots
                .iter()
                .find(|b| b.id == *bid)
                .and_then(bot_default_repo_path)
        };
        if let Some(rp) = bot_repo {
            return pool.get_mounted(&rp).await.ok_or_else(|| {
                format!("bot '{bid}' default repository is not mounted: {rp}")
            });
        }
    }

    // 3) Fallback to active_repo ONLY when target repository is genuinely unspecified.
    let active = pool.active_repo.read().await.clone();
    pool.repos
        .read()
        .await
        .get(&active)
        .filter(|e| !e.closing.load(Ordering::SeqCst))
        .cloned()
        .ok_or_else(|| "no mounted repository available for scheduled job".to_string())
}

const MAX_RUN_SUMMARY_CHARS: usize = 4_000;

/// Bounds a stored run summary, keeping newlines.
fn bound_run_summary(text: &str) -> String {
    match text.char_indices().nth(MAX_RUN_SUMMARY_CHARS) {
        Some((cut, _)) => format!("{}…", &text[..cut]),
        None => text.to_string(),
    }
}

fn evaluate_chat_dispatch_response(
    status_code: StatusCode,
    body_bytes: &[u8],
) -> (String, String, Option<u64>, Option<u64>) {
    if !status_code.is_success() {
        let err_text = String::from_utf8_lossy(body_bytes);
        let summary =
            bound_run_summary(&format!("HTTP {}: {}", status_code.as_u16(), err_text.trim()));
        return ("error".to_string(), summary, None, None);
    }

    // F-13: Strictly deserialize typed response; never report malformed/empty response as "ok".
    let parsed: ChatDispatchResponse = match serde_json::from_slice(body_bytes) {
        Ok(p) => p,
        Err(err) => {
            return (
                "error".to_string(),
                format!("malformed dispatch response JSON: {err}"),
                None,
                None,
            );
        }
    };
    if !parsed.ok {
        return (
            "error".to_string(),
            "chat dispatch returned ok=false".to_string(),
            None,
            parsed.user_message.map(|m| m.id),
        );
    }
    let Some(reply) = parsed.reply_messages.first() else {
        return (
            "error".to_string(),
            "chat dispatch returned no reply message".to_string(),
            None,
            parsed.user_message.map(|m| m.id),
        );
    };

    let msg_id = Some(reply.id);
    let wid = reply.linked_work_item_ids.first().copied();
    let summary = bound_run_summary(&reply.content);

    if let Some(ref plan) = reply.dispatch {
        let failed_steps: Vec<&ChatDispatchStep> = plan
            .steps
            .iter()
            .filter(|s| s.status.eq_ignore_ascii_case("failed"))
            .collect();
        let dispatched_steps = plan
            .steps
            .iter()
            .filter(|s| s.status.eq_ignore_ascii_case("dispatched"))
            .count();

        if !failed_steps.is_empty() {
            let status = if dispatched_steps > 0 {
                "partial".to_string()
            } else {
                "error".to_string()
            };
            let detail = failed_steps
                .iter()
                .filter_map(|s| s.error.as_deref())
                .collect::<Vec<_>>()
                .join("; ");
            let final_summary = if !detail.is_empty() {
                bound_run_summary(&format!("{summary} ({detail})"))
            } else {
                summary
            };
            return (status, final_summary, wid, msg_id);
        }
    }

    ("ok".to_string(), summary, wid, msg_id)
}

/// Shared execution helper used by both `spawn_scheduler_loop` and `POST /api/v1/schedules/{id}/run-now`.
pub async fn execute_scheduled_job(
    pool: &RepoPool,
    job_id: &str,
    force_mock: bool,
) -> Result<RunScheduleResponse, (StatusCode, String)> {
    // Claim in-flight slot shared with cron loop (F-11).
    {
        let mut inflight = pool.schedule_in_flight.lock().await;
        if !inflight.insert(job_id.to_string()) {
            return Err((
                StatusCode::CONFLICT,
                format!("schedule '{job_id}' is already executing"),
            ));
        }
    }
    let _guard = InFlightJobGuard {
        set: pool.schedule_in_flight.clone(),
        job_id: job_id.to_string(),
    };
    execute_scheduled_job_claimed(pool, job_id, force_mock, false).await
}

async fn execute_scheduled_job_claimed(
    pool: &RepoPool,
    job_id: &str,
    force_mock: bool,
    is_automatic: bool,
) -> Result<RunScheduleResponse, (StatusCode, String)> {
    if pool.shutting_down.load(Ordering::SeqCst) {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            "server is shutting down".to_string(),
        ));
    }

    let job_snapshot = {
        let store = pool.schedules.lock().await;
        store
            .jobs
            .iter()
            .find(|j| j.id == job_id)
            .cloned()
            .ok_or_else(|| (StatusCode::NOT_FOUND, format!("schedule '{job_id}' not found")))?
    };

    // F-11: Re-check enabled immediately before automatic cron dispatch.
    if is_automatic && !job_snapshot.enabled {
        return Err((
            StatusCode::CONFLICT,
            format!("schedule '{job_id}' was disabled before execution"),
        ));
    }

    // F-17: Percent-encode bot_id when constructing the channel route.
    let channel_id = match job_snapshot.bot_id.as_deref() {
        Some(bid) if !bid.trim().is_empty() => {
            format!("bot:{}", percent_encode_path_segment(bid.trim()))
        }
        _ => "superagent".to_string(),
    };

    // F-01: Strict target resolution (never silent fallback to active repo if explicit target unmounted).
    let entry = match resolve_job_target_repo(pool, &job_snapshot).await {
        Ok(entry) => entry,
        Err(reason) => {
            let finished_at = now_ms();
            let updated = update_job_after_run(
                pool,
                job_id,
                finished_at,
                "error".to_string(),
                reason,
                None,
                None,
            )
            .await?;
            return Ok(RunScheduleResponse {
                job: updated,
                work_item_id: None,
                message_id: None,
                status: "error".to_string(),
            });
        }
    };

    if entry.closing.load(Ordering::SeqCst) || pool.shutting_down.load(Ordering::SeqCst) {
        let finished_at = now_ms();
        let updated = update_job_after_run(
            pool,
            job_id,
            finished_at,
            "error".to_string(),
            format!("target repository '{}' is closing", entry.repo_path),
            None,
            Some(entry.repo_path.clone()),
        )
        .await?;
        return Ok(RunScheduleResponse {
            job: updated,
            work_item_id: None,
            message_id: None,
            status: "error".to_string(),
        });
    }

    // F-02: Enforce BotProfile.allowed_repo_paths before dispatching!
    if let Some(ref bid) = job_snapshot.bot_id {
        let bot_opt = {
            let settings = pool.settings.read().await;
            settings.bots.iter().find(|b| b.id == *bid).cloned()
        };
        if let Some(bot) = bot_opt {
            if let Err(reason) = check_bot_repo_allowed(&bot, &entry.repo_path) {
                let finished_at = now_ms();
                let updated = update_job_after_run(
                    pool,
                    job_id,
                    finished_at,
                    "error".to_string(),
                    reason.clone(),
                    None,
                    Some(entry.repo_path.clone()),
                )
                .await?;
                if !is_automatic {
                    return Err((StatusCode::FORBIDDEN, reason));
                }
                return Ok(RunScheduleResponse {
                    job: updated,
                    work_item_id: None,
                    message_id: None,
                    status: "error".to_string(),
                });
            }
        }
    }

    let (repo_inst, mount_gen) = {
        let k = entry.state.kernel.lock().await;
        let (i, g) = k.repo_binding();
        (i.as_str().to_string(), g.to_string())
    };
    let payload = serde_json::json!({
        "content": job_snapshot.prompt,
        "auto_dispatch": true,
        "force_mock": force_mock,
    });
    let uri = format!("/api/v1/chat/channels/{channel_id}/messages");
    let req = Request::builder()
        .method("POST")
        .uri(&uri)
        .header(header::HOST, format!("127.0.0.1:{}", pool.bound_port))
        .header(header::CONTENT_TYPE, "application/json")
        .header("x-ade-arbiter-token", pool.session_token.as_str())
        .header("x-tomo-repo-instance", &repo_inst)
        .header("x-tomo-mount-gen", &mount_gen)
        .extension(crate::server::ScheduledMessage)
        .body(Body::from(payload.to_string()))
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("failed to build schedule dispatch request: {e}"),
            )
        })?;

    let resp = match entry.router.clone().oneshot(req).await {
        Ok(r) => r,
        Err(never) => match never {},
    };
    let status_code = resp.status();
    let body_bytes = to_bytes(resp.into_body(), 2 * 1024 * 1024)
        .await
        .unwrap_or_default();

    let (run_status, run_summary, work_item_id, message_id) =
        evaluate_chat_dispatch_response(status_code, &body_bytes);

    let finished_at = now_ms();
    let updated = update_job_after_run(
        pool,
        job_id,
        finished_at,
        run_status.clone(),
        run_summary,
        work_item_id,
        Some(entry.repo_path.clone()),
    )
    .await?;

    Ok(RunScheduleResponse {
        job: updated,
        work_item_id,
        message_id,
        status: run_status,
    })
}

async fn update_job_after_run(
    pool: &RepoPool,
    job_id: &str,
    finished_at: u64,
    status: String,
    summary: String,
    work_item_id: Option<u64>,
    last_repo_path: Option<String>,
) -> Result<ScheduledJob, (StatusCode, String)> {
    let _write_guard = pool.schedules_write_lock.lock().await;
    let (updated_job, next_store) = {
        let store = pool.schedules.lock().await;
        let mut next = store.clone();
        let Some(job) = next.jobs.iter_mut().find(|j| j.id == job_id) else {
            return Err((
                StatusCode::NOT_FOUND,
                format!("schedule '{job_id}' not found"),
            ));
        };
        job.last_run_at_ms = Some(finished_at);
        job.last_run_status = Some(status);
        job.last_run_summary = Some(summary);
        job.last_work_item_id = work_item_id;
        job.last_repo_path = last_repo_path;
        job.next_run_at_ms = if job.enabled {
            Some(compute_next_run_at_ms(&job.schedule_kind, finished_at))
        } else {
            None
        };
        (job.clone(), next)
    };
    // F-11: Propagate persistence errors instead of swallowing them and returning HTTP 200!
    persist_schedules(pool, next_store.clone())
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("failed to persist schedule run metadata: {e}"),
            )
        })?;
    *pool.schedules.lock().await = next_store;
    Ok(updated_job)
}

/// Spawns the resident 15-second cron loop. Persists occurrence claims before dispatch under
/// `schedules_write_lock`, shares `pool.schedule_in_flight` with `run-now`, and tracks child
/// execution handles in `pool.scheduler_child_tasks` so shutdown cancels/joins them cleanly (F-11).
pub fn spawn_scheduler_loop(pool: RepoPool) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(SCHEDULER_TICK_SECS));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        // Consume immediate initial tick so startup waits one full interval.
        interval.tick().await;

        loop {
            interval.tick().await;
            if pool.shutting_down.load(Ordering::SeqCst) {
                break;
            }

            // Reap completed child task handles to prevent unbounded growth.
            {
                let mut tasks = pool.scheduler_child_tasks.lock().await;
                tasks.retain(|h| !h.is_finished());
            }

            // Acquire schedules_write_lock (same lock as CRUD) to claim due jobs & persist
            // next_run_at_ms advancement BEFORE dispatching (F-11).
            let due_ids: Vec<String> = {
                let _write_guard = pool.schedules_write_lock.lock().await;
                if pool.shutting_down.load(Ordering::SeqCst) {
                    break;
                }
                let now = now_ms();
                let mut next_store = pool.schedules.lock().await.clone();
                let mut inflight = pool.schedule_in_flight.lock().await;
                let mut claimed = Vec::new();
                let mut mutated = false;

                for job in &mut next_store.jobs {
                    if !job.enabled || inflight.contains(&job.id) {
                        continue;
                    }
                    let Some(next_at) = job.next_run_at_ms else {
                        job.next_run_at_ms =
                            Some(compute_next_run_at_ms(&job.schedule_kind, now));
                        mutated = true;
                        continue;
                    };
                    if next_at <= now {
                        let same_minute = matches!(
                            job.schedule_kind,
                            ScheduleKind::Daily { .. } | ScheduleKind::Weekly { .. }
                        ) && job
                            .last_run_at_ms
                            .is_some_and(|last| last / 60_000 == now / 60_000);
                        job.next_run_at_ms = Some(compute_next_run_at_ms(
                            &job.schedule_kind,
                            now.max(next_at).saturating_add(1_000),
                        ));
                        mutated = true;
                        if !same_minute {
                            job.last_run_status = Some("running".to_string());
                            inflight.insert(job.id.clone());
                            claimed.push(job.id.clone());
                        }
                    }
                }

                if mutated {
                    match persist_schedules(&pool, next_store.clone()).await {
                        Ok(()) => {
                            *pool.schedules.lock().await = next_store;
                            claimed
                        }
                        Err(err) => {
                            warn!(error = %err, "failed to persist durable schedule claim; skipping tick");
                            for id in &claimed {
                                inflight.remove(id);
                            }
                            Vec::new()
                        }
                    }
                } else {
                    Vec::new()
                }
            };

            for job_id in due_ids {
                if pool.shutting_down.load(Ordering::SeqCst) {
                    pool.schedule_in_flight.lock().await.remove(&job_id);
                    break;
                }
                let pool_clone = pool.clone();
                let handle = tokio::spawn(async move {
                    let _guard = InFlightJobGuard {
                        set: pool_clone.schedule_in_flight.clone(),
                        job_id: job_id.clone(),
                    };
                    if let Err((_, err)) =
                        execute_scheduled_job_claimed(&pool_clone, &job_id, false, true).await
                    {
                        warn!(job_id = %job_id, error = %err, "scheduled job execution failed");
                    }
                });
                pool.scheduler_child_tasks.lock().await.push(handle);
            }
        }
    })
}

pub async fn list_schedules(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
) -> Result<Json<SchedulesListResponse>, (StatusCode, String)> {
    // F-07: Require arbiter authentication to read schedules & prompts.
    verify_pool_arbiter_request(&headers, &pool)?;
    let jobs = pool.schedules.lock().await.jobs.clone();
    Ok(Json(SchedulesListResponse { jobs }))
}

pub async fn create_schedule(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    Json(req): Json<CreateScheduleRequest>,
) -> Result<Json<ScheduleJobResponse>, (StatusCode, String)> {
    verify_pool_arbiter_request(&headers, &pool)?;
    if pool.shutting_down.load(Ordering::SeqCst) {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            "server is shutting down".to_string(),
        ));
    }

    let job = build_job(generate_schedule_id(), req)?;
    let mounted = pool.mounted_repo_paths().await;
    let job = insert_job(
        &pool.schedules,
        &pool.schedules_write_lock,
        &pool.schedules_path,
        mounted,
        job,
    )
    .await?;
    Ok(Json(ScheduleJobResponse { job }))
}

/// Builds and validates a job from a create request.
pub(crate) fn build_job(
    id: String,
    req: CreateScheduleRequest,
) -> Result<ScheduledJob, (StatusCode, String)> {
    let now = now_ms();
    // Validate before computing the next run, which assumes in-range times.
    validate_schedule_kind(&req.schedule_kind).map_err(|e| (StatusCode::BAD_REQUEST, e))?;
    let job = ScheduledJob {
        id,
        name: req.name.trim().to_string(),
        enabled: req.enabled,
        prompt: req.prompt.trim().to_string(),
        bot_id: normalize_opt_field(req.bot_id),
        repo_path: normalize_opt_field(req.repo_path),
        next_run_at_ms: if req.enabled {
            Some(compute_next_run_at_ms(&req.schedule_kind, now))
        } else {
            None
        },
        schedule_kind: req.schedule_kind,
        last_run_at_ms: None,
        last_run_status: None,
        last_run_summary: None,
        last_work_item_id: None,
        last_repo_path: None,
        created_at_ms: now,
    };
    validate_job(&job).map_err(|e| (StatusCode::BAD_REQUEST, e))?;
    Ok(job)
}

/// Persists `job` and publishes it to the live store. A job whose ID already exists is returned
/// unchanged, so callers with a stable ID can retry safely.
pub(crate) async fn insert_job(
    schedules: &tokio::sync::Mutex<ScheduleStore>,
    write_lock: &tokio::sync::Mutex<()>,
    path: &Path,
    mounted_repos: Vec<PathBuf>,
    job: ScheduledJob,
) -> Result<ScheduledJob, (StatusCode, String)> {
    let _write_guard = write_lock.lock().await;
    let next_store = {
        let store = schedules.lock().await;
        if let Some(existing) = store.jobs.iter().find(|j| j.id == job.id) {
            return Ok(existing.clone());
        }
        if store.jobs.len() >= MAX_SCHEDULE_JOBS {
            return Err((
                StatusCode::BAD_REQUEST,
                format!("maximum of {MAX_SCHEDULE_JOBS} scheduled jobs reached"),
            ));
        }
        let mut next = store.clone();
        next.jobs.push(job.clone());
        next
    };

    let to_save = next_store.clone();
    let path = path.to_path_buf();
    tokio::task::spawn_blocking(move || to_save.save_atomic(&path, &mounted_repos))
        .await
        .map_err(|e| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("schedule save task failed: {e}"),
            )
        })?
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
    *schedules.lock().await = next_store;
    Ok(job)
}

pub async fn update_schedule(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<UpdateScheduleRequest>,
) -> Result<Json<ScheduleJobResponse>, (StatusCode, String)> {
    verify_pool_arbiter_request(&headers, &pool)?;
    if pool.shutting_down.load(Ordering::SeqCst) {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            "server is shutting down".to_string(),
        ));
    }

    let _write_guard = pool.schedules_write_lock.lock().await;
    let now = now_ms();
    let (updated_job, next_store) = {
        let store = pool.schedules.lock().await;
        let mut next = store.clone();
        let Some(job) = next.jobs.iter_mut().find(|j| j.id == id) else {
            return Err((StatusCode::NOT_FOUND, format!("schedule '{id}' not found")));
        };
        let mut timing_changed = false;
        if let Some(name) = req.name {
            job.name = name.trim().to_string();
        }
        if let Some(prompt) = req.prompt {
            job.prompt = prompt.trim().to_string();
        }
        if let Some(bot_id_opt) = req.bot_id {
            job.bot_id = normalize_opt_field(bot_id_opt);
        }
        if let Some(repo_path_opt) = req.repo_path {
            job.repo_path = normalize_opt_field(repo_path_opt);
        }
        if let Some(enabled) = req.enabled {
            if job.enabled != enabled {
                job.enabled = enabled;
                timing_changed = true;
            }
        }
        if let Some(kind) = req.schedule_kind {
            if job.schedule_kind != kind {
                job.schedule_kind = kind;
                timing_changed = true;
            }
        }
        validate_job(job).map_err(|e| (StatusCode::BAD_REQUEST, e))?;
        if !job.enabled {
            job.next_run_at_ms = None;
        } else if timing_changed || job.next_run_at_ms.is_none() {
            job.next_run_at_ms = Some(compute_next_run_at_ms(&job.schedule_kind, now));
        }
        (job.clone(), next)
    };

    persist_schedules(&pool, next_store.clone())
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
    *pool.schedules.lock().await = next_store;

    Ok(Json(ScheduleJobResponse { job: updated_job }))
}

pub async fn delete_schedule(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<DeleteScheduleResponse>, (StatusCode, String)> {
    verify_pool_arbiter_request(&headers, &pool)?;
    if pool.shutting_down.load(Ordering::SeqCst) {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            "server is shutting down".to_string(),
        ));
    }

    let _write_guard = pool.schedules_write_lock.lock().await;
    let next_store = {
        let store = pool.schedules.lock().await;
        let mut next = store.clone();
        let before = next.jobs.len();
        next.jobs.retain(|j| j.id != id);
        if next.jobs.len() == before {
            return Err((StatusCode::NOT_FOUND, format!("schedule '{id}' not found")));
        }
        next
    };

    persist_schedules(&pool, next_store.clone())
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
    *pool.schedules.lock().await = next_store;

    Ok(Json(DeleteScheduleResponse { deleted: id }))
}

pub async fn run_schedule_now(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    body: Bytes,
) -> Result<Json<RunScheduleResponse>, (StatusCode, String)> {
    verify_pool_arbiter_request(&headers, &pool)?;
    if pool.shutting_down.load(Ordering::SeqCst) {
        return Err((
            StatusCode::SERVICE_UNAVAILABLE,
            "server is shutting down".to_string(),
        ));
    }
    let req: RunNowRequest = if body.is_empty() {
        RunNowRequest::default()
    } else {
        serde_json::from_slice(&body)
            .map_err(|e| (StatusCode::BAD_REQUEST, format!("invalid JSON body: {e}")))?
    };

    let result = execute_scheduled_job(&pool, &id, req.force_mock).await?;
    Ok(Json(result))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::multi_repo::{build_pool_router, RepoPool};
    use crate::settings::UserSettings;
    use tempfile::TempDir;

    fn init_temp_git_repo(dir: &Path) {
        std::fs::create_dir_all(dir).expect("mkdir repo");
        ade_workspace::run_safe_git(
            dir,
            ade_proto::GitOpClass::WorktreeLocal,
            &["init", "-b", "main"],
        )
        .expect("git init");
        ade_workspace::run_safe_git(
            dir,
            ade_proto::GitOpClass::WorktreeLocal,
            &["config", "user.email", "test@tomo.local"],
        )
        .expect("git config email");
        ade_workspace::run_safe_git(
            dir,
            ade_proto::GitOpClass::WorktreeLocal,
            &["config", "user.name", "Tomo Test"],
        )
        .expect("git config name");
        std::fs::write(dir.join("README.md"), "# test\n").expect("write readme");
        ade_workspace::run_safe_git(dir, ade_proto::GitOpClass::WorktreeLocal, &["add", "."])
            .expect("git add");
        ade_workspace::run_safe_git(
            dir,
            ade_proto::GitOpClass::WorktreeLocal,
            &["commit", "-m", "init"],
        )
        .expect("git commit");
    }

    #[test]
    fn civil_date_roundtrip_and_dst_aware_compute_next_run_math() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(weekday_from_days(0), 4);

        let leap_day = days_from_civil(2024, 2, 29);
        assert_eq!(civil_from_days(leap_day), (2024, 2, 29));
        assert_eq!(weekday_from_days(leap_day), 4);

        // Fixed UTC+8 daily calculation
        let d_2026_05_01 = days_from_civil(2026, 5, 1);
        assert_eq!(weekday_from_days(d_2026_05_01), 5);
        let utc_00_30_ms = ((d_2026_05_01 * 86_400 + 30 * 60) as u64) * 1000;
        let next_same_day = compute_next_run_at_ms_with_offset(
            &ScheduleKind::Daily { hour: 9, minute: 0 },
            utc_00_30_ms,
            8 * 3600,
        );
        let expected_01_00_ms = ((d_2026_05_01 * 86_400 + 3600) as u64) * 1000;
        assert_eq!(next_same_day, expected_01_00_ms);

        // F-12: Simulated US Pacific DST spring-forward transition (2026-03-08 02:00 PST -> 03:00 PDT).
        // Transition instant: 2026-03-08 10:00:00 UTC (02:00 PST = 10:00 UTC).
        let d_dst = days_from_civil(2026, 3, 8);
        let dst_switch_utc = d_dst * 86_400 + 10 * 3600;
        let pacific_offset = |utc_sec: i64| -> i64 {
            if utc_sec < dst_switch_utc {
                -8 * 3600 // PST
            } else {
                -7 * 3600 // PDT
            }
        };
        // At 2026-03-07 09:00:00 PST (= 17:00 UTC), next Daily 09:00 MUST be 2026-03-08 09:00 PDT (= 16:00 UTC, 23h later!).
        let prev_day_9am_pst_utc = (d_dst - 1) * 86_400 + 17 * 3600;
        let next_after_dst = compute_next_run_at_ms_with_offset_fn(
            &ScheduleKind::Daily { hour: 9, minute: 0 },
            (prev_day_9am_pst_utc as u64) * 1000,
            pacific_offset,
        );
        let expected_9am_pdt_utc = (d_dst * 86_400 + 16 * 3600) as u64 * 1000;
        assert_eq!(
            next_after_dst, expected_9am_pdt_utc,
            "daily 09:00 across spring-forward DST must stay 09:00 local (23h elapsed, not 24h)"
        );

        // Weekly Friday(5) 16:00 UTC+0 from Friday 2026-05-01 16:00:00 UTC -> next Friday (+7 days)
        let fri_16_00_ms = ((d_2026_05_01 * 86_400 + 16 * 3600) as u64) * 1000;
        let next_week = compute_next_run_at_ms_with_offset(
            &ScheduleKind::Weekly {
                weekday: 5,
                hour: 16,
                minute: 0,
            },
            fri_16_00_ms,
            0,
        );
        assert_eq!(next_week, fri_16_00_ms + 7 * 86_400 * 1000);

        // IntervalMinutes(30)
        let next_interval = compute_next_run_at_ms_with_offset(
            &ScheduleKind::IntervalMinutes { every_minutes: 30 },
            1_000_000,
            0,
        );
        assert_eq!(next_interval, 1_000_000 + 30 * 60_000);
    }

    #[test]
    fn schedule_validation_and_atomic_persistence_and_dispatch_evaluation() {
        assert!(validate_schedule_kind(&ScheduleKind::Daily { hour: 24, minute: 0 }).is_err());
        assert!(validate_schedule_kind(&ScheduleKind::Daily { hour: 9, minute: 60 }).is_err());
        assert!(
            validate_schedule_kind(&ScheduleKind::Weekly {
                weekday: 7,
                hour: 9,
                minute: 0
            })
            .is_err()
        );
        assert!(
            validate_schedule_kind(&ScheduleKind::IntervalMinutes { every_minutes: 0 }).is_err()
        );
        assert!(
            validate_schedule_kind(&ScheduleKind::IntervalMinutes {
                every_minutes: 10_081
            })
            .is_err()
        );
        assert!(validate_schedule_kind(&ScheduleKind::Daily { hour: 9, minute: 0 }).is_ok());

        // F-13: Evaluate typed dispatch results accurately (failed / partial / malformed).
        let (st_bad, _, _, _) = evaluate_chat_dispatch_response(StatusCode::OK, b"not json");
        assert_eq!(st_bad, "error");
        let failed_payload = serde_json::json!({
            "ok": true,
            "reply_messages": [{
                "id": 10,
                "content": "failed",
                "linked_work_item_ids": [],
                "dispatch": { "steps": [{ "status": "failed", "error": "repo denied" }] }
            }]
        })
        .to_string();
        let (st_fail, _, _, _) =
            evaluate_chat_dispatch_response(StatusCode::OK, failed_payload.as_bytes());
        assert_eq!(st_fail, "error");
        let partial_payload = serde_json::json!({
            "ok": true,
            "reply_messages": [{
                "id": 11,
                "content": "partial",
                "linked_work_item_ids": [1],
                "dispatch": { "steps": [
                    { "status": "dispatched" },
                    { "status": "failed", "error": "step 2 failed" }
                ] }
            }]
        })
        .to_string();
        let (st_partial, _, wid, _) =
            evaluate_chat_dispatch_response(StatusCode::OK, partial_payload.as_bytes());
        assert_eq!(st_partial, "partial");
        assert_eq!(wid, Some(1));

        let tmp = TempDir::new().expect("tempdir");
        let sched_path = tmp.path().join("config").join("schedules.json");
        let repo_dir = tmp.path().join("repo-x");
        std::fs::create_dir_all(&repo_dir).unwrap();

        let seeded = ScheduleStore::load_or_default(&sched_path);
        assert_eq!(seeded.jobs.len(), 2);
        assert_eq!(seeded.jobs[0].id, "daily-brief");
        assert!(!seeded.jobs[0].enabled);
        assert_eq!(seeded.jobs[1].id, "weekly-review");
        assert!(!seeded.jobs[1].enabled);

        seeded
            .save_atomic(&sched_path, std::slice::from_ref(&repo_dir))
            .expect("save atomic");
        let reloaded = ScheduleStore::load_or_default(&sched_path);
        assert_eq!(reloaded.jobs.len(), 2);
        assert_eq!(reloaded.jobs[0].id, "daily-brief");

        let overlapping_path = repo_dir.join("schedules.json");
        let err = seeded
            .save_atomic(&overlapping_path, std::slice::from_ref(&repo_dir))
            .unwrap_err();
        assert!(err.contains("overlaps"), "unexpected err: {err}");
    }

    #[tokio::test]
    async fn schedule_crud_auth_strict_target_and_run_now() {
        let tmp = TempDir::new().expect("tempdir");
        let repo_dir = tmp.path().join("repo-sched");
        init_temp_git_repo(&repo_dir);
        let canon_repo = std::fs::canonicalize(&repo_dir).unwrap();

        let settings_path = tmp.path().join("config").join("settings.json");
        let mut settings = UserSettings::default();
        settings.bots.push(crate::settings::BotProfile {
            id: "bot-mock".to_string(),
            name: "Mock".to_string(),
            role: "Test".to_string(),
            avatar: "avatar-mock".to_string(),
            driver: "mock".to_string(),
            sandbox_tier: "native".to_string(),
            persona_prompt: String::new(),
            enabled: true,
            builtin: false,
            default_repo_path: None,
            allowed_repo_paths: Vec::new(),
            skills: Vec::new(),
            model_override: String::new(),
            reasoning_effort: String::new(),
            soft_context_budget: None,
            disabled_builtin_skills: Vec::new(),
        });
        let pool = RepoPool::new(
            "sched-token-999".to_string(),
            43211,
            "code".to_string(),
            "local-human".to_string(),
            settings,
            settings_path,
        );
        pool.open_or_mount_with_overrides(
            repo_dir.clone(),
            false,
            true,
            Some(tmp.path().join("state")),
            Some(tmp.path().join("ws")),
        )
        .await
        .expect("mount repo");

        let app = build_pool_router(pool.clone());

        // F-07: GET /api/v1/schedules requires authentication!
        let unauth = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/api/v1/schedules")
                    .header("host", "127.0.0.1:43211")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

        // Create a valid schedule targeting bot-mock.
        let created = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/schedules")
                    .header("host", "127.0.0.1:43211")
                    .header("content-type", "application/json")
                    .header("x-ade-arbiter-token", "sched-token-999")
                    .body(Body::from(
                        serde_json::json!({
                            "name": "Mock Health Check",
                            "prompt": "status",
                            "bot_id": "bot-mock",
                            "enabled": true,
                            "schedule_kind": { "kind": "interval_minutes", "every_minutes": 15 }
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(created.status(), StatusCode::OK);
        let created_json: ScheduleJobResponse =
            serde_json::from_slice(&to_bytes(created.into_body(), 1024 * 1024).await.unwrap())
                .unwrap();
        let job_id = created_json.job.id.clone();

        // Run now updates last_run_at_ms, last_run_status, AND last_repo_path (F-14).
        let ran = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/v1/schedules/{job_id}/run-now"))
                    .header("host", "127.0.0.1:43211")
                    .header("content-type", "application/json")
                    .header("x-ade-arbiter-token", "sched-token-999")
                    .body(Body::from(
                        serde_json::json!({ "force_mock": true }).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(ran.status(), StatusCode::OK);
        let ran_json: RunScheduleResponse =
            serde_json::from_slice(&to_bytes(ran.into_body(), 1024 * 1024).await.unwrap())
                .unwrap();
        assert_eq!(ran_json.status, "ok");
        assert!(ran_json.job.last_run_at_ms.is_some());
        assert_eq!(
            ran_json.job.last_repo_path.as_deref(),
            Some(canon_repo.to_string_lossy().as_ref())
        );

        // F-01: Explicit unmounted repo_path MUST fail with status "error" instead of running on active repo!
        let unmounted = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/schedules")
                    .header("host", "127.0.0.1:43211")
                    .header("content-type", "application/json")
                    .header("x-ade-arbiter-token", "sched-token-999")
                    .body(Body::from(
                        serde_json::json!({
                            "name": "Closed Repo Job",
                            "prompt": "status",
                            "repo_path": "/nonexistent/closed-repo",
                            "enabled": true,
                            "schedule_kind": { "kind": "interval_minutes", "every_minutes": 15 }
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unmounted.status(), StatusCode::OK);
        let unmounted_json: ScheduleJobResponse =
            serde_json::from_slice(&to_bytes(unmounted.into_body(), 1024 * 1024).await.unwrap())
                .unwrap();
        let ran_unmounted = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/v1/schedules/{}/run-now", unmounted_json.job.id))
                    .header("host", "127.0.0.1:43211")
                    .header("content-type", "application/json")
                    .header("x-ade-arbiter-token", "sched-token-999")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(ran_unmounted.status(), StatusCode::OK);
        let ran_u_json: RunScheduleResponse = serde_json::from_slice(
            &to_bytes(ran_unmounted.into_body(), 1024 * 1024)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(ran_u_json.status, "error");
        assert!(ran_u_json.work_item_id.is_none());

        // Delete schedule.
        let del = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("DELETE")
                    .uri(format!("/api/v1/schedules/{job_id}"))
                    .header("host", "127.0.0.1:43211")
                    .header("x-ade-arbiter-token", "sched-token-999")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(del.status(), StatusCode::OK);

        pool.shutdown_all(Duration::from_secs(2)).await;
    }
}
