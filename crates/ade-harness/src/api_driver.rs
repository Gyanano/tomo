use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ade_proto::{ActorEvent, ActorEventEnvelope, SessionRef};
use reqwest::header::{HeaderMap, HeaderValue, AUTHORIZATION, CONTENT_TYPE};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::oneshot;

use crate::api_tools::{
    build_anthropic_tools_json, build_gemini_tools_json, build_openai_tools_json,
    collect_turn_tools, execute_tool_call_with_outcome, KernelToolBridge, ToolCallRequest,
    ToolDefinition, ToolExecutionContext, TurnOutcome,
};
use crate::driver::{
    allocate_driver_instance_id, push_envelope, ActorHandler, ContextSize, SteerOutcome, TurnStartSpec,
    MAX_VERBATIM_ASSISTANT_BYTES,
};
use crate::mcp_hub::McpServerSpec;
use crate::sandbox::HarnessError;

/// Limit of one model request, not of the turn.
const DEFAULT_TURN_TIMEOUT_SECS: u64 = 1_800;
const TEST_CONNECTION_TIMEOUT_SECS: u64 = 15;
const DEFAULT_MAX_TOOL_STEPS: usize = 200;
const HARD_MAX_TOOL_STEPS: usize = 1_000;
const ANTHROPIC_API_VERSION: &str = "2023-06-01";
const MAX_ERROR_BODY_CHARS: usize = 2_000;
const MAX_THINKING_PREVIEW_CHARS: usize = 8_000;
const MAX_TOOL_ARGS_CHARS: usize = 2_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApiVendor {
    OpenAi,
    Anthropic,
    Gemini,
    DeepSeek,
}

impl ApiVendor {
    pub const ALL: &'static [ApiVendor] = &[
        ApiVendor::OpenAi,
        ApiVendor::Anthropic,
        ApiVendor::Gemini,
        ApiVendor::DeepSeek,
    ];

    pub fn from_driver_id(id: &str) -> Option<Self> {
        match id.trim().to_ascii_lowercase().as_str() {
            "openai_api" => Some(Self::OpenAi),
            "anthropic_api" => Some(Self::Anthropic),
            "gemini_api" => Some(Self::Gemini),
            "deepseek_api" => Some(Self::DeepSeek),
            _ => None,
        }
    }

    pub fn from_vendor_key(key: &str) -> Option<Self> {
        match key.trim().to_ascii_lowercase().as_str() {
            "openai" | "openai_api" => Some(Self::OpenAi),
            "anthropic" | "anthropic_api" => Some(Self::Anthropic),
            "gemini" | "gemini_api" => Some(Self::Gemini),
            "deepseek" | "deepseek_api" => Some(Self::DeepSeek),
            _ => None,
        }
    }

    pub fn driver_id(&self) -> &'static str {
        match self {
            Self::OpenAi => "openai_api",
            Self::Anthropic => "anthropic_api",
            Self::Gemini => "gemini_api",
            Self::DeepSeek => "deepseek_api",
        }
    }

    pub fn vendor_key(&self) -> &'static str {
        match self {
            Self::OpenAi => "openai",
            Self::Anthropic => "anthropic",
            Self::Gemini => "gemini",
            Self::DeepSeek => "deepseek",
        }
    }

    pub fn display_name(&self) -> &'static str {
        match self {
            Self::OpenAi => "OpenAI",
            Self::Anthropic => "Anthropic",
            Self::Gemini => "Gemini",
            Self::DeepSeek => "DeepSeek",
        }
    }

    pub fn default_base_url(&self) -> &'static str {
        match self {
            Self::OpenAi => "https://api.openai.com/v1",
            Self::Anthropic => "https://api.anthropic.com",
            Self::Gemini => "https://generativelanguage.googleapis.com/v1beta",
            Self::DeepSeek => "https://api.deepseek.com",
        }
    }

    pub fn default_model(&self) -> &'static str {
        match self {
            Self::OpenAi => "gpt-5.4",
            Self::Anthropic => "claude-sonnet-4-6",
            Self::Gemini => "gemini-2.5-pro",
            Self::DeepSeek => "deepseek-flash",
        }
    }

    pub fn env_var_names(&self) -> &'static [&'static str] {
        match self {
            Self::OpenAi => &["OPENAI_API_KEY"],
            Self::Anthropic => &["ANTHROPIC_API_KEY"],
            Self::Gemini => &["GEMINI_API_KEY", "GOOGLE_API_KEY"],
            Self::DeepSeek => &["DEEPSEEK_API_KEY"],
        }
    }

    pub fn primary_env_var(&self) -> &'static str {
        self.env_var_names()[0]
    }

    pub fn resolve_env_api_key(&self) -> Option<(&'static str, String)> {
        for name in self.env_var_names() {
            if let Ok(val) = std::env::var(name) {
                let trimmed = val.trim();
                if !trimmed.is_empty() {
                    return Some((*name, trimmed.to_string()));
                }
            }
        }
        None
    }
}

#[derive(Clone, Debug)]
pub struct ApiTurnConfig {
    pub vendor: ApiVendor,
    pub api_key: String,
    pub base_url: String,
    pub model: String,
    pub reasoning_effort: String,
    pub system_prompt: Option<String>,
    pub proxy_env_overrides: BTreeMap<String, String>,
    pub auto_system_proxy: bool,
    pub enable_tools: bool,
    pub max_tool_steps: usize,
    pub mcp_servers: Vec<McpServerSpec>,
    /// Folders besides the workspace that the file tools may read, as those of skills.
    pub readable_paths: Vec<PathBuf>,
    pub kernel_bridge: Option<Arc<dyn KernelToolBridge>>,
    pub driver_instance_id_override: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ApiConnectionTestResult {
    pub ok: bool,
    pub latency_ms: u64,
    pub message: String,
    pub model: String,
}

pub fn redact_secret(text: &str, secret: &str) -> String {
    let trimmed = secret.trim();
    if trimmed.is_empty() {
        return text.to_string();
    }
    text.replace(trimmed, "[REDACTED]")
}

fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i >= max_chars {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

fn normalize_base_url(vendor: ApiVendor, raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        vendor.default_base_url().to_string()
    } else {
        trimmed.to_string()
    }
}

fn normalize_model(vendor: ApiVendor, raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        vendor.default_model().to_string()
    } else {
        trimmed.to_string()
    }
}

fn normalize_effort(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "off" | "none" => "off",
        "low" => "low",
        "high" => "high",
        "xhigh" => "xhigh",
        _ => "medium",
    }
}

fn is_openai_reasoning_model(model: &str) -> bool {
    let lower = model.trim().to_ascii_lowercase();
    lower.starts_with("o1")
        || lower.starts_with("o3")
        || lower.starts_with("o4")
        || lower.starts_with("gpt-5")
        || lower.starts_with("gpt-6")
        || lower.contains("astra")
}

fn anthropic_thinking_budget(effort: &str) -> Option<u32> {
    match effort {
        "low" => Some(2048),
        "medium" => Some(8192),
        "high" => Some(16384),
        "xhigh" => Some(32768),
        _ => None,
    }
}

fn gemini_thinking_budget(effort: &str) -> Option<u32> {
    match effort {
        "low" => Some(1024),
        "medium" => Some(8192),
        "high" => Some(24576),
        "xhigh" => Some(32768),
        _ => None,
    }
}

fn parse_retry_after_ms(headers: &HeaderMap) -> Option<u64> {
    let val = headers.get("retry-after")?.to_str().ok()?.trim();
    let secs = val.parse::<u64>().ok()?;
    Some(secs.saturating_mul(1000))
}

fn find_proxy_override(proxy_env: &BTreeMap<String, String>, keys: &[&str]) -> Option<String> {
    for k in keys {
        if let Some(v) = proxy_env.get(*k) {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

pub fn build_http_client(
    timeout: Duration,
    auto_system_proxy: bool,
    proxy_env: &BTreeMap<String, String>,
) -> Result<reqwest::Client, String> {
    let mut builder = reqwest::Client::builder().timeout(timeout);
    let mut effective_env = BTreeMap::new();
    for (k, v) in proxy_env {
        let t = v.trim();
        if !t.is_empty() {
            effective_env.insert(k.clone(), t.to_string());
        }
    }
    let has_manual = find_proxy_override(&effective_env, &["HTTPS_PROXY", "https_proxy"]).is_some()
        || find_proxy_override(&effective_env, &["HTTP_PROXY", "http_proxy"]).is_some()
        || find_proxy_override(&effective_env, &["ALL_PROXY", "all_proxy"]).is_some();

    if !has_manual && auto_system_proxy {
        // Fill from process env first, then macOS `scutil --proxy` (covers Finder-launched Tomo.app).
        for k in ["HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy", "NO_PROXY", "no_proxy"] {
            if !effective_env.contains_key(k) {
                if let Ok(val) = std::env::var(k) {
                    let t = val.trim();
                    if !t.is_empty() {
                        effective_env.insert(k.to_string(), t.to_string());
                    }
                }
            }
        }
        let has_proc = find_proxy_override(&effective_env, &["HTTPS_PROXY", "https_proxy"]).is_some()
            || find_proxy_override(&effective_env, &["HTTP_PROXY", "http_proxy"]).is_some()
            || find_proxy_override(&effective_env, &["ALL_PROXY", "all_proxy"]).is_some();
        if !has_proc {
            for (k, v) in crate::sandbox::detect_system_proxy_env() {
                effective_env.entry(k).or_insert(v);
            }
        }
    }

    let has_any_proxy = find_proxy_override(&effective_env, &["HTTPS_PROXY", "https_proxy"]).is_some()
        || find_proxy_override(&effective_env, &["HTTP_PROXY", "http_proxy"]).is_some()
        || find_proxy_override(&effective_env, &["ALL_PROXY", "all_proxy"]).is_some();

    if has_any_proxy {
        let no_proxy = find_proxy_override(&effective_env, &["NO_PROXY", "no_proxy"])
            .and_then(|s| reqwest::NoProxy::from_string(&s));
        // Always disable reqwest implicit env lookup when we explicitly register proxies so
        // precedence is deterministic: HTTPS_PROXY / HTTP_PROXY strictly precede ALL_PROXY.
        builder = builder.no_proxy();
        if let Some(https) = find_proxy_override(&effective_env, &["HTTPS_PROXY", "https_proxy"]) {
            let mut p = reqwest::Proxy::https(&https)
                .map_err(|e| format!("invalid HTTPS_PROXY URL: {e}"))?;
            if let Some(np) = no_proxy.clone() {
                p = p.no_proxy(Some(np));
            }
            builder = builder.proxy(p);
        }
        if let Some(http) = find_proxy_override(&effective_env, &["HTTP_PROXY", "http_proxy"]) {
            let mut p = reqwest::Proxy::http(&http)
                .map_err(|e| format!("invalid HTTP_PROXY URL: {e}"))?;
            if let Some(np) = no_proxy.clone() {
                p = p.no_proxy(Some(np));
            }
            builder = builder.proxy(p);
        }
        if let Some(all) = find_proxy_override(&effective_env, &["ALL_PROXY", "all_proxy"]) {
            let mut p = reqwest::Proxy::all(&all)
                .map_err(|e| format!("invalid ALL_PROXY URL: {e}"))?;
            if let Some(np) = no_proxy {
                p = p.no_proxy(Some(np));
            }
            builder = builder.proxy(p);
        }
    } else {
        builder = builder.no_proxy();
    }

    builder
        .build()
        .map_err(|e| format!("failed to build HTTP client: {e}"))
}

pub fn build_request_endpoint(vendor: ApiVendor, base_url: &str, model: &str) -> String {
    let base = normalize_base_url(vendor, base_url);
    let m = normalize_model(vendor, model);
    match vendor {
        ApiVendor::OpenAi | ApiVendor::DeepSeek => format!("{base}/chat/completions"),
        ApiVendor::Anthropic => {
            if base.ends_with("/v1") {
                format!("{base}/messages")
            } else {
                format!("{base}/v1/messages")
            }
        }
        ApiVendor::Gemini => format!("{base}/models/{m}:generateContent"),
    }
}

pub fn build_test_endpoint(vendor: ApiVendor, base_url: &str, model: &str) -> String {
    let base = normalize_base_url(vendor, base_url);
    let m = normalize_model(vendor, model);
    match vendor {
        ApiVendor::OpenAi | ApiVendor::DeepSeek => format!("{base}/models"),
        ApiVendor::Anthropic => {
            if base.ends_with("/v1") {
                format!("{base}/models")
            } else {
                format!("{base}/v1/models")
            }
        }
        ApiVendor::Gemini => format!("{base}/models/{m}"),
    }
}

pub fn build_request_payload(
    vendor: ApiVendor,
    model: &str,
    prompt: &str,
    system_prompt: Option<&str>,
    reasoning_effort: &str,
) -> Value {
    let m = normalize_model(vendor, model);
    let effort = normalize_effort(reasoning_effort);
    let sys = system_prompt.map(str::trim).filter(|s| !s.is_empty());

    match vendor {
        ApiVendor::OpenAi => {
            let mut messages = Vec::new();
            if let Some(s) = sys {
                messages.push(json!({ "role": "system", "content": s }));
            }
            messages.push(json!({ "role": "user", "content": prompt }));
            let mut body = json!({
                "model": m,
                "messages": messages,
            });
            if matches!(effort, "low" | "medium" | "high" | "xhigh")
                && is_openai_reasoning_model(&m)
            {
                body["reasoning_effort"] = json!(effort);
            }
            body
        }
        ApiVendor::DeepSeek => {
            let mut messages = Vec::new();
            if let Some(s) = sys {
                messages.push(json!({ "role": "system", "content": s }));
            }
            messages.push(json!({ "role": "user", "content": prompt }));
            json!({
                "model": m,
                "messages": messages,
            })
        }
        ApiVendor::Anthropic => {
            let budget = anthropic_thinking_budget(effort);
            let max_tokens = budget.map_or(8192, |b| b + 8192);
            let mut body = json!({
                "model": m,
                "max_tokens": max_tokens,
                "messages": [{ "role": "user", "content": prompt }],
            });
            if let Some(s) = sys {
                body["system"] = json!(s);
            }
            if let Some(b) = budget {
                body["thinking"] = json!({
                    "type": "enabled",
                    "budget_tokens": b,
                });
            }
            body
        }
        ApiVendor::Gemini => {
            let mut body = json!({
                "contents": [{
                    "role": "user",
                    "parts": [{ "text": prompt }],
                }],
            });
            if let Some(s) = sys {
                body["systemInstruction"] = json!({
                    "parts": [{ "text": s }],
                });
            }
            if let Some(budget) = gemini_thinking_budget(effort) {
                body["generationConfig"] = json!({
                    "thinkingConfig": {
                        "thinkingBudget": budget,
                    }
                });
            }
            body
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ParsedApiResponse {
    pub text: String,
    pub thinking: Option<String>,
}

pub fn parse_api_response(vendor: ApiVendor, body: &Value) -> Result<ParsedApiResponse, String> {
    match vendor {
        ApiVendor::OpenAi | ApiVendor::DeepSeek => {
            let msg = body
                .get("choices")
                .and_then(Value::as_array)
                .and_then(|arr| arr.first())
                .and_then(|c| c.get("message"))
                .ok_or_else(|| "missing choices[0].message in API response".to_string())?;
            let text = match msg.get("content") {
                Some(Value::String(s)) => s.clone(),
                Some(Value::Array(parts)) => parts
                    .iter()
                    .filter_map(|p| p.get("text").and_then(Value::as_str))
                    .collect::<Vec<_>>()
                    .join("\n"),
                _ => String::new(),
            };
            let thinking = msg
                .get("reasoning_content")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            Ok(ParsedApiResponse { text, thinking })
        }
        ApiVendor::Anthropic => {
            let blocks = body
                .get("content")
                .and_then(Value::as_array)
                .ok_or_else(|| "missing content array in Anthropic response".to_string())?;
            let mut texts = Vec::new();
            let mut thoughts = Vec::new();
            for block in blocks {
                let kind = block.get("type").and_then(Value::as_str).unwrap_or("");
                match kind {
                    "text" => {
                        if let Some(t) = block.get("text").and_then(Value::as_str) {
                            texts.push(t);
                        }
                    }
                    "thinking" => {
                        if let Some(t) = block.get("thinking").and_then(Value::as_str) {
                            let tr = t.trim();
                            if !tr.is_empty() {
                                thoughts.push(tr);
                            }
                        }
                    }
                    _ => {}
                }
            }
            let thinking = if thoughts.is_empty() {
                None
            } else {
                Some(thoughts.join("\n"))
            };
            Ok(ParsedApiResponse {
                text: texts.join("\n"),
                thinking,
            })
        }
        ApiVendor::Gemini => {
            let parts = body
                .get("candidates")
                .and_then(Value::as_array)
                .and_then(|arr| arr.first())
                .and_then(|c| c.get("content"))
                .and_then(|c| c.get("parts"))
                .and_then(Value::as_array)
                .ok_or_else(|| "missing candidates[0].content.parts in Gemini response".to_string())?;
            let mut texts = Vec::new();
            let mut thoughts = Vec::new();
            for part in parts {
                let is_thought = part.get("thought").and_then(Value::as_bool).unwrap_or(false);
                if let Some(t) = part.get("text").and_then(Value::as_str) {
                    if is_thought {
                        let tr = t.trim();
                        if !tr.is_empty() {
                            thoughts.push(tr);
                        }
                    } else {
                        texts.push(t);
                    }
                }
            }
            let thinking = if thoughts.is_empty() {
                None
            } else {
                Some(thoughts.join("\n"))
            };
            Ok(ParsedApiResponse {
                text: texts.join("\n"),
                thinking,
            })
        }
    }
}

pub fn parse_openai_tool_calls(body: &Value) -> Vec<ToolCallRequest> {
    let Some(calls) = body
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|c| c.get("message"))
        .and_then(|m| m.get("tool_calls"))
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (idx, tc) in calls.iter().enumerate() {
        let Some(name) = tc
            .pointer("/function/name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let id = tc
            .get("id")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| format!("call_{idx}"));
        let args = match tc.pointer("/function/arguments") {
            Some(Value::String(s)) => serde_json::from_str::<Value>(s).unwrap_or_else(|_| json!({})),
            Some(v) if v.is_object() => v.clone(),
            _ => json!({}),
        };
        out.push(ToolCallRequest {
            id,
            name: name.to_string(),
            arguments: args,
        });
    }
    out
}

pub fn parse_anthropic_tool_calls(body: &Value) -> Vec<ToolCallRequest> {
    let Some(blocks) = body.get("content").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (idx, block) in blocks.iter().enumerate() {
        if block.get("type").and_then(Value::as_str) != Some("tool_use") {
            continue;
        }
        let Some(name) = block
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let id = block
            .get("id")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| format!("toolu_{idx}"));
        let args = block
            .get("input")
            .cloned()
            .filter(|v| v.is_object())
            .unwrap_or_else(|| json!({}));
        out.push(ToolCallRequest {
            id,
            name: name.to_string(),
            arguments: args,
        });
    }
    out
}

pub fn parse_gemini_tool_calls(body: &Value) -> Vec<ToolCallRequest> {
    let Some(parts) = body
        .get("candidates")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|c| c.get("content"))
        .and_then(|c| c.get("parts"))
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (idx, part) in parts.iter().enumerate() {
        let Some(fc) = part.get("functionCall") else {
            continue;
        };
        let Some(name) = fc
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let args = fc
            .get("args")
            .cloned()
            .filter(|v| v.is_object())
            .unwrap_or_else(|| json!({}));
        out.push(ToolCallRequest {
            id: format!("gem_{idx}"),
            name: name.to_string(),
            arguments: args,
        });
    }
    out
}

pub fn parse_token_usage(vendor: ApiVendor, body: &Value) -> (u64, u64) {
    match vendor {
        ApiVendor::OpenAi | ApiVendor::DeepSeek => {
            let input = body
                .pointer("/usage/prompt_tokens")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let output = body
                .pointer("/usage/completion_tokens")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            (input, output)
        }
        ApiVendor::Anthropic => {
            let input = body
                .pointer("/usage/input_tokens")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let output = body
                .pointer("/usage/output_tokens")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            (input, output)
        }
        ApiVendor::Gemini => {
            let input = body
                .pointer("/usageMetadata/promptTokenCount")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let output = body
                .pointer("/usageMetadata/candidatesTokenCount")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            (input, output)
        }
    }
}

fn build_loop_payload(
    vendor: ApiVendor,
    model: &str,
    system_prompt: Option<&str>,
    effort: &str,
    history: &[Value],
    tools: &[ToolDefinition],
) -> Value {
    let sys = system_prompt.map(str::trim).filter(|s| !s.is_empty());
    match vendor {
        ApiVendor::OpenAi => {
            let mut messages = Vec::with_capacity(history.len() + 1);
            if let Some(s) = sys {
                messages.push(json!({ "role": "system", "content": s }));
            }
            messages.extend(history.iter().cloned());
            let mut body = json!({
                "model": model,
                "messages": messages,
            });
            if matches!(effort, "low" | "medium" | "high" | "xhigh")
                && is_openai_reasoning_model(model)
            {
                body["reasoning_effort"] = json!(effort);
            }
            if !tools.is_empty() {
                body["tools"] = build_openai_tools_json(tools);
            }
            body
        }
        ApiVendor::DeepSeek => {
            let mut messages = Vec::with_capacity(history.len() + 1);
            if let Some(s) = sys {
                messages.push(json!({ "role": "system", "content": s }));
            }
            messages.extend(history.iter().cloned());
            let mut body = json!({
                "model": model,
                "messages": messages,
            });
            if !tools.is_empty() {
                body["tools"] = build_openai_tools_json(tools);
            }
            body
        }
        ApiVendor::Anthropic => {
            let budget = anthropic_thinking_budget(effort);
            let max_tokens = budget.map_or(8192, |b| b + 8192);
            let mut body = json!({
                "model": model,
                "max_tokens": max_tokens,
                "messages": history,
            });
            if let Some(s) = sys {
                body["system"] = json!(s);
            }
            if let Some(b) = budget {
                body["thinking"] = json!({
                    "type": "enabled",
                    "budget_tokens": b,
                });
            }
            if !tools.is_empty() {
                body["tools"] = build_anthropic_tools_json(tools);
            }
            body
        }
        ApiVendor::Gemini => {
            let mut body = json!({
                "contents": history,
            });
            if let Some(s) = sys {
                body["systemInstruction"] = json!({
                    "parts": [{ "text": s }],
                });
            }
            if let Some(budget) = gemini_thinking_budget(effort) {
                body["generationConfig"] = json!({
                    "thinkingConfig": {
                        "thinkingBudget": budget,
                    }
                });
            }
            if !tools.is_empty() {
                body["tools"] = build_gemini_tools_json(tools);
            }
            body
        }
    }
}

fn summarize_tool_args(args: &Value) -> String {
    let raw = args.to_string();
    truncate_chars(&raw, MAX_TOOL_ARGS_CHARS)
}

fn build_auth_headers(vendor: ApiVendor, api_key: &str) -> Result<HeaderMap, String> {
    let mut headers = HeaderMap::new();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    let trimmed = api_key.trim();
    if trimmed.is_empty() {
        return Err(format!("missing API key for {}", vendor.display_name()));
    }
    match vendor {
        ApiVendor::OpenAi | ApiVendor::DeepSeek => {
            let val = HeaderValue::from_str(&format!("Bearer {trimmed}"))
                .map_err(|_| "API key contains invalid HTTP header characters".to_string())?;
            headers.insert(AUTHORIZATION, val);
        }
        ApiVendor::Anthropic => {
            let val = HeaderValue::from_str(trimmed)
                .map_err(|_| "API key contains invalid HTTP header characters".to_string())?;
            headers.insert("x-api-key", val);
            headers.insert(
                "anthropic-version",
                HeaderValue::from_static(ANTHROPIC_API_VERSION),
            );
        }
        ApiVendor::Gemini => {
            let val = HeaderValue::from_str(trimmed)
                .map_err(|_| "API key contains invalid HTTP header characters".to_string())?;
            headers.insert("x-goog-api-key", val);
        }
    }
    Ok(headers)
}

fn extract_error_detail(body: &str, api_key: &str) -> String {
    let parsed_msg = serde_json::from_str::<Value>(body).ok().and_then(|v| {
        v.get("error")
            .and_then(|e| e.get("message").or(Some(e)))
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| v.get("message").and_then(Value::as_str).map(str::to_string))
    });
    let raw = parsed_msg.unwrap_or_else(|| body.trim().to_string());
    let redacted = redact_secret(&raw, api_key);
    truncate_chars(&redacted, MAX_ERROR_BODY_CHARS)
}

/// Asks a direct API for its models. Only vendor, key, address and proxy of `cfg` matter.
pub async fn list_api_models(cfg: &ApiTurnConfig) -> Result<Vec<crate::models::ModelInfo>, String> {
    let key = cfg.api_key.trim();
    let clean = |e: &str| truncate_chars(&redact_secret(e, key), MAX_ERROR_BODY_CHARS);
    let time_limit = Duration::from_secs(TEST_CONNECTION_TIMEOUT_SECS);
    let client = build_http_client(time_limit, cfg.auto_system_proxy, &cfg.proxy_env_overrides);
    let client = client.map_err(|e| clean(&e))?;
    let headers = build_auth_headers(cfg.vendor, key).map_err(|e| clean(&e))?;
    let url = match cfg.vendor {
        ApiVendor::Gemini => format!("{}/models", normalize_base_url(cfg.vendor, &cfg.base_url)),
        _ => build_test_endpoint(cfg.vendor, &cfg.base_url, ""),
    };
    let query = match cfg.vendor {
        ApiVendor::Gemini => vec![("pageSize", "1000")],
        ApiVendor::Anthropic => vec![("limit", "1000")],
        _ => Vec::new(),
    };
    let answer = client.get(&url).query(&query).headers(headers).send().await;
    let answer = answer.map_err(|e| clean(&e.to_string()))?;
    let status = answer.status();
    let body = answer.text().await.map_err(|e| clean(&e.to_string()))?;
    if !status.is_success() {
        return Err(format!("HTTP {}: {}", status.as_u16(), extract_error_detail(&body, key)));
    }
    let models = serde_json::from_str(&body).map(|b| crate::models::api_models(&b)).unwrap_or_default();
    if models.is_empty() {
        return Err("the service named no models".to_string());
    }
    Ok(models)
}

pub async fn test_api_provider_connection(cfg: &ApiTurnConfig) -> ApiConnectionTestResult {
    let model = normalize_model(cfg.vendor, &cfg.model);
    let api_key = cfg.api_key.trim();
    if api_key.is_empty() {
        return ApiConnectionTestResult {
            ok: false,
            latency_ms: 0,
            message: format!("No API key configured for {}", cfg.vendor.display_name()),
            model,
        };
    }

    let client = match build_http_client(
        Duration::from_secs(TEST_CONNECTION_TIMEOUT_SECS),
        cfg.auto_system_proxy,
        &cfg.proxy_env_overrides,
    ) {
        Ok(c) => c,
        Err(e) => {
            return ApiConnectionTestResult {
                ok: false,
                latency_ms: 0,
                message: redact_secret(&e, api_key),
                model,
            };
        }
    };

    let headers = match build_auth_headers(cfg.vendor, api_key) {
        Ok(h) => h,
        Err(e) => {
            return ApiConnectionTestResult {
                ok: false,
                latency_ms: 0,
                message: redact_secret(&e, api_key),
                model,
            };
        }
    };

    let endpoint = build_test_endpoint(cfg.vendor, &cfg.base_url, &model);
    let started = Instant::now();
    let resp = match client.get(&endpoint).headers(headers).send().await {
        Ok(r) => r,
        Err(e) => {
            return ApiConnectionTestResult {
                ok: false,
                latency_ms: started.elapsed().as_millis() as u64,
                message: truncate_chars(&redact_secret(&e.to_string(), api_key), MAX_ERROR_BODY_CHARS),
                model,
            };
        }
    };
    let latency_ms = started.elapsed().as_millis() as u64;
    let status = resp.status();
    if status.is_success() {
        ApiConnectionTestResult {
            ok: true,
            latency_ms,
            message: format!(
                "{} reachable ({} ms)",
                cfg.vendor.display_name(),
                latency_ms
            ),
            model,
        }
    } else {
        let body = resp.text().await.unwrap_or_default();
        let detail = extract_error_detail(&body, api_key);
        let message = if detail.is_empty() {
            format!("HTTP {}", status.as_u16())
        } else {
            format!("HTTP {}: {}", status.as_u16(), detail)
        };
        ApiConnectionTestResult {
            ok: false,
            latency_ms,
            message,
            model,
        }
    }
}

struct DirectApiActorHandler {
    /// `None` while a request is in flight and after any response without usage.
    reported_tokens: Arc<Mutex<Option<u64>>>,
    context_size: Arc<Mutex<Option<ContextSize>>>,
    driver_instance_id: u64,
    events: Arc<Mutex<VecDeque<ActorEventEnvelope>>>,
    session_ref: Arc<Mutex<Option<SessionRef>>>,
    verbatim_assistant: Arc<Mutex<Option<String>>>,
    yielded_outcome: Arc<Mutex<Option<(ade_proto::AttemptId, ade_proto::DelegationGen)>>>,
    stopped: Arc<AtomicBool>,
    cancel_tx: Option<oneshot::Sender<()>>,
    queued_steers: Vec<(u64, String)>,
}

impl ActorHandler for DirectApiActorHandler {
    fn poll_domain_event(&mut self) -> Option<ActorEventEnvelope> {
        self.events.lock().ok()?.pop_front()
    }

    fn send_steer(&mut self, command_seq: u64, instruction: &str) -> Result<SteerOutcome, HarnessError> {
        self.queued_steers
            .push((command_seq, instruction.to_string()));
        Ok(SteerOutcome::QueuedForNextTurn { command_seq })
    }

    fn cancel_turn(&mut self) -> Result<(), HarnessError> {
        if let Some(tx) = self.cancel_tx.take() {
            let _ = tx.send(());
        }
        Ok(())
    }

    fn session_ref(&self) -> Option<SessionRef> {
        self.session_ref.lock().ok().and_then(|s| s.clone())
    }

    fn is_process_stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst)
    }

    fn reported_tokens(&self) -> Option<u64> {
        self.reported_tokens.lock().ok().and_then(|t| *t)
    }

    fn context_size(&self) -> Option<ContextSize> {
        *self.context_size.lock().ok()?
    }

    fn driver_instance_id(&self) -> u64 {
        self.driver_instance_id
    }

    fn verbatim_assistant_output(&self) -> Option<String> {
        self.verbatim_assistant.lock().ok().and_then(|v| v.clone())
    }

    fn turn_outcome(&self) -> TurnOutcome {
        match self.yielded_outcome.lock().ok().and_then(|y| *y) {
            Some((child_attempt_id, delegation_gen)) => TurnOutcome::Yielded {
                child_attempt_id,
                delegation_gen,
            },
            None => TurnOutcome::Completed,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct DirectApiDriver;

impl DirectApiDriver {
    pub fn new() -> Self {
        Self
    }

    pub fn start_api_turn(
        &self,
        spec: &TurnStartSpec,
        cfg: ApiTurnConfig,
    ) -> Result<Box<dyn ActorHandler>, HarnessError> {
        let api_key = cfg.api_key.trim().to_string();
        if api_key.is_empty() {
            return Err(HarnessError::Driver(format!(
                "missing API key for {} ({})",
                cfg.vendor.display_name(),
                cfg.vendor.primary_env_var()
            )));
        }
        let client = build_http_client(
            Duration::from_secs(DEFAULT_TURN_TIMEOUT_SECS),
            cfg.auto_system_proxy,
            &cfg.proxy_env_overrides,
        )
        .map_err(|e| HarnessError::Driver(redact_secret(&e, &api_key)))?;
        let headers = build_auth_headers(cfg.vendor, &api_key)
            .map_err(|e| HarnessError::Driver(redact_secret(&e, &api_key)))?;

        let model = normalize_model(cfg.vendor, &cfg.model);
        let effort = normalize_effort(&cfg.reasoning_effort).to_string();
        let endpoint = build_request_endpoint(cfg.vendor, &cfg.base_url, &model);
        let enable_tools = cfg.enable_tools;
        let max_tool_steps = if cfg.max_tool_steps == 0 {
            DEFAULT_MAX_TOOL_STEPS
        } else {
            cfg.max_tool_steps.min(HARD_MAX_TOOL_STEPS)
        };
        let mcp_servers = cfg.mcp_servers.clone();
        let system_prompt = cfg.system_prompt.clone();
        let initial_prompt = spec.prompt.clone();
        let tool_ctx = ToolExecutionContext {
            work_dir: spec.work_dir.clone(),
            role: spec.role,
            sandbox_tier: spec.sandbox_tier,
            kernel_port: spec.kernel_port,
            denied_read_paths: spec.denied_read_paths.clone(),
            readable_paths: cfg.readable_paths.clone(),
            auto_system_proxy: cfg.auto_system_proxy,
            proxy_env_overrides: cfg.proxy_env_overrides.clone(),
            kernel_bridge: cfg.kernel_bridge.clone(),
        };

        let driver_instance_id = cfg
            .driver_instance_id_override
            .unwrap_or_else(allocate_driver_instance_id);
        let events = Arc::new(Mutex::new(VecDeque::new()));
        let session_ref = Arc::new(Mutex::new(Some(SessionRef {
            harness: cfg.vendor.driver_id().to_string(),
            cli_version: model.clone(),
            session_id: format!(
                "{}:{}:{}",
                cfg.vendor.driver_id(),
                spec.attempt_id.0,
                spec.turn_id.0
            ),
            last_turn: spec.turn_id,
        })));
        let verbatim_assistant = Arc::new(Mutex::new(None));
        let yielded_outcome = Arc::new(Mutex::new(None));
        let stopped = Arc::new(AtomicBool::new(false));
        let (cancel_tx, mut cancel_rx) = oneshot::channel::<()>();

        let reported_tokens = Arc::new(Mutex::new(Some(0u64)));
        let tokens_bg = reported_tokens.clone();
        let context_size = Arc::new(Mutex::new(None));
        let context_bg = context_size.clone();
        let events_bg = events.clone();
        let verbatim_bg = verbatim_assistant.clone();
        let yielded_bg = yielded_outcome.clone();
        let stopped_bg = stopped.clone();
        let attempt_id = spec.attempt_id;
        let epoch = spec.epoch;
        let turn_id = spec.turn_id;
        let vendor = cfg.vendor;

        tokio::spawn(async move {
            let mut next_seq = 1u64;
            let tool_defs = if enable_tools {
                collect_turn_tools(
                    tool_ctx.role,
                    &mcp_servers,
                    tool_ctx.auto_system_proxy,
                    &tool_ctx.proxy_env_overrides,
                )
                .await
            } else {
                Vec::new()
            };

            push_envelope(
                &events_bg,
                attempt_id,
                epoch,
                turn_id,
                driver_instance_id,
                &mut next_seq,
                ActorEvent::ProgressUpdated {
                    summary: format!(
                        "[api] {} / {} (thinking={}, tools={})",
                        vendor.display_name(),
                        model,
                        effort,
                        tool_defs.len()
                    ),
                    percent: Some(5),
                },
            );

            let mut history: Vec<Value> = match vendor {
                ApiVendor::Gemini => vec![json!({
                    "role": "user",
                    "parts": [{ "text": initial_prompt }],
                })],
                _ => vec![json!({
                    "role": "user",
                    "content": initial_prompt,
                })],
            };

            let mut total_in_tokens = 0u64;
            let mut usage_complete = true;
            let mut total_out_tokens = 0u64;
            let mut total_tool_calls = 0usize;
            let mut final_reply = String::new();
            let max_iters = if enable_tools { max_tool_steps } else { 1 };

            'step_loop: for step in 0..max_iters {
                if let Ok(mut slot) = tokens_bg.lock() {
                    *slot = None;
                }
                let is_last_step = step + 1 == max_iters;
                let active_tools: &[ToolDefinition] = if enable_tools && !is_last_step {
                    &tool_defs
                } else {
                    &[]
                };
                if enable_tools && is_last_step && step > 0 {
                    match vendor {
                        ApiVendor::Gemini => history.push(json!({
                            "role": "user",
                            "parts": [{ "text": "You have reached the tool step limit. Summarize your findings and final answer now." }],
                        })),
                        _ => history.push(json!({
                            "role": "user",
                            "content": "You have reached the tool step limit. Summarize your findings and final answer now.",
                        })),
                    }
                }

                let payload = build_loop_payload(
                    vendor,
                    &model,
                    system_prompt.as_deref(),
                    &effort,
                    &history,
                    active_tools,
                );

                let req_fut = client
                    .post(&endpoint)
                    .headers(headers.clone())
                    .json(&payload)
                    .send();
                let resp = tokio::select! {
                    _ = &mut cancel_rx => {
                        stopped_bg.store(true, Ordering::SeqCst);
                        push_envelope(
                            &events_bg,
                            attempt_id,
                            epoch,
                            turn_id,
                            driver_instance_id,
                            &mut next_seq,
                            ActorEvent::TurnTerminated {
                                exit_code: None,
                                summary: "turn cancelled".to_string(),
                                candidate_branch: None,
                            },
                        );
                        return;
                    }
                    res = req_fut => res,
                };

                let resp = match resp {
                    Ok(r) => r,
                    Err(e) => {
                        stopped_bg.store(true, Ordering::SeqCst);
                        let msg = truncate_chars(
                            &redact_secret(&e.to_string(), &api_key),
                            MAX_ERROR_BODY_CHARS,
                        );
                        push_envelope(
                            &events_bg,
                            attempt_id,
                            epoch,
                            turn_id,
                            driver_instance_id,
                            &mut next_seq,
                            ActorEvent::TurnTerminated {
                                exit_code: Some(1),
                                summary: format!("[api] request failed: {msg}"),
                                candidate_branch: None,
                            },
                        );
                        return;
                    }
                };

                let status = resp.status();
                let retry_after_ms = parse_retry_after_ms(resp.headers());
                let body_text = tokio::select! {
                    _ = &mut cancel_rx => {
                        stopped_bg.store(true, Ordering::SeqCst);
                        push_envelope(
                            &events_bg,
                            attempt_id,
                            epoch,
                            turn_id,
                            driver_instance_id,
                            &mut next_seq,
                            ActorEvent::TurnTerminated {
                                exit_code: None,
                                summary: "turn cancelled".to_string(),
                                candidate_branch: None,
                            },
                        );
                        return;
                    }
                    res = resp.text() => res.unwrap_or_default(),
                };

                if status.as_u16() == 401 || status.as_u16() == 403 {
                    let detail = extract_error_detail(&body_text, &api_key);
                    let reason = format!(
                        "{} authentication failed (HTTP {}): {}",
                        vendor.display_name(),
                        status.as_u16(),
                        detail
                    );
                    push_envelope(
                        &events_bg,
                        attempt_id,
                        epoch,
                        turn_id,
                        driver_instance_id,
                        &mut next_seq,
                        ActorEvent::RateLimitedOrOffline {
                            reason: reason.clone(),
                            retry_after_ms: None,
                            auth_expired: true,
                        },
                    );
                    stopped_bg.store(true, Ordering::SeqCst);
                    push_envelope(
                        &events_bg,
                        attempt_id,
                        epoch,
                        turn_id,
                        driver_instance_id,
                        &mut next_seq,
                        ActorEvent::TurnTerminated {
                            exit_code: Some(1),
                            summary: reason,
                            candidate_branch: None,
                        },
                    );
                    return;
                }

                if status.as_u16() == 429 {
                    let detail = extract_error_detail(&body_text, &api_key);
                    let reason = format!(
                        "{} rate limited (HTTP 429): {}",
                        vendor.display_name(),
                        detail
                    );
                    push_envelope(
                        &events_bg,
                        attempt_id,
                        epoch,
                        turn_id,
                        driver_instance_id,
                        &mut next_seq,
                        ActorEvent::RateLimitedOrOffline {
                            reason: reason.clone(),
                            retry_after_ms,
                            auth_expired: false,
                        },
                    );
                    stopped_bg.store(true, Ordering::SeqCst);
                    push_envelope(
                        &events_bg,
                        attempt_id,
                        epoch,
                        turn_id,
                        driver_instance_id,
                        &mut next_seq,
                        ActorEvent::TurnTerminated {
                            exit_code: Some(1),
                            summary: reason,
                            candidate_branch: None,
                        },
                    );
                    return;
                }

                if !status.is_success() {
                    let detail = extract_error_detail(&body_text, &api_key);
                    stopped_bg.store(true, Ordering::SeqCst);
                    push_envelope(
                        &events_bg,
                        attempt_id,
                        epoch,
                        turn_id,
                        driver_instance_id,
                        &mut next_seq,
                        ActorEvent::TurnTerminated {
                            exit_code: Some(1),
                            summary: format!(
                                "{} API error (HTTP {}): {}",
                                vendor.display_name(),
                                status.as_u16(),
                                detail
                            ),
                            candidate_branch: None,
                        },
                    );
                    return;
                }

                let parsed_json: Value = match serde_json::from_str(&body_text) {
                    Ok(v) => v,
                    Err(e) => {
                        stopped_bg.store(true, Ordering::SeqCst);
                        push_envelope(
                            &events_bg,
                            attempt_id,
                            epoch,
                            turn_id,
                            driver_instance_id,
                            &mut next_seq,
                            ActorEvent::TurnTerminated {
                                exit_code: Some(1),
                                summary: format!(
                                    "{} invalid JSON response: {}",
                                    vendor.display_name(),
                                    truncate_chars(&redact_secret(&e.to_string(), &api_key), 160)
                                ),
                                candidate_branch: None,
                            },
                        );
                        return;
                    }
                };

                let (in_tok, out_tok) = parse_token_usage(vendor, &parsed_json);
                total_in_tokens = total_in_tokens.saturating_add(in_tok);
                total_out_tokens = total_out_tokens.saturating_add(out_tok);
                usage_complete &= in_tok > 0 || out_tok > 0;
                if let Ok(mut slot) = tokens_bg.lock() {
                    *slot = usage_complete.then(|| total_in_tokens.saturating_add(total_out_tokens));
                }
                if let Ok(mut slot) = context_bg.lock() {
                    let used = in_tok.saturating_add(out_tok);
                    *slot = (used > 0).then_some(ContextSize { used, window: None });
                }

                let parsed = match parse_api_response(vendor, &parsed_json) {
                    Ok(p) => p,
                    Err(e) => {
                        stopped_bg.store(true, Ordering::SeqCst);
                        push_envelope(
                            &events_bg,
                            attempt_id,
                            epoch,
                            turn_id,
                            driver_instance_id,
                            &mut next_seq,
                            ActorEvent::TurnTerminated {
                                exit_code: Some(1),
                                summary: format!("{} response parse error: {e}", vendor.display_name()),
                                candidate_branch: None,
                            },
                        );
                        return;
                    }
                };

                if let Some(thinking) = parsed.thinking {
                    let preview = truncate_chars(
                        &redact_secret(&thinking, &api_key),
                        MAX_THINKING_PREVIEW_CHARS,
                    );
                    push_envelope(
                        &events_bg,
                        attempt_id,
                        epoch,
                        turn_id,
                        driver_instance_id,
                        &mut next_seq,
                        ActorEvent::ProgressUpdated {
                            summary: format!("[thinking] {preview}"),
                            percent: Some((15 + (step * 70 / max_iters)).min(85) as u8),
                        },
                    );
                }

                let tool_calls = if !active_tools.is_empty() {
                    match vendor {
                        ApiVendor::OpenAi | ApiVendor::DeepSeek => {
                            parse_openai_tool_calls(&parsed_json)
                        }
                        ApiVendor::Anthropic => parse_anthropic_tool_calls(&parsed_json),
                        ApiVendor::Gemini => parse_gemini_tool_calls(&parsed_json),
                    }
                } else {
                    Vec::new()
                };

                if tool_calls.is_empty() {
                    final_reply = redact_secret(&parsed.text, &api_key);
                    break;
                }

                // Text that accompanies tool calls is part of the reply; surface it before the tools.
                let step_text = redact_secret(&parsed.text, &api_key);
                if !step_text.trim().is_empty() {
                    push_envelope(
                        &events_bg,
                        attempt_id,
                        epoch,
                        turn_id,
                        driver_instance_id,
                        &mut next_seq,
                        ActorEvent::ProgressUpdated {
                            summary: format!(
                                "[assistant] {}",
                                truncate_utf8_bytes(
                                    step_text.trim(),
                                    MAX_VERBATIM_ASSISTANT_BYTES
                                )
                            ),
                            percent: Some((15 + (step * 70 / max_iters)).min(85) as u8),
                        },
                    );
                }

                // Append assistant tool-call message to history in vendor-native shape.
                match vendor {
                    ApiVendor::OpenAi | ApiVendor::DeepSeek => {
                        if let Some(msg) = parsed_json
                            .pointer("/choices/0/message")
                            .cloned()
                        {
                            history.push(msg);
                        }
                    }
                    ApiVendor::Anthropic => {
                        if let Some(content) = parsed_json.get("content").cloned() {
                            history.push(json!({
                                "role": "assistant",
                                "content": content,
                            }));
                        }
                    }
                    ApiVendor::Gemini => {
                        if let Some(content) = parsed_json
                            .pointer("/candidates/0/content")
                            .cloned()
                        {
                            history.push(content);
                        }
                    }
                }

                let mut anthropic_results = Vec::new();
                let mut gemini_parts = Vec::new();
                for call in tool_calls {
                    total_tool_calls += 1;
                    push_envelope(
                        &events_bg,
                        attempt_id,
                        epoch,
                        turn_id,
                        driver_instance_id,
                        &mut next_seq,
                        ActorEvent::ProgressUpdated {
                            summary: format!(
                                "[tool] {}({})",
                                call.name,
                                summarize_tool_args(&call.arguments)
                            ),
                            percent: Some((20 + (step * 70 / max_iters)).min(90) as u8),
                        },
                    );
                    let (output, did_yield) =
                        execute_tool_call_with_outcome(&tool_ctx, active_tools, &call).await;
                    if let Some((child_id, deleg_gen)) = did_yield {
                        if let Ok(mut slot) = yielded_bg.lock() {
                            *slot = Some((child_id, deleg_gen));
                        }
                        push_envelope(
                            &events_bg,
                            attempt_id,
                            epoch,
                            turn_id,
                            driver_instance_id,
                            &mut next_seq,
                            ActorEvent::ProgressUpdated {
                                summary: format!(
                                    "[spawn_worker] yielded turn to child worker #{}",
                                    child_id.0
                                ),
                                percent: Some(90),
                            },
                        );
                        break 'step_loop;
                    }
                    let safe_output = redact_secret(&output, &api_key);
                    match vendor {
                        ApiVendor::OpenAi | ApiVendor::DeepSeek => {
                            history.push(json!({
                                "role": "tool",
                                "tool_call_id": call.id,
                                "content": safe_output,
                            }));
                        }
                        ApiVendor::Anthropic => {
                            anthropic_results.push(json!({
                                "type": "tool_result",
                                "tool_use_id": call.id,
                                "content": safe_output,
                            }));
                        }
                        ApiVendor::Gemini => {
                            gemini_parts.push(json!({
                                "functionResponse": {
                                    "name": call.name,
                                    "response": { "result": safe_output }
                                }
                            }));
                        }
                    }
                }
                if vendor == ApiVendor::Anthropic && !anthropic_results.is_empty() {
                    history.push(json!({
                        "role": "user",
                        "content": anthropic_results,
                    }));
                } else if vendor == ApiVendor::Gemini && !gemini_parts.is_empty() {
                    history.push(json!({
                        "role": "user",
                        "parts": gemini_parts,
                    }));
                }
            }

            let bounded_reply = truncate_utf8_bytes(&final_reply, MAX_VERBATIM_ASSISTANT_BYTES);
            if let Ok(mut slot) = verbatim_bg.lock() {
                *slot = Some(bounded_reply.clone());
            }
            if !bounded_reply.trim().is_empty() {
                push_envelope(
                    &events_bg,
                    attempt_id,
                    epoch,
                    turn_id,
                    driver_instance_id,
                    &mut next_seq,
                    ActorEvent::ProgressUpdated {
                        summary: format!("[assistant] {bounded_reply}"),
                        percent: Some(95),
                    },
                );
            }

            let usage_suffix = if total_in_tokens > 0 || total_out_tokens > 0 || total_tool_calls > 0 {
                format!(" (in={total_in_tokens}, out={total_out_tokens}, tools={total_tool_calls})")
            } else {
                String::new()
            };
            stopped_bg.store(true, Ordering::SeqCst);
            push_envelope(
                &events_bg,
                attempt_id,
                epoch,
                turn_id,
                driver_instance_id,
                &mut next_seq,
                ActorEvent::TurnTerminated {
                    exit_code: Some(0),
                    summary: if bounded_reply.trim().is_empty() {
                        format!("{} turn completed{usage_suffix}", vendor.display_name())
                    } else {
                        format!("{bounded_reply}{usage_suffix}")
                    },
                    candidate_branch: None,
                },
            );
        });

        Ok(Box::new(DirectApiActorHandler {
            reported_tokens,
            context_size,
            driver_instance_id,
            events,
            session_ref,
            verbatim_assistant,
            yielded_outcome,
            stopped,
            cancel_tx: Some(cancel_tx),
            queued_steers: Vec::new(),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vendor_ids_and_defaults_map_cleanly() {
        assert_eq!(ApiVendor::from_driver_id("openai_api"), Some(ApiVendor::OpenAi));
        assert_eq!(
            ApiVendor::from_driver_id("anthropic_api"),
            Some(ApiVendor::Anthropic)
        );
        assert_eq!(ApiVendor::from_driver_id("gemini_api"), Some(ApiVendor::Gemini));
        assert_eq!(
            ApiVendor::from_driver_id("deepseek_api"),
            Some(ApiVendor::DeepSeek)
        );
        assert_eq!(ApiVendor::from_driver_id("claude"), None);
        assert_eq!(ApiVendor::from_vendor_key("gemini"), Some(ApiVendor::Gemini));
        assert_eq!(ApiVendor::OpenAi.primary_env_var(), "OPENAI_API_KEY");
        assert_eq!(ApiVendor::Anthropic.primary_env_var(), "ANTHROPIC_API_KEY");
        assert_eq!(ApiVendor::Gemini.primary_env_var(), "GEMINI_API_KEY");
        assert_eq!(ApiVendor::DeepSeek.primary_env_var(), "DEEPSEEK_API_KEY");
    }

    #[test]
    fn reasoning_budgets_match_for_plain_and_tool_loop_requests() {
        let payloads = |vendor, model: &str, effort: &str| {
            [
                build_request_payload(vendor, model, "hello", None, effort),
                build_loop_payload(vendor, model, None, normalize_effort(effort), &[], &[]),
            ]
        };
        for model in ["gpt-6.3-astra", "gpt-6", "custom-astra"] {
            for body in payloads(ApiVendor::OpenAi, model, "xhigh") {
                assert_eq!(body["reasoning_effort"], "xhigh");
            }
        }
        for body in payloads(ApiVendor::OpenAi, "gpt-4.1", "xhigh") {
            assert!(body.get("reasoning_effort").is_none());
        }
        for (effort, budget) in [("low", 2048), ("high", 16384), ("xhigh", 32768)] {
            for body in payloads(ApiVendor::Anthropic, "claude-opus-5-6", effort) {
                assert_eq!(body["thinking"]["budget_tokens"], budget);
                assert_eq!(body["max_tokens"], budget + 8192);
            }
        }
        for body in payloads(ApiVendor::Gemini, "gemini-2.5-pro", "xhigh") {
            assert_eq!(body["generationConfig"]["thinkingConfig"]["thinkingBudget"], 32768);
        }
    }

    #[test]
    fn request_payloads_map_reasoning_and_thinking_per_vendor() {
        let openai = build_request_payload(
            ApiVendor::OpenAi,
            "gpt-5.4",
            "hello",
            Some("be brief"),
            "high",
        );
        assert_eq!(openai["reasoning_effort"], "high");
        assert_eq!(openai["messages"][0]["role"], "system");
        assert_eq!(openai["messages"][1]["content"], "hello");

        let openai_non_reasoning = build_request_payload(
            ApiVendor::OpenAi,
            "gpt-4.1",
            "hello",
            None,
            "high",
        );
        assert!(openai_non_reasoning.get("reasoning_effort").is_none());

        let anthropic = build_request_payload(
            ApiVendor::Anthropic,
            "claude-sonnet-4-6",
            "hello",
            Some("sys"),
            "medium",
        );
        assert_eq!(anthropic["thinking"]["type"], "enabled");
        assert_eq!(anthropic["thinking"]["budget_tokens"], 8192);
        assert_eq!(anthropic["max_tokens"], 16384);
        assert_eq!(anthropic["system"], "sys");

        let anthropic_off = build_request_payload(
            ApiVendor::Anthropic,
            "claude-sonnet-4-6",
            "hello",
            None,
            "off",
        );
        assert!(anthropic_off.get("thinking").is_none());
        assert_eq!(anthropic_off["max_tokens"], 8192);

        let gemini = build_request_payload(
            ApiVendor::Gemini,
            "gemini-2.5-pro",
            "hello",
            Some("sys"),
            "high",
        );
        assert_eq!(gemini["generationConfig"]["thinkingConfig"]["thinkingBudget"], 24576);
        assert_eq!(gemini["systemInstruction"]["parts"][0]["text"], "sys");

        let deepseek = build_request_payload(
            ApiVendor::DeepSeek,
            "deepseek-flash",
            "hello",
            Some("sys"),
            "high",
        );
        assert_eq!(deepseek["model"], "deepseek-flash");
        assert_eq!(deepseek["messages"][0]["content"], "sys");
    }

    #[test]
    fn response_parsers_separate_thinking_and_text() {
        let anthropic_json = json!({
            "content": [
                { "type": "thinking", "thinking": "step 1" },
                { "type": "text", "text": "final answer" }
            ]
        });
        let parsed = parse_api_response(ApiVendor::Anthropic, &anthropic_json).unwrap();
        assert_eq!(parsed.thinking.as_deref(), Some("step 1"));
        assert_eq!(parsed.text, "final answer");

        let gemini_json = json!({
            "candidates": [{
                "content": {
                    "parts": [
                        { "text": "internal thought", "thought": true },
                        { "text": "visible reply" }
                    ]
                }
            }]
        });
        let parsed = parse_api_response(ApiVendor::Gemini, &gemini_json).unwrap();
        assert_eq!(parsed.thinking.as_deref(), Some("internal thought"));
        assert_eq!(parsed.text, "visible reply");

        let deepseek_json = json!({
            "choices": [{
                "message": {
                    "role": "assistant",
                    "reasoning_content": "chain of thought",
                    "content": "done"
                }
            }]
        });
        let parsed = parse_api_response(ApiVendor::DeepSeek, &deepseek_json).unwrap();
        assert_eq!(parsed.thinking.as_deref(), Some("chain of thought"));
        assert_eq!(parsed.text, "done");
    }

    #[test]
    fn redaction_strips_api_key_everywhere() {
        let key = "sk-secret-1234567890";
        let raw = format!("error authenticating with {key} on server");
        let redacted = redact_secret(&raw, key);
        assert!(!redacted.contains(key));
        assert!(redacted.contains("[REDACTED]"));

        let endpoint = build_request_endpoint(
            ApiVendor::Gemini,
            "https://generativelanguage.googleapis.com/v1beta/",
            "gemini-2.5-pro",
        );
        assert_eq!(
            endpoint,
            "https://generativelanguage.googleapis.com/v1beta/models/gemini-2.5-pro:generateContent"
        );
        assert!(!endpoint.contains("key="));
    }

    #[test]
    fn tool_call_and_usage_parsers_cover_all_vendors() {
        let oa = json!({
            "choices": [{
                "message": {
                    "role": "assistant",
                    "tool_calls": [{
                        "id": "call_1",
                        "type": "function",
                        "function": { "name": "read_file", "arguments": "{\"path\":\"README.md\"}" }
                    }]
                }
            }],
            "usage": { "prompt_tokens": 120, "completion_tokens": 45 }
        });
        let oa_calls = parse_openai_tool_calls(&oa);
        assert_eq!(oa_calls.len(), 1);
        assert_eq!(oa_calls[0].name, "read_file");
        assert_eq!(oa_calls[0].arguments["path"], "README.md");
        assert_eq!(parse_token_usage(ApiVendor::OpenAi, &oa), (120, 45));

        let ant = json!({
            "content": [{
                "type": "tool_use",
                "id": "toolu_1",
                "name": "list_files",
                "input": { "path": "src" }
            }],
            "usage": { "input_tokens": 200, "output_tokens": 30 }
        });
        let ant_calls = parse_anthropic_tool_calls(&ant);
        assert_eq!(ant_calls.len(), 1);
        assert_eq!(ant_calls[0].name, "list_files");
        assert_eq!(ant_calls[0].arguments["path"], "src");
        assert_eq!(parse_token_usage(ApiVendor::Anthropic, &ant), (200, 30));

        let gem = json!({
            "candidates": [{
                "content": {
                    "parts": [{
                        "functionCall": { "name": "search_text", "args": { "query": "tomo" } }
                    }]
                }
            }],
            "usageMetadata": { "promptTokenCount": 80, "candidatesTokenCount": 15 }
        });
        let gem_calls = parse_gemini_tool_calls(&gem);
        assert_eq!(gem_calls.len(), 1);
        assert_eq!(gem_calls[0].name, "search_text");
        assert_eq!(gem_calls[0].arguments["query"], "tomo");
        assert_eq!(parse_token_usage(ApiVendor::Gemini, &gem), (80, 15));
    }
}
