//! Executes the object a decision was made about (`docs/ade-spec.md` v2.2 §3 Domain 3 B17).
//!
//! A path can point to another file by the time it is executed. The kernel therefore copies the
//! open file into a private directory while hashing it, and only that copy may be executed.

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use tempfile::TempDir;

use crate::error::KernelError;

const COPY_BUFFER_BYTES: usize = 64 * 1024;

/// Kernel-private read-only copy of an executable. The copy is deleted on drop.
#[derive(Debug)]
pub struct PinnedExecutable {
    dir: TempDir,
    name: PathBuf,
    digest: [u8; 32],
}

impl PinnedExecutable {
    /// Copies and hashes `source` in one pass over one open file.
    pub fn pin(source: &Path) -> Result<Self, KernelError> {
        let mut from = File::open(source)?;
        if !from.metadata()?.is_file() {
            return Err(KernelError::InvalidState(format!(
                "{} is not a regular file",
                source.display()
            )));
        }
        let name = PathBuf::from(source.file_name().unwrap_or_default());
        // `TempDir` creates the directory with mode 0700.
        let dir = tempfile::Builder::new().prefix("tomo-exec-").tempdir()?;
        let target = dir.path().join(&name);
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o500);
        let mut to = options.open(&target)?;
        let mut hasher = Sha256::new();
        let mut buffer = vec![0u8; COPY_BUFFER_BYTES];
        loop {
            let n = from.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            hasher.update(&buffer[..n]);
            to.write_all(&buffer[..n])?;
        }
        to.sync_all()?;
        Ok(Self {
            dir,
            name,
            digest: hasher.finalize().into(),
        })
    }

    pub fn digest(&self) -> [u8; 32] {
        self.digest
    }

    /// The only path that may be executed for this decision.
    pub fn path(&self) -> PathBuf {
        self.dir.path().join(&self.name)
    }
}
