//! Prepare all destinations before decoding, stage complete JPEGs in the target
//! directories, then publish each with the same no-replace primitive as exports.

use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

use neb_service::CommandError;
use tempfile::NamedTempFile;

use crate::{error, CliResult};

struct PendingFile {
    requested: PathBuf,
    target: PathBuf,
    temporary: NamedTempFile,
}

fn write_error(path: &Path, err: io::Error) -> CommandError {
    let code = match err.kind() {
        io::ErrorKind::AlreadyExists => "E_EXISTS",
        io::ErrorKind::NotFound => "E_NOT_FOUND",
        _ => "E_IO",
    };
    error(code, format!("Cannot create {}: {err}", path.display()))
}

impl PendingFile {
    fn new(path: &Path) -> CliResult<Self> {
        let Some(name) = path.file_name() else {
            return Err(error("E_INVALID", "An output filename is required"));
        };
        if !path
            .as_os_str()
            .as_encoded_bytes()
            .ends_with(name.as_encoded_bytes())
        {
            return Err(error("E_INVALID", "Output must be a file path"));
        }
        #[cfg(windows)]
        if name.to_string_lossy().contains(':') || name.to_string_lossy().ends_with(['.', ' ']) {
            return Err(error("E_INVALID", "Invalid Windows output filename"));
        }
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let parent = fs::canonicalize(parent).map_err(|e| write_error(path, e))?;
        let target = parent.join(name);
        // Include dangling symlinks. This early check saves a potentially
        // expensive remote read, but never replaces the no-clobber commit.
        match target.symlink_metadata() {
            Ok(_) => {
                return Err(error(
                    "E_EXISTS",
                    format!(
                        "{} already exists. Choose a new output path.",
                        path.display()
                    ),
                ))
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(write_error(path, e)),
        }
        let temporary = NamedTempFile::new_in(parent).map_err(|e| write_error(path, e))?;
        Ok(Self {
            requested: path.to_owned(),
            target,
            temporary,
        })
    }

    fn stage(&mut self, bytes: &[u8]) -> CliResult<()> {
        self.temporary
            .write_all(bytes)
            .and_then(|()| self.temporary.as_file().sync_all())
            .map_err(|e| write_error(&self.requested, e))
    }

    fn publish(self) -> CliResult<PathBuf> {
        self.temporary
            .persist_noclobber(self.target)
            .map_err(|e| write_error(&self.requested, e.error))?;
        Ok(self.requested)
    }
}

pub(crate) struct Outputs {
    main: Option<PendingFile>,
    detail: Option<PendingFile>,
}

impl Outputs {
    pub(crate) fn new(main: Option<&Path>, detail: Option<&Path>) -> CliResult<Self> {
        let main = main.map(PendingFile::new).transpose()?;
        let detail = detail.map(PendingFile::new).transpose()?;
        if let (Some(a), Some(b)) = (&main, &detail) {
            let same = a.target == b.target
                || (cfg!(any(windows, target_os = "macos"))
                    && a.target.to_string_lossy().to_lowercase()
                        == b.target.to_string_lossy().to_lowercase());
            if same {
                return Err(error(
                    "E_INVALID",
                    "Use different paths for the preview and detail crop",
                ));
            }
        }
        Ok(Self { main, detail })
    }

    pub(crate) fn publish(mut self, jpeg: &[u8], detail: Option<&[u8]>) -> CliResult<()> {
        if let Some(file) = &mut self.main {
            file.stage(jpeg)?;
        }
        if let Some(file) = &mut self.detail {
            file.stage(detail.ok_or_else(|| error("E_OPERATION", "No detail crop was rendered"))?)?;
        }
        let published = self.main.map(PendingFile::publish).transpose()?;
        if let Some(file) = self.detail {
            file.publish().map_err(|mut error| {
                // A second process may have won a race after preflight. Never
                // unlink by name here, as the first file could have changed.
                if let Some(path) = published {
                    error
                        .message
                        .push_str(&format!(" Preview saved to {}.", path.display()));
                }
                error
            })?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn existing_detail_or_invalid_pair_leaves_no_output_or_staging_files() {
        let dir = tempfile::tempdir().unwrap();
        let main = dir.path().join("overview.jpg");
        let detail = dir.path().join("detail.jpg");
        fs::write(&detail, b"keep").unwrap();
        let pair = |tail: &Path| Outputs::new(Some(&main), Some(tail));
        assert_eq!(pair(&detail).err().unwrap().code, "E_EXISTS");
        assert_eq!(
            pair(&dir.path().join("./overview.jpg")).err().unwrap().code,
            "E_INVALID"
        );
        assert_eq!(
            pair(&dir.path().join("absent/crop.jpg"))
                .err()
                .unwrap()
                .code,
            "E_NOT_FOUND"
        );
        assert!(pair(&dir.path().join("crop.jpg"))
            .unwrap()
            .publish(b"preview", None)
            .is_err());
        assert_eq!(fs::read(&detail).unwrap(), b"keep");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn only_one_concurrent_publisher_wins() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("preview.jpg");
        let barrier = std::sync::Barrier::new(4);
        let outcomes = std::thread::scope(|scope| {
            let jobs: Vec<_> = (1..=4)
                .map(|value| {
                    let output = Outputs::new(Some(&target), None).unwrap();
                    let ready = &barrier;
                    scope.spawn(move || {
                        ready.wait();
                        output.publish(&[value; 4096], None).map(|()| value)
                    })
                })
                .collect();
            jobs.into_iter()
                .map(|job| job.join().unwrap())
                .collect::<Vec<_>>()
        });
        let winners = outcomes
            .iter()
            .filter_map(|r| r.as_ref().ok())
            .collect::<Vec<_>>();
        assert_eq!(winners.len(), 1);
        assert_eq!(fs::read(&target).unwrap(), vec![*winners[0]; 4096]);
        assert!(outcomes
            .iter()
            .filter_map(|r| r.as_ref().err())
            .all(|e| e.code == "E_EXISTS"));
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn late_detail_collision_reports_completed_output_and_preserves_the_competing_file() {
        let dir = tempfile::tempdir().unwrap();
        let main = dir.path().join("overview.jpg");
        let detail = dir.path().join("crop.jpg");
        let pair = Outputs::new(Some(&main), Some(&detail)).unwrap();
        fs::write(&detail, b"other process").unwrap();
        let err = pair.publish(b"preview", Some(b"crop")).unwrap_err();
        assert_eq!(err.code, "E_EXISTS");
        assert!(err.message.contains("overview.jpg"));
        assert_eq!(fs::read(&main).unwrap(), b"preview");
        assert_eq!(fs::read(&detail).unwrap(), b"other process");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    }
}
