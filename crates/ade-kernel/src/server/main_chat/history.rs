//! Finds tasks that are over. The chat state carries only the open ones, so it stays small however
//! many tasks there were.

use std::io::Write;

use super::*;

const ARCHIVE: &str = "runs-archive.jsonl";
const MAX_PAGE: usize = 100;

/// Keeps a task that the index has no room for.
pub(super) fn archive(dir: &FsPath, run: &TaskRun) -> Result<(), String> {
    let mut line = serde_json::to_vec(run).map_err(|e| e.to_string())?;
    line.push(b'\n');
    let dir = crate::memory::ensure_private_dir(dir)?;
    let mut options = std::fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(dir.join(ARCHIVE)).map_err(|e| e.to_string())?;
    file.write_all(&line).map_err(|e| e.to_string())
}

pub(super) fn archived(dir: &FsPath) -> Vec<TaskRun> {
    let raw = std::fs::read_to_string(dir.join(ARCHIVE)).unwrap_or_default();
    raw.lines().filter_map(|line| serde_json::from_str(line).ok()).collect()
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct RunQuery {
    /// Words of the title or the project, or an ID such as `t12`.
    #[serde(default)]
    q: String,
    #[serde(default)]
    channel: Option<String>,
    #[serde(default)]
    project: Option<String>,
    #[serde(default)]
    offset: usize,
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Debug, Serialize)]
pub(crate) struct RunPage {
    runs: Vec<RunView>,
    total: usize,
    /// Projects of all tasks of the channel, for the filter.
    projects: Vec<String>,
}

fn matches(run: &TaskRun, words: &[String]) -> bool {
    let text = format!("{} {} t{}", run.title, run.project, run.id).to_lowercase();
    words.iter().all(|w| match w.strip_prefix('t').and_then(|n| n.parse::<u64>().ok()) {
        Some(id) => run.id == id,
        None => text.contains(w),
    })
}

/// Tasks that are over, the latest first.
pub(crate) async fn find_runs(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    Query(wanted): Query<RunQuery>,
) -> Result<Json<RunPage>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    let main = &pool.main_chats;
    let mut runs = archived(&main.dir);
    {
        let data = main.data.lock().await;
        let known: BTreeSet<u64> = data.index.runs.keys().copied().collect();
        runs.retain(|r| !known.contains(&r.id));
        runs.extend(data.index.runs.values().filter(|r| r.is_over()).cloned());
    }
    runs.retain(|r| wanted.channel.as_ref().is_none_or(|c| *c == r.channel_id));
    let projects: BTreeSet<String> = runs.iter().map(|r| r.project.clone()).collect();
    let words: Vec<String> = wanted.q.to_lowercase().split_whitespace().map(str::to_string).collect();
    runs.retain(|r| {
        wanted.project.as_ref().is_none_or(|p| *p == r.project) && matches(r, &words)
    });
    let ended = |r: &TaskRun| r.updated_at_ms.max(r.created_at_ms);
    runs.sort_by_key(|r| std::cmp::Reverse((ended(r), r.id)));
    let limit = wanted.limit.unwrap_or(30).min(MAX_PAGE);
    let kept = parcels_of(&pool.settings_path);
    let views = main.views.lock().unwrap_or_else(|e| e.into_inner());
    let page = runs.iter().skip(wanted.offset).take(limit);
    let page = page.map(|r| views.get(&r.id).cloned().unwrap_or_else(|| r.archived_view(&kept)));
    Ok(Json(RunPage {
        runs: page.collect(),
        total: runs.len(),
        projects: projects.into_iter().collect(),
    }))
}
