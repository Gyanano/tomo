//! Keeps the log of every attempt on disk, so a thread still shows its history after a restart.

use std::io::Write;
use std::path::Path;

use super::*;

const LOG_DIR: &str = "attempt-logs";
/// Lines of one attempt that are loaded again. The file itself keeps everything.
const RESTORED_LINES: usize = 600;

#[derive(Serialize, Deserialize)]
struct LogLine {
    seq: u64,
    ts_ms: u64,
    line: String,
}

/// Logs of all attempts and the next free sequence number.
#[derive(Default)]
pub(super) struct RestoredLogs {
    pub(super) lines: BTreeMap<u64, Vec<String>>,
    pub(super) events: BTreeMap<u64, Vec<AttemptLogEntry>>,
    pub(super) next_seq: u64,
}

pub(super) fn append(state_dir: &Path, attempt_id: u64, seq: u64, ts_ms: u64, line: &str) {
    let entry = LogLine {
        seq,
        ts_ms,
        line: line.to_string(),
    };
    let write = || -> std::io::Result<()> {
        let dir = state_dir.join(LOG_DIR);
        std::fs::create_dir_all(&dir)?;
        let mut options = std::fs::OpenOptions::new();
        options.create(true).append(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut text = serde_json::to_string(&entry)?;
        text.push('\n');
        options
            .open(dir.join(format!("{attempt_id}.jsonl")))?
            .write_all(text.as_bytes())
    };
    if let Err(e) = write() {
        tracing::warn!(attempt_id, error = %e, "cannot save an attempt log line");
    }
}

pub(super) fn restore(state_dir: &Path) -> RestoredLogs {
    let mut out = RestoredLogs {
        next_seq: 1,
        ..RestoredLogs::default()
    };
    let Ok(dir) = std::fs::read_dir(state_dir.join(LOG_DIR)) else {
        return out;
    };
    for file in dir.flatten() {
        let name = file.file_name().to_string_lossy().into_owned();
        let Some(id) = name.strip_suffix(".jsonl").and_then(|n| n.parse().ok()) else {
            continue;
        };
        let Ok(text) = std::fs::read_to_string(file.path()) else {
            continue;
        };
        let skip = text.lines().count().saturating_sub(RESTORED_LINES);
        // A crash can leave a half-written last line; it is skipped.
        for entry in text
            .lines()
            .skip(skip)
            .filter_map(|l| serde_json::from_str::<LogLine>(l).ok())
        {
            let (kind, title, detail) = classify_log_line(&entry.line);
            out.next_seq = out.next_seq.max(entry.seq + 1);
            out.events.entry(id).or_default().push(AttemptLogEntry {
                seq: entry.seq,
                ts_ms: entry.ts_ms,
                kind: kind.to_string(),
                title,
                detail,
            });
            out.lines.entry(id).or_default().push(entry.line);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logs_survive_a_restart_and_a_torn_last_line() {
        let tmp = tempfile::tempdir().unwrap();
        append(tmp.path(), 3, 1, 10, "[status] started");
        append(tmp.path(), 3, 2, 11, "[assistant] line one\nline two");
        let path = tmp.path().join(LOG_DIR).join("3.jsonl");
        let mut text = std::fs::read_to_string(&path).unwrap();
        text.push_str("{\"seq\":3,\"ts");
        std::fs::write(&path, text).unwrap();

        let back = restore(tmp.path());
        assert_eq!(back.next_seq, 3);
        assert_eq!(back.lines[&3][1], "[assistant] line one\nline two");
        assert_eq!(back.events[&3][1].kind, "assistant");
        assert!(restore(&tmp.path().join("missing")).lines.is_empty());
    }
}
