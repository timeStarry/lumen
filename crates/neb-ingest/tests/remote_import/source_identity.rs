use super::{remote_fixture, ExecuteOptions, OrganizeRules};
use std::fs;

#[test]
fn remote_root_replacement_is_rejected_before_probe_or_upload() {
    let (_state, mut ingest, writer, store) = remote_fixture();
    let root = tempfile::tempdir().unwrap();
    let card = root.path().join("card");
    fs::create_dir(&card).unwrap();
    fs::write(card.join("A.NEF"), b"photo").unwrap();
    let plan = ingest
        .plan_remote(
            &card,
            writer.location_id(),
            "photos",
            &OrganizeRules::from_legacy_layout("preserve").unwrap(),
            true,
            &[],
        )
        .unwrap();
    fs::rename(&card, root.path().join("old-card")).unwrap();
    fs::create_dir(&card).unwrap();
    fs::rename(root.path().join("old-card/A.NEF"), card.join("A.NEF")).unwrap();
    assert!(ingest
        .validate_remote_execution(
            &plan.id,
            writer.location_id(),
            "photos",
            &ExecuteOptions::default(),
        )
        .is_err());
    assert!(ingest.execute_remote(&plan.id, &writer, false).is_err());
    assert!(store.lock().unwrap().is_empty());
    assert!(ingest.history().unwrap().is_empty());
}

#[test]
fn remote_upload_rejects_replaced_members_before_publishing_the_group() {
    let (_state, mut ingest, writer, store) = remote_fixture();
    let card = tempfile::tempdir().unwrap();
    let backup = tempfile::tempdir().unwrap();
    for (name, bytes) in [
        ("A.JPG", "jpeg"),
        ("A.XMP", "edits"),
        ("B.NEF", "unrelated"),
    ] {
        fs::write(card.path().join(name), bytes).unwrap();
    }
    let plan = ingest
        .plan_remote_with_options(
            card.path(),
            writer.location_id(),
            "photos",
            &OrganizeRules::from_legacy_layout("preserve").unwrap(),
            true,
            &[],
            Some(backup.path()),
        )
        .unwrap();
    let sidecar = card.path().join("A.XMP");
    let modified = fs::metadata(&sidecar).unwrap().modified().unwrap();
    fs::rename(&sidecar, card.path().join("A.previous")).unwrap();
    fs::write(&sidecar, b"other").unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&sidecar)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    assert_eq!(
        fs::metadata(&sidecar).unwrap().modified().unwrap(),
        modified
    );
    let result = ingest.execute_remote(&plan.id, &writer, false).unwrap();
    assert_eq!(
        (result.copied, result.failed, result.backup_copied),
        (1, 2, 1)
    );
    let objects = store.lock().unwrap();
    assert_eq!(objects.len(), 1);
    assert_eq!(objects["/dav/photos/B.NEF"], b"unrelated");
    assert!(!backup.path().join("A.JPG").exists());
    assert!(!backup.path().join("A.XMP").exists());
    assert_eq!(fs::read(backup.path().join("B.NEF")).unwrap(), b"unrelated");
}
