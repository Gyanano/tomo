use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use ade_proto::ProcessState;
use serde::{Deserialize, Serialize};
use tokio::process::{Child, Command};

use crate::sandbox::{HarnessError, PreparedCommand};

/// Cross-reboot unique OS process identity preventing PID-reuse mis-kills (`docs/ade-spec.md` §3 Domain 3).
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ProcessIdentity {
    pub boot_id: String,
    pub pid: u32,
    pub start_time_stamp: String,
}

impl ProcessIdentity {
    pub fn capture(pid: u32) -> Result<Self, HarnessError> {
        let boot_id = current_boot_id();
        let start_time_stamp = process_start_stamp(pid)?;
        Ok(Self {
            boot_id,
            pid,
            start_time_stamp,
        })
    }

    /// Returns `true` only if the OS still hosts a live process with matching `(boot_id, pid, start_time)`.
    pub fn is_same_process_alive(&self) -> bool {
        if self.boot_id != current_boot_id() {
            return false;
        }
        match process_start_stamp(self.pid) {
            Ok(stamp) => !stamp.is_empty() && stamp == self.start_time_stamp,
            Err(_) => false,
        }
    }
}

fn current_boot_id() -> String {
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("sysctl")
            .args(["-n", "kern.boottime"])
            .output()
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_else(|| "unknown-boot".to_string())
    }
    #[cfg(target_os = "linux")]
    {
        std::fs::read_to_string("/proc/sys/kernel/random/boot_id")
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|_| "unknown-boot".to_string())
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        "unknown-boot".to_string()
    }
}

fn process_start_stamp(pid: u32) -> Result<String, HarnessError> {
    #[cfg(unix)]
    {
        let out = std::process::Command::new("ps")
            .args(["-o", "lstart=", "-p", &pid.to_string()])
            .output()?;
        if !out.status.success() {
            return Err(HarnessError::Process(format!("pid {pid} not found")));
        }
        let stamp = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if stamp.is_empty() {
            return Err(HarnessError::Process(format!("pid {pid} has empty start stamp")));
        }
        Ok(stamp)
    }
    #[cfg(not(unix))]
    {
        Ok(format!("win-{pid}"))
    }
}

/// Supervised child process bound to an isolated process group (`process_group(0)` on Unix).
/// Explicitly separates `KillRequested` from `ConfirmedStopped` (T6 / A03).
pub struct SupervisedProcess {
    child: Child,
    pid: u32,
    identity: Option<ProcessIdentity>,
    state: ProcessState,
}

impl SupervisedProcess {
    pub fn spawn(prepared: &PreparedCommand) -> Result<Self, HarnessError> {
        let mut cmd = Command::new(&prepared.program);
        cmd.args(&prepared.args)
            .current_dir(&prepared.cwd)
            .env_clear()
            .envs(&prepared.env)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        #[cfg(unix)]
        {
            cmd.process_group(0);
        }

        let child = cmd
            .spawn()
            .map_err(|e| HarnessError::Process(format!("spawn {} failed: {e}", prepared.program)))?;
        let pid = child
            .id()
            .ok_or_else(|| HarnessError::Process("spawned child had no PID".to_string()))?;
        let identity = ProcessIdentity::capture(pid).ok();
        Ok(Self {
            child,
            pid,
            identity,
            state: ProcessState::Running,
        })
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    pub fn identity(&self) -> Option<&ProcessIdentity> {
        self.identity.as_ref()
    }

    pub fn state(&self) -> ProcessState {
        self.state
    }

    pub fn take_stdout(&mut self) -> Option<tokio::process::ChildStdout> {
        self.child.stdout.take()
    }

    pub fn take_stderr(&mut self) -> Option<tokio::process::ChildStderr> {
        self.child.stderr.take()
    }

    pub fn take_stdin(&mut self) -> Option<tokio::process::ChildStdin> {
        self.child.stdin.take()
    }

    pub async fn wait_with_timeout(
        &mut self,
        timeout: Duration,
    ) -> Result<Option<std::process::ExitStatus>, HarnessError> {
        match tokio::time::timeout(timeout, self.child.wait()).await {
            Ok(Ok(status)) => {
                self.state = ProcessState::Stopped;
                Ok(Some(status))
            }
            Ok(Err(e)) => Err(HarnessError::Process(e.to_string())),
            Err(_) => Ok(None),
        }
    }

    /// Terminates the entire process group and confirms exit.
    /// Sets `ProcessState::Unknown` if exit cannot be confirmed within the grace + kill window.
    pub async fn terminate_and_confirm(&mut self, grace: Duration) -> ProcessState {
        if self.state == ProcessState::Stopped {
            return ProcessState::Stopped;
        }
        self.state = ProcessState::Stopping;

        #[cfg(unix)]
        {
            use nix::sys::signal::{killpg, Signal};
            use nix::unistd::Pid;
            let pgid = Pid::from_raw(self.pid as i32);
            let _ = killpg(pgid, Signal::SIGTERM);
        }
        #[cfg(not(unix))]
        {
            let _ = self.child.start_kill();
        }

        if let Ok(Ok(_)) = tokio::time::timeout(grace, self.child.wait()).await {
            self.state = ProcessState::Stopped;
            return self.state;
        }

        #[cfg(unix)]
        {
            use nix::sys::signal::{killpg, Signal};
            use nix::unistd::Pid;
            let pgid = Pid::from_raw(self.pid as i32);
            let _ = killpg(pgid, Signal::SIGKILL);
        }
        #[cfg(not(unix))]
        {
            let _ = self.child.kill().await;
        }

        match tokio::time::timeout(Duration::from_secs(2), self.child.wait()).await {
            Ok(Ok(_)) => {
                // Verify process group has no remaining members on Unix.
                #[cfg(unix)]
                {
                    use nix::sys::signal::killpg;
                    use nix::unistd::Pid;
                    let pgid = Pid::from_raw(self.pid as i32);
                    // Wait briefly for kernel to reap grandchildren signaled with SIGKILL.
                    for _ in 0..10 {
                        if killpg(pgid, None).is_err() {
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                    if killpg(pgid, None).is_ok() {
                        self.state = ProcessState::Unknown;
                        return self.state;
                    }
                }
                self.state = ProcessState::Stopped;
            }
            _ => {
                self.state = ProcessState::Unknown;
            }
        }
        self.state
    }
}

/// Launches an external editor detached from ADE Attempt supervision (separate session/PGID).
pub fn launch_external_editor(editor_bin: &str, target_path: &Path) -> Result<u32, HarnessError> {
    let mut cmd = std::process::Command::new(editor_bin);
    cmd.arg(target_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let child = cmd
        .spawn()
        .map_err(|e| HarnessError::Process(format!("launch editor {editor_bin} failed: {e}")))?;
    Ok(child.id())
}
