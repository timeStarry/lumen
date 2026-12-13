//! A publication witness never crosses IPC or the persistent import journal.
//! An unavailable identity forces a digest read of the target, not the card.
use anyhow::{ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::{
    fs::{File, Metadata},
    io::Read,
    path::Path,
    time::SystemTime,
};

type Identify = fn(&File) -> Result<(u64, u64)>;

#[derive(Clone, Copy)]
pub(crate) struct Evidence {
    id: (u64, u64),
    modified: SystemTime,
    identify: Identify,
}

/// A copied file owns the new batch; a duplicate keeps its previous owner.
/// Both must still identify the bytes in the original verification receipt.
#[derive(Clone, Copy)]
pub struct LocalImportFile<'a> {
    pub(crate) path: &'a Path,
    pub(crate) size: u64,
    pub(crate) sha256: &'a str,
    pub(crate) copied: bool,
    evidence: Option<Evidence>,
}

const CHANGED: &str = "E_CONFLICT: Imported file changed after verification; refresh the library";

fn open(path: &Path) -> Result<(File, Metadata)> {
    let mut options = File::options();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::{
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE, FILE_SHARE_READ,
        };
        options
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
            .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_DELETE.0);
    }
    let file = options.open(path).context(CHANGED)?;
    let meta = file.metadata()?;
    ensure!(meta.is_file() && !meta.is_symlink(), CHANGED);
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        ensure!(
            meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0,
            CHANGED
        );
    }
    Ok((file, meta))
}

pub(crate) struct VerifiedFile {
    path: std::path::PathBuf,
    modified: SystemTime,
    evidence: Option<Evidence>,
}

impl VerifiedFile {
    pub fn recheck(&self, size: u64, sha: &str) -> Result<()> {
        let mut receipt = LocalImportFile::new(&self.path, size, sha, true);
        receipt.evidence = self.evidence;
        receipt.verify(&self.path, self.modified).map(drop)
    }
}

impl<'a> LocalImportFile<'a> {
    pub fn new(path: &'a Path, size: u64, sha256: &'a str, copied: bool) -> Self {
        Self {
            path,
            size,
            sha256,
            copied,
            evidence: None,
        }
    }

    /// Use one platform-specific identity reader for publication and lookup.
    /// No handle is retained past the bounded inspection of a single file.
    pub fn with_version(
        mut self,
        id: (u64, u64),
        modified: SystemTime,
        identify: Identify,
    ) -> Self {
        if id.1 != 0 {
            self.evidence = Some(Evidence {
                id,
                modified,
                identify,
            });
        }
        self
    }

    pub(crate) fn verify(self, path: &Path, inspected: SystemTime) -> Result<VerifiedFile> {
        let (mut file, before) = open(path)?;
        let modified = before.modified()?;
        ensure!(before.len() == self.size && modified == inspected, CHANGED);
        let verified = |evidence| VerifiedFile {
            path: path.to_owned(),
            modified,
            evidence,
        };
        if let Some(version) = self.evidence {
            if let Ok(id) = (version.identify)(&file) {
                if id.1 != 0 {
                    ensure!(version.id == id, CHANGED);
                    if version.modified == modified {
                        return Ok(verified(Some(version)));
                    }
                }
            }
        }
        // Some shares expose no stable file index. Some filesystems also
        // finalize last-write time only on close. Neither is an identity proof.
        let mut hash = Sha256::new();
        let mut buf = vec![0; 128 * 1024];
        let mut size = 0u64;
        loop {
            let n = file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            size += n as u64;
            ensure!(size <= self.size, CHANGED);
            hash.update(&buf[..n]);
        }
        let after = file.metadata()?;
        ensure!(
            size == self.size
                && after.len() == size
                && after.modified()? == modified
                && hex::encode(hash.finalize()) == self.sha256,
            CHANGED
        );
        let (current, now) = open(path)?;
        ensure!(now.len() == size && now.modified()? == modified, CHANGED);
        if let Some(version) = self.evidence {
            if let Ok(id) = (version.identify)(&current) {
                if id.1 != 0 {
                    ensure!(id == version.id, CHANGED);
                    return Ok(verified(Some(Evidence {
                        modified,
                        ..version
                    })));
                }
            }
        }
        Ok(verified(None))
    }
}
