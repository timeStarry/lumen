//! Shared finalization for JPEG renders and byte-preserving original exports.
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

pub(super) fn parent(destination: &Path) -> Result<&Path> {
    ensure!(
        !destination.as_os_str().is_empty(),
        "E_INVALID: Export destination is required"
    );
    Ok(destination
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new(".")))
}

pub(super) fn check_name(destination: &Path) -> Result<()> {
    match fs::symlink_metadata(destination) {
        Ok(_) => bail!("E_EXISTS: Export destination already exists"),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).context("E_IO: Cannot inspect export destination"),
    }
}

pub(super) fn commit(
    temp: NamedTempFile,
    destination: &Path,
    recheck: impl FnOnce() -> Result<()>,
) -> Result<PathBuf> {
    temp.as_file()
        .sync_all()
        .context("E_IO: Cannot flush the export")?;
    recheck()?;
    if let Err(error) = temp.persist_noclobber(destination) {
        if error.error.kind() == io::ErrorKind::AlreadyExists {
            bail!("E_EXISTS: Export destination already exists");
        }
        return Err(error.error).context("E_IO: Cannot publish export without replacement");
    }
    Ok(dunce::canonicalize(destination).unwrap_or_else(|_| destination.to_path_buf()))
}

/// Expected properties of the chosen revision. A catalog size of zero means
/// a remote listing omitted its length. A finished original must contain data.
#[derive(Default, Clone, Copy)]
pub struct OriginalIntegrity<'a> {
    pub size: Option<u64>,
    pub sha256: Option<&'a str>,
}

impl OriginalIntegrity<'_> {
    /// Verify while streaming into an unpublished export or cache reservation.
    pub fn copy_to(self, mut reader: impl Read, mut writer: impl Write) -> Result<u64> {
        if self.sha256.is_some() {
            return self.copy_with_sha256(reader, writer).map(|(size, _)| size);
        }
        let copied = io::copy(&mut reader, &mut writer).map_err(copy_error)?;
        self.check_size(copied)?;
        Ok(copied)
    }

    /// An explicit refresh can index a new revision in the same pass.
    pub fn copy_with_sha256(
        self,
        mut reader: impl Read,
        mut writer: impl Write,
    ) -> Result<(u64, String)> {
        let mut hash = Sha256::new();
        let mut buffer = vec![0; 256 * 1024];
        let mut bytes = 0;
        loop {
            let count = match reader.read(&mut buffer) {
                Ok(0) => break,
                Ok(count) => count,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(copy_error(error)),
            };
            writer.write_all(&buffer[..count]).map_err(copy_error)?;
            hash.update(&buffer[..count]);
            bytes += count as u64;
        }
        self.check_size(bytes)?;
        let actual = hex::encode(hash.finalize());
        ensure!(
            self.sha256.is_none_or(|expected| actual.eq_ignore_ascii_case(expected)),
            "E_CHECKSUM: Original differs from its indexed SHA-256. Verify the source before refreshing it"
        );
        Ok((bytes, actual))
    }

    fn check_size(self, copied: u64) -> Result<()> {
        ensure!(
            copied > 0 && self.size.is_none_or(|size| size == 0 || size == copied),
            "E_CONFLICT: Original is empty or its size changed. Rescan before retrying"
        );
        Ok(())
    }

    pub fn export_reader(self, reader: impl Read, destination: &Path) -> Result<Value> {
        self.export_checked(reader, destination, || Ok(()))
    }

    pub fn export_file(self, source: &Path, destination: &Path) -> Result<Value> {
        ensure!(
            fs::metadata(source)
                .context("E_NOT_FOUND: Original image file is unavailable")?
                .is_file(),
            "E_INVALID: Original source is not a file"
        );
        let file = File::open(source).context("E_IO: Cannot open original image file")?;
        let before = file.metadata().context("E_IO: Cannot inspect original")?;
        ensure!(before.is_file(), "E_INVALID: Original source is not a file");
        ensure!(
            before.len() > 0
                && self
                    .size
                    .is_none_or(|size| size == 0 || size == before.len()),
            "E_CONFLICT: Original is empty or its size changed. Rescan before retrying"
        );
        let expected = Self {
            size: Some(before.len()),
            ..self
        };
        expected.export_checked(&file, destination, || {
            let after = file.metadata().context("E_IO: Cannot recheck original")?;
            ensure!(
                before.len() == after.len() && before.modified().ok() == after.modified().ok(),
                "E_CONFLICT: Original changed while exporting. Retry after it stops changing"
            );
            Ok(())
        })
    }

    fn export_checked(
        self,
        reader: impl Read,
        destination: &Path,
        recheck: impl FnOnce() -> Result<()>,
    ) -> Result<Value> {
        let parent = parent(destination)?;
        check_name(destination)?;
        ensure!(
            parent.is_dir(),
            "E_NOT_FOUND: Export destination folder does not exist"
        );
        let mut temp = NamedTempFile::new_in(parent).context("E_IO: Cannot stage export")?;
        let copied = self.copy_to(reader, temp.as_file_mut())?;
        let path = commit(temp, destination, recheck)?;
        Ok(json!({"path": path.to_string_lossy(), "bytes": copied}))
    }
}

fn copy_error(error: io::Error) -> anyhow::Error {
    if error.kind() == io::ErrorKind::InvalidData && error.to_string().starts_with("E_LIMIT:") {
        return error.into();
    }
    anyhow::Error::new(error).context("E_IO: Cannot copy the complete original")
}

pub fn export_original_file(source: &Path, destination: &Path) -> Result<Value> {
    OriginalIntegrity::default().export_file(source, destination)
}

pub fn export_original_from_reader(
    reader: impl Read,
    expected_size: Option<u64>,
    destination: &Path,
) -> Result<Value> {
    OriginalIntegrity {
        size: expected_size,
        sha256: None,
    }
    .export_reader(reader, destination)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commit_only_reports_a_name_conflict_for_an_existing_destination() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("occupied.jpg");
        fs::write(&path, b"unrelated").unwrap();
        let error = commit(NamedTempFile::new_in(folder.path()).unwrap(), &path, || {
            Ok(())
        })
        .unwrap_err();
        assert!(error.to_string().starts_with("E_EXISTS:"), "{error:#}");
        assert_eq!(fs::read(&path).unwrap(), b"unrelated");
        let missing = folder.path().join("absent").join("photo.jpg");
        let error = commit(
            NamedTempFile::new_in(folder.path()).unwrap(),
            &missing,
            || Ok(()),
        )
        .unwrap_err();
        assert!(error.to_string().starts_with("E_IO:"), "{error:#}");
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
    }

    #[test]
    fn incomplete_or_wrong_originals_never_leave_a_final_or_partial_file() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("photo.nef");
        let hash = hex::encode(Sha256::digest(b"first"));
        for (body, size, digest, code) in [
            (&b""[..], None, None, "E_CONFLICT:"),
            (&b"cut"[..], Some(5), None, "E_CONFLICT:"),
            (&b"other"[..], Some(5), Some(hash.as_str()), "E_CHECKSUM:"),
        ] {
            let error = OriginalIntegrity {
                size,
                sha256: digest,
            }
            .export_reader(body, &path)
            .unwrap_err();
            assert!(error.to_string().starts_with(code), "{error:#}");
            assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 0);
        }
        OriginalIntegrity {
            size: None,
            sha256: Some(&hash),
        }
        .export_reader(&b"first"[..], &path)
        .unwrap();
        assert_eq!(fs::read(path).unwrap(), b"first");
    }
}
