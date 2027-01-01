//! Tasks for later. The user or a Bot writes them down, and nothing runs until one is started.

use super::tools::Tools;
use super::*;

const MAX_PLANS: usize = 300;
pub(super) const MAX_TITLE_CHARS: usize = 120;
pub(in crate::server) const MAX_NOTE_CHARS: usize = 8_000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Plan {
    pub(super) id: u64,
    pub(super) channel_id: String,
    pub(super) bot_id: String,
    pub(super) title: String,
    #[serde(default)]
    pub(super) note: String,
    #[serde(default)]
    pub(super) repo_path: Option<String>,
    #[serde(default)]
    pub(super) project: Option<String>,
    pub(super) created_at_ms: u64,
    #[serde(default)]
    pub(super) ticket: Option<linear::Ticket>,
    /// What Linear was told last.
    #[serde(default)]
    pub(super) synced: String,
    /// It came from Linear.
    #[serde(default)]
    pub(super) imported: bool,
    /// Somebody else than the user wrote it.
    #[serde(default)]
    pub(super) outside: bool,
}

#[derive(Debug, Deserialize)]
pub(crate) struct NewPlan {
    pub(super) title: String,
    #[serde(default)]
    pub(super) note: String,
    #[serde(default)]
    pub(super) repo_path: Option<String>,
}

async fn checked(pool: &RepoPool, new: NewPlan) -> Result<(NewPlan, Option<String>), String> {
    let title: String = new.title.trim().chars().take(MAX_TITLE_CHARS).collect();
    let note = new.note.trim().to_string();
    if title.is_empty() {
        return Err("the title must not be empty".to_string());
    }
    if note.chars().count() > MAX_NOTE_CHARS || note.contains('\0') || title.contains('\0') {
        return Err(format!("the note must be at most {MAX_NOTE_CHARS} characters"));
    }
    let repo_path = new.repo_path.filter(|p| !p.trim().is_empty());
    let all = pool.repo_paths().await;
    let project = match &repo_path {
        Some(path) if !all.contains(path) => return Err("this project is not open".to_string()),
        Some(path) => Some(runs::project_label(path, &all)),
        None => None,
    };
    Ok((NewPlan { title, note, repo_path }, project))
}

pub(super) async fn add(
    pool: &RepoPool,
    channel_id: &str,
    bot_id: &str,
    new: NewPlan,
) -> Result<Plan, String> {
    let (new, project) = checked(pool, new).await?;
    let main = &pool.main_chats;
    let mut data = main.data.lock().await;
    if data.index.plans.len() >= MAX_PLANS {
        return Err(format!("there are {MAX_PLANS} planned tasks already"));
    }
    data.index.next_run += 1;
    let plan = Plan {
        id: data.index.next_run,
        channel_id: channel_id.to_string(),
        bot_id: bot_id.to_string(),
        title: new.title,
        note: new.note,
        repo_path: new.repo_path,
        project,
        created_at_ms: now_ms(),
        ticket: None,
        synced: String::new(),
        imported: false,
        outside: false,
    };
    data.index.plans.insert(plan.id, plan.clone());
    main.save_index(&mut data)?;
    drop(data);
    main.changed();
    Ok(plan)
}

pub(super) async fn remove(pool: &RepoPool, id: u64) -> Result<bool, String> {
    let main = &pool.main_chats;
    let mut data = main.data.lock().await;
    let found = data.index.plans.remove(&id);
    if let Some(plan) = &found {
        main.linear.drop_plan(plan);
    }
    main.save_index(&mut data)?;
    drop(data);
    main.changed();
    Ok(found.is_some())
}

fn bad(e: String) -> HttpError {
    (StatusCode::BAD_REQUEST, e)
}

fn unknown() -> HttpError {
    (StatusCode::NOT_FOUND, "this planned task does not exist any more".to_string())
}

#[derive(Debug, Deserialize)]
pub(crate) struct CreatePlanRequest {
    channel_id: String,
    #[serde(flatten)]
    plan: NewPlan,
}

pub(crate) async fn create_plan(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    Json(req): Json<CreatePlanRequest>,
) -> Result<Json<serde_json::Value>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    let bots = channel_bots(&*pool.settings.read().await, &req.channel_id)?;
    let bot = bots.first().ok_or((StatusCode::CONFLICT, "no enabled Bot is in this chat".to_string()))?;
    let plan = add(&pool, &req.channel_id, &bot.id, req.plan).await.map_err(bad)?;
    Ok(Json(serde_json::json!({ "plan": plan })))
}

pub(crate) async fn change_plan(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    Path(id): Path<u64>,
    Json(new): Json<NewPlan>,
) -> Result<Json<serde_json::Value>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    let (new, project) = checked(&pool, new).await.map_err(bad)?;
    let main = &pool.main_chats;
    let mut data = main.data.lock().await;
    let plan = data.index.plans.get_mut(&id).ok_or_else(unknown)?;
    (plan.title, plan.note, plan.repo_path, plan.project) = (new.title, new.note, new.repo_path, project);
    let plan = plan.clone();
    main.save_index(&mut data).map_err(internal)?;
    drop(data);
    main.changed();
    Ok(Json(serde_json::json!({ "plan": plan })))
}

pub(crate) async fn delete_plan(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    Path(id): Path<u64>,
) -> Result<Json<serde_json::Value>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    match remove(&pool, id).await.map_err(internal)? {
        true => Ok(Json(serde_json::json!({ "ok": true }))),
        false => Err(unknown()),
    }
}

pub(crate) async fn start_plan(
    State(pool): State<RepoPool>,
    headers: HeaderMap,
    Path(id): Path<u64>,
) -> Result<Json<serde_json::Value>, HttpError> {
    crate::multi_repo::verify_pool_arbiter_request(&headers, &pool)?;
    start_planned(&pool, id).await?;
    Ok(Json(serde_json::json!({ "ok": true, "run": id })))
}

/// Writes down a task that comes from elsewhere in Tomo. Returns its number.
pub(in crate::server) async fn plan_for(
    pool: &RepoPool,
    channel_id: &str,
    bot_id: &str,
    title: &str,
    note: String,
    repo_path: Option<String>,
) -> Result<u64, String> {
    let new = NewPlan { title: title.to_string(), note, repo_path };
    add(pool, channel_id, bot_id, new).await.map(|plan| plan.id)
}

/// Starts a planned task and shows its card in the chat.
pub(in crate::server) async fn start_planned(pool: &RepoPool, id: u64) -> Result<(), HttpError> {
    let main = &pool.main_chats;
    let plan = main.data.lock().await.index.plans.get(&id).cloned().ok_or_else(unknown)?;
    let tools = Tools {
        pool: pool.clone(),
        auth: TurnAuth {
            channel_id: plan.channel_id.clone(),
            bot_id: plan.bot_id.clone(),
            trust: TrustLevel::HumanAuthored,
            via: None,
            touched: Arc::default(),
            outside: Arc::default(),
            asked: Vec::new(),
                cards: Arc::default(),
        },
    };
    let task = serde_json::json!({ "task": format!("t{id}") });
    tools.call("start_task", task).await.map_err(|e| (StatusCode::CONFLICT, e))?;
    let mut data = main.data.lock().await;
    let store = main.chat(&mut data, &plan.channel_id).map_err(internal)?;
    let event = ChatSystemEvent::PlanStarted { title: plan.title };
    let message = store.append_system_event(plan.channel_id, event, String::new(), now_ms());
    if let Some(m) = store.get_message_mut(message.id) {
        m.runs = vec![id];
    }
    store.save().map_err(internal)?;
    drop(data);
    main.changed();
    Ok(())
}
