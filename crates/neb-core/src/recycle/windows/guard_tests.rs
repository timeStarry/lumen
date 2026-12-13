//! Model refusal, a permanent-delete fallback, and failures after a move
//! without ever changing system policies or touching an existing recycle item.
use super::*;

struct Probe {
    _dir: tempfile::TempDir,
    photo: PathBuf,
    recovery: PathBuf,
    key: String,
}

impl Probe {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let photo = dir.path().join("原片.jpg");
        fs::write(&photo, b"sample data").unwrap();
        let recovery = recovery_path(&photo).unwrap();
        let key = file_key(&photo).unwrap();
        Self {
            _dir: dir,
            photo,
            recovery,
            key,
        }
    }

    fn protect(&self, action: impl FnOnce() -> Result<PathBuf>) -> Result<PathBuf> {
        protect(&self.photo, &self.key, &self.recovery, action)
    }

    fn check_original(&self) {
        assert_eq!(fs::read(&self.photo).unwrap(), b"sample data");
        assert_eq!(file_key(&self.photo).unwrap(), self.key);
    }
}

#[test]
fn creates_only_new_non_photo_recovery_links() {
    let p = Probe::new();
    assert_eq!(p.recovery.extension().unwrap(), "recovery");
    fs::write(&p.recovery, b"not ours").unwrap();
    assert!(p.protect(|| panic!("must not ask the Shell")).is_err());
    p.check_original();
    assert_eq!(fs::read(&p.recovery).unwrap(), b"not ours");
}

#[test]
fn cancellation_or_permanent_fallback_preserves_exact_original() {
    for fallback in [false, true] {
        let p = Probe::new();
        let result = p.protect(|| {
            assert_eq!(file_key(&p.recovery)?, p.key);
            if fallback {
                fs::remove_file(&p.photo)?;
            }
            bail!("no receipt")
        });
        assert!(result.is_err());
        p.check_original();
        assert!(!p.recovery.exists());
    }
}

#[test]
fn failure_never_overwrites_a_new_occupant() {
    let p = Probe::new();
    let error = p
        .protect(|| {
            fs::remove_file(&p.photo)?;
            fs::write(&p.photo, b"new photo")?;
            bail!("no receipt")
        })
        .unwrap_err();
    assert!(error.to_string().contains(&*p.recovery.to_string_lossy()));
    assert_eq!(fs::read(&p.photo).unwrap(), b"new photo");
    assert_eq!(file_key(&p.recovery).unwrap(), p.key);
}

#[test]
fn a_missing_recycle_entry_cannot_remove_the_last_link() {
    let p = Probe::new();
    let error = p
        .protect(|| {
            fs::remove_file(&p.photo)?;
            Ok("recycle entry vanished".into())
        })
        .unwrap_err();
    assert!(error.to_string().starts_with("E_RECOVERY:"));
    p.check_original();
    assert!(p.recovery.exists());
}

#[test]
fn failed_cleanup_after_a_move_cannot_be_reported_as_success() {
    let p = Probe::new();
    let destination = p.photo.with_extension("fake-bin");
    let result = run(
        &p.photo,
        &p.key,
        &p.recovery,
        || {
            fs::rename(&p.photo, &destination)?;
            Ok(destination.clone())
        },
        |_, _| bail!("simulated sharing violation"),
    );
    let message = result.unwrap_err().to_string();
    assert!(message.starts_with("E_RECOVERY:"));
    assert!(message.contains(&*p.recovery.to_string_lossy()));
    p.check_original();
    assert_eq!(file_key(&destination).unwrap(), p.key);
}

#[test]
fn switched_recovery_name_is_not_removed() {
    let p = Probe::new();
    let result = p.protect(|| {
        fs::remove_file(&p.recovery)?;
        fs::write(&p.recovery, b"unrelated")?;
        bail!("cancelled")
    });
    assert!(result.is_err());
    p.check_original();
    assert_eq!(fs::read(&p.recovery).unwrap(), b"unrelated");
}
