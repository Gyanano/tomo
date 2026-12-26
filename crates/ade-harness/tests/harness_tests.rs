use std::collections::BTreeMap;
use std::time::Duration;

use ade_harness::{
    auto_select_sandbox, build_claude_args, build_codex_args, detect_installed_clis,
    parse_claude_stream_json_line, parse_claude_stream_json_line_with_session,
    parse_codex_json_line, ActorHandler, ClaudeCodeDriver, CodexDriver, CommandSpec, DriverRole,
    EnvelopeFilter, EnvelopeRejectReason, SupervisedProcess, TurnStartSpec,
};
use ade_proto::{
    ActorEvent, ActorEventEnvelope, AttemptEpoch, AttemptId, IsolationCapabilities, ProcessState,
    SandboxTier, TurnId,
};
use tempfile::TempDir;

#[cfg(target_os = "macos")]
#[tokio::test]
async fn macos_seatbelt_enforces_all_5_isolation_boundaries() {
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
    };

    // Positive control A: `/bin/echo HELLO_OK` exits 0 with zero sandbox-exec error
    let mut p_echo = SupervisedProcess::spawn(&sb.prepare(&spec_kport_base).unwrap()).unwrap();
    let echo_stderr = p_echo.take_stderr();
    let echo_status = p_echo.wait_with_timeout(Duration::from_secs(5)).await.unwrap().unwrap();
    assert_eq!(echo_status.code(), Some(0), "SBPL profile failed syntax check!");
    if let Some(mut err) = echo_stderr {
        use tokio::io::AsyncReadExt;
        let mut s = String::new();
        let _ = err.read_to_string(&mut s).await;
        assert!(!s.contains("sandbox-exec:"), "unexpected sandbox-exec stderr: {s}");
    }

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
    };
    let mut proc = SupervisedProcess::spawn(&sb.prepare(&spec).unwrap()).unwrap();
    // Wait briefly until grandchild writes its PID
    for _ in 0..25 {
        if pid_file.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let gc_pid: i32 = std::fs::read_to_string(&pid_file).unwrap().trim().parse().unwrap();
    let state = proc.terminate_and_confirm(Duration::from_millis(200)).await;
    assert_eq!(state, ProcessState::Stopped);

    // Confirm grandchild is truly dead
    use nix::sys::signal::kill;
    use nix::unistd::Pid;
    assert!(kill(Pid::from_raw(gc_pid), None).is_err(), "grandchild pid {gc_pid} survived!");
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

#[cfg(unix)]
#[tokio::test]
async fn live_claude_shim_captures_session_writes_file_and_resumes() {
    let tmp = TempDir::new().unwrap();
    let work_dir = tmp.path().join("work");
    std::fs::create_dir_all(&work_dir).unwrap();
    let shim = tmp.path().join("claude-shim.sh");

    write_executable_shim(
        &shim,
        r#"#!/bin/sh
set -eu
printf '%s\n' "$@" > "$PWD/claude_args.log"
is_resume=0
for arg in "$@"; do
  if [ "$arg" = "--resume" ]; then
    is_resume=1
  fi
done
if [ "$is_resume" -eq 1 ]; then
  echo "resumed" > "$PWD/resumed.txt"
  echo '{"type":"result","subtype":"success","is_error":false,"result":"resumed ok","session_id":"claude-sess-42"}'
elif [ "${11:-}" = "sleep" ] || [ "${9:-}" = "sleep" ]; then
  sleep 30
else
  echo "hello from claude" > "$PWD/hello.txt"
  echo '{"type":"system","subtype":"init","session_id":"claude-sess-42"}'
  echo '{"type":"assistant","session_id":"claude-sess-42","message":{"content":[{"type":"text","text":"wrote hello.txt"}]}}'
  echo '{"type":"result","subtype":"success","is_error":false,"result":"done","session_id":"claude-sess-42"}'
fi
"#,
    );

    let prev_env = std::env::var("ADE_CLAUDE_BIN").ok();
    std::env::set_var("ADE_CLAUDE_BIN", &shim);

    let driver = ClaudeCodeDriver::new(IsolationCapabilities::tier0_local("test", "shim"));
    let turn1_spec = TurnStartSpec {
        attempt_id: AttemptId(10),
        epoch: AttemptEpoch(1),
        turn_id: TurnId(1),
        work_dir: work_dir.clone(),
        prompt: "write hello.txt".to_string(),
        role: DriverRole::Coder,
        resume: None,
        sandbox_tier: SandboxTier::NativeLightweight,
        kernel_port: None,
        denied_read_paths: vec![],
        extra_writable_paths: vec![],
    };

    let mut h1 = driver.start_live_turn(&turn1_spec).unwrap();
    let mut f1 = EnvelopeFilter::new(AttemptId(10), AttemptEpoch(1), TurnId(1), 1);
    let evs1 = collect_until_terminated(&mut h1, &mut f1).await;

    assert!(evs1.iter().any(|e| matches!(e, ActorEvent::ProgressUpdated { summary, .. } if summary == "wrote hello.txt")));
    assert!(evs1.iter().any(|e| matches!(e, ActorEvent::TurnTerminated { exit_code: Some(0), .. })));
    assert_eq!(
        std::fs::read_to_string(work_dir.join("hello.txt")).unwrap().trim(),
        "hello from claude"
    );

    let sess = h1.session_ref().expect("expected captured SessionRef on turn 1");
    assert_eq!(sess.harness, "claude-code");
    assert_eq!(sess.session_id, "claude-sess-42");
    assert_eq!(sess.last_turn, TurnId(1));

    let turn1_args = std::fs::read_to_string(work_dir.join("claude_args.log")).unwrap();
    let turn1_lines: Vec<&str> = turn1_args.lines().collect();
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
            "write hello.txt",
        ]
    );

    // Turn 2: resume in ReviewerReadOnly role
    let turn2_spec = TurnStartSpec {
        attempt_id: AttemptId(10),
        epoch: AttemptEpoch(1),
        turn_id: TurnId(2),
        work_dir: work_dir.clone(),
        prompt: "review changes".to_string(),
        role: DriverRole::ReviewerReadOnly,
        resume: Some(sess),
        sandbox_tier: SandboxTier::NativeLightweight,
        kernel_port: None,
        denied_read_paths: vec![],
        extra_writable_paths: vec![],
    };
    let mut h2 = driver.start_live_turn(&turn2_spec).unwrap();
    let mut f2 = EnvelopeFilter::new(AttemptId(10), AttemptEpoch(1), TurnId(2), 2);
    let evs2 = collect_until_terminated(&mut h2, &mut f2).await;
    assert!(evs2.iter().any(|e| matches!(e, ActorEvent::TurnTerminated { exit_code: Some(0), .. })));
    assert!(work_dir.join("resumed.txt").exists());

    let turn2_args = std::fs::read_to_string(work_dir.join("claude_args.log")).unwrap();
    let turn2_lines: Vec<&str> = turn2_args.lines().collect();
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
            "--resume",
            "claude-sess-42",
            "review changes",
        ]
    );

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
    };
    let mut h3 = driver.start_live_turn(&turn3_spec).unwrap();
    tokio::time::sleep(Duration::from_millis(30)).await;
    h3.cancel_turn().unwrap();
    let mut f3 = EnvelopeFilter::new(AttemptId(10), AttemptEpoch(1), TurnId(3), 3);
    let evs3 = collect_until_terminated(&mut h3, &mut f3).await;
    assert!(evs3.iter().any(|e| matches!(e, ActorEvent::TurnTerminated { exit_code: None, .. })));

    match prev_env {
        Some(v) => std::env::set_var("ADE_CLAUDE_BIN", v),
        None => std::env::remove_var("ADE_CLAUDE_BIN"),
    }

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

    let prev_env = std::env::var("ADE_CODEX_BIN").ok();
    std::env::set_var("ADE_CODEX_BIN", &shim);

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
        sandbox_tier: SandboxTier::NativeLightweight,
        kernel_port: None,
        denied_read_paths: vec![],
        extra_writable_paths: vec![],
    };
    let mut h1 = driver.start_live_turn(&spec_native).unwrap();
    let mut f1 = EnvelopeFilter::new(AttemptId(20), AttemptEpoch(1), TurnId(1), 1);
    let evs1 = collect_until_terminated(&mut h1, &mut f1).await;

    assert!(evs1.iter().any(|e| matches!(e, ActorEvent::ProgressUpdated { summary, .. } if summary == "codex working")));
    assert!(evs1.iter().any(|e| matches!(e, ActorEvent::RateLimitedOrOffline { auth_expired: false, .. })));
    assert!(evs1.iter().any(|e| matches!(e, ActorEvent::RateLimitedOrOffline { auth_expired: true, .. })));
    assert!(evs1.iter().any(|e| matches!(e, ActorEvent::TurnTerminated { exit_code: Some(0), .. })));

    let sess = h1.session_ref().expect("expected codex thread_id as SessionRef");
    assert_eq!(sess.harness, "codex");
    assert_eq!(sess.session_id, "codex-thread-99");

    let args1 = std::fs::read_to_string(work_dir.join("codex_args.log")).unwrap();
    let lines1: Vec<&str> = args1.lines().collect();
    if auto_select_sandbox(SandboxTier::NativeLightweight).tier() >= SandboxTier::NativeLightweight {
        assert!(lines1.contains(&"--dangerously-bypass-approvals-and-sandbox"));
        assert!(!lines1.contains(&"--sandbox"));
    }

    // 2. LocalTrusted + resume -> --sandbox workspace-write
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
    };
    let mut h2 = driver.start_live_turn(&spec_local).unwrap();
    let mut f2 = EnvelopeFilter::new(AttemptId(20), AttemptEpoch(1), TurnId(2), 2);
    let evs2 = collect_until_terminated(&mut h2, &mut f2).await;
    assert!(evs2.iter().any(|e| matches!(e, ActorEvent::TurnTerminated { exit_code: Some(0), .. })));

    let args2 = std::fs::read_to_string(work_dir.join("codex_args.log")).unwrap();
    let lines2: Vec<&str> = args2.lines().collect();
    assert_eq!(
        lines2,
        vec![
            "exec",
            "resume",
            "codex-thread-99",
            "continue task",
            "--json",
            "--sandbox",
            "workspace-write",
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

    let (tid, ev_tf) = parse_codex_json_line(r#"{"type":"turn.failed","error":{"message":"need user input"}}"#);
    assert!(tid.is_none());
    assert!(matches!(ev_tf, Some(ActorEvent::ClarificationNeeded { .. })));

    let _clis = detect_installed_clis();

    match prev_env {
        Some(v) => std::env::set_var("ADE_CODEX_BIN", v),
        None => std::env::remove_var("ADE_CODEX_BIN"),
    }
}
