use neb_ingest::{ImportPlan, IngestService, OrganizeRules};
use sha2::{Digest, Sha256};
use std::{fs, path::PathBuf};

struct Import {
    card: PathBuf,
    primary: PathBuf,
    backup: PathBuf,
    service: IngestService,
    _temp: tempfile::TempDir,
}

impl Import {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let card = temp.path().join("card");
        let primary = temp.path().join("Albums");
        let backup = temp.path().join("Albums2");
        for path in [&card, &primary, &backup] {
            fs::create_dir(path).unwrap();
        }
        fs::write(card.join("A.NEF"), b"original").unwrap();
        Self {
            card,
            primary,
            backup,
            service: IngestService::open(temp.path().join("data")).unwrap(),
            _temp: temp,
        }
    }

    fn plan(&mut self) -> ImportPlan {
        self.service
            .plan_with_options(
                &self.card,
                &self.primary,
                &OrganizeRules::from_legacy_layout("preserve").unwrap(),
                true,
                Some(&self.backup),
            )
            .unwrap()
    }
}

#[test]
fn independent_siblings_on_one_volume_can_reuse_verified_files() {
    let mut import = Import::new();
    for path in [&import.primary, &import.backup] {
        fs::write(path.join("A.NEF"), b"original").unwrap();
    }
    let plan = import.plan();
    let result = import.service.execute(&plan.id).unwrap();
    assert_eq!(result.status, "completed");
    assert_eq!(
        (
            result.duplicates,
            result.backup_copied,
            result.backup_failed
        ),
        (1, 0, 0)
    );
}

#[test]
fn backup_hard_link_to_differently_named_primary_is_not_a_second_copy() {
    let mut import = Import::new();
    let existing = import.primary.join("older.NEF");
    fs::write(&existing, b"original").unwrap();
    let plan = import.plan();
    assert_eq!(plan.items[0].duplicate_path.as_deref(), Some("older.NEF"));
    fs::hard_link(&existing, import.backup.join("A.NEF")).unwrap();
    let result = import.service.execute(&plan.id).unwrap();
    assert_eq!(result.status, "partial");
    assert_eq!(
        (
            result.duplicates,
            result.backup_copied,
            result.backup_failed
        ),
        (1, 0, 1)
    );
    assert!(result.backup_errors[0].contains("硬链接"));
    assert_eq!(fs::read(existing).unwrap(), b"original");
    assert_eq!(fs::read(import.backup.join("A.NEF")).unwrap(), b"original");
    assert_eq!(fs::read(import.card.join("A.NEF")).unwrap(), b"original");
    assert!(!import.primary.join("A.NEF").exists());
}

#[test]
fn backup_hard_link_to_card_does_not_invalidate_the_primary_receipt() {
    let mut import = Import::new();
    fs::hard_link(import.card.join("A.NEF"), import.backup.join("A.NEF")).unwrap();
    let plan = import.plan();
    let result = import.service.execute(&plan.id).unwrap();
    assert_eq!(result.status, "partial");
    assert_eq!(
        (result.copied, result.failed, result.backup_failed),
        (1, 0, 1)
    );
    assert!(result.backup_errors[0].contains("硬链接"));
    assert_eq!(fs::read(import.primary.join("A.NEF")).unwrap(), b"original");
    assert_eq!(fs::read(import.card.join("A.NEF")).unwrap(), b"original");
}

#[test]
fn generated_conflict_name_cannot_reuse_a_primary_hard_link() {
    let mut import = Import::new();
    fs::write(import.primary.join("A.NEF"), b"original").unwrap();
    fs::write(import.backup.join("A.NEF"), b"other").unwrap();
    let sha = hex::encode(Sha256::digest(b"original"));
    let suffix = import.backup.join(format!("A-{}.NEF", &sha[..12]));
    fs::hard_link(import.primary.join("A.NEF"), &suffix).unwrap();
    let plan = import.plan();
    let result = import.service.execute(&plan.id).unwrap();
    assert_eq!((result.duplicates, result.backup_failed), (1, 1));
    assert!(result.backup_errors[0].contains("硬链接"));
    assert_eq!(fs::read(import.backup.join("A.NEF")).unwrap(), b"other");
    assert_eq!(fs::read(suffix).unwrap(), b"original");
}

#[test]
fn linked_sidecar_blocks_the_backup_group_before_first_publication() {
    let mut import = Import::new();
    fs::write(import.card.join("A.xmp"), b"edits").unwrap();
    fs::write(import.primary.join("A.xmp"), b"edits").unwrap();
    fs::hard_link(import.primary.join("A.xmp"), import.backup.join("A.xmp")).unwrap();
    let plan = import.plan();
    let result = import.service.execute(&plan.id).unwrap();
    assert_eq!(result.status, "partial");
    assert_eq!(
        (result.copied, result.duplicates, result.backup_failed),
        (1, 1, 2)
    );
    assert!(result
        .backup_errors
        .iter()
        .all(|error| error.contains("硬链接")));
    assert!(!import.backup.join("A.NEF").exists());
    assert_eq!(fs::read(import.primary.join("A.NEF")).unwrap(), b"original");
    assert_eq!(fs::read(import.backup.join("A.xmp")).unwrap(), b"edits");
}

#[cfg(windows)]
#[test]
fn missing_case_aliases_and_their_descendants_are_rejected_at_review() {
    let mut import = Import::new();
    let base = import.primary.parent().unwrap();
    for (target, backup) in [
        ("Pending", "pending"),
        ("Pending", "pending/secondary"),
        ("pending/primary", "Pending"),
    ] {
        let error = import
            .service
            .plan_with_options(
                &import.card,
                base.join(target),
                &OrganizeRules::from_legacy_layout("preserve").unwrap(),
                true,
                Some(&base.join(backup)),
            )
            .unwrap_err();
        assert!(error.to_string().contains("E_INVALID"), "{error:#}");
        assert!(!base.join(target).exists());
        assert!(!base.join(backup).exists());
    }
}

#[test]
fn replacing_an_existing_backup_anchor_cannot_redirect_a_reviewed_import() {
    let mut import = Import::new();
    let anchor = import.backup.clone();
    import.backup = anchor.join("missing");
    let plan = import.plan();
    let relocated = import.card.join("relocated");
    if let Err(error) = fs::rename(&anchor, &relocated) {
        // A pinned Windows directory may already exclude a rename.
        #[cfg(windows)]
        if matches!(error.raw_os_error(), Some(5 | 32)) {
            assert!(!relocated.exists());
            return;
        }
        panic!("rename failed: {error}");
    }
    fs::create_dir(&anchor).unwrap();
    let error = import.service.execute(&plan.id).unwrap_err();
    assert!(error.to_string().contains("E_INVALID"), "{error:#}");
    assert!(!import.primary.join("A.NEF").exists());
    assert!(!relocated.join("missing").exists());
    assert!(!import.backup.exists());
}
