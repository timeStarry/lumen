use super::*;
use crate::{ExecuteOptions, IngestService, OrganizeRules};
use neb_storage::PreparedDestination;
use std::{
    fs,
    sync::atomic::{AtomicBool, Ordering},
};

#[test]
fn a_missing_file_id_defers_to_a_full_execution_time_check() {
    let root = tempfile::tempdir().unwrap();
    let directory = fs::canonicalize(root.path()).unwrap();
    let target = directory.join("existing.NEF");
    fs::write(&target, b"photo A").unwrap();
    let scope = ScopedSource::open(&directory).unwrap();
    let original = scope.open_file("existing.NEF").unwrap();
    let mut version = FileVersion::read(&original).unwrap();
    version.id = None;
    assert!(!version.still_named(&scope, "existing.NEF").unwrap());

    let pinned = PreparedDestination::new(&directory)
        .unwrap()
        .materialize()
        .unwrap();
    let (_, sha) = hash_reader(&mut &original).unwrap();
    version
        .recheck(&original, &pinned, "existing.NEF", &sha)
        .unwrap();
    assert!(version
        .recheck(&original, &pinned, "existing.NEF", "wrong")
        .is_err());
}

#[test]
fn deleted_or_replaced_target_is_not_a_verified_duplicate() {
    for replace in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let directory = fs::canonicalize(root.path()).unwrap();
        let target = directory.join("existing.NEF");
        fs::write(&target, b"photo A").unwrap();
        let pinned = PreparedDestination::new(&directory)
            .unwrap()
            .materialize()
            .unwrap();
        let original = pinned.reader("existing.NEF").unwrap();
        let before = FileVersion::read(&original).unwrap();
        let (_, sha) = hash_reader(&mut &original).unwrap();
        // Simulate an external writer while the card is still being hashed.
        if replace {
            fs::rename(&target, directory.join("moved.NEF")).unwrap();
            fs::write(&target, b"photo B").unwrap();
            fs::File::options()
                .write(true)
                .open(&target)
                .unwrap()
                .set_modified(before.modified)
                .unwrap();
        } else {
            fs::remove_file(&target).unwrap();
        }
        assert!(before
            .recheck(&original, &pinned, "existing.NEF", &sha)
            .unwrap_err()
            .to_string()
            .contains("E_CONFLICT"));
    }
}

#[test]
fn normal_publications_and_duplicates_retain_the_checked_version_only_in_memory() {
    let temp = tempfile::tempdir().unwrap();
    let card = temp.path().join("card");
    let destination = temp.path().join("photos");
    fs::create_dir(&card).unwrap();
    fs::write(card.join("A.NEF"), b"photo").unwrap();
    let mut service = IngestService::open(temp.path().join("state")).unwrap();
    for status in ["copied", "duplicate"] {
        let plan = service
            .plan_with_rules(&card, &destination, &OrganizeRules::default(), true)
            .unwrap();
        let outcome = service.execute(&plan.id).unwrap();
        let item = &outcome.items[0];
        assert_eq!(item.status, status);
        let actual = FileVersion::read(&File::open(&item.destination).unwrap()).unwrap();
        let expected = outcome.local_versions[0].unwrap();
        assert!(expected.id.is_some());
        assert_eq!(expected.id, actual.id);
        assert_eq!(expected.size, actual.size);
        assert_eq!(expected.modified, actual.modified);
        assert!(!serde_json::to_value(&outcome)
            .unwrap()
            .as_object()
            .unwrap()
            .contains_key("local_versions"));
        assert!(service
            .history()
            .unwrap()
            .iter()
            .all(|r| r.local_versions.is_empty()));
    }
}

#[test]
fn a_source_changed_after_the_last_block_is_not_published() {
    for collision in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let card = temp.path().join("card");
        let destination = temp.path().join("photos");
        fs::create_dir(&card).unwrap();
        fs::create_dir(&destination).unwrap();
        let source = card.join("A.NEF");
        File::create(&source).unwrap().set_len(1024 * 1024).unwrap();
        if collision {
            fs::write(destination.join("A.NEF"), b"unrelated").unwrap();
        }
        let mut service = IngestService::open(temp.path().join("state")).unwrap();
        let rules = OrganizeRules::from_legacy_layout("preserve").unwrap();
        let plan = service
            .plan_with_rules(&card, &destination, &rules, true)
            .unwrap();
        let changed = AtomicBool::new(false);
        let outcome = service
            .execute_with_options(
                &plan.id,
                ExecuteOptions {
                    progress: Some(&|p| {
                        if p.staged.is_some_and(|s| s.written_bytes == s.total_bytes)
                            && !changed.swap(true, Ordering::SeqCst)
                        {
                            File::options()
                                .write(true)
                                .open(&source)
                                .unwrap()
                                .set_len(42)
                                .unwrap();
                        }
                    }),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(changed.load(Ordering::SeqCst));
        assert_eq!((outcome.copied, outcome.failed), (0, 1));
        assert!(outcome.items[0]
            .error
            .as_deref()
            .unwrap()
            .contains("Source changed"));
        assert_eq!(
            fs::read_dir(&destination).unwrap().count(),
            usize::from(collision)
        );
        if collision {
            assert_eq!(fs::read(destination.join("A.NEF")).unwrap(), b"unrelated");
        }
    }
}

#[test]
fn companion_collision_messages_only_show_three_examples() {
    let temp = tempfile::tempdir().unwrap();
    let card = temp.path().join("card");
    let destination = temp.path().join("photos");
    for n in 1..=12 {
        let dir = card.join(format!("folder-{n:02}"));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("A.NEF"), b"raw").unwrap();
        fs::write(dir.join("A.XMP"), b"xmp").unwrap();
    }
    let mut service = IngestService::open(temp.path().join("state")).unwrap();
    let plan = service
        .plan_with_rules(&card, &destination, &OrganizeRules::default(), false)
        .unwrap();
    let receipt = service.execute(&plan.id).unwrap();
    assert_eq!(receipt.failed, 24);
    for item in &receipt.items {
        let error = item.error.as_ref().unwrap();
        assert!(error.contains("12 groups"));
        assert_eq!(error.matches("folder-").count(), 3);
        assert!(error.len() < 500);
    }
    assert_eq!(fs::read_dir(destination).unwrap().count(), 0);
}
