//! Physical file identity distinguishes an alias on a case-insensitive volume
//! from a second, independent file with the same case-folded extension.
use super::MAX_XMP_BYTES;
use anyhow::{ensure, Context, Result};
use std::{
    fs::{self, File, Metadata},
    io::{ErrorKind, Read, Seek},
    path::Path,
    time::SystemTime,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Identity(u64, u64);

pub(super) struct Source {
    file: File,
    pub id: Identity,
    size: u64,
    modified: SystemTime,
}

fn reject_link(meta: &Metadata) -> Result<()> {
    ensure!(!meta.is_symlink(), "E_PATH: XMP path is a symbolic link");
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        ensure!(
            meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0,
            "E_PATH: XMP path is a Windows reparse point"
        );
    }
    Ok(())
}

pub(super) fn check_parent(parent: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(parent).context("E_OFFLINE: Image folder is unavailable")?;
    reject_link(&meta)?;
    ensure!(meta.is_dir(), "E_PATH: Invalid XMP folder");
    Ok(())
}

fn check_file(meta: &Metadata) -> Result<()> {
    reject_link(meta)?;
    ensure!(meta.is_file(), "E_PATH: XMP sidecar must be a regular file");
    ensure!(
        meta.len() <= MAX_XMP_BYTES,
        "E_LIMIT: XMP sidecar exceeds 2 MiB limit"
    );
    Ok(())
}

#[cfg(unix)]
fn identity(_: &File, meta: &Metadata) -> Result<Identity> {
    use std::os::unix::fs::MetadataExt;
    ensure!(meta.ino() != 0, "E_PATH: XMP file identity unavailable");
    ensure!(
        meta.nlink() == 1,
        "E_PATH: XMP sidecar must not be a hard link"
    );
    Ok(Identity(meta.dev(), meta.ino()))
}

#[cfg(windows)]
fn identity(file: &File, _: &Metadata) -> Result<Identity> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION},
    };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: file owns the handle throughout this call, and info is writable.
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }
        .context("E_IO: Cannot verify XMP file identity")?;
    let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    ensure!(index != 0, "E_PATH: XMP file identity unavailable");
    ensure!(
        info.nNumberOfLinks == 1,
        "E_PATH: XMP sidecar must not be a hard link"
    );
    Ok(Identity(u64::from(info.dwVolumeSerialNumber), index))
}

pub(super) fn open(path: &Path) -> Result<Option<Source>> {
    let before = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).context("E_IO: Cannot inspect XMP candidate"),
    };
    check_file(&before)?;
    let mut options = File::options();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // A replacement FIFO must not block a scan between lstat and open.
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
    let file = options
        .open(path)
        .context("E_IO: Cannot open XMP sidecar without following links")?;
    let meta = file
        .metadata()
        .context("E_IO: Cannot inspect opened XMP sidecar")?;
    check_file(&meta)?;
    let id = identity(&file, &meta)?;
    #[cfg(unix)]
    ensure!(
        id == identity(&file, &before)?,
        "E_CONFLICT: XMP changed during lookup"
    );
    Ok(Some(Source {
        file,
        id,
        size: meta.len(),
        modified: meta
            .modified()
            .context("E_IO: Cannot verify XMP modification time")?,
    }))
}

impl Source {
    pub(super) fn read(&self) -> Result<String> {
        let mut file = &self.file;
        file.rewind().context("E_IO: Cannot seek XMP sidecar")?;
        let mut bytes = Vec::with_capacity(self.size as usize);
        file.take(MAX_XMP_BYTES + 1)
            .read_to_end(&mut bytes)
            .context("E_IO: Cannot read XMP sidecar")?;
        ensure!(
            bytes.len() as u64 <= MAX_XMP_BYTES,
            "E_LIMIT: XMP sidecar exceeds 2 MiB limit"
        );
        let meta = self
            .file
            .metadata()
            .context("E_IO: Cannot recheck XMP sidecar")?;
        ensure!(
            bytes.len() as u64 == self.size
                && meta.len() == self.size
                && meta.modified().ok() == Some(self.modified)
                && identity(&self.file, &meta)? == self.id,
            "E_CONFLICT: XMP changed while reading"
        );
        String::from_utf8(bytes).context("E_INVALID: XMP sidecar is not valid UTF-8")
    }
}
