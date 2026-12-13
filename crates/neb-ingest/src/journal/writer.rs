//! A running snapshot is an interrupted import only once its writer is gone.
//! A process crash releases the OS lock even when the marker is left behind.
use anyhow::{ensure, Context, Result};
use neb_storage::ScopedSource;
use std::{
    fs::{self, File, TryLockError},
    io::ErrorKind,
    path::{Path, PathBuf},
};

pub(super) struct Lease {
    path: PathBuf,
    file: File,
}

// Keep the open marker beside the imports folder, not inside it. On Windows
// a live child handle could otherwise prevent moving an unavailable journal
// folder aside for recovery. Never build a path from deserialized metadata.
fn marker(journal: &Path) -> Option<PathBuf> {
    let id = uuid::Uuid::parse_str(journal.file_stem()?.to_str()?).ok()?;
    Some(
        journal
            .parent()?
            .parent()?
            .join(format!(".import-{id}.active")),
    )
}

impl Lease {
    pub(super) fn acquire(journal: &Path) -> Result<Self> {
        let path = marker(journal).context("E_IO: Invalid journal name")?;
        let file = File::create_new(&path).context("E_IO: Cannot reserve import journal")?;
        let lease = Self { path, file };
        lease
            .file
            .try_lock()
            .context("E_IO: Cannot lock import journal")?;
        Ok(lease)
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        if super::partial::check_owned(&self.file, &self.path).is_ok() {
            let _ = fs::remove_file(&self.path);
        }
    }
}

pub(super) fn active(journal: &Path) -> Result<bool> {
    let Some(path) = marker(journal) else {
        return Ok(false);
    };
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .context("Invalid journal name")?;
    let metadata = match fs::symlink_metadata(&path) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
        result => result?,
    };
    ensure!(metadata.is_file(), "Invalid journal marker");
    let scope = ScopedSource::open(path.parent().context("Missing journal directory")?)?;
    let file = match scope.open_file(name) {
        Ok(file) => file,
        Err(_) if fs::symlink_metadata(&path).is_err_and(|e| e.kind() == ErrorKind::NotFound) => {
            return Ok(false)
        }
        Err(e) => return Err(e),
    };
    match file.try_lock_shared() {
        Ok(()) => Ok(false),
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(e)) => Err(e.into()),
    }
}
