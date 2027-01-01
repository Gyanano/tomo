//! Tasks that keep improving something measurable.
//!
//! The Bot has the ideas and decides when to stop. Tomo measures: it runs the command that was
//! fixed at the start, keeps a state that is better, and puts the files back otherwise. So a Bot
//! never judges its own work.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use ade_proto::{AttemptId, GitOpClass};
use ade_workspace::{git_stdout, run_safe_git};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::watch;

use super::parcels::Parcels;
use super::{
    append_attempt_log, canonical_settings_deny_paths, now_ms, parcels_of, result_key, AppState, ServerKernelToolBridge,
};

/// An engine may give up on a tool that answers later than this.
const PATIENCE: Duration = Duration::from_secs(45);
const MIN_LIMIT: Duration = Duration::from_secs(1_800);
const MAX_RUNS: usize = 9;
const MAX_TRIES: usize = 500;
/// Tries that the Bot is reminded of.
const TOLD: usize = 15;
const MAX_NOTE: usize = 300;
const MAX_PATCH: usize = 400 * 1024;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Goal {
    /// Attempt that works on it.
    attempt: u64,
    pub(super) name: String,
    pub(super) command: String,
    pub(super) lower: bool,
    #[serde(default)]
    pub(super) unit: String,
    #[serde(default)]
    pub(super) target: Option<f64>,
    /// A smaller change is noise.
    least: f64,
    /// The command runs this often, and the middle value counts.
    runs: usize,
    /// Files that measure. They stay as they are in the commit `locked_at`.
    #[serde(default)]
    pub(super) locked: Vec<String>,
    locked_at: String,
    best_at: String,
    pub(super) best: f64,
    /// The first one is the state before any change.
    pub(super) tries: Vec<Try>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Try {
    /// `None` when it was given up without a measurement.
    pub(super) value: Option<f64>,
    pub(super) kept: bool,
    pub(super) note: String,
    pub(super) at_ms: u64,
}

/// What the card of a task shows.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct Progress {
    name: String,
    unit: String,
    lower: bool,
    target: Option<f64>,
    first: f64,
    best: f64,
    tries: usize,
    kept: usize,
    /// Value after each try that was measured, and whether it was kept.
    line: Vec<(f64, bool)>,
}

impl Goal {
    fn better(&self, value: f64) -> bool {
        match self.lower {
            true => value < self.best - self.least,
            false => value > self.best + self.least,
        }
    }

    fn reached(&self) -> bool {
        self.target.is_some_and(|t| if self.lower { self.best <= t } else { self.best >= t })
    }

    fn first(&self) -> f64 {
        self.tries.first().and_then(|t| t.value).unwrap_or(self.best)
    }

    fn with_unit(&self, value: f64) -> String {
        format!("{}{}{}", number(value), if self.unit.is_empty() || self.unit == "%" { "" } else { " " }, self.unit)
    }

    /// What the Bot learns after each step.
    fn told(&self) -> Value {
        let from = self.tries.len().saturating_sub(TOLD);
        let tries: Vec<String> = self.tries.iter().enumerate().skip(from).map(|(n, t)| {
            let value = t.value.map_or("not measured".to_string(), |v| self.with_unit(v));
            let what = if n == 0 { "start" } else if t.kept { "kept" } else { "put back" };
            format!("{n}. {value}, {what}: {}", t.note)
        }).collect();
        json!({
            "start": self.first(), "best": self.best, "target": self.target, "target_reached": self.reached(),
            "tries": tries,
        })
    }

    fn progress(&self) -> Progress {
        Progress {
            name: self.name.clone(), unit: self.unit.clone(), lower: self.lower, target: self.target,
            first: self.first(), best: self.best,
            // The last look at what is merged is no try, and has no note.
            tries: self.tries.iter().skip(1).filter(|t| !t.note.is_empty()).count(),
            kept: self.tries.iter().skip(1).filter(|t| t.kept && !t.note.is_empty()).count(),
            line: self.tries.iter().filter_map(|t| Some((t.value?, t.kept))).collect(),
        }
    }
}

impl Progress {
    /// In words, for the report of a Bot.
    pub(super) fn words(&self) -> String {
        let unit = if self.unit.is_empty() || self.unit == "%" { self.unit.clone() } else { format!(" {}", self.unit) };
        let target = self.target.map(|t| {
            let there = if self.lower { self.best <= t } else { self.best >= t };
            format!("The target of {}{unit} is {}. ", number(t), if there { "reached" } else { "not reached" })
        });
        format!(
            "Tomo measured “{}”: {}{unit} at the start, {}{unit} now. {}It tried {} changes and kept {}.",
            self.name, number(self.first), number(self.best), target.unwrap_or_default(), self.tries, self.kept,
        )
    }
}

pub(super) fn number(n: f64) -> String {
    let places = if n.abs() >= 100.0 { 1 } else { 3 };
    let text = format!("{n:.places$}");
    match text.contains('.') {
        true => text.trim_end_matches('0').trim_end_matches('.').to_string(),
        false => text,
    }
}

fn dir(kept: &Parcels) -> PathBuf {
    kept.root().join("goals")
}

pub(super) fn read(kept: &Parcels, key: &str) -> Option<Goal> {
    let raw = std::fs::read(dir(kept).join(format!("{key}.json"))).ok()?;
    serde_json::from_slice(&raw).ok()
}

fn write(kept: &Parcels, key: &str, goal: &Goal) -> Result<(), String> {
    let dir = dir(kept);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let raw = serde_json::to_vec(goal).map_err(|e| e.to_string())?;
    crate::memory::write_regular_atomic(&dir, &format!("{key}.json"), &raw).map_err(|e| e.to_string())
}

/// What a try changed, if it was put back.
pub(super) fn patch(kept: &Parcels, key: &str, n: usize) -> Option<String> {
    std::fs::read_to_string(dir(kept).join(key).join(format!("{n}.diff"))).ok()
}

pub(super) fn progress(kept: &Parcels, key: &str) -> Option<Progress> {
    type Known = HashMap<PathBuf, (SystemTime, Progress)>;
    /// The chats ask for it again and again, and it seldom changes.
    static KNOWN: Mutex<Option<Known>> = Mutex::new(None);
    let path = dir(kept).join(format!("{key}.json"));
    let at = std::fs::metadata(&path).and_then(|m| m.modified()).ok()?;
    let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    let known = known.get_or_insert_with(HashMap::new);
    if let Some((_, progress)) = known.get(&path).filter(|(then, _)| *then == at) {
        return Some(progress.clone());
    }
    let progress = read(kept, key)?.progress();
    known.insert(path, (at, progress.clone()));
    Some(progress)
}

/// The number that a command printed: the last one in its last line.
fn value_of(output: &str) -> Option<f64> {
    let line = output.lines().rev().find(|l| !l.trim().is_empty())?;
    let mut found = None;
    let mut word = String::new();
    for c in line.chars().chain([' ']) {
        let fits = c.is_ascii_digit() || matches!(c, '.' | ',') || (c == '-' && word.is_empty());
        let exponent = matches!(c, 'e' | 'E') && word.ends_with(|c: char| c.is_ascii_digit());
        let sign = matches!(c, '-' | '+') && word.ends_with(['e', 'E']);
        if fits || exponent || sign {
            word.push(c);
            continue;
        }
        let text = word.replace(',', "");
        let text = text.trim_end_matches(['.', 'e', 'E']);
        found = text.parse::<f64>().ok().filter(|n| n.is_finite()).or(found);
        word.clear();
    }
    found
}

fn middle(mut values: Vec<f64>) -> (f64, f64) {
    values.sort_by(f64::total_cmp);
    let n = values.len();
    let middle = if n % 2 == 1 { values[n / 2] } else { (values[n / 2 - 1] + values[n / 2]) / 2.0 };
    (middle, values[n - 1] - values[0])
}

/// A workspace whose work is measured.
#[derive(Clone)]
struct Place {
    ws: PathBuf,
    kept: Parcels,
    key: String,
    denied: Vec<PathBuf>,
    limit: Duration,
}

impl Place {
    fn git(&self, args: &[&str]) -> Result<(), String> {
        run_safe_git(&self.ws, GitOpClass::WorktreeLocal, args).map(|_| ()).map_err(|e| e.to_string())
    }

    fn ask(&self, args: &[&str]) -> Result<String, String> {
        git_stdout(&self.ws, GitOpClass::ReadOnly, args).map(|s| s.trim().to_string()).map_err(|e| e.to_string())
    }

    /// Keeps all files in a commit and names it.
    async fn save(&self, state: &AppState, message: &str) -> Result<String, String> {
        state.kernel.lock().await.commit_working_tree_if_dirty(&self.ws, message).map_err(|e| e.to_string())?;
        self.ask(&["rev-parse", "HEAD"])
    }

    fn back_to(&self, commit: &str) -> Result<(), String> {
        self.git(&["reset", "-q", "--hard", commit])?;
        self.git(&["clean", "-fdq"])
    }

    /// Runs the command and leaves nothing behind that it made.
    async fn measure(&self, command: &str, runs: usize) -> Result<(f64, f64), String> {
        let mut values = Vec::new();
        let mut failed = None;
        for _ in 0..runs {
            let (code, out) = ade_harness::run_workspace_command(&self.ws, command, self.limit, self.denied.clone()).await?;
            let end = crate::verify::tail_excerpt(out.trim(), 3_000);
            match value_of(&out) {
                Some(value) if code == Some(0) => values.push(value),
                _ if code != Some(0) => failed = Some(format!("the command failed (exit {code:?}):\n{end}")),
                _ => failed = Some(format!("the last line of the output holds no number:\n{end}")),
            }
            if failed.is_some() {
                break;
            }
        }
        self.back_to("HEAD")?;
        failed.map_or_else(|| Ok(middle(values)), Err)
    }

    /// Takes back changes to the files that measure. Returns whether there were any.
    fn relock(&self, goal: &Goal) -> Result<bool, String> {
        if goal.locked.is_empty() {
            return Ok(false);
        }
        let with = |args: &[&'static str]| -> Vec<String> {
            let paths = goal.locked.iter().map(|p| format!(":(top,literal){p}"));
            args.iter().map(|a| a.to_string()).chain([goal.locked_at.clone(), "--".to_string()]).chain(paths).collect()
        };
        let changed = with(&["diff", "--name-only", "--no-renames", "-z"]);
        let changed = self.ask(&changed.iter().map(String::as_str).collect::<Vec<_>>())?;
        if changed.is_empty() {
            return Ok(false);
        }
        let added = with(&["diff", "--name-only", "--no-renames", "--diff-filter=A", "-z"]);
        let added = self.ask(&added.iter().map(String::as_str).collect::<Vec<_>>())?;
        for path in added.split('\0').filter(|p| !p.is_empty()) {
            let _ = std::fs::remove_file(self.ws.join(path));
        }
        let back = with(&["checkout", "-q"]);
        self.git(&back.iter().map(String::as_str).collect::<Vec<_>>())?;
        Ok(true)
    }
}

type Told = Result<Value, String>;

/// Measurements that go on, by attempt. An answer waits here until the Bot takes it.
static JOBS: Mutex<Option<HashMap<u64, watch::Receiver<Option<Told>>>>> = Mutex::new(None);

fn job(attempt: u64) -> Option<watch::Receiver<Option<Told>>> {
    JOBS.lock().unwrap_or_else(|e| e.into_inner()).as_ref()?.get(&attempt).cloned()
}

fn begin(attempt: u64, work: impl std::future::Future<Output = Told> + Send + 'static) {
    let (done, wait) = watch::channel(None);
    JOBS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(attempt, wait);
    tokio::spawn(async move {
        let _ = done.send(Some(work.await));
    });
}

/// Waits for the answer, or says that it takes longer.
async fn take(attempt: u64, patience: Duration) -> Told {
    let Some(mut wait) = job(attempt) else { return Err("nothing is being measured".to_string()) };
    let came = tokio::time::timeout(patience, wait.wait_for(Option::is_some)).await;
    let told = match came {
        Err(_) => {
            return Ok(json!({ "running": true, "note": "The measurement is still running. Call `measure` again, without arguments, to wait for it. Change no files until then." }))
        }
        Ok(Ok(told)) => told.clone().unwrap_or_else(|| Err("the measurement was lost".to_string())),
        Ok(Err(_)) => Err("the measurement was cut off; call `measure` again".to_string()),
    };
    if let Some(jobs) = JOBS.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        jobs.remove(&attempt);
    }
    told
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SetGoal {
    name: String,
    command: String,
    better: Better,
    #[serde(default)]
    unit: String,
    #[serde(default)]
    target: Option<f64>,
    #[serde(default)]
    least: Option<f64>,
    #[serde(default)]
    runs: Option<usize>,
    #[serde(default)]
    locked: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Better {
    Lower,
    Higher,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Measure {
    #[serde(default)]
    note: String,
    #[serde(default)]
    drop: bool,
}

async fn place(state: &AppState, attempt: AttemptId, ws: PathBuf) -> Result<Place, String> {
    let (repo, item, state_dir) = {
        let k = state.kernel.lock().await;
        let a = k.attempts.get(&attempt).ok_or("this task is over")?;
        if a.parent_attempt_id.is_some() {
            return Err("only the Bot that leads the task measures; report your result to it".to_string());
        }
        (k.authoritative_repo.clone(), a.work_item_id.0, k.state_dir().to_path_buf())
    };
    let mut denied = vec![state_dir, repo.clone()];
    denied.extend(canonical_settings_deny_paths(&state.settings_path));
    let limit = Duration::from_secs(state.settings.read().await.verify_timeout_secs).max(MIN_LIMIT);
    let key = result_key(&repo.to_string_lossy(), item);
    Ok(Place { ws, kept: parcels_of(&state.settings_path), key, denied, limit })
}

fn clean_path(raw: &str) -> Result<String, String> {
    let path = raw.trim().trim_start_matches("./").trim_end_matches('/').replace('\\', "/");
    let odd = path.is_empty() || path.starts_with('/') || path.contains(':') || path.split('/').any(|p| p == ".." || p == ".git");
    match odd {
        true => Err(format!("'{raw}' is not a path in the workspace")),
        false => Ok(path),
    }
}

fn line(raw: &str, max: usize) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(max).collect()
}

/// Fixes what is measured and measures the state before any change.
pub(super) async fn set_goal(bridge: &ServerKernelToolBridge, args: SetGoal) -> Told {
    let attempt = bridge.parent_attempt_id.0;
    if job(attempt).is_some() {
        return take(attempt, PATIENCE).await;
    }
    let state = bridge.state.clone();
    let place = place(&state, bridge.parent_attempt_id, bridge.parent_ws_path.clone()).await?;
    if read(&place.kept, &place.key).is_some_and(|g| g.attempt == attempt) {
        return Err("the goal of this task is set and stays as it is; go on with `measure`".to_string());
    }
    let (name, command, unit) = (line(&args.name, 60), args.command.trim().to_string(), line(&args.unit, 12));
    if name.is_empty() || command.is_empty() {
        return Err("name and command must not be empty".to_string());
    }
    let runs = args.runs.unwrap_or(1);
    if !(1..=MAX_RUNS).contains(&runs) {
        return Err(format!("runs must be 1 to {MAX_RUNS}"));
    }
    if args.least.is_some_and(|l| !l.is_finite() || l < 0.0) || args.target.is_some_and(|t| !t.is_finite()) {
        return Err("least and target must be ordinary numbers".to_string());
    }
    let locked = args.locked.iter().map(|p| clean_path(p)).collect::<Result<Vec<_>, _>>()?;
    if let Some(missing) = locked.iter().find(|p| !place.ws.join(p).exists()) {
        return Err(format!("'{missing}' does not exist"));
    }
    let lower = args.better == Better::Lower;
    begin(attempt, async move {
        let commit = place.save(&state, "tomo: before improving").await?;
        append_attempt_log(&state, attempt, format!("[verify] Measuring “{name}”: {command}")).await;
        let (value, spread) = place.measure(&command, runs).await?;
        let first = Try { value: Some(value), kept: true, note: String::new(), at_ms: now_ms() };
        let goal = Goal {
            attempt, name, command, lower, unit, target: args.target,
            least: args.least.unwrap_or(spread),
            runs, locked, locked_at: commit.clone(), best_at: commit, best: value, tries: vec![first],
        };
        write(&place.kept, &place.key, &goal)?;
        append_attempt_log(&state, attempt, format!("[verify] {} at the start", goal.with_unit(value))).await;
        let mut told = goal.told();
        told["least"] = json!(goal.least);
        told["spread"] = json!(spread);
        told["note"] = json!("This is the start. Now change something and call `measure` with what you changed. A change smaller than `least` does not count.");
        Ok(told)
    });
    take(attempt, PATIENCE).await
}

/// Measures what the Bot changed since the best state, and keeps it or puts it back.
pub(super) async fn measure(bridge: &ServerKernelToolBridge, args: Measure) -> Told {
    let attempt = bridge.parent_attempt_id.0;
    if job(attempt).is_some() {
        return take(attempt, PATIENCE).await;
    }
    let state = bridge.state.clone();
    let place = place(&state, bridge.parent_attempt_id, bridge.parent_ws_path.clone()).await?;
    let goal = read(&place.kept, &place.key).filter(|g| g.attempt == attempt).ok_or("set a goal with `set_goal` first")?;
    let note = line(&args.note, MAX_NOTE);
    if note.is_empty() {
        return Err("`note` is missing: say in one sentence what you changed".to_string());
    }
    begin(attempt, async move { step(&state, place, goal, note, args.drop).await });
    take(attempt, PATIENCE).await
}

async fn step(state: &AppState, place: Place, mut goal: Goal, note: String, drop: bool) -> Told {
    let n = goal.tries.len();
    place.save(state, &format!("tomo: try {n}")).await?;
    let relocked = place.relock(&goal)?;
    let here = place.save(state, "tomo: files that measure stay").await?;
    let diff = ade_workspace::diff_between_trees(&place.ws, &goal.best_at, &here).unwrap_or_default();
    let lock_note = if relocked { " You had changed files that measure; they are as they were." } else { "" };
    if diff.trim().is_empty() {
        return Err(format!("nothing differs from the best state, so there is nothing to measure.{lock_note}"));
    }
    let value = match drop {
        true => None,
        // The files stay, so the Bot can repair them.
        false => match place.measure(&goal.command, goal.runs).await {
            Ok((value, _)) => Some(value),
            Err(e) => return Err(format!("{e}\n\nYour files are as you left them. Repair them and measure again, or give this try up with `drop`.{lock_note}")),
        },
    };
    let kept = value.is_some_and(|v| goal.better(v));
    if let (true, Some(value)) = (kept, value) {
        goal.best = value;
        goal.best_at = here;
    } else {
        let dir = dir(&place.kept).join(&place.key);
        let mut end = diff.len().min(MAX_PATCH);
        while !diff.is_char_boundary(end) {
            end -= 1;
        }
        let saved = std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(dir.join(format!("{n}.diff")), &diff[..end]));
        if let Err(e) = saved {
            tracing::warn!(error = %e, "cannot keep what a try changed");
        }
        place.back_to(&goal.best_at)?;
    }
    if goal.tries.len() < MAX_TRIES {
        goal.tries.push(Try { value, kept, note: note.clone(), at_ms: now_ms() });
    }
    write(&place.kept, &place.key, &goal)?;
    let shown = value.map_or("given up".to_string(), |v| goal.with_unit(v));
    append_attempt_log(state, goal.attempt, format!("[verify] Try {n}: {shown}, {}: {note}", if kept { "kept" } else { "put back" })).await;
    let mut told = goal.told();
    told["value"] = json!(value);
    told["kept"] = json!(kept);
    told["note"] = json!(format!(
        "{}{lock_note} {}",
        if kept { "Better, so it stays." } else { "Not better, so your files are back at the best state." },
        if goal.reached() { "The target is reached. You may stop, or go on if more is easy to get." }
        else { "Try the next idea, or stop when different ideas no longer help." },
    ));
    Ok(told)
}

/// The task ended. What changed since the last measurement is measured too, so that the number on
/// the card belongs to what is merged.
pub(super) async fn settle(state: &AppState, attempt: AttemptId, ws: &Path, base: &str) {
    let Ok(place) = place(state, attempt, ws.to_path_buf()).await else { return };
    if job(attempt.0).is_some() {
        let _ = take(attempt.0, place.limit * MAX_RUNS as u32).await;
    }
    let Some(goal) = read(&place.kept, &place.key).filter(|g| g.attempt == attempt.0) else { return };
    measure_rest(state, &place, goal).await;
    // The tries are commits of Tomo. The project gets one, like from any other task.
    let meta = state.attempt_meta.read().await.get(&attempt.0).cloned();
    let Some(meta) = meta else { return };
    let message = format!("tomo({}): {}", meta.driver, meta.title);
    let Ok(before) = place.ask(&["rev-parse", "HEAD"]) else { return };
    let one = match place.git(&["reset", "-q", "--soft", base]) {
        Ok(()) => place.save(state, &message).await.map(|_| ()),
        Err(e) => Err(e),
    };
    if let Err(e) = one {
        tracing::warn!(error = %e, "the tries of a task stay separate commits");
        let _ = place.git(&["reset", "-q", "--soft", &before]);
    }
}

async fn measure_rest(state: &AppState, place: &Place, mut goal: Goal) {
    let attempt = goal.attempt;
    let Ok(here) = place.save(state, "tomo: after improving").await else { return };
    if ade_workspace::diff_between_trees(&place.ws, &goal.best_at, &here).unwrap_or_default().trim().is_empty() {
        return;
    }
    append_attempt_log(state, attempt, "[verify] Files changed after the last measurement; measuring again".to_string()).await;
    match place.measure(&goal.command, goal.runs).await {
        Ok((value, _)) => {
            (goal.best, goal.best_at) = (value, here);
            goal.tries.push(Try { value: Some(value), kept: true, note: String::new(), at_ms: now_ms() });
            if let Err(e) = write(&place.kept, &place.key, &goal) {
                tracing::warn!(error = %e, "cannot keep a measurement");
            }
        }
        Err(e) => append_attempt_log(state, attempt, format!("[verify] {e}")).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_number_counts() {
        for (out, value) in [
            ("warm up 3\n42.5\n", Some(42.5)),
            ("p99: 1,234.5 ms\n\n", Some(1234.5)),
            ("score 7 of 10: 0.7", Some(0.7)),
            ("-3", Some(-3.0)),
            ("1.2e-3 s", Some(0.0012)),
            ("took 12s.", Some(12.0)),
            ("5\ndone", None),
            ("", None),
        ] {
            assert_eq!(value_of(out), value, "{out}");
        }
        assert_eq!(middle(vec![9.0, 1.0, 2.0]), (2.0, 8.0));
        assert_eq!(middle(vec![1.0, 2.0]), (1.5, 1.0));
        assert_eq!([number(1234.56), number(0.5), number(40.0), number(100.0)], ["1234.6", "0.5", "40", "100"]);
    }

    #[test]
    fn only_paths_of_the_workspace_are_locked() {
        assert_eq!(clean_path("./bench/").unwrap(), "bench");
        for bad in ["../x", "/etc", "", ".git/config", "C:\\x", "a/../../b"] {
            assert!(clean_path(bad).is_err(), "{bad}");
        }
    }
}
