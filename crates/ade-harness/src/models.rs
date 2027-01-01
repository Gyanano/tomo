//! Asks an engine which models the account can use, so that TOMO needs no list of its own.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use crate::acp;
use crate::driver::{resolve_cli_binary, DSH_ARGS};
use crate::sandbox::{CommandSpec, LocalTrustedSandbox, SandboxProvider};
use crate::supervisor::SupervisedProcess;

const TIME_LIMIT: Duration = Duration::from_secs(30);
const MAX_MODELS: usize = 500;
/// Levels of thinking that TOMO knows, from the lowest to the highest.
const LEVELS: [&str; 5] = ["off", "low", "medium", "high", "xhigh"];

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelInfo {
    pub id: String,
    pub name: String,
    /// Levels of thinking that the model takes. Empty when the engine does not say.
    #[serde(default)]
    pub efforts: Vec<String>,
    /// The engine uses it when nothing is chosen.
    #[serde(default)]
    pub is_default: bool,
}

/// How to reach the engine.
pub struct ModelQuery<'a> {
    pub driver: &'a str,
    pub binary_override: Option<&'a str>,
    /// Empty folder to run in.
    pub work_dir: &'a Path,
    pub auto_system_proxy: bool,
    pub proxy_env_overrides: BTreeMap<String, String>,
}

pub async fn list_cli_models(query: &ModelQuery<'_>) -> Result<Vec<ModelInfo>, String> {
    let bin = resolve_cli_binary(query.driver, query.binary_override).map_err(|e| e.to_string())?;
    let args = |list: &[&str]| list.iter().map(|a| a.to_string()).collect::<Vec<_>>();
    let mut models = match query.driver {
        "claude" => {
            let args = args(&["-p", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose"]);
            let hello = json!({ "type": "control_request", "request_id": "1", "request": { "subtype": "initialize" } });
            let answer = ask(query, bin, args, &[hello.to_string()], |line| line["type"] == "control_response").await?;
            claude_models(&answer["response"]["response"]["models"])
        }
        "codex" => {
            let hello = json!({ "id": 1, "method": "initialize", "params": {
                "clientInfo": { "name": "tomo", "title": "TOMO", "version": env!("CARGO_PKG_VERSION") }
            } });
            let lines = [
                hello.to_string(),
                json!({ "method": "initialized" }).to_string(),
                json!({ "id": 2, "method": "model/list", "params": {} }).to_string(),
            ];
            let answer = ask(query, bin, args(&["app-server"]), &lines, |line| line["id"] == 2).await?;
            codex_models(&answer["result"]["data"])
        }
        "dsh" => {
            // Sessions of this question stay out of the history of the user.
            let patch = query.work_dir.join("tomo-models.patch.json");
            let root = query.work_dir.join("sessions");
            let entries = json!([
                { "id": "session-persistence-jsonl", "config": { "root": root } },
                { "id": "session-query-sqlite", "disabled": true },
            ]);
            std::fs::write(&patch, entries.to_string()).map_err(|e| e.to_string())?;
            let mut args = args(&DSH_ARGS);
            args.extend(["--patch".to_string(), patch.to_string_lossy().into_owned()]);
            let lines = acp::probe_lines(&query.work_dir.to_string_lossy());
            let answer = ask(query, bin, args, &lines, |line| line["id"] == 2).await?;
            acp_models(&answer["result"])
        }
        "agy" => agy_models(&read(query, bin, args(&["models"])).await?),
        "opencode" => opencode_models(&read(query, bin, args(&["models"])).await?),
        "pi" => pi_models(&read(query, bin, args(&["--list-models"])).await?),
        other => match crate::engines::acp_engine(other) {
            Some(engine) => {
                let lines = acp::probe_lines(&query.work_dir.to_string_lossy());
                let answer = ask(query, bin, engine.args.clone(), &lines, |line| line["id"] == 2).await?;
                let refused = answer["error"]["message"].as_str();
                if let Some(said) = refused {
                    return Err(format!("{said}. Run `{}` in a terminal.", engine.login));
                }
                acp_models(&answer["result"])
            }
            None => return Err(format!("'{other}' has no list of models")),
        },
    };
    models.truncate(MAX_MODELS);
    if models.is_empty() {
        return Err("the engine named no models; it may need a sign-in".to_string());
    }
    Ok(models)
}

fn start(query: &ModelQuery<'_>, program: String, args: Vec<String>) -> Result<SupervisedProcess, String> {
    let spec = CommandSpec {
        program,
        args,
        cwd: query.work_dir.to_path_buf(),
        env_allowlist: BTreeMap::new(),
        network_allowed: true,
        writable_paths: Vec::new(),
        denied_read_paths: Vec::new(),
        kernel_port: None,
        read_only_cwd: false,
        read_only_paths: Vec::new(),
        auto_system_proxy: query.auto_system_proxy,
        proxy_env_overrides: query.proxy_env_overrides.clone(),
    };
    let prepared = LocalTrustedSandbox.prepare(&spec).map_err(|e| e.to_string())?;
    SupervisedProcess::spawn(&prepared).map_err(|e| e.to_string())
}

/// Writes `lines` and returns the first line that `is_answer` accepts.
async fn ask(
    query: &ModelQuery<'_>,
    program: String,
    args: Vec<String>,
    lines: &[String],
    is_answer: fn(&Value) -> bool,
) -> Result<Value, String> {
    let mut process = start(query, program, args)?;
    let mut stdin = process.take_stdin().ok_or("no stdin")?;
    let stdout = process.take_stdout().ok_or("no stdout")?;
    let found = tokio::time::timeout(TIME_LIMIT, async {
        for line in lines {
            stdin.write_all(format!("{line}\n").as_bytes()).await.map_err(|e| e.to_string())?;
        }
        stdin.flush().await.map_err(|e| e.to_string())?;
        let mut reader = BufReader::new(stdout).lines();
        while let Some(line) = reader.next_line().await.map_err(|e| e.to_string())? {
            if let Some(answer) = serde_json::from_str(&line).ok().filter(is_answer) {
                return Ok(answer);
            }
        }
        Err("the engine ended without an answer".to_string())
    })
    .await;
    process.terminate_and_confirm(Duration::from_millis(500)).await;
    found.map_err(|_| "the engine did not answer in time".to_string())?
}

async fn read(query: &ModelQuery<'_>, program: String, args: Vec<String>) -> Result<String, String> {
    let mut process = start(query, program, args)?;
    drop(process.take_stdin());
    let stdout = process.take_stdout().ok_or("no stdout")?;
    let mut text = String::new();
    let mut reader = BufReader::new(stdout).lines();
    let all = tokio::time::timeout(TIME_LIMIT, async {
        while let Ok(Some(line)) = reader.next_line().await {
            if text.len() < 200_000 {
                text.push_str(&line);
                text.push('\n');
            }
        }
    })
    .await;
    process.terminate_and_confirm(Duration::from_millis(500)).await;
    all.map(|()| text).map_err(|_| "the engine did not answer in time".to_string())
}

fn text(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_string()
}

fn known_levels<'a>(levels: impl Iterator<Item = &'a str>) -> Vec<String> {
    let all: Vec<&str> = levels.collect();
    LEVELS.iter().filter(|l| all.contains(l)).map(|l| l.to_string()).collect()
}

fn claude_models(list: &Value) -> Vec<ModelInfo> {
    let list: Vec<&Value> = list.as_array().into_iter().flatten().collect();
    let default = list.iter().find(|m| m["value"] == "default").map(|m| text(&m["resolvedModel"]));
    let mut models: Vec<ModelInfo> = Vec::new();
    for m in list.iter().filter(|m| m["value"] != "default") {
        // The alias `opus` moves on to a newer model. The full name stays what the user chose.
        let id = Some(text(&m["resolvedModel"])).filter(|r| !r.is_empty()).unwrap_or_else(|| text(&m["value"]));
        if id.is_empty() || models.iter().any(|known| known.id == id) {
            continue;
        }
        let levels = m["supportedEffortLevels"].as_array().into_iter().flatten().filter_map(Value::as_str);
        models.push(ModelInfo {
            name: text(&m["displayName"]),
            efforts: known_levels(levels),
            is_default: Some(&id) == default.as_ref(),
            id,
        });
    }
    models
}

fn codex_models(list: &Value) -> Vec<ModelInfo> {
    let shown = list.as_array().into_iter().flatten().filter(|m| m["hidden"] != true);
    let read = |m: &Value| {
        let levels = m["supportedReasoningEfforts"].as_array().into_iter().flatten();
        ModelInfo {
            id: text(&m["model"]),
            name: text(&m["displayName"]),
            efforts: known_levels(levels.filter_map(|l| l["reasoningEffort"].as_str())),
            is_default: m["isDefault"] == true,
        }
    };
    shown.map(read).filter(|m| !m.id.is_empty()).collect()
}

fn acp_models(session: &Value) -> Vec<ModelInfo> {
    let (models, levels) = acp::offered(session);
    // Its highest level is called `max` there.
    let efforts = known_levels(levels.iter().map(|l| if l == "max" { "xhigh" } else { l.as_str() }));
    let current = acp::current_model(session);
    // Two accounts may offer the same model.
    let twice = |name: &str| models.iter().filter(|m| m.name == name).count() > 1;
    models
        .iter()
        .map(|m| ModelInfo {
            name: match m.id.split_once('/') {
                Some((provider, _)) if twice(&m.name) => format!("{} ({provider})", m.name),
                _ => m.name.clone(),
            },
            efforts: efforts.clone(),
            is_default: Some(&m.id) == current.as_ref(),
            id: m.id.clone(),
        })
        .collect()
}

/// `gemini-4-neon-high<TAB>Gemini Neon (High)`: one line for every level of a model.
fn agy_models(out: &str) -> Vec<ModelInfo> {
    let mut models: Vec<ModelInfo> = Vec::new();
    for (id, name) in out.lines().filter_map(|l| l.split_once('\t')) {
        let level = LEVELS.iter().find(|l| id.ends_with(&format!("-{l}")));
        let base = level.map_or(id, |l| &id[..id.len() - l.len() - 1]).trim();
        let name = match (level, name.rfind(" (")) {
            (Some(_), Some(at)) => &name[..at],
            _ => name,
        };
        let known = models.iter().position(|m| m.id == base).unwrap_or_else(|| {
            models.push(ModelInfo { id: base.to_string(), name: name.trim().to_string(), ..ModelInfo::default() });
            models.len() - 1
        });
        models[known].efforts.extend(level.map(|l| l.to_string()));
    }
    for m in &mut models {
        m.efforts = known_levels(m.efforts.iter().map(String::as_str));
    }
    models
}

/// One `provider/model` a line.
fn opencode_models(out: &str) -> Vec<ModelInfo> {
    let ids = out.lines().map(str::trim).filter(|l| l.contains('/') && !l.contains(char::is_whitespace));
    ids.map(|id| ModelInfo { id: id.to_string(), name: id.to_string(), ..ModelInfo::default() }).collect()
}

/// A table that starts with the columns `provider` and `model`.
fn pi_models(out: &str) -> Vec<ModelInfo> {
    let rows = out.lines().skip_while(|l| !l.trim_start().starts_with("provider")).skip(1);
    rows.filter_map(|l| {
        let mut columns = l.split_whitespace();
        let id = format!("{}/{}", columns.next()?, columns.next()?);
        Some(ModelInfo { name: id.clone(), id, ..ModelInfo::default() })
    })
    .collect()
}

/// Reads the list of a direct API.
pub(crate) fn api_models(body: &Value) -> Vec<ModelInfo> {
    let list = body["data"].as_array().or(body["models"].as_array());
    let read = |m: &Value| {
        // Gemini also lists models that cannot answer.
        let answers = m["supportedGenerationMethods"].as_array();
        if answers.is_some_and(|a| !a.iter().any(|w| w == "generateContent")) {
            return None;
        }
        let id = m["id"].as_str().or(m["name"].as_str())?.trim_start_matches("models/").to_string();
        let name = m["display_name"].as_str().or(m["displayName"].as_str()).unwrap_or(&id).to_string();
        Some(ModelInfo { id, name, ..ModelInfo::default() })
    };
    let mut models: Vec<ModelInfo> = list.into_iter().flatten().filter_map(read).collect();
    models.truncate(MAX_MODELS);
    models
}

#[cfg(test)]
mod tests {
    use super::*;

    fn short(models: &[ModelInfo]) -> Vec<(&str, &str, String, bool)> {
        models.iter().map(|m| (m.id.as_str(), m.name.as_str(), m.efforts.join(","), m.is_default)).collect()
    }

    #[test]
    fn the_lists_of_all_engines_are_read() {
        let claude = json!([
            { "value": "default", "resolvedModel": "claude-opus-5-6", "displayName": "Default" },
            { "value": "opus", "resolvedModel": "claude-opus-5-6", "displayName": "Opus 5.6", "supportedEffortLevels": ["low", "high", "max"] },
            { "value": "haiku", "resolvedModel": "claude-haiku-5-5", "displayName": "Haiku 5.5" },
        ]);
        assert_eq!(short(&claude_models(&claude)), [
            ("claude-opus-5-6", "Opus 5.6", "low,high".into(), true),
            ("claude-haiku-5-5", "Haiku 5.5", String::new(), false),
        ]);
        let codex = json!([
            { "model": "gpt-a", "displayName": "GPT A", "isDefault": true, "supportedReasoningEfforts": [{ "reasoningEffort": "xhigh" }, { "reasoningEffort": "ultra" }] },
            { "model": "old", "hidden": true },
        ]);
        assert_eq!(short(&codex_models(&codex)), [("gpt-a", "GPT A", "xhigh".into(), true)]);
        let agy = "Fetching available models...\ngemini-4-neon-high\tGemini Neon (High)\ngemini-4-neon-low\tGemini Neon (Low)\ngemini-pro-orchestrator\tOrchestrator (Carbon)\n";
        assert_eq!(short(&agy_models(agy)), [
            ("gemini-4-neon", "Gemini Neon", "low,high".into(), false),
            ("gemini-pro-orchestrator", "Orchestrator (Carbon)", String::new(), false),
        ]);
        assert_eq!(opencode_models("opencode/big-pickle\nnot a model\n").len(), 1);
        assert_eq!(pi_models("Warning: x\nprovider  model  context\nanthropic  claude-x  200K\n")[0].id, "anthropic/claude-x");
        assert!(pi_models("No models available. Use /login").is_empty());
    }

    #[test]
    fn the_lists_of_the_apis_are_read() {
        let gemini = json!({ "models": [
            { "name": "models/gemini-x", "displayName": "Gemini X", "supportedGenerationMethods": ["generateContent"] },
            { "name": "models/embed", "supportedGenerationMethods": ["embedContent"] },
        ] });
        assert_eq!(short(&api_models(&gemini)), [("gemini-x", "Gemini X", String::new(), false)]);
        assert_eq!(api_models(&json!({ "data": [{ "id": "deepseek-flash" }] }))[0].name, "deepseek-flash");
    }
}
