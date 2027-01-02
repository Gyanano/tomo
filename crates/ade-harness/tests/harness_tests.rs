use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use ade_harness::{
    auto_select_sandbox, build_claude_args, build_claude_args_with_tier, build_codex_args,
    detect_installed_clis, detect_installed_editors, launch_external_editor,
    parse_claude_stream_json_events, parse_claude_stream_json_line,
    parse_claude_stream_json_line_with_session, parse_codex_json_line, parse_editor_spec,
    parse_scutil_proxy_output, select_sandbox_strict, ActorHandler, ClaudeCodeDriver, CodexDriver,
    CommandSpec, DetectedEditor, DriverRole, EnvelopeFilter, EnvelopeRejectReason,
    LocalTrustedSandbox, ParsedEditor, SupervisedProcess, TurnStartSpec,
};
use ade_proto::{
    ActorEvent, ActorEventEnvelope, AttemptEpoch, AttemptId, IsolationCapabilities, ProcessState,
    SandboxTier, TurnId,
};
use tempfile::TempDir;

static ENV_TEST_LOCK: Mutex<()> = Mutex::new(());

struct EnvGuard {
    _lock: MutexGuard<'static, ()>,
    saved: Vec<(String, Option<String>)>,
}

impl EnvGuard {
    fn new(overrides: &[(&str, Option<&str>)]) -> Self {
        let lock = ENV_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut saved = Vec::with_capacity(overrides.len());
        for (k, v) in overrides {
            saved.push(((*k).to_string(), std::env::var(k).ok()));
            match v {
                Some(val) => std::env::set_var(k, val),
                None => std::env::remove_var(k),
            }
        }
        Self { _lock: lock, saved }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        for (k, prev) in self.saved.drain(..) {
            match prev {
                Some(val) => std::env::set_var(&k, val),
                None => std::env::remove_var(&k),
            }
        }
    }
}

fn require_seatbelt_or_skip_nested(test_name: &str) -> bool {
    #[cfg(target_os = "macos")]
    {
        if ade_harness::seatbelt_can_apply() {
            return true;
        }
        if std::env::var("TOMO_VERIFY_SANDBOXED").as_deref() == Ok("1") {
            eprintln!("SKIPPED(nested-seatbelt): {test_name}");
            return false;
        }
        panic!(
            "{test_name}: sandbox-exec cannot apply a Seatbelt profile outside TOMO_VERIFY_SANDBOXED=1"
        );
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = test_name;
        false
    }
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn macos_seatbelt_enforces_all_5_isolation_boundaries() {
    if !require_seatbelt_or_skip_nested("macos_seatbelt_enforces_all_5_isolation_boundaries") {
        return;
    }
    use ade_harness::{MacOsSeatbeltSandbox, SandboxProvider};
    use std::fs;
    use tokio::net::TcpListener;

    let tmp = TempDir::new().unwrap();
    let work_dir = tmp.path().join("work");
    fs::create_dir_all(&work_dir).unwrap();
    let secret = tmp.path().join("secret.txt");
    fs::write(&secret, "TOP_SECRET_DATA").unwrap();
    let outside = tmp.path().join("outside.txt");

    let sb = MacOsSeatbeltSandbox;
    assert!(sb.is_available());

    // 1..4: write inside allowed, read secret denied, write outside denied, egress denied
    let spec_no_net = CommandSpec {
        program: "/bin/sh".to_string(),
        args: vec![
            "-c".to_string(),
            format!("echo ok > '{}'", work_dir.join("ok.txt").display()),
        ],
        cwd: work_dir.clone(),
        env_allowlist: BTreeMap::new(),
        network_allowed: false,
        writable_paths: vec![],
        denied_read_paths: vec![secret.clone()],
        kernel_port: None,
        read_only_cwd: false,
        read_only_paths: vec![],
        auto_system_proxy: false,
        proxy_env_overrides: BTreeMap::new(),
    };
    let mut p_ok = SupervisedProcess::spawn(&sb.prepare(&spec_no_net).unwrap()).unwrap();
    assert_eq!(p_ok.wait_with_timeout(Duration::from_secs(5)).await.unwrap().unwrap().code(), Some(0));

    let spec_read_secret = CommandSpec {
        program: "/bin/cat".to_string(),
        args: vec![secret.to_string_lossy().to_string()],
        ..spec_no_net.clone()
    };
    let mut p_sec = SupervisedProcess::spawn(&sb.prepare(&spec_read_secret).unwrap()).unwrap();
    assert_ne!(p_sec.wait_with_timeout(Duration::from_secs(5)).await.unwrap().unwrap().code(), Some(0));

    let spec_write_out = CommandSpec {
        program: "/bin/sh".to_string(),
        args: vec!["-c".to_string(), format!("echo bad > '{}'", outside.display())],
        ..spec_no_net.clone()
    };
    let mut p_out = SupervisedProcess::spawn(&sb.prepare(&spec_write_out).unwrap()).unwrap();
    assert_ne!(p_out.wait_with_timeout(Duration::from_secs(5)).await.unwrap().unwrap().code(), Some(0));
    assert!(!outside.exists());

    let spec_egress = CommandSpec {
        program: "/usr/bin/curl".to_string(),
        args: vec!["--max-time".to_string(), "2".to_string(), "-s".to_string(), "https://example.com".to_string()],
        ..spec_no_net.clone()
    };
    let mut p_net = SupervisedProcess::spawn(&sb.prepare(&spec_egress).unwrap()).unwrap();
    assert_ne!(p_net.wait_with_timeout(Duration::from_secs(5)).await.unwrap().unwrap().code(), Some(0));

    // 4b: Host macOS TMPDIR (/var/folders/.../T/) is not in writable_paths for offline verify;
    // MacOsSeatbeltSandbox::prepare must pin TMPDIR below /private/tmp so mktemp / os.tmpdir() succeeds.
    {
        let mut allowlist_host_tmp = BTreeMap::new();
        allowlist_host_tmp.insert(
            "TMPDIR".to_string(),
            "/var/folders/xx/unwritable_host_tmp/T/".to_string(),
        );
        let spec_tmpdir = CommandSpec {
            program: "/bin/sh".to_string(),
            args: vec![
                "-c".to_string(),
                r#"f=$(mktemp "$TMPDIR/ade_seatbelt_tmp.XXXXXX") && echo ok > "$f" && rm -f "$f""#.to_string(),
            ],
            env_allowlist: allowlist_host_tmp,
            ..spec_no_net.clone()
        };
        let prepared_tmp = sb.prepare(&spec_tmpdir).unwrap();
        assert!(
            prepared_tmp.env["TMPDIR"].starts_with("/private/tmp/tomo-ws-"),
            "each workspace gets a temp folder of its own"
        );
        let mut p_tmp = SupervisedProcess::spawn(&prepared_tmp).unwrap();
        assert_eq!(
            p_tmp.wait_with_timeout(Duration::from_secs(5)).await.unwrap().unwrap().code(),
            Some(0),
            "writing inside $TMPDIR under Seatbelt failed"
        );
    }

    // 5: kernel_port loopback connection MUST be denied even when network_allowed = true,
    // WITH MANDATORY positive controls verifying valid SBPL syntax (never exit code 65!)
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let kernel_port = listener.local_addr().unwrap().port();
    let control_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let control_port = control_listener.local_addr().unwrap().port();

    let spec_kport_base = CommandSpec {
        program: "/bin/echo".to_string(),
        args: vec!["HELLO_OK".to_string()],
        cwd: work_dir,
        env_allowlist: BTreeMap::new(),
        network_allowed: true,
        writable_paths: vec![],
        denied_read_paths: vec![],
        kernel_port: Some(kernel_port),
        read_only_cwd: false,
        read_only_paths: vec![],
        auto_system_proxy: true,
        proxy_env_overrides: BTreeMap::new(),
    };

    // Positive control A: `/bin/echo HELLO_OK` exits 0 with zero sandbox-exec error
    let mut p_echo = SupervisedProcess::spawn(&sb.prepare(&spec_kport_base).unwrap()).unwrap();
    let echo_stderr = p_echo.take_stderr();
    let echo_status = p_echo.wait_with_timeout(Duration::from_secs(5)).await.unwrap().unwrap();
    let mut said = String::new();
    if let Some(mut err) = echo_stderr {
        use tokio::io::AsyncReadExt;
        let _ = err.read_to_string(&mut said).await;
    }
    assert_eq!(echo_status.code(), Some(0), "SBPL profile failed syntax check: {said}");
    assert!(!said.contains("sandbox-exec:"), "unexpected sandbox-exec stderr: {said}");

    // Positive control B: writing to /dev/null succeeds inside Seatbelt
    let spec_devnull = CommandSpec {
        program: "/bin/sh".to_string(),
        args: vec!["-c".to_string(), "echo ok > /dev/null".to_string()],
        ..spec_kport_base.clone()
    };
    let mut p_dn = SupervisedProcess::spawn(&sb.prepare(&spec_devnull).unwrap()).unwrap();
    assert_eq!(p_dn.wait_with_timeout(Duration::from_secs(5)).await.unwrap().unwrap().code(), Some(0));

    // Positive control C: connecting to an unrelated loopback control port succeeds
    let spec_ctrl = CommandSpec {
        program: "/usr/bin/nc".to_string(),
        args: vec!["-z".to_string(), "-w".to_string(), "1".to_string(), "127.0.0.1".to_string(), control_port.to_string()],
        ..spec_kport_base.clone()
    };
    let mut p_ctrl = SupervisedProcess::spawn(&sb.prepare(&spec_ctrl).unwrap()).unwrap();
    assert_eq!(p_ctrl.wait_with_timeout(Duration::from_secs(5)).await.unwrap().unwrap().code(), Some(0), "control loopback port should remain reachable");

    // Negative checks: BOTH 127.0.0.1:<kernel_port> and localhost:<kernel_port> are denied cleanly (not exit 65)
    for host in ["127.0.0.1", "localhost"] {
        let spec_kport = CommandSpec {
            program: "/usr/bin/nc".to_string(),
            args: vec!["-z".to_string(), "-w".to_string(), "1".to_string(), host.to_string(), kernel_port.to_string()],
            ..spec_kport_base.clone()
        };
        let mut p_kp = SupervisedProcess::spawn(&sb.prepare(&spec_kport).unwrap()).unwrap();
        let kp_stderr = p_kp.take_stderr();
        let kp_status = p_kp.wait_with_timeout(Duration::from_secs(5)).await.unwrap().unwrap();
        assert_ne!(kp_status.code(), Some(0), "sandbox allowed connection to {host}:{kernel_port}!");
        if let Some(mut err) = kp_stderr {
            use tokio::io::AsyncReadExt;
            let mut s = String::new();
            let _ = err.read_to_string(&mut s).await;
            assert!(!s.contains("sandbox-exec:"), "sandbox-exec syntax error instead of deny: {s}");
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn supervised_process_tree_kills_child_and_grandchild() {
    let tmp = TempDir::new().unwrap();
    let sb = auto_select_sandbox(SandboxTier::LocalTrusted);
    let pid_file = tmp.path().join("grandchild.pid");
    let spec = CommandSpec {
        program: "/bin/sh".to_string(),
        args: vec![
            "-c".to_string(),
            format!("sleep 60 & echo $! > '{}' && wait", pid_file.display()),
        ],
        cwd: tmp.path().to_path_buf(),
        env_allowlist: BTreeMap::new(),
        network_allowed: false,
        writable_paths: vec![tmp.path().to_path_buf()],
        denied_read_paths: vec![],
        kernel_port: None,
        read_only_cwd: false,
        read_only_paths: vec![],
        auto_system_proxy: false,
        proxy_env_overrides: BTreeMap::new(),
    };
    let mut proc = SupervisedProcess::spawn(&sb.prepare(&spec).unwrap()).unwrap();
    // The file is there a moment before the PID is in it.
    let mut found = None;
    for _ in 0..250 {
        found = std::fs::read_to_string(&pid_file).ok().and_then(|text| text.trim().parse::<i32>().ok());
        if found.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let gc_pid = found.expect("the grandchild starts");
    let state = proc.terminate_and_confirm(Duration::from_millis(200)).await;
    assert_eq!(state, ProcessState::Stopped);

    // Confirm grandchild is truly dead (allow brief macOS kernel async reap window).
    use nix::sys::signal::kill;
    use nix::unistd::Pid;
    let mut dead = false;
    for _ in 0..25 {
        if kill(Pid::from_raw(gc_pid), None).is_err() {
            dead = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(dead, "grandchild pid {gc_pid} survived!");
}

#[test]
fn envelope_filter_rejects_stale_epoch_turn_driver_and_duplicate_seq() {
    let mut f = EnvelopeFilter::new(AttemptId(1), AttemptEpoch(2), TurnId(3), 10);
    let mk = |aid, ep, turn, drv, seq| ActorEventEnvelope {
        attempt_id: AttemptId(aid),
        attempt_epoch: AttemptEpoch(ep),
        turn_id: TurnId(turn),
        driver_instance_id: drv,
        source_seq: seq,
        caused_by_command: None,
        applied_command_seq: None,
        payload: ActorEvent::ProgressUpdated {
            summary: "ok".to_string(),
            percent: None,
        },
    };
    assert_eq!(f.accept(&mk(1, 2, 3, 10, 1)), Ok(()));
    assert!(matches!(f.accept(&mk(1, 2, 3, 10, 1)), Err(EnvelopeRejectReason::NonMonotonicSeq { .. })));
    assert!(matches!(f.accept(&mk(1, 1, 3, 10, 2)), Err(EnvelopeRejectReason::EpochMismatch { .. })));
    assert!(matches!(f.accept(&mk(1, 2, 2, 10, 2)), Err(EnvelopeRejectReason::TurnMismatch { .. })));
    assert!(matches!(f.accept(&mk(1, 2, 3, 9, 2)), Err(EnvelopeRejectReason::DriverInstanceMismatch { .. })));
    assert_eq!(f.accept(&mk(1, 2, 3, 10, 2)), Ok(()));
}

#[test]
fn claude_stream_json_parser_classifies_rate_limit_and_auth() {
    let rl = parse_claude_stream_json_line(r#"{"type":"result","is_error":true,"result":"HTTP 429 rate limit exceeded"}"#).unwrap();
    assert!(matches!(rl, ActorEvent::RateLimitedOrOffline { auth_expired: false, .. }));

    let auth = parse_claude_stream_json_line(r#"{"type":"result","is_error":true,"result":"HTTP 401 unauthorized auth expired"}"#).unwrap();
    assert!(matches!(auth, ActorEvent::RateLimitedOrOffline { auth_expired: true, .. }));

    let done = parse_claude_stream_json_line(r#"{"type":"result","is_error":false,"result":"completed"}"#).unwrap();
    assert!(matches!(done, ActorEvent::TurnTerminated { exit_code: Some(0), .. }));
}

#[cfg(unix)]
fn write_executable_shim(path: &std::path::Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, body).unwrap();
    let mut perms = std::fs::metadata(path).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(path, perms).unwrap();
}

async fn collect_until_terminated(
    handler: &mut Box<dyn ActorHandler>,
    filter: &mut EnvelopeFilter,
) -> Vec<ActorEvent> {
    let mut out = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        while let Some(env) = handler.poll_domain_event() {
            assert_eq!(filter.accept(&env), Ok(()));
            let is_done = matches!(env.payload, ActorEvent::TurnTerminated { .. });
            out.push(env.payload);
            if is_done {
                return out;
            }
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for TurnTerminated; collected: {out:?}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn state_dir_denied_read_and_write_in_seatbelt() {
    if !require_seatbelt_or_skip_nested("state_dir_denied_read_and_write_in_seatbelt") {
        return;
    }
    use ade_harness::{MacOsSeatbeltSandbox, SandboxProvider};
    use std::fs;

    let tmp = TempDir::new().unwrap();
    let work_dir = tmp.path().join("work");
    let state_dir = tmp.path().join("state");
    let private_integ = state_dir.join("private-integration");
    fs::create_dir_all(&work_dir).unwrap();
    fs::create_dir_all(&private_integ).unwrap();

    let kernel_db = state_dir.join("tomo-kernel.db");
    fs::write(&kernel_db, "KERNEL_DB_MAGIC").unwrap();
    let integ_head = private_integ.join("HEAD");
    fs::write(&integ_head, "ref: refs/heads/main\n").unwrap();

    let sb = MacOsSeatbeltSandbox;
    assert!(sb.is_available());

    let base_spec = CommandSpec {
        program: "/bin/sh".to_string(),
        args: vec![],
        cwd: work_dir.clone(),
        env_allowlist: BTreeMap::new(),
        network_allowed: true,
        // Even if tmp is listed in writable_paths, denied_read_paths must deny both read & write.
        writable_paths: vec![work_dir.clone(), tmp.path().to_path_buf()],
        denied_read_paths: vec![state_dir.clone()],
        kernel_port: None,
        read_only_cwd: false,
        read_only_paths: vec![],
        auto_system_proxy: true,
        proxy_env_overrides: BTreeMap::new(),
    };

    // Reading tomo-kernel.db must fail.
    let read_spec = CommandSpec {
        program: "/bin/cat".to_string(),
        args: vec![kernel_db.to_string_lossy().to_string()],
        ..base_spec.clone()
    };
    let mut p_read = SupervisedProcess::spawn(&sb.prepare(&read_spec).unwrap()).unwrap();
    assert_ne!(
        p_read.wait_with_timeout(Duration::from_secs(5)).await.unwrap().unwrap().code(),
        Some(0),
        "seatbelt allowed reading tomo-kernel.db inside state_dir"
    );

    // Writing/overwriting tomo-kernel.db must fail and preserve original content.
    let write_db_spec = CommandSpec {
        args: vec![
            "-c".to_string(),
            format!("echo corrupted > '{}'", kernel_db.display()),
        ],
        ..base_spec.clone()
    };
    let mut p_write_db = SupervisedProcess::spawn(&sb.prepare(&write_db_spec).unwrap()).unwrap();
    assert_ne!(
        p_write_db.wait_with_timeout(Duration::from_secs(5)).await.unwrap().unwrap().code(),
        Some(0),
        "seatbelt allowed writing tomo-kernel.db inside state_dir"
    );
    assert_eq!(fs::read_to_string(&kernel_db).unwrap(), "KERNEL_DB_MAGIC");

    // Writing inside private-integration/ must also fail.
    let evil_ref = private_integ.join("evil.lock");
    let write_integ_spec = CommandSpec {
        args: vec![
            "-c".to_string(),
            format!("echo lock > '{}'", evil_ref.display()),
        ],
        ..base_spec.clone()
    };
    let mut p_write_integ = SupervisedProcess::spawn(&sb.prepare(&write_integ_spec).unwrap()).unwrap();
    assert_ne!(
        p_write_integ.wait_with_timeout(Duration::from_secs(5)).await.unwrap().unwrap().code(),
        Some(0),
        "seatbelt allowed writing into private-integration/"
    );
    assert!(!evil_ref.exists());

    // Normal write inside work_dir still succeeds.
    let ok_file = work_dir.join("allowed.txt");
    let ok_spec = CommandSpec {
        args: vec![
            "-c".to_string(),
            format!("echo ok > '{}'", ok_file.display()),
        ],
        ..base_spec
    };
    let mut p_ok = SupervisedProcess::spawn(&sb.prepare(&ok_spec).unwrap()).unwrap();
    assert_eq!(
        p_ok.wait_with_timeout(Duration::from_secs(5)).await.unwrap().unwrap().code(),
        Some(0)
    );
    assert_eq!(fs::read_to_string(&ok_file).unwrap().trim(), "ok");
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn macos_seatbelt_read_only_cwd_physically_blocks_writes() {
    if !require_seatbelt_or_skip_nested("macos_seatbelt_read_only_cwd_physically_blocks_writes") {
        return;
    }
    use ade_harness::{MacOsSeatbeltSandbox, SandboxProvider};
    use std::fs;

    let tmp = TempDir::new().unwrap();
    let work_dir = tmp.path().join("work");
    let cli_tmp = tmp.path().join("cli_tmp");
    fs::create_dir_all(&work_dir).unwrap();
    fs::create_dir_all(&cli_tmp).unwrap();
    let existing = work_dir.join("existing.txt");
    fs::write(&existing, "READ_ONLY_CONTENT").unwrap();
    let attempted = work_dir.join("evil_write.txt");
    let scratch = cli_tmp.join("ok_scratch.txt");

    let sb = MacOsSeatbeltSandbox;
    assert!(sb.is_available());

    // Even when parent tmp dir (like TMPDIR) is in writable_paths, read_only_cwd MUST deny
    // all writes inside cwd while still permitting reads in cwd and writes to cli_tmp.
    let base = CommandSpec {
        program: "/bin/sh".to_string(),
        args: vec![],
        cwd: work_dir.clone(),
        env_allowlist: BTreeMap::new(),
        network_allowed: true,
        writable_paths: vec![tmp.path().to_path_buf(), cli_tmp.clone()],
        denied_read_paths: vec![],
        kernel_port: None,
        read_only_cwd: true,
        read_only_paths: vec![],
        auto_system_proxy: true,
        proxy_env_overrides: BTreeMap::new(),
    };

    let write_cwd = CommandSpec {
        args: vec![
            "-c".to_string(),
            format!("echo bad > '{}'", attempted.display()),
        ],
        ..base.clone()
    };
    let mut p_w = SupervisedProcess::spawn(&sb.prepare(&write_cwd).unwrap()).unwrap();
    assert_ne!(
        p_w.wait_with_timeout(Duration::from_secs(5)).await.unwrap().unwrap().code(),
        Some(0),
        "read_only_cwd=true allowed writing inside cwd!"
    );
    assert!(!attempted.exists());

    let read_cwd = CommandSpec {
        program: "/bin/cat".to_string(),
        args: vec![existing.to_string_lossy().to_string()],
        ..base.clone()
    };
    let mut p_r = SupervisedProcess::spawn(&sb.prepare(&read_cwd).unwrap()).unwrap();
    assert_eq!(
        p_r.wait_with_timeout(Duration::from_secs(5)).await.unwrap().unwrap().code(),
        Some(0),
        "read_only_cwd=true blocked reading existing file in cwd"
    );

    let write_tmp = CommandSpec {
        args: vec![
            "-c".to_string(),
            format!("echo ok > '{}'", scratch.display()),
        ],
        ..base
    };
    let mut p_t = SupervisedProcess::spawn(&sb.prepare(&write_tmp).unwrap()).unwrap();
    assert_eq!(
        p_t.wait_with_timeout(Duration::from_secs(5)).await.unwrap().unwrap().code(),
        Some(0),
        "read_only_cwd=true blocked writing to cli_tmp outside cwd"
    );
    assert_eq!(fs::read_to_string(&scratch).unwrap().trim(), "ok");
}

#[cfg(unix)]
#[tokio::test]
async fn live_claude_shim_captures_session_writes_file_and_resumes() {
    let tmp = TempDir::new().unwrap();
    let work_dir = tmp.path().join("work");
    std::fs::create_dir_all(&work_dir).unwrap();
    let args_log = tmp.path().join("claude_args.log");
    let shim = tmp.path().join("claude-shim.sh");

    write_executable_shim(
        &shim,
        &format!(
            r#"#!/bin/sh
set -eu
printf '%s\n' "$@" > "{}"
is_resume=0
is_sleep=0
for arg in "$@"; do
  if [ "$arg" = "--resume" ]; then
    is_resume=1
  fi
  if [ "$arg" = "sleep" ]; then
    is_sleep=1
  fi
done
if [ "$is_resume" -eq 1 ]; then
  # ReviewerReadOnly under macOS Seatbelt MUST physically block this write to $PWD:
  (echo "resumed" > "$PWD/resumed.txt") 2>/dev/null || true
  echo '{{"type":"result","subtype":"success","is_error":false,"result":"resumed ok","session_id":"claude-sess-42"}}'
elif [ "$is_sleep" -eq 1 ]; then
  sleep 30
else
  echo "hello from claude" > "$PWD/hello.txt"
  echo '{{"type":"system","subtype":"init","session_id":"claude-sess-42"}}'
  echo '{{"type":"system","subtype":"hook_started","session_id":"claude-sess-42"}}'
  echo '{{"type":"system","subtype":"hook_response","session_id":"claude-sess-42"}}'
  echo '{{"type":"system","subtype":"thinking_tokens","session_id":"claude-sess-42"}}'
  echo '{{"type":"assistant","session_id":"claude-sess-42","message":{{"content":[{{"type":"thinking","thinking":"planning write"}},{{"type":"tool_use","name":"Write","input":{{"file_path":"hello.txt"}}}},{{"type":"text","text":"wrote hello.txt"}}]}} }}'
  echo '{{"type":"user","session_id":"claude-sess-42","message":{{"content":[{{"type":"tool_result","is_error":true,"content":"lint warning"}}]}}}}'
  echo '{{"type":"result","subtype":"success","is_error":false,"result":"done","session_id":"claude-sess-42"}}'
fi
"#,
            args_log.display()
        ),
    );

    let shim_str = shim.to_string_lossy().to_string();
    let _env_guard = EnvGuard::new(&[
        ("ADE_CLAUDE_BIN", Some(&shim_str)),
        ("ADE_CLAUDE_KEEP_USER_MCP", None),
    ]);
    if !require_seatbelt_or_skip_nested("claude_driver_live_turn_and_resume") {
        return;
    }

    let active_tier = auto_select_sandbox(SandboxTier::NativeLightweight).tier();
    let driver = ClaudeCodeDriver::new(IsolationCapabilities::tier0_local("test", "shim"));
    let turn1_spec = TurnStartSpec {
        attempt_id: AttemptId(10),
        epoch: AttemptEpoch(1),
        turn_id: TurnId(1),
        work_dir: work_dir.clone(),
        prompt: "write hello.txt".to_string(),
        role: DriverRole::Coder,
        resume: None,
        sandbox_tier: active_tier,
        kernel_port: None,
        denied_read_paths: vec![],
        extra_writable_paths: vec![],
        read_only_paths: Vec::new(),
        binary_override: None,
        keep_user_mcp: None,
        auto_system_proxy: None,
        proxy_env_overrides: BTreeMap::new(),
        mcp_config_path: None,
        extra_env: BTreeMap::new(),
        model: None,
        reasoning_effort: None,
    };

    // Verify F-15: passing a Tier 0 sandbox for a NativeLightweight spec is rejected.
    if active_tier >= SandboxTier::NativeLightweight {
        let downgraded = driver.start_live_turn_with_sandbox(
            &turn1_spec,
            Box::new(LocalTrustedSandbox),
        );
        assert!(downgraded.is_err(), "start_live_turn_with_sandbox must reject tier downgrade");
    }

    let admitted_sb = select_sandbox_strict(active_tier).unwrap();
    let mut h1 = driver
        .start_live_turn_with_sandbox(&turn1_spec, admitted_sb)
        .unwrap();
    let id1 = h1.driver_instance_id();
    assert!(id1 > 0);
    let mut f1 = EnvelopeFilter::new(AttemptId(10), AttemptEpoch(1), TurnId(1), id1);
    let evs1 = collect_until_terminated(&mut h1, &mut f1).await;

    // Noisy internal system events (init, hook_started, hook_response, thinking_tokens) dropped.
    assert!(!evs1.iter().any(|e| matches!(
        e,
        ActorEvent::ProgressUpdated { summary, .. }
            if summary.contains("hook_started")
                || summary.contains("hook_response")
                || summary.contains("thinking_tokens")
                || summary == "init"
    )));
    assert!(evs1.iter().any(|e| matches!(e, ActorEvent::ProgressUpdated { summary, .. } if summary == "[thinking] planning write")));
    assert!(evs1.iter().any(|e| matches!(e, ActorEvent::ProgressUpdated { summary, .. } if summary == "[tool] Write: hello.txt")));
    assert!(evs1.iter().any(|e| matches!(e, ActorEvent::ProgressUpdated { summary, .. } if summary == "[assistant] wrote hello.txt")));
    assert!(evs1.iter().any(|e| matches!(e, ActorEvent::ProgressUpdated { summary, .. } if summary == "[tool-err] lint warning")));
    assert!(evs1.iter().any(|e| matches!(e, ActorEvent::TurnTerminated { exit_code: Some(0), .. })));
    assert_eq!(
        std::fs::read_to_string(work_dir.join("hello.txt")).unwrap().trim(),
        "hello from claude"
    );

    let sess = h1.session_ref().expect("expected captured SessionRef on turn 1");
    assert_eq!(sess.harness, "claude-code");
    assert_eq!(sess.session_id, "claude-sess-42");
    assert_eq!(sess.last_turn, TurnId(1));

    let turn1_args = std::fs::read_to_string(&args_log).unwrap();
    let turn1_lines: Vec<&str> = turn1_args.lines().collect();
    if active_tier >= SandboxTier::NativeLightweight {
        assert_eq!(
            turn1_lines,
            vec![
                "-p",
                "--output-format",
                "stream-json",
                "--verbose",
                "--setting-sources",
                "user",
                "--permission-mode",
                "bypassPermissions",
                "--settings",
                r#"{"sandbox":{"enabled":false}}"#,
                "--strict-mcp-config",
                "--",
                "write hello.txt",
            ]
        );
    } else {
        assert_eq!(
            turn1_lines,
            vec![
                "-p",
                "--output-format",
                "stream-json",
                "--verbose",
                "--setting-sources",
                "user",
                "--permission-mode",
                "acceptEdits",
                "--strict-mcp-config",
                "--",
                "write hello.txt",
            ]
        );
    }

    // Turn 2: resume in ReviewerReadOnly role -> macOS Seatbelt physically blocks writing to work_dir
    let turn2_spec = TurnStartSpec {
        attempt_id: AttemptId(10),
        epoch: AttemptEpoch(1),
        turn_id: TurnId(2),
        work_dir: work_dir.clone(),
        prompt: "review changes".to_string(),
        role: DriverRole::ReviewerReadOnly,
        resume: Some(sess),
        sandbox_tier: active_tier,
        kernel_port: None,
        denied_read_paths: vec![],
        extra_writable_paths: vec![],
        read_only_paths: Vec::new(),
        binary_override: None,
        keep_user_mcp: None,
        auto_system_proxy: None,
        proxy_env_overrides: BTreeMap::new(),
        mcp_config_path: None,
        extra_env: BTreeMap::new(),
        model: None,
        reasoning_effort: None,
    };
    let mut h2 = driver.start_live_turn(&turn2_spec).unwrap();
    let id2 = h2.driver_instance_id();
    assert!(id2 > id1, "driver_instance_id must be monotonically unique");
    let mut f2 = EnvelopeFilter::new(AttemptId(10), AttemptEpoch(1), TurnId(2), id2);
    let evs2 = collect_until_terminated(&mut h2, &mut f2).await;
    assert!(evs2.iter().any(|e| matches!(e, ActorEvent::TurnTerminated { exit_code: Some(0), .. })));
    if active_tier >= SandboxTier::NativeLightweight {
        assert!(
            !work_dir.join("resumed.txt").exists(),
            "ReviewerReadOnly Seatbelt must physically deny writes inside work_dir"
        );
    }

    let turn2_args = std::fs::read_to_string(&args_log).unwrap();
    let turn2_lines: Vec<&str> = turn2_args.lines().collect();
    if active_tier >= SandboxTier::NativeLightweight {
        assert_eq!(
            turn2_lines,
            vec![
                "-p",
                "--output-format",
                "stream-json",
                "--verbose",
                "--setting-sources",
                "user",
                "--permission-mode",
                "plan",
                "--settings",
                r#"{"sandbox":{"enabled":false}}"#,
                "--strict-mcp-config",
                "--resume",
                "claude-sess-42",
                "--",
                "review changes",
            ]
        );
    }

    // Turn 3: cancel_turn terminates running process group and emits TurnTerminated
    let turn3_spec = TurnStartSpec {
        attempt_id: AttemptId(10),
        epoch: AttemptEpoch(1),
        turn_id: TurnId(3),
        work_dir: work_dir.clone(),
        prompt: "sleep".to_string(),
        role: DriverRole::Coder,
        resume: None,
        sandbox_tier: SandboxTier::LocalTrusted,
        kernel_port: None,
        denied_read_paths: vec![],
        extra_writable_paths: vec![],
        read_only_paths: Vec::new(),
        binary_override: None,
        keep_user_mcp: None,
        auto_system_proxy: None,
        proxy_env_overrides: BTreeMap::new(),
        mcp_config_path: None,
        extra_env: BTreeMap::new(),
        model: None,
        reasoning_effort: None,
    };
    let mut h3 = driver.start_live_turn(&turn3_spec).unwrap();
    let id3 = h3.driver_instance_id();
    assert!(id3 > id2);
    tokio::time::sleep(Duration::from_millis(30)).await;
    h3.cancel_turn().unwrap();
    let mut f3 = EnvelopeFilter::new(AttemptId(10), AttemptEpoch(1), TurnId(3), id3);
    let evs3 = collect_until_terminated(&mut h3, &mut f3).await;
    assert!(evs3.iter().any(|e| matches!(e, ActorEvent::TurnTerminated { exit_code: None, .. })));

    // Verify parse_claude_stream_json_line_with_session directly.
    let (sid, ev) = parse_claude_stream_json_line_with_session(
        r#"{"type":"assistant","session_id":"s-99","message":{"content":[{"type":"text","text":"step"}]}}"#,
    );
    assert_eq!(sid.as_deref(), Some("s-99"));
    assert!(matches!(ev, Some(ActorEvent::ProgressUpdated { .. })));
    let _ = build_claude_args(&turn2_spec);
}

#[cfg(unix)]
#[tokio::test]
async fn live_codex_shim_nesting_flag_and_session_capture() {
    let tmp = TempDir::new().unwrap();
    let work_dir = tmp.path().join("work");
    std::fs::create_dir_all(&work_dir).unwrap();
    let shim = tmp.path().join("codex-shim.sh");

    write_executable_shim(
        &shim,
        r#"#!/bin/sh
set -eu
printf '%s\n' "$@" > "$PWD/codex_args.log"
echo '{"type":"thread.started","thread_id":"codex-thread-99"}'
echo '{"type":"item.completed","item":{"id":"item_1","type":"agent_message","text":"codex working"}}'
echo '{"type":"error","message":"HTTP 429 rate limit exceeded"}'
echo '{"type":"error","message":"HTTP 401 unauthorized"}'
echo '{"type":"turn.completed","summary":"codex done"}'
"#,
    );

    let shim_str = shim.to_string_lossy().to_string();
    let _env_guard = EnvGuard::new(&[
        ("ADE_CODEX_BIN", Some(&shim_str)),
        ("ADE_CODEX_KEEP_USER_CONFIG", None),
    ]);
    if !require_seatbelt_or_skip_nested("codex_driver_live_turn_and_resume") {
        return;
    }

    let active_tier = auto_select_sandbox(SandboxTier::NativeLightweight).tier();
    let driver = CodexDriver::new(IsolationCapabilities::tier0_local("test", "shim"));

    // 1. NativeLightweight -> bypass outer nesting when native sandbox is active
    let spec_native = TurnStartSpec {
        attempt_id: AttemptId(20),
        epoch: AttemptEpoch(1),
        turn_id: TurnId(1),
        work_dir: work_dir.clone(),
        prompt: "implement feature".to_string(),
        role: DriverRole::Coder,
        resume: None,
        sandbox_tier: active_tier,
        kernel_port: None,
        denied_read_paths: vec![],
        extra_writable_paths: vec![],
        read_only_paths: Vec::new(),
        binary_override: None,
        keep_user_mcp: None,
        auto_system_proxy: None,
        proxy_env_overrides: BTreeMap::new(),
        mcp_config_path: None,
        extra_env: BTreeMap::new(),
        model: None,
        reasoning_effort: None,
    };
    let mut h1 = driver.start_live_turn(&spec_native).unwrap();
    let id1 = h1.driver_instance_id();
    let mut f1 = EnvelopeFilter::new(AttemptId(20), AttemptEpoch(1), TurnId(1), id1);
    let evs1 = collect_until_terminated(&mut h1, &mut f1).await;

    assert!(evs1.iter().any(|e| matches!(e, ActorEvent::ProgressUpdated { summary, .. } if summary == "[assistant] codex working")));
    assert!(evs1.iter().any(|e| matches!(e, ActorEvent::RateLimitedOrOffline { auth_expired: false, .. })));
    assert!(evs1.iter().any(|e| matches!(e, ActorEvent::RateLimitedOrOffline { auth_expired: true, .. })));
    assert!(evs1.iter().any(|e| matches!(e, ActorEvent::TurnTerminated { exit_code: Some(0), .. })));

    let sess = h1.session_ref().expect("expected codex thread_id as SessionRef");
    assert_eq!(sess.harness, "codex");
    assert_eq!(sess.session_id, "codex-thread-99");

    let args1 = std::fs::read_to_string(work_dir.join("codex_args.log")).unwrap();
    let lines1: Vec<&str> = args1.lines().collect();
    assert!(lines1.contains(&"--ignore-user-config"));
    assert!(lines1.contains(&"--ignore-rules"));
    assert!(lines1.contains(&"--skip-git-repo-check"));
    if active_tier >= SandboxTier::NativeLightweight {
        assert!(lines1.contains(&"--dangerously-bypass-approvals-and-sandbox"));
        assert!(!lines1.contains(&"--sandbox"));
    }

    // 2. LocalTrusted + resume -> NEVER passes --sandbox on `exec resume`!
    let spec_local = TurnStartSpec {
        attempt_id: AttemptId(20),
        epoch: AttemptEpoch(1),
        turn_id: TurnId(2),
        work_dir: work_dir.clone(),
        prompt: "continue task".to_string(),
        role: DriverRole::Coder,
        resume: Some(sess),
        sandbox_tier: SandboxTier::LocalTrusted,
        kernel_port: None,
        denied_read_paths: vec![],
        extra_writable_paths: vec![],
        read_only_paths: Vec::new(),
        binary_override: None,
        keep_user_mcp: None,
        auto_system_proxy: None,
        proxy_env_overrides: BTreeMap::new(),
        mcp_config_path: None,
        extra_env: BTreeMap::new(),
        model: None,
        reasoning_effort: None,
    };
    let mut h2 = driver.start_live_turn(&spec_local).unwrap();
    let id2 = h2.driver_instance_id();
    assert!(id2 > id1);
    let mut f2 = EnvelopeFilter::new(AttemptId(20), AttemptEpoch(1), TurnId(2), id2);
    let evs2 = collect_until_terminated(&mut h2, &mut f2).await;
    assert!(evs2.iter().any(|e| matches!(e, ActorEvent::TurnTerminated { exit_code: Some(0), .. })));

    // F-14: Re-spawning with the SAME TurnId (e.g. Level 2 cold-start retry) allocates a fresh
    // globally unique driver_instance_id so (driver_instance_id, source_seq) never collides.
    let mut h2_retry = driver
        .start_live_turn_with_sandbox(&spec_local, Box::new(LocalTrustedSandbox))
        .unwrap();
    let id2_retry = h2_retry.driver_instance_id();
    assert!(id2_retry > id2, "retry on same turn_id must allocate new driver_instance_id");
    let mut f2_retry = EnvelopeFilter::new(AttemptId(20), AttemptEpoch(1), TurnId(2), id2_retry);
    let _ = collect_until_terminated(&mut h2_retry, &mut f2_retry).await;

    let args2 = std::fs::read_to_string(work_dir.join("codex_args.log")).unwrap();
    let lines2: Vec<&str> = args2.lines().collect();
    assert!(!lines2.contains(&"--sandbox"), "codex exec resume must NEVER pass --sandbox");
    assert_eq!(
        lines2,
        vec![
            "exec",
            "resume",
            "--json",
            "--ignore-user-config",
            "--web-search",
            "live",
            "--ignore-rules",
            "--skip-git-repo-check",
            "codex-thread-99",
            "continue task",
        ]
    );

    // 3. Direct unit checks for ReviewerReadOnly nesting args, parser variants, and detect_installed_clis
    let ro_spec = TurnStartSpec {
        role: DriverRole::ReviewerReadOnly,
        resume: None,
        ..spec_local
    };
    let ro_args = build_codex_args(&ro_spec, SandboxTier::LocalTrusted);
    assert!(ro_args.windows(2).any(|w| w == ["--sandbox", "read-only"]));
    assert!(ro_args.contains(&"--ignore-user-config".to_string()));
    assert!(ro_args.contains(&"--ignore-rules".to_string()));
    assert!(ro_args.contains(&"--skip-git-repo-check".to_string()));

    let (tid, ev_tf) = parse_codex_json_line(r#"{"type":"turn.failed","error":{"message":"need user input"}}"#);
    assert!(tid.is_none());
    assert!(matches!(ev_tf, Some(ActorEvent::ClarificationNeeded { .. })));

    let _clis = detect_installed_clis();
}

#[test]
fn codex_args_and_rich_event_parser() {
    let _env_guard = EnvGuard::new(&[("ADE_CODEX_KEEP_USER_CONFIG", None)]);
    let base_spec = TurnStartSpec {
        attempt_id: AttemptId(30),
        epoch: AttemptEpoch(1),
        turn_id: TurnId(1),
        work_dir: std::path::PathBuf::from("/tmp/repo"),
        prompt: "fix bug".to_string(),
        role: DriverRole::Coder,
        resume: None,
        sandbox_tier: SandboxTier::LocalTrusted,
        kernel_port: None,
        denied_read_paths: vec![],
        extra_writable_paths: vec![],
        read_only_paths: Vec::new(),
        binary_override: None,
        keep_user_mcp: None,
        auto_system_proxy: None,
        proxy_env_overrides: BTreeMap::new(),
        mcp_config_path: None,
        extra_env: BTreeMap::new(),
        model: None,
        reasoning_effort: None,
    };

    // Fresh Tier 0 Coder -> --sandbox workspace-write + isolation flags
    let fresh_t0 = build_codex_args(&base_spec, SandboxTier::LocalTrusted);
    assert!(fresh_t0.windows(2).any(|w| w == ["--sandbox", "workspace-write"]));
    assert!(fresh_t0.contains(&"--ignore-user-config".to_string()));
    assert!(fresh_t0.contains(&"--ignore-rules".to_string()));
    assert!(fresh_t0.contains(&"--skip-git-repo-check".to_string()));

    // Fresh Tier 1 Coder -> --dangerously-bypass-approvals-and-sandbox
    let fresh_t1 = build_codex_args(&base_spec, SandboxTier::NativeLightweight);
    assert!(fresh_t1.contains(&"--dangerously-bypass-approvals-and-sandbox".to_string()));
    assert!(!fresh_t1.contains(&"--sandbox".to_string()));

    // Fresh Tier 1 ReviewerReadOnly -> outer Seatbelt physically enforces read_only_cwd,
    // so bypass inner Codex sandbox to avoid nested sandbox_apply EPERM crash.
    let ro_fresh = TurnStartSpec {
        role: DriverRole::ReviewerReadOnly,
        ..base_spec.clone()
    };
    let ro_t1_args = build_codex_args(&ro_fresh, SandboxTier::NativeLightweight);
    assert!(ro_t1_args.contains(&"--dangerously-bypass-approvals-and-sandbox".to_string()));
    assert!(!ro_t1_args.contains(&"--sandbox".to_string()));

    // Fresh Tier 0 ReviewerReadOnly -> --sandbox read-only (no outer Seatbelt)
    let ro_t0_args = build_codex_args(&ro_fresh, SandboxTier::LocalTrusted);
    assert!(ro_t0_args.windows(2).any(|w| w == ["--sandbox", "read-only"]));
    assert!(!ro_t0_args.contains(&"--dangerously-bypass-approvals-and-sandbox".to_string()));

    // Resume Tier 1 Coder -> bypass flag, no --sandbox
    let resume_spec = TurnStartSpec {
        resume: Some(ade_proto::SessionRef {
            harness: "codex".to_string(),
            cli_version: "stream-v1".to_string(),
            session_id: "thr-123".to_string(),
            last_turn: TurnId(1),
        }),
        ..base_spec.clone()
    };
    let res_t1 = build_codex_args(&resume_spec, SandboxTier::NativeLightweight);
    assert!(res_t1.contains(&"--dangerously-bypass-approvals-and-sandbox".to_string()));
    assert!(!res_t1.contains(&"--sandbox".to_string()));
    assert!(res_t1.contains(&"--ignore-rules".to_string()));
    assert!(res_t1.contains(&"--skip-git-repo-check".to_string()));

    // Resume Tier 0 ReviewerReadOnly -> converts to fresh exec --sandbox read-only (F-06)
    let res_ro = TurnStartSpec {
        role: DriverRole::ReviewerReadOnly,
        ..resume_spec
    };
    let res_ro_t0 = build_codex_args(&res_ro, SandboxTier::LocalTrusted);
    assert_ne!(res_ro_t0.get(1).map(String::as_str), Some("resume"));
    assert!(res_ro_t0.windows(2).any(|w| w == ["--sandbox", "read-only"]));
    assert!(!res_ro_t0.contains(&"--dangerously-bypass-approvals-and-sandbox".to_string()));

    // Resume Tier 1 ReviewerReadOnly -> outer Seatbelt enforces read_only_cwd, bypass inner sandbox
    let res_ro_t1 = build_codex_args(&res_ro, SandboxTier::NativeLightweight);
    assert!(!res_ro_t1.contains(&"--sandbox".to_string()));
    assert!(res_ro_t1.contains(&"--dangerously-bypass-approvals-and-sandbox".to_string()));

    // Rich structured event parsing
    let (_, started) = parse_codex_json_line(r#"{"type":"turn.started"}"#);
    assert!(started.is_none(), "turn.started is lifecycle noise");

    let (_, cmd_start) = parse_codex_json_line(
        r#"{"type":"item.started","item":{"id":"i1","type":"command_execution","command":"cargo test -p ade-harness"}}"#,
    );
    assert!(matches!(cmd_start, Some(ActorEvent::ProgressUpdated { summary, .. }) if summary == "[cmd] cargo test -p ade-harness"));

    let (_, cmd_done) = parse_codex_json_line(
        r#"{"type":"item.completed","item":{"id":"i1","type":"command_execution","command":"cargo test -p ade-harness","exit_code":0}}"#,
    );
    assert!(matches!(cmd_done, Some(ActorEvent::ProgressUpdated { summary, .. }) if summary == "[cmd-done] cargo test -p ade-harness (exit=0)"));

    let (_, file_ev) = parse_codex_json_line(
        r#"{"type":"item.completed","item":{"id":"i2","type":"file_change","changes":[{"path":"src/driver.rs","kind":"update"}]}}"#,
    );
    assert!(matches!(file_ev, Some(ActorEvent::ProgressUpdated { summary, .. }) if summary == "[file] update src/driver.rs"));

    let (_, think_ev) = parse_codex_json_line(
        r#"{"type":"item.completed","item":{"id":"i3","type":"reasoning","text":"checking edge cases"}}"#,
    );
    assert!(matches!(think_ev, Some(ActorEvent::ProgressUpdated { summary, .. }) if summary == "[thinking] checking edge cases"));

    let (_, mcp_ev) = parse_codex_json_line(
        r#"{"type":"item.started","item":{"id":"i4","type":"mcp_tool_call","server":"docs","tool":"search"}}"#,
    );
    assert!(matches!(mcp_ev, Some(ActorEvent::ProgressUpdated { summary, .. }) if summary == "[tool] docs/search"));

    let (_, done_usage) = parse_codex_json_line(
        r#"{"type":"turn.completed","usage":{"input_tokens":1500,"output_tokens":320}}"#,
    );
    assert!(matches!(
        done_usage,
        Some(ActorEvent::TurnTerminated {
            exit_code: Some(0),
            summary,
            candidate_branch: None
        }) if summary == "turn completed (in=1500, out=320)"
    ));
}

#[test]
fn claude_args_tiers_and_multi_block_stream_parser() {
    let _env_guard = EnvGuard::new(&[("ADE_CLAUDE_KEEP_USER_MCP", None)]);
    let base_spec = TurnStartSpec {
        attempt_id: AttemptId(31),
        epoch: AttemptEpoch(1),
        turn_id: TurnId(1),
        work_dir: std::path::PathBuf::from("/tmp/repo"),
        prompt: "implement".to_string(),
        role: DriverRole::Coder,
        resume: None,
        sandbox_tier: SandboxTier::LocalTrusted,
        kernel_port: None,
        denied_read_paths: vec![],
        extra_writable_paths: vec![],
        read_only_paths: Vec::new(),
        binary_override: None,
        keep_user_mcp: None,
        auto_system_proxy: None,
        proxy_env_overrides: BTreeMap::new(),
        mcp_config_path: None,
        extra_env: BTreeMap::new(),
        model: None,
        reasoning_effort: None,
    };

    let t0 = build_claude_args_with_tier(&base_spec, SandboxTier::LocalTrusted);
    assert!(t0.windows(2).any(|w| w == ["--permission-mode", "acceptEdits"]));
    assert!(t0.contains(&"--strict-mcp-config".to_string()));
    assert!(!t0.contains(&"--settings".to_string()));

    let t1 = build_claude_args_with_tier(&base_spec, SandboxTier::NativeLightweight);
    assert!(t1.windows(2).any(|w| w == ["--permission-mode", "bypassPermissions"]));
    assert!(t1.windows(2).any(|w| w == ["--settings", r#"{"sandbox":{"enabled":false}}"#]));
    assert!(t1.contains(&"--strict-mcp-config".to_string()));

    let ro = TurnStartSpec {
        role: DriverRole::ReviewerReadOnly,
        sandbox_tier: SandboxTier::NativeLightweight,
        ..base_spec.clone()
    };
    let ro_args = build_claude_args_with_tier(&ro, SandboxTier::NativeLightweight);
    assert!(ro_args.windows(2).any(|w| w == ["--permission-mode", "plan"]));
    assert!(ro_args.windows(2).any(|w| w == ["--settings", r#"{"sandbox":{"enabled":false}}"#]));
    assert_eq!(build_claude_args(&ro), ro_args);

    // Noisy internal system subtypes are suppressed while session_id is still captured
    for noisy in [
        "init",
        "hook_started",
        "hook_response",
        "thinking_tokens",
        "task_started",
        "task_progress",
        "task_notification",
    ] {
        let line = format!(r#"{{"type":"system","subtype":"{noisy}","session_id":"s-sys"}}"#);
        let (sid, evs) = parse_claude_stream_json_events(&line);
        assert_eq!(sid.as_deref(), Some("s-sys"));
        assert!(evs.is_empty(), "noisy subtype {noisy} should be dropped");
    }
    let (_, sys_meaningful) =
        parse_claude_stream_json_events(r#"{"type":"system","subtype":"compact_boundary"}"#);
    assert_eq!(sys_meaningful.len(), 1);
    assert!(matches!(
        &sys_meaningful[0],
        ActorEvent::ProgressUpdated { summary, .. } if summary == "[status] compact_boundary"
    ));

    // Multi-block assistant message
    let multi_line = r#"{"type":"assistant","session_id":"s-multi","message":{"content":[{"type":"thinking","thinking":"analyzing codebase"},{"type":"tool_use","name":"Read","input":{"file_path":"src/lib.rs"}},{"type":"tool_use","name":"Bash","input":{"command":"cargo test"}},{"type":"tool_use","name":"Grep","input":{"pattern":"OnceLock"}},{"type":"tool_use","name":"WebFetch","input":{"url":"https://example.com"}},{"type":"text","text":"All checks look good"}]}}"#;
    let (sid, events) = parse_claude_stream_json_events(multi_line);
    assert_eq!(sid.as_deref(), Some("s-multi"));
    let summaries: Vec<String> = events
        .into_iter()
        .map(|e| match e {
            ActorEvent::ProgressUpdated { summary, .. } => summary,
            other => panic!("unexpected event: {other:?}"),
        })
        .collect();
    assert_eq!(
        summaries,
        vec![
            "[thinking] analyzing codebase",
            "[tool] Read: src/lib.rs",
            "[tool] Bash: cargo test",
            "[tool] Grep: OnceLock",
            "[tool] WebFetch: https://example.com",
            "[assistant] All checks look good",
        ]
    );

    // User tool_result with is_error=true vs is_error=false
    let user_err_line = r#"{"type":"user","session_id":"s-multi","message":{"content":[{"type":"tool_result","is_error":false,"content":"ok output"},{"type":"tool_result","is_error":true,"content":"Exit code 1: failed"}]}}"#;
    let (_, err_events) = parse_claude_stream_json_events(user_err_line);
    assert_eq!(err_events.len(), 2);
    assert!(matches!(&err_events[0], ActorEvent::ProgressUpdated { summary, .. } if summary == "[tool-out] ok output"));
    assert!(matches!(&err_events[1], ActorEvent::ProgressUpdated { summary, .. } if summary == "[tool-err] Exit code 1: failed"));

    // Public re-export smoke check for parse_scutil_proxy_output
    let parsed = parse_scutil_proxy_output("HTTPEnable : 1\nHTTPProxy : 127.0.0.1\nHTTPPort : 6152\n");
    assert_eq!(parsed.get("HTTP_PROXY").map(String::as_str), Some("http://127.0.0.1:6152"));
}

#[cfg(unix)]
#[tokio::test]
async fn live_turn_per_turn_binary_mcp_and_proxy_overrides_without_global_env() {
    let tmp = TempDir::new().unwrap();
    let work_dir = tmp.path().join("work");
    std::fs::create_dir_all(&work_dir).unwrap();
    let args_log = tmp.path().join("args.log");
    let env_log = tmp.path().join("env.log");
    let shim = tmp.path().join("custom-claude.sh");

    write_executable_shim(
        &shim,
        &format!(
            r#"#!/bin/sh
set -eu
printf '%s\n' "$@" > "{}"
printf 'HTTP_PROXY=%s\nhttp_proxy=%s\nNO_PROXY=%s\nFOO_BAD=%s\n' "${{HTTP_PROXY:-}}" "${{http_proxy:-}}" "${{NO_PROXY:-}}" "${{FOO_BAD:-}}" > "{}"
echo '{{"type":"result","subtype":"success","is_error":false,"result":"override ok","session_id":"s-ovr"}}'
"#,
            args_log.display(),
            env_log.display()
        ),
    );

    // Ensure process-global env does NOT point to our shim or enable user MCP.
    let _env_guard = EnvGuard::new(&[
        ("ADE_CLAUDE_BIN", None),
        ("ADE_CLAUDE_KEEP_USER_MCP", None),
    ]);

    let mut proxy_overrides = BTreeMap::new();
    proxy_overrides.insert("HTTP_PROXY".to_string(), "http://127.0.0.1:7890".to_string());
    proxy_overrides.insert("NO_PROXY".to_string(), "localhost,127.0.0.1".to_string());
    proxy_overrides.insert("FOO_BAD".to_string(), "should-not-leak".to_string());

    let driver = ClaudeCodeDriver::new(IsolationCapabilities::tier0_local("test", "shim"));
    let spec = TurnStartSpec {
        attempt_id: AttemptId(40),
        epoch: AttemptEpoch(1),
        turn_id: TurnId(1),
        work_dir: work_dir.clone(),
        prompt: "verify overrides".to_string(),
        role: DriverRole::Coder,
        resume: None,
        sandbox_tier: SandboxTier::LocalTrusted,
        kernel_port: None,
        denied_read_paths: vec![],
        extra_writable_paths: vec![],
        read_only_paths: Vec::new(),
        binary_override: Some(shim.to_string_lossy().to_string()),
        keep_user_mcp: Some(true),
        auto_system_proxy: Some(false),
        proxy_env_overrides: proxy_overrides,
        mcp_config_path: None,
        extra_env: BTreeMap::new(),
        model: None,
        reasoning_effort: None,
    };

    let mut h = driver.start_live_turn(&spec).unwrap();
    let id = h.driver_instance_id();
    let mut f = EnvelopeFilter::new(AttemptId(40), AttemptEpoch(1), TurnId(1), id);
    let evs = collect_until_terminated(&mut h, &mut f).await;
    assert!(evs
        .iter()
        .any(|e| matches!(e, ActorEvent::TurnTerminated { exit_code: Some(0), .. })));

    let recorded_args = std::fs::read_to_string(&args_log).unwrap();
    assert!(
        !recorded_args.lines().any(|l| l == "--strict-mcp-config"),
        "keep_user_mcp=Some(true) must omit --strict-mcp-config"
    );

    let recorded_env = std::fs::read_to_string(&env_log).unwrap();
    assert!(recorded_env.contains("HTTP_PROXY=http://127.0.0.1:7890"));
    assert!(recorded_env.contains("http_proxy=http://127.0.0.1:7890"));
    assert!(recorded_env.contains("NO_PROXY=localhost,127.0.0.1"));
    assert!(recorded_env.contains("FOO_BAD=\n"));

    // Public re-export smoke checks for editor detection, parse_editor_spec, and safe launch rejection
    let editors: Vec<DetectedEditor> = detect_installed_editors();
    assert!(editors.iter().all(|e| e.available));
    assert_eq!(
        parse_editor_spec("code").unwrap(),
        ParsedEditor::Executable("code".to_string())
    );
    assert!(parse_editor_spec(" code").is_err());
    assert!(parse_editor_spec("app:-n").is_err());
    assert!(launch_external_editor("app:../Evil", work_dir.as_path()).is_err());
    assert!(launch_external_editor("code;whoami", work_dir.as_path()).is_err());
}

/// B08, B16, B18: Git metadata and protected Bot directories stay read-only even when a parent is
/// writable, and the reported capabilities describe the command that was actually prepared.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn seatbelt_keeps_git_metadata_and_bot_homes_read_only() {
    if !require_seatbelt_or_skip_nested("seatbelt_keeps_git_metadata_and_bot_homes_read_only") {
        return;
    }
    use ade_harness::{MacOsSeatbeltSandbox, SandboxProvider};
    use std::fs;

    // Below /private/tmp, which the profile leaves writable, so every rename has a target.
    let tmp = tempfile::Builder::new().tempdir_in("/private/tmp").unwrap();
    let ws = tmp.path().join("ws");
    let home = tmp.path().join("runtime/bots/b1");
    fs::create_dir_all(ws.join(".git/hooks")).unwrap();
    fs::create_dir_all(&home).unwrap();
    fs::write(ws.join(".git/config"), "clean").unwrap();
    fs::write(home.join("MEMORY.md"), "clean").unwrap();
    let base = CommandSpec {
        program: "/bin/sh".into(),
        args: vec![],
        cwd: ws.clone(),
        env_allowlist: BTreeMap::new(),
        network_allowed: true,
        writable_paths: vec![ws.clone(), tmp.path().join("runtime")],
        denied_read_paths: vec![],
        kernel_port: None,
        read_only_cwd: false,
        read_only_paths: vec![tmp.path().join("runtime/bots")],
        auto_system_proxy: false,
        proxy_env_overrides: BTreeMap::new(),
    };
    let run = |script: String| {
        let spec = CommandSpec { args: vec!["-c".into(), script], ..base.clone() };
        async move {
            let mut p =
                SupervisedProcess::spawn(&MacOsSeatbeltSandbox.prepare(&spec).unwrap()).unwrap();
            p.wait_with_timeout(Duration::from_secs(5)).await.unwrap().unwrap().code()
        }
    };
    let dir = tmp.path().display();
    assert_eq!(run("echo ok > file.txt && mkdir -p d && mv d e".into()).await, Some(0));
    // A repository of its own is fine in the temp folder, but not next to the project's files.
    assert_eq!(run("cd \"$(mktemp -d \"$TMPDIR/r.XXXX\")\" && git init -q .".into()).await, Some(0));
    assert_ne!(run("mkdir -p sub && git init -q sub".into()).await, Some(0));
    for script in [
        "echo x >> .git/config".to_string(),
        "echo x >> .GIT/config".into(),
        "echo x > .git/hooks/pre-commit".into(),
        "mv .git g2".into(),
        "rm -rf .git".into(),
        "ln .git/config hard && echo x >> hard".into(),
        "ln -s .git/config soft && echo x >> soft".into(),
        "mkdir -p \"$TMPDIR/h/.git\" && ln .git/config \"$TMPDIR/h/.git/c\" && echo x >> \"$TMPDIR/h/.git/c\"".into(),
        "mv .git \"$TMPDIR/g\"".into(),
        format!("mv '{dir}/ws' '{dir}/moved' && echo x >> '{dir}/moved/.git/config'"),
        format!("echo x >> '{}/MEMORY.md'", home.display()),
        format!("mkdir '{}/skills'", home.display()),
        format!("mv '{dir}/runtime' '{dir}/r2' && echo x >> '{dir}/r2/bots/b1/MEMORY.md'"),
    ] {
        assert_ne!(run(script.clone()).await, Some(0), "{script}");
        assert_eq!(fs::read_to_string(ws.join(".git/config")).unwrap(), "clean", "{script}");
        assert_eq!(fs::read_to_string(home.join("MEMORY.md")).unwrap(), "clean", "{script}");
    }
    assert_eq!(fs::read_dir(ws.join(".git/hooks")).unwrap().count(), 0);

    let sb = MacOsSeatbeltSandbox;
    let caps = sb.enforced_for(&base);
    assert!(caps.git_dir_readonly && caps.bot_home_readonly && !caps.network_denied);
    let open_home = CommandSpec { read_only_paths: vec![], network_allowed: false, ..base.clone() };
    let caps = sb.enforced_for(&open_home);
    assert!(caps.network_denied && !caps.bot_home_readonly);
    let library = CommandSpec { read_only_paths: vec![std::path::PathBuf::from("/x/.tomo/skills")], ..base.clone() };
    assert!(!sb.enforced_for(&library).bot_home_readonly);
    // /private/tmp is shared with other attempts, so the write restriction is not claimed.
    assert!(!caps.workspace_only_write);
    assert_eq!(caps.effective_tier(), SandboxTier::LocalTrusted);
}
