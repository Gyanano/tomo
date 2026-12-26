use std::collections::BTreeMap;
use std::time::Duration;

use ade_harness::{
    auto_select_sandbox, parse_claude_stream_json_line, CommandSpec, EnvelopeFilter,
    EnvelopeRejectReason, SupervisedProcess,
};
use ade_proto::{
    ActorEvent, ActorEventEnvelope, AttemptEpoch, AttemptId, ProcessState, SandboxTier, TurnId,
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

    // 5: kernel_port loopback connection MUST be denied even when network_allowed = true
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let kernel_port = listener.local_addr().unwrap().port();
    let spec_kport = CommandSpec {
        program: "/usr/bin/nc".to_string(),
        args: vec!["-z".to_string(), "-w".to_string(), "1".to_string(), "127.0.0.1".to_string(), kernel_port.to_string()],
        cwd: work_dir,
        env_allowlist: BTreeMap::new(),
        network_allowed: true,
        writable_paths: vec![],
        denied_read_paths: vec![],
        kernel_port: Some(kernel_port),
    };
    let mut p_kp = SupervisedProcess::spawn(&sb.prepare(&spec_kport).unwrap()).unwrap();
    let kp_status = p_kp.wait_with_timeout(Duration::from_secs(5)).await.unwrap().unwrap();
    assert_ne!(kp_status.code(), Some(0), "sandbox allowed connection to kernel_port {kernel_port}!");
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
