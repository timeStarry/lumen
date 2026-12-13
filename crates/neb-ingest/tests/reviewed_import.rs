use neb_ingest::{ExecuteOptions, IngestService, OrganizeRules};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs,
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
};

struct Fixture {
    _root: tempfile::TempDir,
    card: PathBuf,
    library: PathBuf,
    backup: PathBuf,
    service: IngestService,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let card = root.path().join("card");
        let library = root.path().join("library");
        let backup = root.path().join("backup");
        for directory in [&card, &library, &backup] {
            fs::create_dir(directory).unwrap();
        }
        Self {
            card,
            library,
            backup,
            service: IngestService::open(root.path().join("data")).unwrap(),
            _root: root,
        }
    }

    fn plan(&mut self, backup: bool) -> neb_ingest::ImportPlan {
        self.service
            .plan_with_options(
                &self.card,
                &self.library,
                &OrganizeRules::from_legacy_layout("preserve").unwrap(),
                true,
                backup.then_some(self.backup.as_path()),
            )
            .unwrap()
    }
}

fn sample(middle: u8) -> Vec<u8> {
    let mut bytes = vec![0; 256 * 1024];
    bytes[128 * 1024] = middle;
    bytes
}

#[test]
fn a_sample_match_never_hides_distinct_photos_or_backup_conflicts() {
    let mut f = Fixture::new();
    fs::write(f.library.join("A.NEF"), sample(0)).unwrap();
    fs::write(f.backup.join("A.NEF"), sample(0)).unwrap();
    fs::write(f.card.join("A.NEF"), sample(1)).unwrap();
    fs::write(f.card.join("B.NEF"), sample(2)).unwrap();
    fs::write(f.card.join("C.NEF"), sample(2)).unwrap();
    let plan = f.plan(true);
    assert_eq!(plan.duplicate_count, 1);
    assert_eq!(plan.total_bytes, 2 * 256 * 1024);
    assert_eq!(plan.items[2].duplicate_path.as_deref(), Some("B.NEF"));
    let result = f.service.execute(&plan.id).unwrap();
    assert_eq!((result.copied, result.duplicates, result.failed), (2, 1, 0));
    assert_eq!((result.backup_copied, result.backup_failed), (3, 0));
    let sha = hex::encode(Sha256::digest(sample(1)));
    for root in [&f.library, &f.backup] {
        assert_eq!(fs::read(root.join("A.NEF")).unwrap(), sample(0));
        let conflict = root.join(format!("A-{}.NEF", &sha[..12]));
        assert_eq!(fs::read(conflict).unwrap(), sample(1));
        assert_eq!(fs::read(root.join("B.NEF")).unwrap(), sample(2));
    }
    let retry = f.plan(true);
    assert_eq!(retry.duplicate_count, 3);
    let result = f.service.execute(&retry.id).unwrap();
    assert_eq!((result.copied, result.backup_copied), (0, 0));
    assert_eq!(result.duplicates, 3);
}

#[test]
fn matching_samples_are_rechecked_after_review_including_sidecar_preflight() {
    let mut f = Fixture::new();
    for name in ["A.NEF", "B.NEF"] {
        fs::write(f.card.join(name), sample(1)).unwrap();
        fs::write(f.library.join(name), sample(1)).unwrap();
    }
    fs::write(f.card.join("B.xmp"), b"edits").unwrap();
    let plan = f.plan(false);
    assert_eq!(plan.duplicate_count, 2);
    for name in ["A.NEF", "B.NEF"] {
        fs::write(f.library.join(name), sample(2)).unwrap();
    }
    let result = f.service.execute(&plan.id).unwrap();
    assert_eq!((result.copied, result.duplicates, result.failed), (1, 0, 2));
    assert_eq!(fs::read(&result.items[0].destination).unwrap(), sample(1));
    assert!(!f.library.join("B.xmp").exists());
    for name in ["A.NEF", "B.NEF"] {
        assert_eq!(fs::read(f.library.join(name)).unwrap(), sample(2));
        assert_eq!(fs::read(f.card.join(name)).unwrap(), sample(1));
    }
}

#[test]
fn a_changed_source_cannot_reuse_a_reviewed_digest_even_with_the_same_size_and_timestamp() {
    let mut f = Fixture::new();
    let original = f.card.join("A.NEF");
    fs::write(&original, sample(1)).unwrap();
    fs::write(f.library.join("A.NEF"), sample(1)).unwrap();
    let modified = fs::metadata(&original).unwrap().modified().unwrap();
    let plan = f.plan(true);
    assert_eq!(plan.duplicate_count, 1);
    fs::write(&original, sample(2)).unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&original)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    let result = f.service.execute(&plan.id).unwrap();
    assert_eq!((result.copied, result.duplicates, result.failed), (0, 0, 1));
    assert_eq!(result.backup_copied, 0);
    assert_eq!(fs::read(original).unwrap(), sample(2));
    assert_eq!(fs::read(f.library.join("A.NEF")).unwrap(), sample(1));
}

#[test]
fn invalid_selection_and_unreviewed_backup_cannot_create_any_files_or_consume_the_plan() {
    let mut f = Fixture::new();
    fs::write(f.card.join("A.NEF"), b"image").unwrap();
    let other = f.backup.with_file_name("unreviewed");
    for configured in [true, false] {
        let plan = f.plan(configured);
        for selection in [
            HashSet::new(),
            HashSet::from(["A.NEF".into(), "typo".into()]),
        ] {
            let options = ExecuteOptions {
                selected_sources: Some(selection),
                ..Default::default()
            };
            assert!(f.service.execute_with_options(&plan.id, options).is_err());
        }
        let options = ExecuteOptions {
            backup_destination: Some(other.clone()),
            ..Default::default()
        };
        assert!(f.service.execute_with_options(&plan.id, options).is_err());
        assert!(!other.exists());
        assert!(f.service.history().unwrap().is_empty());
    }
    assert_eq!(fs::read_dir(&f.library).unwrap().count(), 0);
    let plan = f.plan(true);
    assert_eq!(f.service.execute(&plan.id).unwrap().backup_copied, 1);
    assert!(f.service.execute(&plan.id).is_err());
}

#[test]
fn selection_only_adds_the_exact_sidecar_and_never_expands_to_unchecked_siblings() {
    let mut f = Fixture::new();
    for folder in ["A", "B"] {
        fs::create_dir(f.card.join(folder)).unwrap();
        for file in ["SHOT.NEF", "SHOT.JPG", "SHOT.XMP"] {
            fs::write(f.card.join(folder).join(file), file).unwrap();
        }
    }
    fs::create_dir(f.library.join("A")).unwrap();
    fs::write(f.library.join("A/SHOT.NEF"), b"unrelated").unwrap();
    fs::write(f.library.join("A/SHOT.XMP"), b"SHOT.XMP").unwrap();
    let plan = f.plan(true);
    let options = ExecuteOptions {
        selected_sources: Some(HashSet::from(["A/SHOT.JPG".into()])),
        ..Default::default()
    };
    let result = f.service.execute_with_options(&plan.id, options).unwrap();
    assert_eq!((result.copied, result.duplicates, result.failed), (1, 1, 0));
    assert_eq!(result.skipped_unselected, 4);
    assert_eq!(result.backup_copied, 2);
    assert_eq!(
        fs::read(f.library.join("A/SHOT.NEF")).unwrap(),
        b"unrelated"
    );
    assert!(!f.backup.join("A/SHOT.NEF").exists());
    assert!(!f.library.join("B").exists());
    assert!(!f.backup.join("B").exists());
    assert!(f.service.execute(&plan.id).is_err());
}

#[test]
fn cancellation_does_not_split_a_group_with_an_interleaved_filename() {
    let mut f = Fixture::new();
    for name in ["A.NEF", "A.PORTRAIT.JPG", "A.XMP"] {
        fs::write(f.card.join(name), name).unwrap();
    }
    let plan = f.plan(false);
    let cancel = AtomicBool::new(false);
    let progress = |p: neb_ingest::ImportProgress| {
        if p.done_items == 1 {
            cancel.store(true, Ordering::SeqCst);
        }
    };
    let options = ExecuteOptions {
        progress: Some(&progress),
        cancel: Some(&cancel),
        ..Default::default()
    };
    let result = f.service.execute_with_options(&plan.id, options).unwrap();
    assert_eq!(result.status, "cancelled");
    assert_eq!(result.copied, 2);
    assert!(f.library.join("A.NEF").exists());
    assert!(f.library.join("A.XMP").exists());
    assert!(!f.library.join("A.PORTRAIT.JPG").exists());
    assert!(f.service.execute(&plan.id).is_err());
    let retry = f.plan(false);
    let result = f.service.execute(&retry.id).unwrap();
    assert_eq!((result.copied, result.duplicates), (1, 2));
}

#[test]
fn a_backup_conflict_never_pairs_a_new_photo_with_unrelated_edits() {
    let mut f = Fixture::new();
    fs::write(f.card.join("A.NEF"), b"image").unwrap();
    fs::write(f.card.join("A.xmp"), b"new edits").unwrap();
    fs::write(f.backup.join("A.xmp"), b"old edits").unwrap();
    let plan = f.plan(true);
    let result = f.service.execute(&plan.id).unwrap();
    assert_eq!(result.status, "partial");
    assert_eq!(
        (result.copied, result.backup_copied, result.backup_failed),
        (2, 0, 2)
    );
    assert!(!f.backup.join("A.NEF").exists());
    assert_eq!(fs::read(f.backup.join("A.xmp")).unwrap(), b"old edits");
    let retry = f.plan(true);
    fs::remove_file(f.backup.join("A.xmp")).unwrap();
    let result = f.service.execute(&retry.id).unwrap();
    assert_eq!(
        (result.copied, result.duplicates, result.backup_copied),
        (0, 2, 2)
    );
    assert_eq!(fs::read(f.backup.join("A.xmp")).unwrap(), b"new edits");
}

#[test]
fn staged_bytes_advance_before_publication_without_counting_a_lost_race_as_copied() {
    for lose_race in [false, true] {
        let mut f = Fixture::new();
        let source = vec![0x5au8; 2 * 1024 * 1024];
        let size = source.len() as u64;
        fs::write(f.card.join("large.nef"), &source).unwrap();
        let target = f.library.join("large.nef");
        let plan = f.plan(false);
        let events = std::sync::Mutex::new(Vec::new());
        let progress = |p: neb_ingest::ImportProgress| {
            if let Some(staged) = &p.staged {
                assert_eq!(staged.total_bytes, size);
                assert_eq!((p.done_items, p.copied_bytes, p.processed_bytes), (0, 0, 0));
                if lose_race && staged.written_bytes == size {
                    fs::write(&target, b"somebody else's file").unwrap();
                }
            }
            events.lock().unwrap().push(p);
        };
        let result = f
            .service
            .execute_with_options(
                &plan.id,
                ExecuteOptions {
                    progress: Some(&progress),
                    ..Default::default()
                },
            )
            .unwrap();
        let events = events.into_inner().unwrap();
        let staging: Vec<_> = events
            .iter()
            .filter_map(|p| p.staged.as_ref().map(|s| s.written_bytes))
            .collect();
        assert!(staging[0] > 0 && staging[0] < size);
        assert_eq!(staging.last(), Some(&size));
        assert!(staging.windows(2).all(|pair| pair[0] < pair[1]));
        let terminal = events.last().unwrap();
        assert!(terminal.staged.is_none());
        assert_eq!(terminal.processed_bytes, size);
        assert_eq!(fs::read(f.card.join("large.nef")).unwrap(), source);
        assert_eq!(fs::read_dir(&f.library).unwrap().count(), 1);
        if lose_race {
            assert_eq!((result.failed, terminal.copied_bytes), (1, 0));
            assert_eq!(fs::read(&target).unwrap(), b"somebody else's file");
        } else {
            assert_eq!((result.copied, terminal.copied_bytes), (1, size));
            assert_eq!(fs::read(&target).unwrap(), source);
        }
    }
}

#[test]
fn reported_transfer_bytes_do_not_include_skips_failures_or_backups() {
    let mut f = Fixture::new();
    fs::write(f.card.join("image.jpg"), b"new").unwrap();
    fs::write(f.card.join("old.jpg"), b"old!").unwrap();
    fs::write(f.library.join("old.jpg"), b"old!").unwrap();
    fs::write(f.card.join("changed.jpg"), b"before").unwrap();
    let plan = f.plan(true);
    fs::write(f.card.join("changed.jpg"), b"after").unwrap();
    let events = std::sync::Mutex::new(Vec::new());
    let progress = |p| events.lock().unwrap().push(p);
    let result = f
        .service
        .execute_with_options(
            &plan.id,
            ExecuteOptions {
                progress: Some(&progress),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!((result.copied, result.duplicates, result.failed), (1, 1, 1));
    let events = events.into_inner().unwrap();
    let done = events.last().unwrap();
    assert_eq!((done.processed_bytes, done.total_bytes), (13, 13));
    assert_eq!((done.copied_bytes, done.backup_copied), (3, 2));
    assert!(events
        .windows(2)
        .all(|pair| pair[0].copied_bytes <= pair[1].copied_bytes
            && pair[0].processed_bytes <= pair[1].processed_bytes));
}
