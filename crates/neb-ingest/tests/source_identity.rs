use neb_ingest::{ExecuteOptions, IngestService, OrganizeRules};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    time::{Duration, UNIX_EPOCH},
};

struct Fixture {
    root: tempfile::TempDir,
    card: PathBuf,
    primary: PathBuf,
    backup: PathBuf,
    ingest: IngestService,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let card = root.path().join("card");
        fs::create_dir(&card).unwrap();
        Self {
            primary: root.path().join("library"),
            backup: root.path().join("backup"),
            ingest: IngestService::open(root.path().join("state")).unwrap(),
            root,
            card,
        }
    }

    fn review(&mut self) -> neb_ingest::ImportPlan {
        self.ingest
            .plan_with_options(
                &self.card,
                &self.primary,
                &OrganizeRules::from_legacy_layout("preserve").unwrap(),
                true,
                Some(&self.backup),
            )
            .unwrap()
    }

    fn replace(&self, name: &str) {
        let path = self.card.join(name);
        let before = fs::metadata(&path).unwrap();
        // Keep the old file alive to ensure its ID cannot be recycled.
        fs::rename(&path, self.root.path().join(name)).unwrap();
        write(&path, b"changed");
        let after = fs::metadata(path).unwrap();
        assert_eq!(after.len(), before.len());
        assert_eq!(after.modified().unwrap(), before.modified().unwrap());
    }
}

fn write(path: &Path, bytes: &[u8]) {
    fs::write(path, bytes).unwrap();
    let when = UNIX_EPOCH + Duration::from_secs(1_720_000_000);
    fs::OpenOptions::new()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(when)
        .unwrap();
}

#[test]
fn swapping_the_card_root_rejects_a_review_before_creating_outputs_or_consuming_it() {
    let mut f = Fixture::new();
    write(&f.card.join("A.NEF"), b"planned");
    let plan = f.review();
    assert!(plan.items[0].sha256.is_empty());
    assert!(plan.items[0].quick_fingerprint.is_empty());
    assert!(!serde_json::to_string(&plan)
        .unwrap()
        .contains("source_identity"));
    let original = f.root.path().join("old-card");
    fs::rename(&f.card, &original).unwrap();
    fs::create_dir(&f.card).unwrap();
    // Even an identical file handle under the replacement root cannot rebind a plan.
    fs::rename(original.join("A.NEF"), f.card.join("A.NEF")).unwrap();
    let error = f.ingest.execute(&plan.id).unwrap_err();
    assert!(error.to_string().contains("source changed"));
    assert!(!f.primary.exists() && !f.backup.exists());
    assert!(f.ingest.history().unwrap().is_empty());
    fs::rename(f.card.join("A.NEF"), original.join("A.NEF")).unwrap();
    fs::remove_dir(&f.card).unwrap();
    fs::rename(original, &f.card).unwrap();
    assert_eq!(f.ingest.execute(&plan.id).unwrap().copied, 1);
}

#[test]
fn a_replaced_unique_size_member_fails_without_blocking_other_primary_or_backup_copies() {
    let mut f = Fixture::new();
    write(&f.card.join("A.NEF"), b"planned");
    write(&f.card.join("B.NEF"), b"safe");
    let plan = f.review();
    f.replace("A.NEF");
    let result = f.ingest.execute(&plan.id).unwrap();
    assert_eq!(result.status, "partial");
    assert_eq!(
        (result.copied, result.failed, result.backup_copied),
        (1, 1, 1)
    );
    assert!(result.items[0]
        .error
        .as_ref()
        .unwrap()
        .contains("Source changed"));
    for destination in [&f.primary, &f.backup] {
        assert!(!destination.join("A.NEF").exists());
        assert_eq!(fs::read(destination.join("B.NEF")).unwrap(), b"safe");
    }
    assert_eq!(fs::read(f.card.join("A.NEF")).unwrap(), b"changed");
}

#[test]
fn a_replaced_later_sidecar_blocks_only_its_own_group_before_publication() {
    let mut f = Fixture::new();
    write(&f.card.join("A.JPG"), b"photo");
    write(&f.card.join("A.XMP"), b"planned");
    write(&f.card.join("B.JPG"), b"other photo");
    let plan = f.review();
    f.replace("A.XMP");
    let result = f.ingest.execute(&plan.id).unwrap();
    assert_eq!(
        (result.copied, result.failed, result.backup_copied),
        (1, 2, 1)
    );
    for destination in [&f.primary, &f.backup] {
        assert!(!destination.join("A.JPG").exists());
        assert!(!destination.join("A.XMP").exists());
        assert!(destination.join("B.JPG").exists());
    }
}

#[test]
fn a_replaced_unselected_sibling_and_new_files_do_not_invalidate_the_review() {
    let mut f = Fixture::new();
    write(&f.card.join("A.NEF"), b"planned");
    write(&f.card.join("A.JPG"), b"photo");
    write(&f.card.join("A.xmp"), b"edits");
    let plan = f.review();
    f.replace("A.NEF");
    write(&f.card.join("NEW.JPG"), b"not reviewed");
    let result = f
        .ingest
        .execute_with_options(
            &plan.id,
            ExecuteOptions {
                selected_sources: Some(HashSet::from(["A.JPG".to_owned()])),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(
        (result.copied, result.failed, result.backup_copied),
        (2, 0, 2)
    );
    for destination in [&f.primary, &f.backup] {
        assert!(destination.join("A.JPG").exists());
        assert!(destination.join("A.xmp").exists());
        assert!(!destination.join("A.NEF").exists());
        assert!(!destination.join("NEW.JPG").exists());
    }
}
