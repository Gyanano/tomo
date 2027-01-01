mod acp;
pub mod api_driver;
pub mod api_tools;
pub mod driver;
mod engines;
pub mod filter;
mod limit;
pub mod mcp_hub;
mod models;
pub mod sandbox;
pub mod supervisor;
pub mod trackers;

pub use api_tools::{bridge_tool_specs, run_workspace_command, KernelToolBridge, TurnOutcome, BRIDGE_TOOLS};
pub use models::{list_cli_models, ModelInfo, ModelQuery};
pub use api_driver::{
    build_http_client, list_api_models, test_api_provider_connection, ApiConnectionTestResult, ApiTurnConfig, ApiVendor,
    DirectApiDriver,
};
pub use mcp_hub::{
    asks_to_sign_in, build_mcp_config_json, call_mcp_tool, is_secret_env_key, probe_mcp_server,
    validate_mcp_server_spec, write_mcp_config_json, McpProbeResult, McpServerSpec, McpToolInfo, TEAM_SERVER_ID,
    McpTransport,
};
pub use trackers::{
    fetch_github_issues, fetch_linear_issues, test_github_connection, test_linear_connection,
    ExternalIssue, TrackerProvider, TrackerTestResult,
};
pub use engines::{acp_engine, acp_engines, takes_mcp_servers, AcpEngine};
pub use driver::{
    ContextSize, CLAUDE_CONTEXT_PROMPT,
    allocate_driver_instance_id, build_agy_args, build_claude_args, build_claude_args_with_tier, build_codex_args,
    build_opencode_args, build_pi_args, detect_installed_cli_paths, detect_installed_clis,
    parse_claude_stream_json_events, parse_claude_stream_json_line,
    parse_claude_stream_json_line_with_session, parse_codex_json_line,
    parse_generic_harness_json_line, ActorHandler, AgyDriver, ClaudeCodeDriver, CodexDriver,
    DriverRole, GenericStreamParser, HarnessDriver, MockScriptedDriver, OpenCodeDriver, PiDriver,
    start_cli_turn, SteerOutcome, TurnStartSpec,
};
pub use limit::{is_quota_error, is_quota_notice, reset_after_ms};
pub use filter::{EnvelopeFilter, EnvelopeRejectReason};
#[cfg(target_os = "macos")]
pub use sandbox::MacOsSeatbeltSandbox;
pub use sandbox::{
    auto_select_sandbox, describe_effective_proxy, detect_system_proxy_env, effective_tool_path,
    effective_verify_path, find_on_effective_tool_path, find_on_effective_verify_path,
    parse_scutil_proxy_output, remove_scratch_dir, seatbelt_can_apply, select_sandbox_strict, CommandSpec,
    ContainerOrRemoteProvider, HarnessError, LinuxLightweightProvider, LocalTrustedSandbox,
    PreparedCommand, SandboxProvider, WindowsLightweightProvider,
};
pub use supervisor::{
    detect_installed_editors, launch_external_editor, parse_editor_spec, DetectedEditor,
    ParsedEditor, ProcessIdentity, SupervisedProcess,
};
