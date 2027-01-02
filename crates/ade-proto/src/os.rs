//! What differs between the operating systems Tomo runs on.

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

/// Keeps a console window from flashing up for each program that Tomo starts on Windows.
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
        let mut set = vec![("core.longpaths", "true".to_string())];
        set.extend(safe_folders().into_iter().map(|dir| ("safe.directory", dir)));
        cmd.env("GIT_CONFIG_COUNT", set.len().to_string());
        for (n, (key, value)) in set.iter().enumerate() {
            cmd.env(format!("GIT_CONFIG_KEY_{n}"), key).env(format!("GIT_CONFIG_VALUE_{n}"), value);
        }
    }
    cmd
}

/// A value that is asked for again after half a minute, because the user may change it meanwhile.
type Recent<T> = std::sync::Mutex<Option<(std::time::Instant, T)>>;

fn recent<T: Clone>(kept: &Recent<T>, ask: impl FnOnce() -> T) -> T {
    let mut kept = kept.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, value)) = kept.as_ref().filter(|(at, _)| at.elapsed().as_secs() < 30) {
        return value.clone();
    }
    let value = ask();
    *kept = Some((std::time::Instant::now(), value.clone()));
    value
}

/// Folders of another owner that the user told Git to trust, as on disks from an older Windows.
/// Tomo runs Git without the other settings of the user.
fn safe_folders() -> Vec<String> {
    static KEPT: Recent<Vec<String>> = Recent::new(None);
    recent(&KEPT, || {
        let mut cmd = command("git");
        cmd.args(["config", "--global", "--get-all", "safe.directory"]);
        let out = cmd.output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
        out.lines().map(str::trim).filter(|l| !l.is_empty()).take(200).map(str::to_string).collect()
    })
}

/// Folders of the `PATH` as Windows has it now. A program that runs keeps the one from its start,
/// so what was installed since would not be found.
pub fn registry_path() -> Vec<PathBuf> {
    static KEPT: Recent<Vec<PathBuf>> = Recent::new(None);
    if !cfg!(windows) {
        return Vec::new();
    }
    recent(&KEPT, || {
        let keys = [r"HKCU\Environment", r"HKLM\SYSTEM\CurrentControlSet\Control\Session Manager\Environment"];
        let read = |key: &str| {
            let out = command("reg").args(["query", key, "/v", "Path"]).output().ok()?;
            path_in_registry(&String::from_utf8_lossy(&out.stdout), |name| std::env::var(name).ok())
        };
        let all = keys.into_iter().filter_map(read).collect::<Vec<_>>().join(";");
        std::env::split_paths(&all).filter(|d| d.is_absolute()).collect()
    })
}

/// Reads the value from the output of `reg query` and fills in names such as `%USERPROFILE%`.
fn path_in_registry(output: &str, var: impl Fn(&str) -> Option<String>) -> Option<String> {
    let line = output.lines().map(str::trim).find(|l| l.to_ascii_lowercase().starts_with("path "))?;
    let raw = line.split("    ").nth(2)?.trim();
    let mut parts = raw.split('%');
    let mut out = parts.next()?.to_string();
    let mut inside = true;
    for part in parts {
        match (inside, var(part)) {
            (true, Some(value)) => {
                out.push_str(&value);
                inside = false;
            }
            // No name after all, so the sign stays.
            (true, None) => {
                out.push('%');
                out.push_str(part);
            }
            (false, _) => {
                out.push_str(part);
                inside = true;
            }
        }
    }
    Some(out)
}

/// The line-ending setting for Git, which Tomo otherwise runs without the settings of the user. Git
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

/// Windows names the home folder `USERPROFILE`, and the engines keep their files there whatever
/// `HOME` says. Call this first thing in `main`, before any thread.
pub fn set_home() {
    if cfg!(windows) {
        if let Some(home) = std::env::var_os("USERPROFILE") {
            std::env::set_var("HOME", home);
        }
    }
}

/// Whoever touched the keyboard or the mouse this recently sits at the computer.
const AT_DESK_MS: u64 = 2 * 60_000;

/// Whether somebody uses this computer right now.
pub fn at_desk() -> bool {
    // Tests decide it themselves.
    if let Ok(set) = std::env::var("TOMO_AT_DESK") {
        return set == "1";
    }
    untouched_ms().is_some_and(|ms| ms < AT_DESK_MS)
}

#[cfg(target_os = "macos")]
fn untouched_ms() -> Option<u64> {
    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGEventSourceSecondsSinceLastEventType(state: i32, event: u32) -> f64;
    }
    const HARDWARE: i32 = 1;
    const ANY_INPUT: u32 = u32::MAX;
    // SAFETY: the call takes two numbers and returns one.
    let seconds = unsafe { CGEventSourceSecondsSinceLastEventType(HARDWARE, ANY_INPUT) };
    (seconds >= 0.0).then_some((seconds * 1000.0) as u64)
}

#[cfg(windows)]
fn untouched_ms() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::GetTickCount;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    let mut last = LASTINPUTINFO { cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    // SAFETY: `last` has the type the call fills and names its own size.
    let now = unsafe { (GetLastInputInfo(&mut last) != 0).then(|| GetTickCount())? };
    Some(u64::from(now.wrapping_sub(last.dwTime)))
}

#[cfg(not(any(target_os = "macos", windows)))]
fn untouched_ms() -> Option<u64> {
    None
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

/// Name of a program without its folder and the ending that Windows adds, in lower case.
pub fn program_name(program: &str) -> String {
    let base = program.trim().rsplit(['/', '\\']).next().unwrap_or_default().to_lowercase();
    match base.rsplit_once('.') {
        Some((name, ending)) if PROGRAM_ENDINGS.contains(&ending) => name.to_string(),
        _ => base,
    }
}

/// Names that Windows refuses for a file or folder, out of paths with `/`.
pub fn names_windows_refuses<'a>(paths: impl Iterator<Item = &'a str>) -> Vec<String> {
    let refused = |part: &str| {
        let stem = part.split('.').next().unwrap_or_default().trim_end().to_ascii_lowercase();
        let device = matches!(stem.as_str(), "con" | "prn" | "aux" | "nul")
            || (stem.len() == 4
                && (stem.starts_with("com") || stem.starts_with("lpt"))
                && stem.ends_with(|c: char| ('1'..='9').contains(&c)));
        device
            || part.ends_with(['.', ' '])
            || part.chars().any(|c| c.is_control() || r#"<>:"|?*\"#.contains(c))
    };
    paths.filter(|path| path.split('/').any(refused)).map(str::to_string).collect()
}

/// How a command line starts Python 3. On Windows `python3` is often a stub that opens the store.
pub fn python() -> &'static str {
    static PYTHON: OnceLock<&'static str> = OnceLock::new();
    if !cfg!(windows) {
        return "python3";
    }
    PYTHON.get_or_init(|| {
        let mut dirs: Vec<PathBuf> = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).collect();
        dirs.extend(registry_path());
        dirs.retain(|d| !d.to_string_lossy().to_lowercase().contains("windowsapps"));
        let there = |name: &str| dirs.iter().any(|d| d.join(name).is_file());
        match () {
            () if there("python3.exe") => "python3",
            () if there("python.exe") => "python",
            () if there("py.exe") => "py -3",
            () => "python",
        }
    })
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
    // The files of npm itself look their script up in a way of their own.
    let own = path.file_stem().map(|stem| format!("node_modules/npm/bin/{}-cli.js", stem.to_string_lossy().to_lowercase()));
    let target = [target, own].into_iter().flatten().find_map(|rel| canonicalize(path.parent()?.join(rel)).ok());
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
/// Tomo needs anyway, brings one along. `bash.exe` of Windows itself is a Linux and does not count.
pub fn shell() -> String {
    static SHELL: OnceLock<String> = OnceLock::new();
    if !cfg!(windows) {
        return "/bin/sh".to_string();
    }
    let found = SHELL.get_or_init(|| {
        // Some package managers put a stand-in for Git on the `PATH`; Git itself knows where it is.
        let own = command("git").arg("--exec-path").output().ok();
        let own = own.map(|o| PathBuf::from(String::from_utf8_lossy(&o.stdout).trim().to_string()));
        let on_path = std::env::var_os("PATH").unwrap_or_default();
        let mut roots: Vec<PathBuf> = std::env::split_paths(&on_path)
            .filter(|d| d.join("git.exe").is_file())
            .flat_map(|d| d.ancestors().skip(1).take(2).map(Path::to_path_buf).collect::<Vec<_>>())
            .collect();
        roots.extend(own.iter().flat_map(|p| p.ancestors().skip(1).take(3)).map(Path::to_path_buf));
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

/// Makes `link` lead to the folder `target`. Windows gets a junction, which needs no special rights.
pub fn link_dir(target: &Path, link: &Path) -> io::Result<()> {
    let target = canonicalize(target)?;
    #[cfg(unix)]
    return std::os::unix::fs::symlink(target, link);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let text = |p: &Path| p.to_string_lossy().replace('/', "\\");
        let mut cmd = command("cmd.exe");
        cmd.raw_arg(format!("/d /c mklink /J \"{}\" \"{}\"", text(link), text(&target)));
        let out = cmd.output()?;
        match out.status.success() && is_link(link) {
            true => Ok(()),
            false => Err(io::Error::other(String::from_utf8_lossy(&out.stderr).trim().to_string())),
        }
    }
}

/// Whether a path is a link itself, which a junction counts as.
pub fn is_link(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
}

/// Removes a link to a folder. What it leads to stays as it is.
pub fn unlink_dir(link: &Path) -> io::Result<()> {
    if !is_link(link) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "this is not a link"));
    }
    if cfg!(windows) {
        std::fs::remove_dir(link)
    } else {
        std::fs::remove_file(link)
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
    fn reads_the_path_that_windows_keeps() {
        let output = "\r\nHKEY_CURRENT_USER\\Environment\r\n    Path    REG_EXPAND_SZ    %USERPROFILE%\\bin;C:\\50% off;D:\\a b\r\n\r\n";
        let var = |name: &str| (name == "USERPROFILE").then(|| r"C:\Users\u".to_string());
        assert_eq!(path_in_registry(output, var).as_deref(), Some(r"C:\Users\u\bin;C:\50% off;D:\a b"));
        assert_eq!(path_in_registry("ERROR: none", |_| None), None);
    }

    #[test]
    fn programs_are_known_by_their_plain_name() {
        for (program, name) in [
            (r"C:\Program Files\nodejs\npm.CMD", "npm"),
            ("/usr/bin/python3.12", "python3.12"),
            ("PowerShell.exe", "powershell"),
            ("bash", "bash"),
        ] {
            assert_eq!(program_name(program), name);
        }
    }

    #[test]
    fn finds_names_that_windows_refuses() {
        let paths = ["src/a.rs", "docs/12:30.md", "aux.txt", "lib/Com1/x", "end./x", "why?.md", "console.log", "中文 名.txt"];
        let refused = names_windows_refuses(paths.into_iter());
        assert_eq!(refused, ["docs/12:30.md", "aux.txt", "lib/Com1/x", "end./x", "why?.md"]);
    }

    #[test]
    fn a_link_to_a_folder_can_go_without_the_folder() {
        let tmp = std::env::temp_dir().join(format!("tomo link & {}", std::process::id()));
        let (one, other) = (tmp.join("library/drinks/skills/one"), tmp.join("library/drinks/skills/other"));
        for dir in [&one, &other, &tmp.join("bot")] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::write(one.join("SKILL.md"), "one").unwrap();
        std::fs::write(other.join("SKILL.md"), "other").unwrap();
        let (original, link) = (tmp.join("library/drinks"), tmp.join("bot/drinks"));
        link_dir(&original, &link).unwrap();
        assert!(is_link(&link) && !is_link(&original));
        assert_eq!(canonicalize(&link).unwrap(), canonicalize(&original).unwrap());
        assert_eq!(std::fs::read_to_string(link.join("skills/one/SKILL.md")).unwrap(), "one");
        assert_eq!(std::fs::read_to_string(link.join("skills/one/../other/SKILL.md")).unwrap(), "other");
        assert!(unlink_dir(&original).is_err() && link_dir(&original, &link).is_err());
        unlink_dir(&link).unwrap();
        assert!(!link.exists() && one.join("SKILL.md").is_file());
        // Removing a whole folder leaves alone what its links lead to.
        link_dir(&original, &link).unwrap();
        std::fs::remove_dir_all(tmp.join("bot")).unwrap();
        assert!(one.join("SKILL.md").is_file());
        std::fs::remove_dir_all(&tmp).unwrap();
    }

    #[test]
    fn the_shell_runs_commands() {
        let out = command(shell()).args(["-c", "echo hi"]).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "hi");
    }
}
