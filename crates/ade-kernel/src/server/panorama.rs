//! Read-only HTTP endpoint for the Panorama view (`GET /api/v1/query/panorama`).
//!
//! Enriches the pure WAL `PanoramaProjector` snapshot with host metadata (`bot_id`, `driver`,
//! `model`, `reasoning_effort`, `archived`, and `external` source). NEVER exposes prompts,
//! logs, diff text, or workspace paths.

use ade_projector::{PanoramaBucket, PanoramaProducer};

use super::*;

type HttpError = (StatusCode, String);

fn enrich_attempt_meta(
    attempt_id: u64,
    attempt_meta: &BTreeMap<u64, AttemptRuntimeMeta>,
    settings: &UserSettings,
) -> (Option<String>, Option<String>, Option<String>, Option<String>) {
    let Some(meta) = attempt_meta.get(&attempt_id) else {
        return (None, None, None, None);
    };
    let bot_id = meta.bot_id.clone();
    let driver = Some(meta.driver.clone());
    let (model, reasoning_effort) =
        bot_model_for_driver(settings, meta.bot_id.as_deref(), &meta.driver);
    (bot_id, driver, model, reasoning_effort)
}

pub(super) async fn get_panorama(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, HttpError> {
    if let Err((code, msg)) = verify_loopback_host(&headers, state.bound_port) {
        return Err((code, msg.to_string()));
    }

    let (cursor, snapshot) = {
        let views = state.views.read().await;
        views.panorama.snapshot()
    };
    let attempt_meta = state.attempt_meta.read().await.clone();
    let settings = state.settings.read().await.clone();
    let hidden_work_items: BTreeSet<u64> = state
        .chat_store
        .lock()
        .await
        .hidden_work_items()
        .iter()
        .copied()
        .collect();
    let external_sources = state.external_sources.read().await.clone();

    let mut total_needs_you: usize = 0;
    let mut total_active: usize = 0;
    let mut total_failed: usize = 0;
    let mut total_done: usize = 0;
    let mut total_turns: u64 = 0;
    let mut total_tokens: u64 = 0;
    let mut total_estimated = false;

    // Fixed Bot roster ONLY from settings; temporary child workers never appear here.
    struct BotAccum {
        name: String,
        active: usize,
        needs_you: usize,
        failed: usize,
        done: usize,
        total_turns: u64,
        tokens_reported: u64,
        is_estimated: bool,
    }
    let mut bot_loads: BTreeMap<String, BotAccum> = BTreeMap::new();
    for bot in &settings.bots {
        bot_loads.insert(
            bot.id.clone(),
            BotAccum {
                name: bot.name.clone(),
                active: 0,
                needs_you: 0,
                failed: 0,
                done: 0,
                total_turns: 0,
                tokens_reported: 0,
                is_estimated: false,
            },
        );
    }

    let mut tasks_out: Vec<serde_json::Value> = Vec::with_capacity(snapshot.tasks.len());
    for task in snapshot.tasks.values() {
        let wid = task.work_item_id.0;
        let archived = hidden_work_items.contains(&wid);

        match task.bucket {
            PanoramaBucket::NeedsYou => total_needs_you += 1,
            PanoramaBucket::Active => total_active += 1,
            PanoramaBucket::Failed => total_failed += 1,
            PanoramaBucket::Done => total_done += 1,
        }
        total_turns = total_turns.saturating_add(task.usage.turns);
        total_tokens = total_tokens.saturating_add(task.usage.tokens_reported);
        total_estimated |= task.usage.is_estimated;

        let producer = if let Some(source) = external_sources.get(&wid) {
            PanoramaProducer::External {
                source: source.clone(),
            }
        } else {
            task.producer.clone()
        };

        // F-10: Attribute load to the executing attempt's bot_id first (preferring the latest
        // active attempt, then latest attempt with a bot_id), falling back to producer's bot_id
        // only when no attempt has a bot_id — matching `web/src/lib/panorama.ts`.
        let mut active_attempt_bot_id: Option<String> = None;
        let mut latest_attempt_bot_id: Option<String> = None;

        let mut attempts_out: Vec<serde_json::Value> = Vec::with_capacity(task.attempts.len());
        for att in &task.attempts {
            let (att_bot_id, att_driver, att_model, att_effort) =
                enrich_attempt_meta(att.attempt_id.0, &attempt_meta, &settings);
            if let Some(ref bid) = att_bot_id {
                latest_attempt_bot_id = Some(bid.clone());
                let st = format!("{:?}", att.state).to_ascii_lowercase();
                if st.contains("wait")
                    || st.contains("run")
                    || st.contains("exec")
                    || st.contains("verif")
                    || st.contains("integrat")
                {
                    active_attempt_bot_id = Some(bid.clone());
                }
            }
            let workers_out: Vec<serde_json::Value> = att
                .workers
                .iter()
                .map(|w| {
                    let (w_bot_id, w_driver, w_model, w_effort) =
                        enrich_attempt_meta(w.attempt_id.0, &attempt_meta, &settings);
                    serde_json::json!({
                        "attempt_id": w.attempt_id.0,
                        "parent_attempt_id": w.parent_attempt_id.0,
                        "state": w.state,
                        "usage": w.usage,
                        "bot_id": w_bot_id,
                        "driver": w_driver,
                        "model": w_model,
                        "reasoning_effort": w_effort,
                    })
                })
                .collect();

            attempts_out.push(serde_json::json!({
                "attempt_id": att.attempt_id.0,
                "state": att.state,
                "usage": att.usage,
                "workers": workers_out,
                "bot_id": att_bot_id,
                "driver": att_driver,
                "model": att_model,
                "reasoning_effort": att_effort,
            }));
        }

        let primary_bot_id: Option<String> = active_attempt_bot_id
            .or(latest_attempt_bot_id)
            .or_else(|| match &producer {
                PanoramaProducer::Bot { bot_id, .. } => Some(bot_id.0.clone()),
                _ => None,
            });

        if let Some(ref bid) = primary_bot_id {
            if let Some(acc) = bot_loads.get_mut(bid) {
                match task.bucket {
                    PanoramaBucket::NeedsYou => acc.needs_you += 1,
                    PanoramaBucket::Active => acc.active += 1,
                    PanoramaBucket::Failed => acc.failed += 1,
                    PanoramaBucket::Done => acc.done += 1,
                }
                acc.total_turns = acc.total_turns.saturating_add(task.usage.turns);
                acc.tokens_reported = acc.tokens_reported.saturating_add(task.usage.tokens_reported);
                acc.is_estimated |= task.usage.is_estimated;
            }
        }

        tasks_out.push(serde_json::json!({
            "work_item_id": wid,
            "title": task.title,
            "state": task.state,
            "bucket": task.bucket,
            "blocker": task.blocker,
            "producer": producer,
            "usage": task.usage,
            "dependencies": task.dependencies.iter().map(|d| d.0).collect::<Vec<_>>(),
            "winner_attempt_id": task.winner_attempt_id.map(|a| a.0),
            "attempts": attempts_out,
            "bot_id": primary_bot_id,
            "updated_at_ms": task.updated_at_ms,
            "archived": archived,
        }));
    }

    let team_out: Vec<serde_json::Value> = bot_loads
        .into_iter()
        .map(|(bot_id, acc)| {
            serde_json::json!({
                "bot_id": bot_id,
                "name": acc.name,
                "active": acc.active,
                "needs_you": acc.needs_you,
                "failed": acc.failed,
                "done": acc.done,
                "total_turns": acc.total_turns,
                "tokens_reported": acc.tokens_reported,
                "is_estimated": acc.is_estimated,
            })
        })
        .collect();

    Ok(Json(serde_json::json!({
        "cursor": cursor,
        "tasks": tasks_out,
        "team": team_out,
        "totals": {
            "all": snapshot.tasks.len(),
            "needs_you": total_needs_you,
            "active": total_active,
            "failed": total_failed,
            "done": total_done,
            "turns": total_turns,
            "tokens_reported": total_tokens,
            "is_estimated": total_estimated,
        },
    })))
}

#[cfg(test)]
mod tests {
    use super::super::tests::{read_json, seed_work_item, test_state, TEST_PORT};
    use super::*;
    use tower::ServiceExt;

    #[tokio::test]
    async fn panorama_enriches_safe_fields_and_never_leaks_secrets() {
        let tmp = tempfile::tempdir().unwrap();
        let state = test_state(&tmp);
        let (wid, ids) = seed_work_item(&state, 1).await;
        let aid = ids[0];
        let ws_path = state.kernel.lock().await.start_attempt(aid, 102).unwrap().1;
        state
            .external_sources
            .write()
            .await
            .insert(wid, "github:org/repo#42".to_string());
        let bot = state.settings.read().await.bots[0].clone();
        state.attempt_meta.write().await.insert(
            aid.0,
            AttemptRuntimeMeta {
                attempt_id: aid.0,
                work_item_id: wid,
                title: "Safe title".to_string(),
                prompt: "SUPER_SECRET_PROMPT_XYZ".to_string(),
                driver: bot.driver.clone(),
                sandbox_tier: "NativeLightweight".to_string(),
                workspace_id: None,
                workspace_path: Some(ws_path.to_string_lossy().to_string()),
                session_id: None,
                turns_used: 1,
                started_at_ms: 1,
                elapsed_ms: 10,
                verify_program: None,
                verify_args: Vec::new(),
                bot_id: Some(bot.id.clone()),
                bot_name: Some(bot.name.clone()),
                bot_role: None,
                bot_avatar: None,
                reviewer_bot_id: None,
                updated_at_ms: 10,
                state_revision: None,
                parent_attempt_id: None,
            },
        );
        append_attempt_log(&state, aid.0, "SUPER_SECRET_LOG_LINE_999".to_string()).await;
        let evs = state.kernel.lock().await.event_log().to_vec();
        *state.views.write().await = ProjectedViews::rebuild_from(&evs);

        let req = Request::builder()
            .uri("/api/v1/query/panorama")
            .header(header::HOST, format!("127.0.0.1:{TEST_PORT}"))
            .body(axum::body::Body::empty())
            .unwrap();
        let (status, json) = read_json(build_router(state).oneshot(req).await.unwrap()).await;
        assert_eq!(status, StatusCode::OK, "{json}");
        let raw = json.to_string();
        assert!(!raw.contains("SUPER_SECRET_PROMPT_XYZ"));
        assert!(!raw.contains("SUPER_SECRET_LOG_LINE_999"));
        assert!(!raw.contains(&ws_path.to_string_lossy().to_string()));

        let task = &json["tasks"][0];
        assert_eq!(task["producer"]["kind"], "external");
        assert_eq!(task["producer"]["source"], "github:org/repo#42");
        assert_eq!(task["bot_id"], bot.id);
        assert_eq!(task["archived"], false);
        assert_eq!(task["attempts"][0]["driver"], bot.driver);
        assert_eq!(json["totals"]["all"], 1);
    }

    #[tokio::test]
    async fn panorama_attributes_load_to_executing_attempt_bot_over_producer() {
        let tmp = tempfile::tempdir().unwrap();
        let state = test_state(&tmp);
        let bots = state.settings.read().await.bots.clone();
        assert!(bots.len() >= 2, "test settings must have at least two bots");
        let producer_bot = &bots[0];
        let executor_bot = &bots[1];

        let (wid, ids) = seed_work_item(&state, 1).await;
        let aid = ids[0];
        let _ws_path = state.kernel.lock().await.start_attempt(aid, 102).unwrap().1;

        state.attempt_meta.write().await.insert(
            aid.0,
            AttemptRuntimeMeta {
                attempt_id: aid.0,
                work_item_id: wid,
                title: "delegated by bot A to bot B".into(),
                prompt: "p".into(),
                driver: executor_bot.driver.clone(),
                sandbox_tier: "NativeLightweight".into(),
                workspace_id: None,
                workspace_path: None,
                session_id: None,
                turns_used: 1,
                started_at_ms: 1,
                elapsed_ms: 10,
                verify_program: None,
                verify_args: Vec::new(),
                bot_id: Some(executor_bot.id.clone()),
                bot_name: Some(executor_bot.name.clone()),
                bot_role: None,
                bot_avatar: None,
                reviewer_bot_id: None,
                updated_at_ms: 10,
                state_revision: None,
                parent_attempt_id: None,
            },
        );
        let mut evs = state.kernel.lock().await.event_log().to_vec();
        for ev in &mut evs {
            if let ade_proto::KernelDomainEvent::WorkItemCreated {
                dispatch_origin, ..
            } = &mut ev.payload
            {
                *dispatch_origin = Some(ade_proto::DispatchOrigin {
                    plan_id: 1,
                    owner_bot_id: ade_proto::BotId(producer_bot.id.clone()),
                    owner_work_item_id: None,
                    origin_command_id: 1,
                    plan_digest: [0u8; 32],
                });
            }
        }
        *state.views.write().await = ProjectedViews::rebuild_from(&evs);

        let req = Request::builder()
            .uri("/api/v1/query/panorama")
            .header(header::HOST, format!("127.0.0.1:{TEST_PORT}"))
            .body(axum::body::Body::empty())
            .unwrap();
        let (status, json) = read_json(build_router(state).oneshot(req).await.unwrap()).await;
        assert_eq!(status, StatusCode::OK, "{json}");

        assert_eq!(json["tasks"][0]["bot_id"], executor_bot.id);
        let team = json["team"].as_array().unwrap();
        let prod_entry = team.iter().find(|e| e["bot_id"] == producer_bot.id).unwrap();
        let exec_entry = team.iter().find(|e| e["bot_id"] == executor_bot.id).unwrap();
        assert_eq!(prod_entry["active"], 0);
        assert_eq!(exec_entry["active"], 1);
    }
}
