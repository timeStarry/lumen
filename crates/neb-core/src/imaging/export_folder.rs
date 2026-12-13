//! A preset may create one automatic subfolder next to the selected photo.
//! Treat that extra component as untrusted, even if the directory already exists.
use anyhow::{bail, ensure, Context, Result};
use std::{fs, io, path::Path};

#[derive(Debug)]
pub(super) struct AutoFolder<'a> {
    path: &'a Path,
    #[cfg(windows)]
    _pinned: fs::File,
    #[cfg(unix)]
    identity: (u64, u64),
}

impl<'a> AutoFolder<'a> {
    pub(super) fn prepare(path: &'a Path) -> Result<Self> {
        if let Err(error) = fs::symlink_metadata(path) {
            if error.kind() != io::ErrorKind::NotFound {
                return Err(error).context("E_IO: Cannot inspect export subfolder");
            }
            match fs::create_dir(path) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    bail!("E_NOT_FOUND: The parent of the export subfolder does not exist")
                }
                Err(error) => return Err(error).context("E_IO: Cannot create export subfolder"),
            }
        }
        let info = checked_metadata(path)?;
        #[cfg(windows)]
        let pinned = {
            use std::os::windows::fs::OpenOptionsExt;
            use windows::Win32::Storage::FileSystem::{
                FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
                FILE_SHARE_WRITE,
            };
            // Hold this directory without sharing DELETE through publication.
            // Attribute-only handles do not prevent a rename, so request read
            // access. Open the reparse point itself if it raced the first check.
            let file = fs::OpenOptions::new()
                .read(true)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
                .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0)
                .open(path)
                .context("E_IO: Cannot pin the export subfolder")?;
            check_kind(&file.metadata()?)?;
            file
        };
        #[cfg(not(unix))]
        let _ = info;
        Ok(Self {
            path,
            #[cfg(windows)]
            _pinned: pinned,
            #[cfg(unix)]
            identity: identity(&info),
        })
    }

    /// Recheck after rendering and immediately before publishing.
    pub(super) fn check(&self) -> Result<()> {
        let info = checked_metadata(self.path)?;
        #[cfg(unix)]
        ensure!(
            identity(&info) == self.identity,
            "E_PATH: The export subfolder changed while rendering"
        );
        #[cfg(not(unix))]
        let _ = info;
        Ok(())
    }
}

#[cfg(unix)]
fn identity(info: &fs::Metadata) -> (u64, u64) {
    use std::os::unix::fs::MetadataExt;
    (info.dev(), info.ino())
}

fn checked_metadata(path: &Path) -> Result<fs::Metadata> {
    let info = fs::symlink_metadata(path).context("E_IO: Cannot inspect export subfolder")?;
    check_kind(&info)?;
    Ok(info)
}

fn check_kind(info: &fs::Metadata) -> Result<()> {
    ensure!(
        info.is_dir() && !info.is_symlink(),
        "E_PATH: Automatic export subfolder must be a directory without links"
    );
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        ensure!(
            info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0,
            "E_PATH: Automatic export subfolder cannot be a junction or reparse point"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_only_one_level_and_allows_reusing_that_real_directory() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("edits");
        assert!(AutoFolder::prepare(&folder.join("escaped")).is_err());
        assert!(!folder.exists());
        AutoFolder::prepare(&folder).unwrap().check().unwrap();
        let guard = AutoFolder::prepare(&folder).unwrap();
        fs::write(folder.join("fixture.jpg"), b"photo").unwrap();
        guard.check().unwrap();
        let moved = root.path().join("moved");
        #[cfg(windows)]
        assert!(fs::rename(&folder, &moved).is_err());
        #[cfg(unix)]
        {
            fs::rename(&folder, &moved).unwrap();
            fs::create_dir(&folder).unwrap();
            assert!(guard.check().is_err());
        }
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn rejects_a_link_in_place_of_the_automatic_export_subfolder() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let folder = root.path().join("edits");
        #[cfg(unix)]
        std::os::unix::fs::symlink(outside.path(), &folder).unwrap();
        #[cfg(windows)]
        {
            // A directory junction works without Developer Mode or elevation.
            let output = std::process::Command::new("powershell.exe")
                .args(["-NoProfile", "-NonInteractive", "-Command"])
                .arg("New-Item -ItemType Junction -Path $env:LUMEN_TEST_LINK -Target $env:LUMEN_TEST_TARGET -ErrorAction Stop | Out-Null")
                .env("LUMEN_TEST_LINK", &folder)
                .env("LUMEN_TEST_TARGET", outside.path())
                .output().unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        let error = AutoFolder::prepare(&folder).unwrap_err();
        assert!(error.to_string().starts_with("E_PATH:"), "{error:#}");
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
        #[cfg(windows)]
        fs::remove_dir(folder).unwrap();
    }
}
