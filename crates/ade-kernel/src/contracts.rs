use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub const MAX_CONTRACT_BYTES: usize = 64 * 1024;
pub const MAX_CONTRACT_PROMPT_EXCERPT_CHARS: usize = 3500;
const HANDOFF_SECTION_HEADER: &str = "## Handoffs & Decisions";
const TRUNC_SUFFIX: &str = "\n...(truncated)\n";

static PLAN_CONTRACT_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContractSummary {
    pub id: String,
    pub title: String,
    pub bytes: usize,
    pub updated_at_ms: u64,
    #[serde(default)]
    pub work_item_ids: Vec<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContractDetail {
    pub id: String,
    pub title: String,
    pub content: String,
    pub bytes: usize,
    pub updated_at_ms: u64,
    pub content_sha256: String,
    #[serde(default)]
    pub work_item_ids: Vec<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ContractError {
    NotFound(String),
    Conflict(String),
    Invalid(String),
    Io(String),
}

impl std::fmt::Display for ContractError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ContractError::NotFound(m)
            | ContractError::Conflict(m)
            | ContractError::Invalid(m)
            | ContractError::Io(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for ContractError {}

/// Validates a contract identifier strictly: 1..=64 ASCII `[A-Za-z0-9_-]`.
/// Rejects path traversal, dots, slashes, whitespace, and control characters.
pub fn validate_contract_id(id: &str) -> Result<(), String> {
    if id.is_empty() || id.len() > 64 {
        return Err("contract_id must be 1..=64 characters".to_string());
    }
    if !id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(format!(
            "contract_id '{id}' must contain only ASCII letters, digits, '-', or '_'"
        ));
    }
    Ok(())
}

pub fn sha256_hex(content: &str) -> String {
    let digest = Sha256::digest(content.as_bytes());
    hex::encode(digest)
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

#[cfg(not(unix))]
fn file_mtime_ms(meta: &fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn extract_title(id: &str, content: &str) -> String {
    for line in content.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("# ") {
            let t = rest.trim();
            if !t.is_empty() {
                return t.chars().take(120).collect();
            }
        }
    }
    id.to_string()
}

fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

#[cfg(unix)]
fn open_contracts_dir_fd(state_dir: &Path, create: bool) -> Result<std::os::fd::OwnedFd, ContractError> {
    use nix::errno::Errno;
    use nix::fcntl::{openat, OFlag};
    use nix::sys::stat::{fchmod, fstat, mkdirat, Mode, SFlag};

    let parent_fd = crate::settings::open_verified_dir_fd(state_dir)
        .map_err(|e| ContractError::Invalid(format!("unsafe state_dir: {e}")))?;

    if create {
        match mkdirat(&parent_fd, "contracts", Mode::from_bits_truncate(0o700)) {
            Ok(()) | Err(Errno::EEXIST) => {}
            Err(e) => {
                return Err(ContractError::Io(format!(
                    "failed to create contracts directory: {e}"
                )));
            }
        }
    }

    let dir_fd = openat(
        &parent_fd,
        "contracts",
        OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
        Mode::empty(),
    )
    .map_err(|e| {
        if e == Errno::ENOENT {
            ContractError::NotFound("contracts directory does not exist".to_string())
        } else {
            ContractError::Invalid(format!("contracts directory is invalid or a symlink: {e}"))
        }
    })?;

    let st = fstat(&dir_fd)
        .map_err(|e| ContractError::Io(format!("failed to fstat contracts directory: {e}")))?;
    let kind = SFlag::from_bits_truncate(st.st_mode);
    if kind.contains(SFlag::S_IFLNK) || !kind.contains(SFlag::S_IFDIR) {
        return Err(ContractError::Invalid(
            "contracts directory is invalid or a symlink".to_string(),
        ));
    }
    if create {
        let _ = fchmod(&dir_fd, Mode::from_bits_truncate(0o700));
    }
    Ok(dir_fd)
}

#[cfg(unix)]
fn read_file_at_fd(dir_fd: &std::os::fd::OwnedFd, file_name: &str) -> Result<(String, u64), ContractError> {
    use nix::errno::Errno;
    use nix::fcntl::{openat, OFlag};
    use nix::sys::stat::{fstat, Mode, SFlag};

    let fd = openat(
        dir_fd,
        file_name,
        OFlag::O_RDONLY | OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK | OFlag::O_CLOEXEC,
        Mode::empty(),
    )
    .map_err(|e| {
        if e == Errno::ENOENT {
            ContractError::NotFound(format!("contract file '{file_name}' not found"))
        } else {
            ContractError::Invalid(format!("refusing to open contract file '{file_name}': {e}"))
        }
    })?;

    let st = fstat(&fd)
        .map_err(|e| ContractError::Io(format!("failed to stat contract file '{file_name}': {e}")))?;
    let kind = SFlag::from_bits_truncate(st.st_mode);
    if kind.contains(SFlag::S_IFLNK) || !kind.contains(SFlag::S_IFREG) {
        return Err(ContractError::Invalid(format!(
            "contract file '{file_name}' is not a regular file"
        )));
    }
    let mtime_ms = (st.st_mtime.max(0) as u64)
        .saturating_mul(1000)
        .saturating_add((st.st_mtime_nsec.max(0) as u64) / 1_000_000);

    let mut file = File::from(fd);
    let mut buf = Vec::new();
    Read::by_ref(&mut file)
        .take((MAX_CONTRACT_BYTES + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|e| ContractError::Io(format!("failed to read contract file: {e}")))?;
    // M9b: Reject oversized or invalid UTF-8 files rather than truncating before CAS hashing.
    if buf.len() > MAX_CONTRACT_BYTES {
        return Err(ContractError::Invalid(format!(
            "contract file '{file_name}' exceeds max size of {MAX_CONTRACT_BYTES} bytes"
        )));
    }
    let content = String::from_utf8(buf).map_err(|_| {
        ContractError::Invalid(format!("contract file '{file_name}' is not valid UTF-8"))
    })?;
    Ok((content, mtime_ms))
}

#[cfg(unix)]
fn write_file_at_fd_atomic(
    dir_fd: &std::os::fd::OwnedFd,
    contract_id: &str,
    content: &str,
    expected_sha256: Option<&str>,
) -> Result<u64, ContractError> {
    use nix::errno::Errno;
    use nix::fcntl::{openat, renameat, AtFlags, OFlag};
    use nix::sys::stat::{fchmod, fstatat, Mode, SFlag};
    use nix::unistd::fsync;

    let file_name = format!("{contract_id}.md");
    match fstatat(dir_fd, file_name.as_str(), AtFlags::AT_SYMLINK_NOFOLLOW) {
        Ok(st) => {
            let kind = SFlag::from_bits_truncate(st.st_mode);
            if kind.contains(SFlag::S_IFLNK) || !kind.contains(SFlag::S_IFREG) {
                return Err(ContractError::Invalid(format!(
                    "refusing to overwrite non-regular or symlink contract '{file_name}'"
                )));
            }
            if let Some(expected) = expected_sha256 {
                let (existing, _) = read_file_at_fd(dir_fd, &file_name)?;
                let actual = sha256_hex(&existing);
                if actual != expected {
                    return Err(ContractError::Conflict(format!(
                        "contract '{contract_id}' changed on disk (expected {expected}, got {actual})"
                    )));
                }
            }
        }
        Err(Errno::ENOENT) => {
            if let Some(expected) = expected_sha256 {
                if !expected.is_empty() {
                    return Err(ContractError::Conflict(format!(
                        "contract '{contract_id}' no longer exists on disk"
                    )));
                }
            }
        }
        Err(e) => {
            return Err(ContractError::Io(format!(
                "failed to inspect contract file '{file_name}': {e}"
            )));
        }
    }

    let seq = PLAN_CONTRACT_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_name = format!(".{contract_id}.tmp.{}.{seq}", std::process::id());
    let tmp_fd = openat(
        dir_fd,
        tmp_name.as_str(),
        OFlag::O_WRONLY | OFlag::O_CREAT | OFlag::O_EXCL | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
        Mode::from_bits_truncate(0o600),
    )
    .map_err(|e| ContractError::Io(format!("failed to create temp contract file: {e}")))?;
    let mut guard = crate::settings::OwnedTempFileGuard::new(dir_fd, tmp_name.clone());

    fchmod(&tmp_fd, Mode::from_bits_truncate(0o600))
        .map_err(|e| ContractError::Io(format!("failed to chmod temp contract file: {e}")))?;

    let mut file = File::from(tmp_fd);
    file.write_all(content.as_bytes())
        .and_then(|_| file.sync_all())
        .map_err(|e| ContractError::Io(format!("failed to write temp contract file: {e}")))?;
    drop(file);

    renameat(dir_fd, tmp_name.as_str(), dir_fd, file_name.as_str())
        .map_err(|e| ContractError::Io(format!("failed to commit contract file: {e}")))?;
    guard.disarm();
    let _ = fsync(dir_fd);

    let st = fstatat(dir_fd, file_name.as_str(), AtFlags::AT_SYMLINK_NOFOLLOW)
        .map_err(|e| ContractError::Io(format!("failed to stat committed contract file: {e}")))?;
    Ok((st.st_mtime.max(0) as u64)
        .saturating_mul(1000)
        .saturating_add((st.st_mtime_nsec.max(0) as u64) / 1_000_000))
}

/// Per-repo shared task contract blackboard rooted at `<state_dir>/contracts`.
/// Uses pinned `O_DIRECTORY | O_NOFOLLOW` dirfds on Unix so reads, writes, chmod, and atomic
/// renames are strictly bound to the verified directory descriptor (M6).
#[derive(Clone, Debug)]
pub struct ContractStore {
    state_dir: PathBuf,
    root: PathBuf,
}

impl ContractStore {
    pub fn new(state_dir: &Path) -> Self {
        Self {
            state_dir: state_dir.to_path_buf(),
            root: state_dir.join("contracts"),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn file_path(&self, contract_id: &str) -> Result<PathBuf, ContractError> {
        validate_contract_id(contract_id).map_err(ContractError::Invalid)?;
        Ok(self.root.join(format!("{contract_id}.md")))
    }

    #[cfg(not(unix))]
    fn ensure_non_unix_dirs_safe(&self) -> Result<(), ContractError> {
        if let Ok(meta) = fs::symlink_metadata(&self.state_dir) {
            if meta.file_type().is_symlink() {
                return Err(ContractError::Invalid("unsafe state_dir symlink".into()));
            }
        }
        if let Ok(meta) = fs::symlink_metadata(&self.root) {
            if meta.file_type().is_symlink() {
                return Err(ContractError::Invalid("unsafe contracts dir symlink".into()));
            }
        }
        Ok(())
    }

    pub fn list(
        &self,
        linked_map: &BTreeMap<u64, String>,
    ) -> Result<Vec<ContractSummary>, ContractError> {
        let mut reverse_links: BTreeMap<String, Vec<u64>> = BTreeMap::new();
        for (&wid, cid) in linked_map {
            reverse_links.entry(cid.clone()).or_default().push(wid);
        }

        #[cfg(unix)]
        {
            let dir_fd = match open_contracts_dir_fd(&self.state_dir, false) {
                Ok(fd) => fd,
                Err(ContractError::NotFound(_)) => return Ok(Vec::new()),
                Err(e) => return Err(e),
            };
            let entries = fs::read_dir(&self.root)
                .map_err(|e| ContractError::Io(format!("failed to read contracts dir: {e}")))?;
            let mut out = Vec::new();
            for entry in entries.flatten() {
                let Ok(name_os) = entry.file_name().into_string() else {
                    continue;
                };
                let Some(id) = name_os.strip_suffix(".md") else {
                    continue;
                };
                if validate_contract_id(id).is_err() {
                    continue;
                }
                let Ok((content, mtime_ms)) = read_file_at_fd(&dir_fd, &name_os) else {
                    continue;
                };
                let work_item_ids = reverse_links.remove(id).unwrap_or_default();
                out.push(ContractSummary {
                    id: id.to_string(),
                    title: extract_title(id, &content),
                    bytes: content.len(),
                    updated_at_ms: mtime_ms,
                    work_item_ids,
                });
            }
            out.sort_by(|a, b| {
                b.updated_at_ms
                    .cmp(&a.updated_at_ms)
                    .then_with(|| a.id.cmp(&b.id))
            });
            Ok(out)
        }

        #[cfg(not(unix))]
        {
            self.ensure_non_unix_dirs_safe()?;
            if !self.root.exists() {
                return Ok(Vec::new());
            }
            let entries = fs::read_dir(&self.root)
                .map_err(|e| ContractError::Io(format!("failed to read contracts dir: {e}")))?;
            let mut out = Vec::new();
            for entry in entries.flatten() {
                let path = entry.path();
                let Ok(meta) = fs::symlink_metadata(&path) else {
                    continue;
                };
                if meta.file_type().is_symlink() || !meta.is_file() {
                    continue;
                }
                let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                let Some(id) = name.strip_suffix(".md") else {
                    continue;
                };
                if validate_contract_id(id).is_err() {
                    continue;
                }
                let content = fs::read_to_string(&path).unwrap_or_default();
                let work_item_ids = reverse_links.remove(id).unwrap_or_default();
                out.push(ContractSummary {
                    id: id.to_string(),
                    title: extract_title(id, &content),
                    bytes: content.len(),
                    updated_at_ms: file_mtime_ms(&meta),
                    work_item_ids,
                });
            }
            out.sort_by(|a, b| {
                b.updated_at_ms
                    .cmp(&a.updated_at_ms)
                    .then_with(|| a.id.cmp(&b.id))
            });
            Ok(out)
        }
    }

    pub fn read(
        &self,
        contract_id: &str,
        work_item_ids: Vec<u64>,
    ) -> Result<ContractDetail, ContractError> {
        validate_contract_id(contract_id).map_err(ContractError::Invalid)?;
        let file_name = format!("{contract_id}.md");

        #[cfg(unix)]
        let (content, updated_at_ms) = {
            let dir_fd = open_contracts_dir_fd(&self.state_dir, false)?;
            read_file_at_fd(&dir_fd, &file_name)?
        };

        #[cfg(not(unix))]
        let (content, updated_at_ms) = {
            self.ensure_non_unix_dirs_safe()?;
            let path = self.root.join(&file_name);
            let meta = fs::symlink_metadata(&path)
                .map_err(|e| ContractError::NotFound(format!("contract '{contract_id}' not found: {e}")))?;
            if meta.file_type().is_symlink() || !meta.is_file() {
                return Err(ContractError::Invalid("contract file is invalid or a symlink".into()));
            }
            let buf = fs::read(&path)
                .map_err(|e| ContractError::Io(format!("failed to read contract: {e}")))?;
            if buf.len() > MAX_CONTRACT_BYTES {
                return Err(ContractError::Invalid(format!(
                    "contract '{contract_id}' exceeds max size of {MAX_CONTRACT_BYTES} bytes"
                )));
            }
            let c = String::from_utf8(buf).map_err(|_| {
                ContractError::Invalid(format!("contract '{contract_id}' is not valid UTF-8"))
            })?;
            (c, file_mtime_ms(&meta))
        };

        Ok(ContractDetail {
            id: contract_id.to_string(),
            title: extract_title(contract_id, &content),
            bytes: content.len(),
            content_sha256: sha256_hex(&content),
            content,
            updated_at_ms,
            work_item_ids,
        })
    }

    pub fn write_atomic(
        &self,
        contract_id: &str,
        content: &str,
        expected_sha256: Option<&str>,
    ) -> Result<ContractDetail, ContractError> {
        self.write_atomic_inner(contract_id, content, expected_sha256, false)
    }

    /// Strict CAS write for external API callers (M9): existing contracts REQUIRE a matching
    /// `expected_sha256`; omitting it succeeds ONLY for create-only (missing file).
    pub fn write_atomic_strict_cas(
        &self,
        contract_id: &str,
        content: &str,
        expected_sha256: Option<&str>,
    ) -> Result<ContractDetail, ContractError> {
        self.write_atomic_inner(contract_id, content, expected_sha256, true)
    }

    fn write_atomic_inner(
        &self,
        contract_id: &str,
        content: &str,
        expected_sha256: Option<&str>,
        require_cas_on_existing: bool,
    ) -> Result<ContractDetail, ContractError> {
        validate_contract_id(contract_id).map_err(ContractError::Invalid)?;
        if content.len() > MAX_CONTRACT_BYTES {
            return Err(ContractError::Invalid(format!(
                "contract exceeds max size of {MAX_CONTRACT_BYTES} bytes (got {})",
                content.len()
            )));
        }

        if require_cas_on_existing {
            match self.read(contract_id, Vec::new()) {
                Ok(existing) => {
                    let Some(exp) = expected_sha256.filter(|s| !s.is_empty()) else {
                        return Err(ContractError::Conflict(format!(
                            "contract '{contract_id}' already exists; expected_sha256 is required"
                        )));
                    };
                    if existing.content_sha256 != exp {
                        return Err(ContractError::Conflict(format!(
                            "contract '{contract_id}' changed on disk (expected {exp}, got {})",
                            existing.content_sha256
                        )));
                    }
                }
                Err(ContractError::NotFound(_)) => {
                    if let Some(exp) = expected_sha256.filter(|s| !s.is_empty()) {
                        return Err(ContractError::Conflict(format!(
                            "contract '{contract_id}' does not exist (expected sha256 {exp})"
                        )));
                    }
                }
                Err(e) => return Err(e),
            }
        }

        #[cfg(unix)]
        let updated_at_ms = {
            let dir_fd = open_contracts_dir_fd(&self.state_dir, true)?;
            write_file_at_fd_atomic(&dir_fd, contract_id, content, expected_sha256)?
        };

        #[cfg(not(unix))]
        let updated_at_ms = {
            // M6: Refuse symlinks and replace atomically via unique sibling temp file + rename.
            if let Ok(meta) = fs::symlink_metadata(&self.state_dir) {
                if meta.file_type().is_symlink() {
                    return Err(ContractError::Invalid("unsafe state_dir symlink".into()));
                }
            }
            if let Ok(meta) = fs::symlink_metadata(&self.root) {
                if meta.file_type().is_symlink() {
                    return Err(ContractError::Invalid("unsafe contracts dir symlink".into()));
                }
            }
            fs::create_dir_all(&self.root)
                .map_err(|e| ContractError::Io(format!("failed to create contracts dir: {e}")))?;
            let path = self.root.join(format!("{contract_id}.md"));
            match fs::symlink_metadata(&path) {
                Ok(meta) => {
                    if meta.file_type().is_symlink() || !meta.is_file() {
                        return Err(ContractError::Invalid(
                            "refusing to overwrite symlink or non-regular contract file".into(),
                        ));
                    }
                    if let Some(expected) = expected_sha256 {
                        let existing = fs::read_to_string(&path).unwrap_or_default();
                        if sha256_hex(&existing) != expected {
                            return Err(ContractError::Conflict("contract changed on disk".into()));
                        }
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    if expected_sha256.is_some_and(|s| !s.is_empty()) {
                        return Err(ContractError::Conflict("contract does not exist".into()));
                    }
                }
                Err(e) => return Err(ContractError::Io(e.to_string())),
            }
            let seq = PLAN_CONTRACT_SEQ.fetch_add(1, Ordering::Relaxed);
            let tmp_path = self
                .root
                .join(format!(".{contract_id}.tmp.{}.{seq}", std::process::id()));
            let mut tmp_file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&tmp_path)
                .map_err(|e| ContractError::Io(format!("failed to create temp contract: {e}")))?;
            if let Err(e) = tmp_file
                .write_all(content.as_bytes())
                .and_then(|_| tmp_file.sync_all())
            {
                let _ = fs::remove_file(&tmp_path);
                return Err(ContractError::Io(format!("failed to write temp contract: {e}")));
            }
            drop(tmp_file);
            if let Err(e) = fs::rename(&tmp_path, &path) {
                let _ = fs::remove_file(&tmp_path);
                return Err(ContractError::Io(format!("failed to commit contract: {e}")));
            }
            now_ms()
        };

        Ok(ContractDetail {
            id: contract_id.to_string(),
            title: extract_title(contract_id, content),
            bytes: content.len(),
            content_sha256: sha256_hex(content),
            content: content.to_string(),
            updated_at_ms,
            work_item_ids: Vec::new(),
        })
    }

    /// Atomically creates a brand-new, collision-resistant plan contract with `O_CREAT | O_EXCL`.
    pub fn create_unique_plan_contract(&self, initial_markdown: &str) -> Result<String, ContractError> {
        self.create_unique_prefixed_contract("plan", initial_markdown)
    }

    /// Atomically creates a unique contract under `prefix` using `O_CREAT | O_EXCL` so existing
    /// user-authored contracts can never be silently overwritten (M9a).
    pub fn create_unique_prefixed_contract(
        &self,
        prefix: &str,
        initial_markdown: &str,
    ) -> Result<String, ContractError> {
        let safe_prefix: String = prefix
            .bytes()
            .filter(|b| b.is_ascii_alphanumeric() || *b == b'-' || *b == b'_')
            .take(36)
            .map(char::from)
            .collect();
        let norm_prefix = if safe_prefix.is_empty() {
            "contract"
        } else {
            safe_prefix.as_str()
        };
        let capped = truncate_utf8_bytes(initial_markdown, MAX_CONTRACT_BYTES);
        #[cfg(unix)]
        {
            use nix::errno::Errno;
            use nix::fcntl::{openat, OFlag};
            use nix::sys::stat::{fchmod, Mode};
            use nix::unistd::fsync;

            let dir_fd = open_contracts_dir_fd(&self.state_dir, true)?;
            for _ in 0..32 {
                let seq = PLAN_CONTRACT_SEQ.fetch_add(1, Ordering::Relaxed);
                let cid = format!("{norm_prefix}-{}-{seq}", now_ms());
                let file_name = format!("{cid}.md");
                match openat(
                    &dir_fd,
                    file_name.as_str(),
                    OFlag::O_WRONLY
                        | OFlag::O_CREAT
                        | OFlag::O_EXCL
                        | OFlag::O_NOFOLLOW
                        | OFlag::O_CLOEXEC,
                    Mode::from_bits_truncate(0o600),
                ) {
                    Ok(fd) => {
                        let mut guard =
                            crate::settings::OwnedTempFileGuard::new(&dir_fd, file_name);
                        let _ = fchmod(&fd, Mode::from_bits_truncate(0o600));
                        let mut file = File::from(fd);
                        file.write_all(capped.as_bytes())
                            .and_then(|_| file.sync_all())
                            .map_err(|e| {
                                ContractError::Io(format!("failed to write plan contract: {e}"))
                            })?;
                        drop(file);
                        guard.disarm();
                        let _ = fsync(&dir_fd);
                        return Ok(cid);
                    }
                    Err(Errno::EEXIST) => continue,
                    Err(e) => {
                        return Err(ContractError::Io(format!(
                            "failed to create unique plan contract: {e}"
                        )));
                    }
                }
            }
            Err(ContractError::Conflict(
                "exhausted attempts to allocate unique plan contract id".to_string(),
            ))
        }

        #[cfg(not(unix))]
        {
            self.ensure_non_unix_dirs_safe()?;
            fs::create_dir_all(&self.root)
                .map_err(|e| ContractError::Io(format!("failed to create contracts dir: {e}")))?;
            for _ in 0..32 {
                let seq = PLAN_CONTRACT_SEQ.fetch_add(1, Ordering::Relaxed);
                let cid = format!("{norm_prefix}-{}-{seq}", now_ms());
                let path = self.root.join(format!("{cid}.md"));
                match std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&path)
                {
                    Ok(mut file) => {
                        file.write_all(capped.as_bytes())
                            .and_then(|_| file.sync_all())
                            .map_err(|e| ContractError::Io(e.to_string()))?;
                        return Ok(cid);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(e) => return Err(ContractError::Io(e.to_string())),
                }
            }
            Err(ContractError::Conflict(
                "exhausted attempts to allocate unique plan contract id".to_string(),
            ))
        }
    }

    /// Creates a contract file only if it does not already exist (atomic no-replace).
    pub fn init_if_missing(
        &self,
        contract_id: &str,
        initial_markdown: &str,
    ) -> Result<bool, ContractError> {
        validate_contract_id(contract_id).map_err(ContractError::Invalid)?;
        let capped = truncate_utf8_bytes(initial_markdown, MAX_CONTRACT_BYTES);
        #[cfg(unix)]
        {
            use nix::errno::Errno;
            use nix::fcntl::{openat, OFlag};
            use nix::sys::stat::{fchmod, Mode};
            use nix::unistd::fsync;

            let dir_fd = open_contracts_dir_fd(&self.state_dir, true)?;
            let file_name = format!("{contract_id}.md");
            match openat(
                &dir_fd,
                file_name.as_str(),
                OFlag::O_WRONLY
                    | OFlag::O_CREAT
                    | OFlag::O_EXCL
                    | OFlag::O_NOFOLLOW
                    | OFlag::O_CLOEXEC,
                Mode::from_bits_truncate(0o600),
            ) {
                Ok(fd) => {
                    let mut guard = crate::settings::OwnedTempFileGuard::new(&dir_fd, file_name);
                    let _ = fchmod(&fd, Mode::from_bits_truncate(0o600));
                    let mut file = File::from(fd);
                    file.write_all(capped.as_bytes())
                        .and_then(|_| file.sync_all())
                        .map_err(|e| ContractError::Io(format!("failed to write contract: {e}")))?;
                    drop(file);
                    guard.disarm();
                    let _ = fsync(&dir_fd);
                    Ok(true)
                }
                Err(Errno::EEXIST) => {
                    // Verify existing target is a regular non-symlink file.
                    let _ = read_file_at_fd(&dir_fd, &file_name)?;
                    Ok(false)
                }
                Err(e) => Err(ContractError::Io(format!("failed to init contract: {e}"))),
            }
        }

        #[cfg(not(unix))]
        {
            self.ensure_non_unix_dirs_safe()?;
            let path = self.file_path(contract_id)?;
            if path.exists() {
                return Ok(false);
            }
            self.write_atomic(contract_id, capped, None)?;
            Ok(true)
        }
    }

    /// Idempotently appends a handoff decision block keyed by `work_item_id`.
    /// Reserves full marker bytes BEFORE clipping `markdown_block` so idempotency never breaks (m3).
    pub fn append_handoff_once(
        &self,
        contract_id: &str,
        work_item_id: u64,
        markdown_block: &str,
    ) -> Result<bool, ContractError> {
        let marker = format!("<!-- handoff:wi-{work_item_id} -->");
        let (mut base, expected_sha) = match self.read(contract_id, Vec::new()) {
            Ok(d) => (d.content, Some(d.content_sha256)),
            Err(ContractError::NotFound(_)) => (
                format!("# Task Contract: {contract_id}\n\n{HANDOFF_SECTION_HEADER}\n"),
                None,
            ),
            Err(e) => return Err(e),
        };
        if base.contains(&marker) {
            return Ok(false);
        }
        if !base.contains(HANDOFF_SECTION_HEADER) {
            if !base.ends_with('\n') {
                base.push('\n');
            }
            base.push('\n');
            base.push_str(HANDOFF_SECTION_HEADER);
            base.push('\n');
        } else if !base.ends_with('\n') {
            base.push('\n');
        }

        let marker_prefix = format!("\n{marker}\n");
        let body = markdown_block.trim();
        let full_block = format!("{marker_prefix}{body}\n");
        let combined = if base.len() + full_block.len() <= MAX_CONTRACT_BYTES {
            format!("{base}{full_block}")
        } else {
            // Reserve the COMPLETE marker prefix + trailing newline + truncation suffix first.
            let min_needed = base.len() + marker_prefix.len() + 1 + TRUNC_SUFFIX.len();
            if min_needed > MAX_CONTRACT_BYTES {
                return Err(ContractError::Conflict(format!(
                    "contract '{contract_id}' capacity reached; cannot append handoff marker for #{work_item_id}"
                )));
            }
            let body_budget = MAX_CONTRACT_BYTES - min_needed;
            let clipped_body = truncate_utf8_bytes(body, body_budget);
            format!("{base}{marker_prefix}{clipped_body}{TRUNC_SUFFIX}")
        };
        debug_assert!(combined.contains(&marker));
        self.write_atomic(contract_id, &combined, expected_sha.as_deref())?;
        Ok(true)
    }

    /// Returns a bounded excerpt suitable for Bot prompt injection, or `None` if missing/empty.
    pub fn read_prompt_excerpt(&self, contract_id: &str) -> Option<String> {
        let detail = self.read(contract_id, Vec::new()).ok()?;
        let trimmed = detail.content.trim();
        if trimmed.is_empty() {
            return None;
        }
        let total = trimmed.chars().count();
        if total <= MAX_CONTRACT_PROMPT_EXCERPT_CHARS {
            Some(trimmed.to_string())
        } else {
            let head: String = trimmed
                .chars()
                .take(MAX_CONTRACT_PROMPT_EXCERPT_CHARS)
                .collect();
            Some(format!("{head}\n...(contract truncated)"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn validates_contract_ids_strictly() {
        assert!(validate_contract_id("task-42").is_ok());
        assert!(validate_contract_id("adopted-wi-7").is_ok());
        assert!(validate_contract_id("Spec_v1-A").is_ok());
        for bad in ["", "../etc", "a/b", "a\\b", "task.md", "has space", "a:b"] {
            assert!(
                validate_contract_id(bad).is_err(),
                "expected '{bad}' to be rejected"
            );
        }
    }

    #[test]
    fn atomic_write_read_list_cas_and_unique_ids() {
        let tmp = TempDir::new().unwrap();
        let store = ContractStore::new(tmp.path());
        let saved = store
            .write_atomic(
                "task-10",
                "# Checkout Contract\n\nKeep API backwards compatible.",
                None,
            )
            .unwrap();
        assert_eq!(saved.id, "task-10");
        assert_eq!(saved.title, "Checkout Contract");

        // Stale SHA-256 must fail with Conflict
        let err = store
            .write_atomic("task-10", "# Tampered", Some("deadbeef"))
            .unwrap_err();
        assert!(matches!(err, ContractError::Conflict(_)));

        // Matching SHA-256 succeeds
        let updated = store
            .write_atomic(
                "task-10",
                "# Checkout Contract\n\nUpdated.",
                Some(&saved.content_sha256),
            )
            .unwrap();
        assert_ne!(updated.content_sha256, saved.content_sha256);

        // Collision-resistant unique plan contract IDs
        let id1 = store.create_unique_plan_contract("# Plan A").unwrap();
        let id2 = store.create_unique_plan_contract("# Plan B").unwrap();
        assert_ne!(id1, id2);

        let mut links = BTreeMap::new();
        links.insert(10, "task-10".to_string());
        let listed = store.list(&links).unwrap();
        assert_eq!(listed.len(), 3);
    }

    #[test]
    fn enforces_size_limit_and_idempotent_handoff_marker_boundary() {
        let tmp = TempDir::new().unwrap();
        let store = ContractStore::new(tmp.path());
        let huge = "x".repeat(MAX_CONTRACT_BYTES + 10);
        assert!(store.write_atomic("task-big", &huge, None).is_err());

        // Near-capacity doc leaving only 10 bytes (< marker length) must return Conflict, NOT truncate marker!
        let near_full = format!("# Full\n\n{HANDOFF_SECTION_HEADER}\n{}", "a".repeat(MAX_CONTRACT_BYTES - 48));
        assert!(near_full.len() <= MAX_CONTRACT_BYTES);
        store.write_atomic("task-full", &near_full, None).unwrap();
        let res = store.append_handoff_once("task-full", 99, "overflowing handoff");
        assert!(matches!(res, Err(ContractError::Conflict(_))));

        assert!(store.init_if_missing("task-1", "# Goal\n\nShip v1.").unwrap());
        assert!(!store.init_if_missing("task-1", "# Different").unwrap());
        assert!(store
            .append_handoff_once("task-1", 1, "### WI #1\nAdded backend endpoint.")
            .unwrap());
        assert!(!store
            .append_handoff_once("task-1", 1, "### WI #1\nDuplicate block.")
            .unwrap());
        let content = store.read("task-1", vec![1]).unwrap().content;
        assert_eq!(content.matches("<!-- handoff:wi-1 -->").count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlinked_state_dir_contracts_dir_and_file() {
        let tmp = TempDir::new().unwrap();
        let outside = TempDir::new().unwrap();
        let target_file = outside.path().join("evil.md");
        fs::write(&target_file, "secret").unwrap();

        // Symlinked state_dir rejected on read & list
        let sym_state = tmp.path().join("sym-state");
        std::os::unix::fs::symlink(outside.path(), &sym_state).unwrap();
        let sym_store = ContractStore::new(&sym_state);
        assert!(sym_store.list(&BTreeMap::new()).is_err());
        assert!(sym_store.read("evil", vec![]).is_err());

        // Symlinked contracts dir rejected
        let store = ContractStore::new(tmp.path());
        std::os::unix::fs::symlink(outside.path(), store.root()).unwrap();
        assert!(store.write_atomic("task-1", "hi", None).is_err());
        assert!(store.list(&BTreeMap::new()).is_err());

        // Symlinked contract file rejected
        fs::remove_file(store.root()).unwrap();
        fs::create_dir_all(store.root()).unwrap();
        std::os::unix::fs::symlink(&target_file, store.root().join("task-2.md")).unwrap();
        assert!(store.read("task-2", vec![]).is_err());
        assert!(store.write_atomic("task-2", "overwrite", None).is_err());
    }
}
