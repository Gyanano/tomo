use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use ade_proto::ProcessState;
use serde::{Deserialize, Serialize};
use tokio::process::{Child, Command};

use crate::driver::is_executable_file;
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

    /// True only if neither the process nor any member of the process group it led still exists.
    pub fn is_group_gone(&self) -> bool {
        if self.boot_id != current_boot_id() {
            return true;
        }
        if self.is_same_process_alive() {
            return false;
        }
        #[cfg(unix)]
        {
            use nix::{errno::Errno, sys::signal::killpg, unistd::Pid};
            i32::try_from(self.pid)
                .is_ok_and(|pid| killpg(Pid::from_raw(pid), None) == Err(Errno::ESRCH))
        }
        // The job of a turn ends all its processes at the latest when Tomo itself ends.
        #[cfg(not(unix))]
        {
            true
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
    // The start time of a process on Windows is exact enough to tell two of them apart.
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        "any-boot".to_string()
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
    #[cfg(windows)]
    {
        job::start_stamp(pid).ok_or_else(|| HarnessError::Process(format!("pid {pid} not found")))
    }
    #[cfg(not(any(unix, windows)))]
    {
        Ok(format!("pid-{pid}"))
    }
}

/// Process trees on Windows: a job holds a process with everything it starts, and ends them all
/// when it is closed.
#[cfg(windows)]
pub(crate) mod job {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};

    use windows_sys::Win32::Foundation::{FILETIME, STILL_ACTIVE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectBasicAccountingInformation,
        JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject, TerminateJobObject,
        JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    pub struct Job(OwnedHandle);

    impl Job {
        /// Puts a process that was just started into a job of its own.
        pub fn holding(process: std::os::windows::io::RawHandle) -> std::io::Result<Self> {
            let fail = std::io::Error::last_os_error;
            // SAFETY: plain calls into the system. The handle is owned from here on, and `limits`
            // outlives the call that reads it.
            unsafe {
                let raw = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if raw.is_null() {
                    return Err(fail());
                }
                let job = Self(OwnedHandle::from_raw_handle(raw));
                let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let size = std::mem::size_of_val(&limits) as u32;
                let set = SetInformationJobObject(
                    raw,
                    JobObjectExtendedLimitInformation,
                    std::ptr::from_ref(&limits).cast(),
                    size,
                );
                if set == 0 {
                    return Err(fail());
                }
                let mut code = 0;
                if AssignProcessToJobObject(raw, process) == 0
                    && (GetExitCodeProcess(process, &mut code) == 0 || code == STILL_ACTIVE as u32)
                {
                    return Err(fail());
                }
                Ok(job)
            }
        }

        pub fn end(&self) {
            // SAFETY: the handle is open as long as `self` lives.
            unsafe { TerminateJobObject(self.0.as_raw_handle(), 1) };
        }

        pub fn is_empty(&self) -> bool {
            // SAFETY: as above, and `facts` is as large as the size says.
            unsafe {
                let mut facts: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = std::mem::zeroed();
                let size = std::mem::size_of_val(&facts) as u32;
                let read = QueryInformationJobObject(
                    self.0.as_raw_handle(),
                    JobObjectBasicAccountingInformation,
                    std::ptr::from_mut(&mut facts).cast(),
                    size,
                    std::ptr::null_mut(),
                );
                read != 0 && facts.ActiveProcesses == 0
            }
        }
    }

    /// When a running process started. `None` once it has ended.
    pub fn start_stamp(pid: u32) -> Option<String> {
        // SAFETY: the handle is checked and owned; the times are plain values.
        unsafe {
            let raw = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if raw.is_null() {
                return None;
            }
            let process = OwnedHandle::from_raw_handle(raw);
            let raw = process.as_raw_handle();
            let mut code = 0;
            if GetExitCodeProcess(raw, &mut code) == 0 || code != STILL_ACTIVE as u32 {
                return None;
            }
            let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
            let (mut start, mut end, mut kernel, mut user) = (zero, zero, zero, zero);
            (GetProcessTimes(raw, &mut start, &mut end, &mut kernel, &mut user) != 0)
                .then(|| format!("{:08x}{:08x}", start.dwHighDateTime, start.dwLowDateTime))
        }
    }
}

/// Supervised child process bound to an isolated process group (`process_group(0)` on Unix).
/// Explicitly separates `KillRequested` from `ConfirmedStopped` (T6 / A03).
pub struct SupervisedProcess {
    child: Child,
    pid: u32,
    identity: Option<ProcessIdentity>,
    state: ProcessState,
    /// The sandbox reads its rules from this file only after the process has started.
    _profile: Option<std::sync::Arc<tempfile::TempPath>>,
    #[cfg(windows)]
    job: job::Job,
}

impl SupervisedProcess {
    pub fn spawn(prepared: &PreparedCommand) -> Result<Self, HarnessError> {
        let (program, first) = ade_proto::os::launch(&prepared.program, prepared.env.get("PATH").map(String::as_str));
        let mut cmd = Command::from(ade_proto::os::command(program));
        cmd.args(first)
            .args(&prepared.args)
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
        #[cfg(windows)]
        let job = {
            let handle = child.raw_handle().ok_or_else(|| HarnessError::Process("the program ended at once".into()))?;
            job::Job::holding(handle).map_err(|e| HarnessError::Process(format!("no job for the program: {e}")))?
        };
        let identity = ProcessIdentity::capture(pid).ok();
        Ok(Self {
            child,
            pid,
            identity,
            state: ProcessState::Running,
            _profile: prepared._profile_guard.clone(),
            #[cfg(windows)]
            job,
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
        // Windows has no polite way to end a program without a window.
        #[cfg(windows)]
        self.job.end();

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
        #[cfg(windows)]
        self.job.end();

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
                #[cfg(windows)]
                {
                    for _ in 0..50 {
                        if self.job.is_empty() {
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                    if !self.job.is_empty() {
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

/// Descriptor for a locally installed GUI or CLI code editor detected by the harness.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetectedEditor {
    pub id: String,
    pub label: String,
    pub command: String,
    pub available: bool,
}

#[cfg(any(target_os = "macos", test))]
const MACOS_APP_EDITORS: &[(&str, &str)] = &[
    ("vscode", "Visual Studio Code"),
    ("cursor", "Cursor"),
    ("zed", "Zed"),
    ("windsurf", "Windsurf"),
    ("rustrover", "RustRover"),
    ("webstorm", "WebStorm"),
    ("xcode", "Xcode"),
    ("antigravity", "Antigravity"),
    ("orca", "Orca"),
];

/// Editors that a command starts. A terminal editor shows nothing without a terminal, which Tomo
/// does not open on Windows.
const CLI_EDITORS: &[(&str, &str, &str)] = if cfg!(windows) {
    &[
        ("cli-code", "VS Code", "code"),
        ("cli-cursor", "Cursor", "cursor"),
        ("cli-zed", "Zed", "zed"),
        ("cli-windsurf", "Windsurf", "windsurf"),
        ("cli-webstorm", "WebStorm", "webstorm"),
        ("cli-rustrover", "RustRover", "rustrover"),
        ("cli-subl", "Sublime Text", "subl"),
    ]
} else {
    &[
        ("cli-code", "VS Code (CLI)", "code"),
        ("cli-cursor", "Cursor (CLI)", "cursor"),
        ("cli-zed", "Zed (CLI)", "zed"),
        ("cli-windsurf", "Windsurf (CLI)", "windsurf"),
        ("cli-subl", "Sublime Text (CLI)", "subl"),
        ("cli-nvim", "Neovim (CLI)", "nvim"),
        ("cli-vim", "Vim (CLI)", "vim"),
    ]
};

/// Where installers on Windows put the commands of editors, whether or not they are on the `PATH`.
fn windows_editor_dirs() -> Vec<PathBuf> {
    [
        ("LOCALAPPDATA", "Programs/Microsoft VS Code/bin"),
        ("ProgramFiles", "Microsoft VS Code/bin"),
        ("LOCALAPPDATA", "Programs/cursor/resources/app/bin"),
        ("LOCALAPPDATA", "Programs/Windsurf/bin"),
        ("LOCALAPPDATA", "Programs/Zed/bin"),
        ("LOCALAPPDATA", "JetBrains/Toolbox/scripts"),
        ("ProgramFiles", "Sublime Text"),
    ]
    .into_iter()
    .filter_map(|(base, rel)| Some(PathBuf::from(std::env::var_os(base)?).join(rel)))
    .collect()
}

fn canonical_editor_binary(path: &Path) -> Option<String> {
    if !is_executable_file(path) {
        return None;
    }
    let canonical = ade_proto::os::canonicalize(path).ok()?;
    if !canonical.is_absolute() || !is_executable_file(&canonical) {
        return None;
    }
    let utf8 = canonical.to_str()?;
    if has_forbidden_editor_chars(utf8) {
        return None;
    }
    Some(utf8.to_string())
}

fn find_cli_editor_command_in(
    bin: &str,
    path_os: Option<&std::ffi::OsStr>,
    home_os: Option<&std::ffi::OsStr>,
) -> Option<String> {
    if let Some(path_val) = path_os {
        for dir in std::env::split_paths(path_val) {
            if !dir.as_os_str().is_empty() && dir.is_absolute() {
                let files = ade_proto::os::program_files(&dir, bin);
                if let Some(resolved) = files.iter().find_map(|f| canonical_editor_binary(f)) {
                    return Some(resolved);
                }
            }
        }
    }
    if let Some(home_val) = home_os {
        let home_path = PathBuf::from(home_val);
        if home_path.is_absolute() {
            let local_bin = home_path.join(".local").join("bin").join(bin);
            if let Some(resolved) = canonical_editor_binary(&local_bin) {
                return Some(resolved);
            }
        }
    }
    None
}

fn find_cli_editor_command(bin: &str) -> Option<String> {
    let mut path = std::ffi::OsString::from(crate::sandbox::effective_tool_path());
    if cfg!(windows) {
        let dirs = std::env::split_paths(&path).chain(windows_editor_dirs()).collect::<Vec<_>>();
        path = std::env::join_paths(dirs).unwrap_or(path);
    }
    find_cli_editor_command_in(bin, Some(&path), std::env::var_os("HOME").as_deref())
}

fn resolve_editor_executable(bin: &str) -> Result<PathBuf, HarnessError> {
    let p = Path::new(bin);
    if p.is_absolute() {
        if !is_executable_file(p) {
            return Err(HarnessError::Process(format!(
                "editor binary is not executable or missing: {bin}"
            )));
        }
        let canonical = ade_proto::os::canonicalize(p).map_err(|e| {
            HarnessError::Process(format!("editor binary failed to canonicalize '{bin}': {e}"))
        })?;
        if !canonical.is_absolute() || !is_executable_file(&canonical) {
            return Err(HarnessError::Process(format!(
                "editor binary is not a valid absolute executable: {}",
                canonical.display()
            )));
        }
        return Ok(canonical);
    }
    let is_bare = !bin.contains('/')
        && !bin.contains('\\')
        && matches!(
            {
                let mut c = p.components();
                (c.next(), c.next())
            },
            (Some(std::path::Component::Normal(_)), None)
        );
    if is_bare {
        if let Some(resolved) = find_cli_editor_command(bin) {
            return Ok(PathBuf::from(resolved));
        }
        return Err(HarnessError::Process(format!(
            "editor binary '{bin}' was not found on this computer. Install it, or set its full path in the settings"
        )));
    }
    Err(HarnessError::Process(format!(
        "editor binary must be an absolute path or bare command name (relative paths rejected): {bin}"
    )))
}

fn detect_installed_editors_in(
    #[allow(unused_variables)] app_dirs: &[PathBuf],
    cli_finder: impl Fn(&str) -> Option<String>,
) -> Vec<DetectedEditor> {
    let mut editors = Vec::new();
    #[cfg(any(target_os = "macos", test))]
    {
        for (id, app_name) in MACOS_APP_EDITORS {
            let bundle_name = format!("{app_name}.app");
            if app_dirs.iter().any(|dir| dir.join(&bundle_name).is_dir()) {
                editors.push(DetectedEditor {
                    id: (*id).to_string(),
                    label: (*app_name).to_string(),
                    command: format!("app:{app_name}"),
                    available: true,
                });
            }
        }
    }
    for (id, label, bin) in CLI_EDITORS {
        if let Some(command) = cli_finder(bin) {
            editors.push(DetectedEditor {
                id: (*id).to_string(),
                label: (*label).to_string(),
                command,
                available: true,
            });
        }
    }
    editors
}

/// Detects locally installed GUI editors (macOS `.app` bundles in `/Applications` and
/// `~/Applications`) and CLI editors in `PATH` or `~/.local/bin`.
pub fn detect_installed_editors() -> Vec<DetectedEditor> {
    let mut app_dirs = Vec::new();
    #[cfg(target_os = "macos")]
    {
        app_dirs.push(PathBuf::from("/Applications"));
        if let Some(home) = std::env::var_os("HOME") {
            app_dirs.push(PathBuf::from(home).join("Applications"));
        }
    }
    detect_installed_editors_in(&app_dirs, find_cli_editor_command)
}

/// Validated external editor launch target returned by [`parse_editor_spec`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParsedEditor {
    MacOsApp(String),
    Executable(String),
}

fn has_forbidden_editor_chars(s: &str) -> bool {
    s.chars()
        .any(|c| c == '\0' || c.is_control() || matches!(c, ';' | '|' | '&' | '$' | '`'))
}

/// Validates and parses an external editor specification into either a macOS `.app` target
/// (`"app:<App Name>"`) or a direct executable binary spec.
///
/// Rejects empty/whitespace-only inputs, leading/trailing whitespace or newlines, NUL/control
/// characters, shell metacharacters, and unsafe `app:` names (non-macOS, leading `-`, `/`, `\`, `..`).
pub fn parse_editor_spec(editor_spec: &str) -> Result<ParsedEditor, HarnessError> {
    if has_forbidden_editor_chars(editor_spec) {
        return Err(HarnessError::Process(
            "editor spec contains forbidden control or shell metacharacters".to_string(),
        ));
    }
    if editor_spec.is_empty() || editor_spec.trim().is_empty() {
        return Err(HarnessError::Process(
            "editor spec must not be empty".to_string(),
        ));
    }
    if editor_spec != editor_spec.trim() {
        return Err(HarnessError::Process(
            "editor spec must not have leading or trailing whitespace".to_string(),
        ));
    }
    if let Some(app_name) = editor_spec.strip_prefix("app:") {
        #[cfg(target_os = "macos")]
        {
            if app_name.is_empty()
                || app_name != app_name.trim()
                || app_name.starts_with('-')
                || app_name.contains('/')
                || app_name.contains('\\')
                || app_name.contains("..")
                || has_forbidden_editor_chars(app_name)
            {
                return Err(HarnessError::Process(format!(
                    "invalid macOS app editor spec: {editor_spec}"
                )));
            }
            return Ok(ParsedEditor::MacOsApp(app_name.to_string()));
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = app_name;
            return Err(HarnessError::Process(
                "app: editor spec is only supported on macOS".to_string(),
            ));
        }
    }
    Ok(ParsedEditor::Executable(editor_spec.to_string()))
}

/// Launches an external editor detached from ADE Attempt supervision (separate session/PGID).
///
/// Accepts either a direct CLI binary path/name or, on macOS, `"app:<App Name>"` which spawns
/// `/usr/bin/open -a <App Name> <target_path>` without invoking a shell and verifies quick exit
/// status so missing applications fail cleanly instead of silently succeeding.
pub fn launch_external_editor(editor_spec: &str, target_path: &Path) -> Result<u32, HarnessError> {
    let target = parse_editor_spec(editor_spec)?;
    match target {
        ParsedEditor::MacOsApp(app_name) => {
            #[cfg(target_os = "macos")]
            {
                use std::io::Read;
                let mut cmd = std::process::Command::new("/usr/bin/open");
                cmd.arg("-a")
                    .arg(&app_name)
                    .arg(target_path)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::piped());
                {
                    use std::os::unix::process::CommandExt;
                    cmd.process_group(0);
                }
                let mut child = cmd.spawn().map_err(|e| {
                    HarnessError::Process(format!("launch editor {editor_spec} failed: {e}"))
                })?;
                let pid = child.id();
                // `/usr/bin/open` is a short-lived launcher; poll up to 400ms to catch immediate
                // failure (e.g. non-existent application bundle) before returning success.
                for _ in 0..20 {
                    if let Some(status) = child.try_wait().map_err(|e| {
                        HarnessError::Process(format!("wait editor {editor_spec} failed: {e}"))
                    })? {
                        if status.success() {
                            return Ok(pid);
                        }
                        let mut err_buf = Vec::new();
                        if let Some(stderr) = child.stderr.take() {
                            let _ = stderr.take(512).read_to_end(&mut err_buf);
                        }
                        let detail = String::from_utf8_lossy(&err_buf).trim().to_string();
                        return Err(HarnessError::Process(if detail.is_empty() {
                            format!("launch editor {editor_spec} failed with status {status}")
                        } else {
                            format!("launch editor {editor_spec} failed ({status}): {detail}")
                        }));
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
                Ok(pid)
            }
            #[cfg(not(target_os = "macos"))]
            {
                let _ = app_name;
                Err(HarnessError::Process(
                    "app: editor spec is only supported on macOS".to_string(),
                ))
            }
        }
        ParsedEditor::Executable(bin) => {
            let resolved = resolve_editor_executable(&bin)?;
            let mut cmd = ade_proto::os::command(&resolved);
            cmd.arg(target_path)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            #[cfg(unix)]
            {
                use std::os::unix::process::CommandExt;
                cmd.process_group(0);
            }
            let child = cmd.spawn().map_err(|e| {
                HarnessError::Process(format!("launch editor {editor_spec} failed: {e}"))
            })?;
            Ok(child.id())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn detect_installed_editors_runs_cleanly_and_deduplicates_apps() {
        let live = detect_installed_editors();
        for ed in &live {
            assert!(ed.available);
            assert!(!ed.id.is_empty());
            assert!(!ed.label.is_empty());
            assert!(!ed.command.is_empty());
            if !ed.command.starts_with("app:") {
                assert!(
                    Path::new(&ed.command).is_absolute(),
                    "detected CLI editor command must be canonical absolute path, got {:?}",
                    ed.command
                );
            }
        }

        let tmp = tempfile::TempDir::new().unwrap();
        let sys_apps = tmp.path().join("sys_apps");
        let user_apps = tmp.path().join("user_apps");
        std::fs::create_dir_all(sys_apps.join("Cursor.app")).unwrap();
        std::fs::create_dir_all(user_apps.join("Cursor.app")).unwrap();
        std::fs::create_dir_all(user_apps.join("Visual Studio Code.app")).unwrap();
        std::fs::create_dir_all(sys_apps.join("Antigravity.app")).unwrap();
        std::fs::create_dir_all(user_apps.join("Orca.app")).unwrap();

        let detected = detect_installed_editors_in(&[sys_apps, user_apps], |bin| match bin {
            "code" => Some("code".to_string()),
            "nvim" => Some("/Users/dev/.local/bin/nvim".to_string()),
            _ => None,
        });

        assert_eq!(
            detected
                .iter()
                .filter(|e| e.id == "cursor")
                .count(),
            1,
            "Cursor.app in both dirs must not duplicate"
        );
        assert!(detected.iter().any(|e| {
            e.id == "vscode"
                && e.label == "Visual Studio Code"
                && e.command == "app:Visual Studio Code"
                && e.available
        }));
        assert!(detected
            .iter()
            .any(|e| e.id == "antigravity" && e.command == "app:Antigravity"));
        assert!(detected
            .iter()
            .any(|e| e.id == "orca" && e.command == "app:Orca"));
        assert!(detected
            .iter()
            .any(|e| e.id == "cli-code" && e.command == "code"));
        assert!(detected
            .iter()
            .any(|e| e.id == "cli-nvim" && e.command == "/Users/dev/.local/bin/nvim"));
    }

    #[test]
    fn editor_spec_validation_rejects_traversal_control_and_metacharacters() {
        for bad in [
            "",
            "   ",
            " code",
            "code ",
            "\ncode",
            "vim\n",
            "vim\r",
            "vim\0",
            "code;rm -rf /",
            "code|cat",
            "code&whoami",
            "code$(id)",
            "code`id`",
            "app:",
            "app:   ",
            "app: Cursor",
            "app:Cursor ",
            " app:Cursor",
            "app:../Evil",
            "app:../../Applications/Evil",
            "app:Foo/Bar",
            "app:Foo\\Bar",
            "app:-n",
            "app:Cursor;id",
            "app:Cursor|cat",
            "app:Cursor&id",
            "app:Cursor$HOME",
            "app:Cursor`id`",
            "app:Cursor\n",
            "app:Cursor\0",
        ] {
            assert!(
                parse_editor_spec(bad).is_err(),
                "expected editor spec {bad:?} to be rejected"
            );
            assert!(
                launch_external_editor(bad, Path::new("/tmp")).is_err(),
                "expected launch_external_editor({bad:?}) to return Err"
            );
        }

        assert_eq!(
            parse_editor_spec("code").unwrap(),
            ParsedEditor::Executable("code".to_string())
        );
        assert_eq!(
            parse_editor_spec("/usr/local/bin/nvim").unwrap(),
            ParsedEditor::Executable("/usr/local/bin/nvim".to_string())
        );
        #[cfg(target_os = "macos")]
        {
            assert_eq!(
                parse_editor_spec("app:Visual Studio Code").unwrap(),
                ParsedEditor::MacOsApp("Visual Studio Code".to_string())
            );
            assert_eq!(
                parse_editor_spec("app:Cursor").unwrap(),
                ParsedEditor::MacOsApp("Cursor".to_string())
            );

            // Non-existent macOS app must fail promptly when `/usr/bin/open -a` exits non-zero (F-10)
            let missing = launch_external_editor(
                "app:NonExistentTomoEditorApp99999",
                Path::new("/tmp"),
            );
            assert!(
                missing.is_err(),
                "expected launching non-existent macOS app to fail with HarnessError::Process"
            );
        }

        // Relative executable paths must be rejected at launch (F-03)
        assert!(launch_external_editor("./evil-editor", Path::new("/tmp")).is_err());
        assert!(launch_external_editor("sub/vim", Path::new("/tmp")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn find_cli_editor_command_returns_canonical_absolute_path_and_ignores_relative_path() {
        use std::ffi::OsStr;
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::TempDir::new().unwrap();
        let abs_dir = tmp.path().join("bin");
        std::fs::create_dir_all(&abs_dir).unwrap();
        let fake_vim = abs_dir.join("vim");
        std::fs::write(&fake_vim, "#!/bin/sh\nexit 0\n").unwrap();
        let mut perms = std::fs::metadata(&fake_vim).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&fake_vim, perms).unwrap();

        let expected = ade_proto::os::canonicalize(&fake_vim)
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        let path_env = format!(".:./rel:{}", abs_dir.display());
        let resolved = find_cli_editor_command_in("vim", Some(OsStr::new(&path_env)), None)
            .expect("should find vim in absolute PATH dir");
        assert_eq!(resolved, expected);
        assert!(Path::new(&resolved).is_absolute());
    }
}
