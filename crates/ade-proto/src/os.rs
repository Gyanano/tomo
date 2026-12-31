//! What differs between the operating systems TOMO runs on.

use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

/// Resolves links. Windows answers with `\\?\C:\…`, which Git and `cmd.exe` do not take, so the
/// short form is used wherever it means the same.
pub fn canonicalize(path: impl AsRef<Path>) -> io::Result<PathBuf> {
    dunce::canonicalize(path)
}

/// Keeps a console window from flashing up for each program that TOMO starts on Windows.
pub fn quiet(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// A command that shows no window.
pub fn command(program: impl AsRef<OsStr>) -> Command {
    let mut cmd = Command::new(program);
    quiet(&mut cmd);
    cmd
}

/// Git, able to handle long paths on Windows.
pub fn git() -> Command {
    let mut cmd = command("git");
    if cfg!(windows) {
        cmd.env("GIT_CONFIG_COUNT", "1")
            .env("GIT_CONFIG_KEY_0", "core.longpaths")
            .env("GIT_CONFIG_VALUE_0", "true");
    }
    cmd
}

/// The line-ending setting for Git, which TOMO otherwise runs without the settings of the user. Git
/// for Windows turns the conversion on, and checkouts of the user would look changed without it.
pub fn git_autocrlf() -> &'static str {
    static SETTING: OnceLock<String> = OnceLock::new();
    if !cfg!(windows) {
        return "core.autocrlf=false";
    }
    SETTING.get_or_init(|| {
        let mut cmd = git();
        cmd.args(["config", "--get", "core.autocrlf"]).current_dir(std::env::temp_dir());
        let out = cmd.output().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_lowercase());
        match out.as_deref() {
            Ok("true") => "core.autocrlf=true".to_string(),
            Ok("input") => "core.autocrlf=input".to_string(),
            _ => "core.autocrlf=false".to_string(),
        }
    })
}

/// Windows names the home folder `USERPROFILE`. Call this first thing in `main`, before any thread.
pub fn set_home() {
    if cfg!(windows) && std::env::var_os("HOME").is_none_or(|h| !Path::new(&h).is_absolute()) {
        if let Some(home) = std::env::var_os("USERPROFILE") {
            std::env::set_var("HOME", home);
        }
    }
}

/// The disk of a file or folder and its number there. It stays the same when the entry is moved, and
/// a new entry at the same path gets another one. Links are not followed.
#[cfg(unix)]
pub fn file_identity(path: &Path) -> io::Result<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::symlink_metadata(path)?;
    Ok((meta.dev(), meta.ino()))
}

#[cfg(windows)]
pub fn file_identity(path: &Path) -> io::Result<(u64, u64)> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT,
    };
    let flags = FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT;
    let file = std::fs::OpenOptions::new().access_mode(0).custom_flags(flags).open(path)?;
    // SAFETY: the handle stays open during the call, and `facts` has the type the call fills.
    let facts = unsafe {
        let mut facts: BY_HANDLE_FILE_INFORMATION = std::mem::zeroed();
        if GetFileInformationByHandle(file.as_raw_handle(), &mut facts) == 0 {
            return Err(io::Error::last_os_error());
        }
        facts
    };
    let number = (u64::from(facts.nFileIndexHigh) << 32) | u64::from(facts.nFileIndexLow);
    Ok((u64::from(facts.dwVolumeSerialNumber), number))
}

/// A path below a folder as Git and people write it, with `/`.
pub fn with_slashes(path: &Path) -> String {
    let text = path.to_string_lossy();
    if cfg!(windows) { text.replace('\\', "/") } else { text.into_owned() }
}

/// Endings of files that Windows can start, best first.
const PROGRAM_ENDINGS: [&str; 4] = ["exe", "com", "cmd", "bat"];

/// Whether the name of a file marks it as a program on Windows.
pub fn has_program_ending(path: &Path) -> bool {
    let ending = path.extension().and_then(OsStr::to_str).unwrap_or_default();
    PROGRAM_ENDINGS.iter().any(|e| ending.eq_ignore_ascii_case(e))
}

/// Files that `name` may stand for in `dir`. npm puts a script without an ending next to the one
/// for Windows, so only names with an ending count there.
pub fn program_files(dir: &Path, name: &str) -> Vec<PathBuf> {
    program_files_on(cfg!(windows), dir, name)
}

fn program_files_on(windows: bool, dir: &Path, name: &str) -> Vec<PathBuf> {
    if !windows || has_program_ending(Path::new(name)) {
        return vec![dir.join(name)];
    }
    PROGRAM_ENDINGS.iter().map(|e| dir.join(format!("{name}.{e}"))).collect()
}

/// What to start for `program`, and the arguments that go before its own. `search` is the `PATH` to
/// look in. Only Windows needs this: programs from npm are batch files there, and those take neither
/// line breaks nor long arguments, so the program behind the file is started instead.
pub fn launch(program: &str, search: Option<&str>) -> (String, Vec<String>) {
    if !cfg!(windows) {
        return (program.to_string(), Vec::new());
    }
    let dirs: Vec<PathBuf> = search.map(|s| std::env::split_paths(s).collect()).unwrap_or_default();
    let find = |name: &str| {
        let found = dirs.iter().filter(|d| d.is_absolute()).flat_map(|d| program_files(d, name));
        found.into_iter().find(|f| f.is_file())
    };
    if matches!(program, "sh" | "bash" | "/bin/sh" | "/bin/bash") {
        return (shell(), Vec::new());
    }
    let path = Path::new(program);
    let path = if path.is_absolute() { Some(path.to_path_buf()) } else { find(program) };
    let Some(path) = path else {
        return (program.to_string(), Vec::new());
    };
    let ending = path.extension().and_then(OsStr::to_str).unwrap_or_default().to_lowercase();
    let script = matches!(ending.as_str(), "cmd" | "bat").then(|| std::fs::read_to_string(&path).ok());
    let target = script.flatten().and_then(|text| behind_batch_file(&text));
    let target = target.and_then(|rel| canonicalize(path.parent()?.join(rel)).ok());
    match target {
        Some(exe) if exe.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")) => (text(&exe), Vec::new()),
        Some(js) => {
            let own = path.parent().map(|d| d.join("node.exe")).filter(|n| n.is_file());
            match own.or_else(|| find("node")) {
                Some(node) => (text(&node), vec![text(&js)]),
                None => (text(&path), Vec::new()),
            }
        }
        None => (text(&path), Vec::new()),
    }
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// The program or script that a batch file of npm or pnpm starts, relative to the file.
fn behind_batch_file(text: &str) -> Option<String> {
    let line = text.lines().rev().find(|l| l.contains("%*"))?;
    let quoted = line.split('"').skip(1).step_by(2);
    let target = quoted.filter_map(|q| {
        let rel = q.strip_prefix("%dp0%").or_else(|| q.strip_prefix("%~dp0"))?;
        Some(rel.trim_start_matches(['\\', '/']).to_string())
    });
    let target = target.last()?;
    let ending = Path::new(&target.replace('\\', "/")).extension()?.to_str()?.to_lowercase();
    let known = matches!(ending.as_str(), "exe" | "js" | "cjs" | "mjs");
    (known && !target.eq_ignore_ascii_case("node.exe")).then_some(target)
}

/// The shell that runs the commands of checks and Bots. Windows has none; Git for Windows, which
/// TOMO needs anyway, brings one along. `bash.exe` of Windows itself is a Linux and does not count.
pub fn shell() -> String {
    static SHELL: OnceLock<String> = OnceLock::new();
    if !cfg!(windows) {
        return "/bin/sh".to_string();
    }
    let found = SHELL.get_or_init(|| {
        let on_path = std::env::var_os("PATH").unwrap_or_default();
        let mut roots: Vec<PathBuf> = std::env::split_paths(&on_path)
            .filter(|d| d.join("git.exe").is_file())
            .flat_map(|d| d.ancestors().skip(1).take(2).map(Path::to_path_buf).collect::<Vec<_>>())
            .collect();
        for base in ["ProgramFiles", "ProgramW6432", "LOCALAPPDATA"] {
            let base = std::env::var_os(base).map(PathBuf::from).unwrap_or_default();
            roots.extend([base.join("Git"), base.join("Programs/Git")]);
        }
        let shells = roots.iter().flat_map(|r| [r.join("bin/bash.exe"), r.join("usr/bin/bash.exe")]);
        shells.into_iter().find(|s| s.is_file()).map_or_else(|| "bash.exe".to_string(), |s| text(&s))
    });
    found.clone()
}

/// A program that does nothing and succeeds.
pub fn nothing() -> (String, Vec<String>) {
    if cfg!(windows) {
        ("cmd.exe".to_string(), vec!["/c".to_string(), "exit 0".to_string()])
    } else {
        ("/usr/bin/true".to_string(), Vec::new())
    }
}

/// What people call this computer.
pub const COMPUTER: &str = if cfg!(target_os = "macos") { "Mac" } else { "computer" };

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_program_behind_a_batch_file() {
        let npm = concat!(
            "@ECHO off\r\nGOTO start\r\n:find_dp0\r\nSET dp0=%~dp0\r\nEXIT /b\r\n:start\r\n",
            "IF EXIST \"%dp0%\\node.exe\" (\r\n  SET \"_prog=%dp0%\\node.exe\"\r\n)\r\n",
            "endLocal & goto #_undefined_# 2>NUL || title %COMSPEC% & \"%_prog%\"  ",
            "\"%dp0%\\node_modules\\@openai\\codex\\bin\\codex.js\" %*\r\n",
        );
        assert_eq!(behind_batch_file(npm).as_deref(), Some("node_modules\\@openai\\codex\\bin\\codex.js"));
        let exe = "@ECHO off\r\n\"%dp0%\\node_modules\\@anthropic-ai\\claude-code\\bin\\claude.exe\"   %*\r\n";
        assert_eq!(
            behind_batch_file(exe).as_deref(),
            Some("node_modules\\@anthropic-ai\\claude-code\\bin\\claude.exe")
        );
        let pnpm = "@IF EXIST \"%~dp0\\node.exe\" (\r\n  \"%~dp0\\node.exe\"  \"%~dp0\\global\\5\\pi.mjs\" %*\r\n) ELSE (\r\n  node  \"%~dp0\\global\\5\\pi.mjs\" %*\r\n)";
        assert_eq!(behind_batch_file(pnpm).as_deref(), Some("global\\5\\pi.mjs"));
        for other in ["\"%NODE_EXE%\" \"%NPM_CLI_JS%\" %*", "volta run %~n0 %*", "@echo hi", "\"%~dp0\\node.exe\" %*"] {
            assert_eq!(behind_batch_file(other), None, "{other}");
        }
    }

    #[test]
    fn only_names_with_an_ending_are_programs_on_windows() {
        let dir = Path::new("d");
        assert_eq!(program_files_on(false, dir, "claude"), [dir.join("claude")]);
        assert_eq!(program_files_on(true, dir, "claude")[0], dir.join("claude.exe"));
        assert!(!program_files_on(true, dir, "claude").contains(&dir.join("claude")));
        assert_eq!(program_files_on(true, dir, "tool.CMD"), [dir.join("tool.CMD")]);
    }

    #[test]
    fn the_shell_runs_commands() {
        let out = command(shell()).args(["-c", "echo hi"]).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "hi");
    }
}
