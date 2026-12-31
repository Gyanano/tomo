use super::super::tests::{fixture, Fixture};
use super::*;

/// Plays Linear.
#[derive(Default)]
struct Service {
    /// Tickets by ID: `(title, description, state type, labels, written by the user)`.
    issues: std::sync::Mutex<BTreeMap<String, Fake>>,
    comments: std::sync::Mutex<BTreeMap<String, (String, String)>>,
    labels: std::sync::Mutex<Vec<String>>,
    down: AtomicBool,
    /// Accepts the next request, but the answer gets lost.
    loses_answer: AtomicBool,
}

#[derive(Clone, Debug)]
struct Fake {
    number: usize,
    title: String,
    description: String,
    state: String,
    labels: Vec<String>,
    mine: bool,
}

const STATES: [&str; 6] = ["backlog", "unstarted", "started", "completed", "canceled", "duplicate"];

impl Fake {
    fn json(&self, id: &str) -> Value {
        let labels: Vec<Value> = self.labels.iter().map(|l| json!({ "id": l, "name": l })).collect();
        json!({
            "id": id, "identifier": format!("ENG-{}", self.number), "title": self.title,
            "description": self.description, "url": format!("https://linear.app/x/issue/ENG-{}", self.number),
            "creator": { "isMe": self.mine }, "state": { "name": self.state, "type": self.state },
            "labels": { "nodes": labels }, "team": { "key": "ENG" },
        })
    }
}

impl Service {
    fn answer(&self, query: &str, v: &Value) -> Result<Value, &'static str> {
        let mut issues = self.issues.lock().unwrap();
        let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
        let find = |issues: &BTreeMap<String, Fake>, id: &str| {
            let by_key = issues.iter().find(|(_, i)| format!("ENG-{}", i.number) == id);
            by_key.map_or_else(|| id.to_string(), |(id, _)| id.clone())
        };
        let input = &v["input"];
        if query.contains("teams(") {
            let states: Vec<Value> = STATES.iter().enumerate().map(|(n, s)| json!({ "id": s, "type": s, "position": n })).collect();
            let labels = self.labels.lock().unwrap();
            let labels: Vec<Value> = labels.iter().map(|l| json!({ "id": l, "name": l })).collect();
            return Ok(json!({
                "teams": { "nodes": [{ "id": "team", "key": "ENG", "name": "Engineering", "states": { "nodes": states } }] },
                "issueLabels": { "nodes": labels },
            }));
        }
        if query.contains("issueLabelUpdate") {
            let (old, new) = (text(&v["id"]), text(&input["name"]));
            let mut labels = self.labels.lock().unwrap();
            *labels.iter_mut().find(|l| **l == old).ok_or("Entity not found")? = new.clone();
            // This service uses the name as the ID.
            for issue in issues.values_mut() {
                issue.labels.iter_mut().filter(|l| **l == old).for_each(|l| l.clone_from(&new));
            }
            return Ok(json!({ "issueLabelUpdate": { "success": true } }));
        }
        if query.contains("issueLabelCreate") {
            self.labels.lock().unwrap().push(text(&input["name"]));
            return Ok(json!({ "issueLabelCreate": { "issueLabel": { "id": input["name"] } } }));
        }
        if query.contains("issueCreate") {
            let id = text(&input["id"]);
            if issues.contains_key(&id) {
                return Err("Entity already exists");
            }
            let labels = input["labelIds"].as_array().unwrap().iter().map(&text).collect();
            let issue = Fake {
                number: issues.len() + 1,
                title: text(&input["title"]),
                description: text(&input["description"]),
                state: text(&input["stateId"]),
                labels,
                mine: true,
            };
            let made = issue.json(&id);
            issues.insert(id, issue);
            return Ok(json!({ "issueCreate": { "issue": made } }));
        }
        if query.contains("issueUpdate") {
            let issue = issues.get_mut(&text(&v["id"])).ok_or("Entity not found")?;
            for (key, field) in [("title", &mut issue.title), ("description", &mut issue.description), ("stateId", &mut issue.state)] {
                if let Some(new) = input[key].as_str() {
                    *field = new.to_string();
                }
            }
            issue.labels.extend(input["addedLabelIds"].as_array().into_iter().flatten().map(&text));
            issue.labels.sort();
            issue.labels.dedup();
            let removed = input["removedLabelIds"].as_array().cloned().unwrap_or_default();
            issue.labels.retain(|l| !removed.contains(&json!(l)));
            return Ok(json!({ "issueUpdate": { "success": true } }));
        }
        if query.contains("commentCreate") {
            let mut comments = self.comments.lock().unwrap();
            if comments.contains_key(&text(&input["id"])) {
                return Err("Entity already exists");
            }
            comments.insert(text(&input["id"]), (text(&input["issueId"]), text(&input["body"])));
            return Ok(json!({ "commentCreate": { "success": true } }));
        }
        if query.contains("comments(") {
            let nodes = [json!({ "body": "please hurry", "createdAt": "1", "user": { "name": "Zoe", "isMe": false } })];
            return Ok(json!({ "issue": { "comments": { "nodes": nodes } } }));
        }
        if query.contains("issue(id") {
            let id = find(&issues, &text(&v["id"]));
            return Ok(json!({ "issue": issues.get(&id).ok_or("Entity not found")?.json(&id) }));
        }
        let kinds = v["filter"]["state"]["type"]["in"].as_array().cloned();
        let nodes: Vec<Value> = issues
            .iter()
            .filter(|(_, i)| kinds.as_ref().is_none_or(|k| k.contains(&json!(i.state))))
            .filter(|(_, i)| v["filter"]["labels"].is_null() || i.labels.iter().any(|l| l.starts_with("bot:")))
            .map(|(id, i)| i.json(id))
            .collect();
        Ok(json!({ "issues": { "pageInfo": { "hasNextPage": false }, "nodes": nodes } }))
    }

    fn put(&self, id: &str, title: &str, labels: &[&str], mine: bool) {
        let mut issues = self.issues.lock().unwrap();
        let number = issues.len() + 1;
        let labels = labels.iter().map(|l| l.to_string()).collect();
        let issue = Fake { number, title: title.into(), description: "Details".into(), state: "unstarted".into(), labels, mine };
        issues.insert(id.to_string(), issue);
    }

    fn all(&self) -> Vec<Fake> {
        let mut all: Vec<Fake> = self.issues.lock().unwrap().values().cloned().collect();
        all.sort_by_key(|i| i.number);
        all
    }

    fn said(&self) -> Vec<String> {
        self.comments.lock().unwrap().values().map(|(_, body)| body.clone()).collect()
    }
}

async fn serve(State(s): State<Arc<Service>>, headers: HeaderMap, Json(req): Json<Value>) -> Response {
    assert_eq!(headers.get("authorization").unwrap(), "key-of-the-user");
    if s.down.load(Ordering::SeqCst) {
        return StatusCode::BAD_GATEWAY.into_response();
    }
    let answer = s.answer(req["query"].as_str().unwrap(), &req["variables"]);
    if s.loses_answer.swap(false, Ordering::SeqCst) {
        return StatusCode::BAD_GATEWAY.into_response();
    }
    match answer {
        Ok(data) => Json(json!({ "data": data })).into_response(),
        Err(why) => (StatusCode::BAD_REQUEST, Json(json!({ "errors": [{ "message": why }] }))).into_response(),
    }
}

struct World {
    f: Fixture,
    service: Arc<Service>,
    api: Api,
}

impl World {
    async fn new() -> Self {
        let f = fixture().await;
        let service = Arc::new(Service::default());
        let app = Router::new().route("/graphql", axum::routing::post(serve)).with_state(service.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/graphql", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        *lock(&f.pool.main_chats.linear.url) = url;
        {
            let mut settings = f.pool.settings.write().await;
            settings.trackers.linear.enabled = true;
            settings.trackers.linear.api_key = "key-of-the-user".to_string();
        }
        let api = connect(&f.pool).await.unwrap();
        Self { f, service, api }
    }

    async fn turn_on(&self) {
        let body = json!({ "repo_path": self.f.projects[0], "team": "ENG", "name": "Shop" });
        let (status, view) = self.f.call("PUT", "/api/v1/linear", body).await;
        assert_eq!(status, StatusCode::OK, "{view}");
        assert_eq!(view["projects"].as_array().unwrap().iter().filter(|p| p["synced"] == true).count(), 1);
    }

    async fn sync(&self) -> Result<(), LinearError> {
        push(&self.f.pool, &self.api).await?;
        pull(&self.f.pool, &self.api).await
    }

    async fn plans(&self) -> Vec<Plan> {
        self.f.pool.main_chats.data.lock().await.index.plans.values().cloned().collect()
    }

    /// Lets a task reach `status`, as the watcher would note it.
    async fn becomes(&self, id: u64, status: RunStatus) {
        let mut data = self.f.pool.main_chats.data.lock().await;
        let run = data.index.runs.get_mut(&id).unwrap();
        (run.status, run.told, run.merged) = (status, format!("{status:?}"), status == RunStatus::Done);
        run.changed_files = Some(2);
    }

    async fn call(&self, tool: &str, args: Value) -> Result<Value, String> {
        self.f.tools(TrustLevel::HumanAuthored).call(tool, args).await
    }
}

#[tokio::test]
async fn nothing_leaves_this_computer_before_the_user_turns_it_on() {
    let w = World::new().await;
    w.call("start_task", json!({ "title": "Early", "prompt": "x", "project": "shop/app" })).await.unwrap();
    w.sync().await.unwrap();
    assert!(w.service.all().is_empty());
    assert!(w.call("find_tickets", json!({})).await.unwrap_err().contains("not turned on"));

    w.turn_on().await;
    // Old tasks and other projects stay out.
    w.call("start_task", json!({ "title": "Elsewhere", "prompt": "x", "project": "blog/app" })).await.unwrap();
    w.sync().await.unwrap();
    assert!(w.service.all().is_empty(), "{:?}", w.service.all());
}

#[tokio::test]
async fn a_task_becomes_a_ticket_and_its_result_follows() {
    let w = World::new().await;
    w.turn_on().await;
    let key = format!("sk-{}", "a".repeat(30));
    let task = json!({ "title": "Fix the cart", "prompt": format!("Use {key} for the desk-lamp"), "project": "shop/app" });
    w.call("start_task", task).await.unwrap();
    // The first answer gets lost, and the ticket must not exist twice.
    workspace(&w.f.pool, &w.api).await.unwrap();
    let settings = w.f.pool.settings.read().await.clone();
    label_of(&w.f.pool, &w.api, &settings, "bot-a").await.unwrap();
    w.service.loses_answer.store(true, Ordering::SeqCst);
    w.becomes(1, RunStatus::Working).await;
    assert!(matches!(w.sync().await, Err(LinearError::Offline(_))));
    w.sync().await.unwrap();
    let all = w.service.all();
    assert_eq!(all.len(), 1);
    assert_eq!((all[0].title.as_str(), all[0].state.as_str()), ("[Shop] Fix the cart", "started"));
    assert_eq!(all[0].labels, ["bot:Ann"]);
    assert!(!all[0].description.contains(&key) && all[0].description.contains("desk-lamp"), "{}", all[0].description);
    assert_eq!(w.f.run_view(1).await["ticket"]["key"], "ENG-1");

    w.becomes(1, RunStatus::Done).await;
    w.sync().await.unwrap();
    w.sync().await.unwrap();
    assert_eq!(w.service.all()[0].state, "completed");
    let said = w.service.said();
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].starts_with("Done.") && said[0].ends_with("From Ann · TOMO"), "{}", said[0]);
}

#[tokio::test]
async fn a_labeled_ticket_becomes_a_plan_and_is_started_only_once() {
    let w = World::new().await;
    w.turn_on().await;
    w.service.put("a", "[shop] Dark mode", &["bot:ann", "Feature"], true);
    w.service.put("b", "Write docs", &["bot:Ben"], false);
    w.service.put("c", "[shop] Not for a Bot", &["Bug"], true);
    w.service.put("d", "[shop] For nobody here", &["bot:Zed"], true);
    w.sync().await.unwrap();
    w.sync().await.unwrap();
    let plans = w.plans().await;
    assert_eq!(plans.len(), 2, "{plans:?}");
    assert_eq!((plans[0].title.as_str(), plans[0].bot_id.as_str()), ("Dark mode", "bot-a"));
    assert_eq!(plans[0].project.as_deref(), Some("shop/app"));
    assert_eq!((plans[1].bot_id.as_str(), plans[1].repo_path.as_ref()), ("bot-b", None));
    assert!(plans[1].outside && !plans[0].outside);

    // A change in Linear arrives here, and one here arrives there.
    w.service.issues.lock().unwrap().get_mut("a").unwrap().title = "[Shop] Dark theme".to_string();
    w.sync().await.unwrap();
    assert_eq!(w.plans().await[0].title, "Dark theme");
    let change = json!({ "title": "Dark theme", "note": "Only the cart", "repo_path": w.f.projects[0] });
    let uri = format!("/api/v1/chat/plans/{}", plans[0].id);
    assert_eq!(w.f.call("PUT", &uri, change).await.0, StatusCode::OK);
    w.sync().await.unwrap();
    assert_eq!(w.service.all()[0].description, "Only the cart");

    // Another computer was faster.
    w.service.issues.lock().unwrap().get_mut("b").unwrap().state = "started".to_string();
    let taken = w.call("start_task", json!({ "task": format!("t{}", plans[1].id) })).await.unwrap_err();
    assert!(taken.contains("ENG-2"), "{taken}");
    assert_eq!(w.plans().await.len(), 2);
    for plan in w.f.pool.main_chats.data.lock().await.index.plans.values_mut() {
        plan.created_at_ms = 0;
    }
    w.sync().await.unwrap();
    assert_eq!(w.plans().await.len(), 1);

    w.call("start_task", json!({ "task": format!("t{}", plans[0].id) })).await.unwrap();
    let run = w.f.pool.main_chats.data.lock().await.index.runs[&plans[0].id].clone();
    let entry = w.f.pool.get_mounted(&run.repo_path).await.unwrap();
    let prompt = entry.state.attempt_meta.read().await[&run.attempt_id].prompt.clone();
    assert!(prompt.contains("Dark theme") && prompt.contains("Only the cart"), "{prompt}");
    w.becomes(plans[0].id, RunStatus::Working).await;
    w.sync().await.unwrap();
    assert_eq!(w.service.all()[0].state, "started");
    assert!(w.plans().await.is_empty());
    assert_eq!(w.service.all().len(), 4);
}

#[tokio::test]
async fn a_ticket_without_a_project_hears_of_its_task() {
    let w = World::new().await;
    w.turn_on().await;
    w.service.put("a", "Compare prices", &["bot:Ann"], true);
    w.sync().await.unwrap();
    // The blog is not synced itself.
    let start = json!({ "task": "t1", "project": "blog/app" });
    w.call("start_task", start).await.unwrap();
    w.becomes(1, RunStatus::Done).await;
    w.sync().await.unwrap();
    assert_eq!(w.service.all()[0].state, "completed");
    assert_eq!(w.service.all()[0].title, "Compare prices");
    assert_eq!(w.service.said().len(), 1);
}

#[tokio::test]
async fn a_deleted_plan_cancels_only_a_ticket_that_came_from_here() {
    let w = World::new().await;
    w.turn_on().await;
    w.service.put("a", "[Shop] Theirs", &["bot:Ann"], false);
    w.call("plan_task", json!({ "title": "Mine", "project": "shop/app" })).await.unwrap();
    w.sync().await.unwrap();
    let mine = w.service.all().into_iter().find(|i| i.title == "[Shop] Mine").unwrap();
    assert_eq!(mine.state, "backlog");
    for plan in w.plans().await {
        let uri = format!("/api/v1/chat/plans/{}", plan.id);
        assert_eq!(w.f.call("DELETE", &uri, Value::Null).await.0, StatusCode::OK);
    }
    // Without Linear the wish is kept.
    w.service.down.store(true, Ordering::SeqCst);
    assert!(w.sync().await.is_err());
    w.service.down.store(false, Ordering::SeqCst);
    w.sync().await.unwrap();
    let all = w.service.all();
    let of = |title: &str| all.iter().find(|i| i.title == title).unwrap();
    assert_eq!(of("[Shop] Mine").state, "canceled");
    assert_eq!((of("[Shop] Theirs").state.as_str(), of("[Shop] Theirs").labels.len()), ("unstarted", 0));
    w.sync().await.unwrap();
    assert!(w.plans().await.is_empty());
}

#[tokio::test]
async fn words_of_others_lower_the_trust_of_a_turn() {
    let w = World::new().await;
    w.turn_on().await;
    w.service.put("a", "[Shop] Mine", &[], true);
    let tools = w.f.tools(TrustLevel::HumanAuthored);
    let found = tools.call("find_tickets", json!({ "query": "mine" })).await.unwrap();
    assert_eq!(found["tickets"][0]["ticket"], "ENG-1");
    assert_eq!(tools.auth.trust(), TrustLevel::HumanAuthored);
    let read = tools.call("read_ticket", json!({ "ticket": "eng-1" })).await.unwrap();
    assert_eq!(read["comments"][0]["by"], "Zoe");
    assert_eq!(tools.auth.trust(), TrustLevel::UntrustedExternal);

    let change = json!({ "ticket": "ENG-1", "state": "in_progress", "comment": "Started on it" });
    tools.call("update_ticket", change).await.unwrap();
    assert_eq!(w.service.all()[0].state, "started");
    assert_eq!(w.service.said(), ["Started on it\n\nFrom Ann · TOMO"]);
}

#[tokio::test]
async fn a_renamed_bot_keeps_its_tickets() {
    let w = World::new().await;
    w.turn_on().await;
    w.call("plan_task", json!({ "title": "Mine", "project": "shop/app" })).await.unwrap();
    w.sync().await.unwrap();
    assert_eq!(w.service.all()[0].labels, ["bot:Ann"]);
    w.f.pool.settings.write().await.bots.iter_mut().find(|b| b.id == "bot-a").unwrap().name = "Anna".into();
    w.sync().await.unwrap();
    assert_eq!(w.service.all()[0].labels, ["bot:Anna"]);
    assert_eq!(w.service.labels.lock().unwrap().len(), 1);
}

#[test]
fn no_two_bots_share_a_handle() {
    let bots = |names: &[(&str, &str)]| -> Vec<BotProfile> {
        let mut bots = UserSettings::default().bots;
        bots.truncate(names.len());
        assert_eq!(bots.len(), names.len());
        for (bot, (id, name)) in bots.iter_mut().zip(names) {
            (bot.id, bot.name) = (id.to_string(), name.to_string());
        }
        bots
    };
    let mut tags = BTreeMap::new();
    assert!(tag_bots(&mut tags, &bots(&[("1", "Ann"), ("2", "ann")])));
    assert_eq!((tags["1"].handle.as_str(), tags["2"].handle.as_str()), ("Ann", "ann-2"));
    assert!(!tag_bots(&mut tags, &bots(&[("1", "Ann"), ("2", "ann")])));
    // The first one was deleted. Its handle stays taken, because its tickets carry it.
    assert!(!tag_bots(&mut tags, &bots(&[("2", "ann")])));
    assert!(tag_bots(&mut tags, &bots(&[("2", "Bea"), ("3", "Ann")])));
    assert_eq!((tags["2"].handle.as_str(), tags["3"].handle.as_str()), ("Bea", "Ann-2"));
}

#[test]
fn names_and_keys_are_read_right() {
    assert_eq!(untitled("[Shop] Fix it"), (Some("Shop"), "Fix it"));
    assert_eq!(untitled("[Shop]"), (None, "[Shop]"));
    assert_eq!(untitled("No [name] here"), (None, "No [name] here"));
    let project = Project { team: "ENG".into(), name: "喝水".into(), since_ms: 0 };
    assert_eq!(titled(&project, "喝水：导出"), "[喝水] 导出");
    assert_eq!(titled(&project, "喝水提醒"), "[喝水] 喝水提醒");
    assert_eq!(scrub("task-list-of-the-day, sk-short"), "task-list-of-the-day, sk-short");
    assert_eq!(scrub(&format!("a lin_api_{} b", "x".repeat(40))), "a […] b");
    let ticket = Ticket { id: new_id(), ..Ticket::default() };
    assert_eq!(comment_id(&ticket, "done"), comment_id(&ticket, "done"));
    assert_ne!(comment_id(&ticket, "done"), comment_id(&ticket, "failed"));
}
