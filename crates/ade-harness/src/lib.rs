pub mod api_driver;
pub mod driver;
pub mod filter;
pub mod sandbox;
pub mod supervisor;
pub mod trackers;

pub use api_driver::{
    test_api_provider_connection, ApiConnectionTestResult, ApiTurnConfig, ApiVendor,
    DirectApiDriver,
};
pub use trackers::{
    fetch_github_issues, fetch_linear_issues, test_github_connection, test_linear_connection,
    ExternalIssue, TrackerProvider, TrackerTestResult,
};
pub use driver::{
    build_claude_args, build_claude_args_with_tier, build_codex_args, build_cursor_args,
    build_gemini_args, build_opencode_args, build_pi_args, detect_installed_clis,
    parse_claude_stream_json_events, parse_claude_stream_json_line,
    parse_claude_stream_json_line_with_session, parse_codex_json_line,
    parse_generic_harness_json_line, ActorHandler, ClaudeCodeDriver, CodexDriver, CursorDriver,
    DriverRole, GeminiDriver, HarnessDriver, MockScriptedDriver, OpenCodeDriver, PiDriver,
    SteerOutcome, TurnStartSpec,
};
pub use filter::{EnvelopeFilter, EnvelopeRejectReason};
#[cfg(target_os = "macos")]
pub use sandbox::MacOsSeatbeltSandbox;
pub use sandbox::{
    auto_select_sandbox, describe_effective_proxy, detect_system_proxy_env,
    parse_scutil_proxy_output, select_sandbox_strict, CommandSpec,
    ContainerOrRemoteProvider, HarnessError, LinuxLightweightProvider, LocalTrustedSandbox,
    PreparedCommand, SandboxProvider, WindowsLightweightProvider,
};
pub use supervisor::{
    detect_installed_editors, launch_external_editor, parse_editor_spec, DetectedEditor,
    ParsedEditor, ProcessIdentity, SupervisedProcess,
};
