//! Simulate the catalog volume becoming unwritable without permissions, an
//! actual full disk or touching anything outside this test's temporary root.
use neb_ingest::{ExecuteOptions, ImportProgress, IngestService};
use std::{fs, path::Path};

fn block_journal(state: &Path) {
    fs::rename(state.join("imports"), state.join("saved")).unwrap();
    fs::write(state.join("imports"), b"not a directory").unwrap();
}

fn restore_journal(state: &Path) {
    fs::remove_file(state.join("imports")).unwrap();
    fs::rename(state.join("saved"), state.join("imports")).unwrap();
}

#[test]
fn initial_journal_failure_prevents_copying_any_media() {
    let state = tempfile::tempdir().unwrap();
    let card = tempfile::tempdir().unwrap();
    let destination = tempfile::tempdir().unwrap();
    fs::write(card.path().join("A.NEF"), b"raw").unwrap();
    let mut ingest = IngestService::open(state.path()).unwrap();
    let plan = ingest
        .plan(card.path(), destination.path(), "preserve", true)
        .unwrap();
    block_journal(state.path());
    let error = ingest.execute(&plan.id).unwrap_err();
    assert!(error.to_string().starts_with("E_IO:"));
    assert_eq!(fs::read_dir(destination.path()).unwrap().count(), 0);
    assert_eq!(fs::read(card.path().join("A.NEF")).unwrap(), b"raw");
}

#[test]
fn plan_capacity_evicts_only_the_oldest_unconsumed_review() {
    let state = tempfile::tempdir().unwrap();
    let card = tempfile::tempdir().unwrap();
    let destination = tempfile::tempdir().unwrap();
    fs::write(card.path().join("A.NEF"), b"raw").unwrap();
    let mut ingest = IngestService::open(state.path()).unwrap();
    let plans: Vec<_> = (0..33)
        .map(|_| {
            ingest
                .plan(card.path(), destination.path(), "preserve", true)
                .unwrap()
                .id
        })
        .collect();
    assert!(ingest.execute(&plans[0]).is_err());
    assert_eq!(ingest.execute(&plans[1]).unwrap().copied, 1);
    assert_eq!(ingest.execute(&plans[31]).unwrap().duplicates, 1);
    assert_eq!(ingest.execute(&plans[32]).unwrap().duplicates, 1);
}

#[test]
fn a_checkpoint_failure_retains_receipts_finishes_the_current_group_then_allows_recovery() {
    let state = tempfile::tempdir().unwrap();
    let card = tempfile::tempdir().unwrap();
    let destination = tempfile::tempdir().unwrap();
    for name in ["A.NEF", "A.XMP", "B.NEF"] {
        fs::write(card.path().join(name), name).unwrap();
    }
    let mut ingest = IngestService::open(state.path()).unwrap();
    let plan = ingest
        .plan(card.path(), destination.path(), "preserve", true)
        .unwrap();
    let progress = |event: ImportProgress| {
        if event.done_items == 0 && event.current_file.is_none() && event.status == "running" {
            block_journal(state.path());
        }
    };
    let result = ingest
        .execute_with_options(
            &plan.id,
            ExecuteOptions {
                progress: Some(&progress),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(result.status, "partial");
    assert_eq!(
        (
            result.total,
            result.items.len(),
            result.copied,
            result.failed
        ),
        (3, 2, 2, 0)
    );
    assert!(result.journal_error.unwrap().starts_with("E_IO:"));
    assert!(result
        .items
        .iter()
        .all(|item| item.status == "copied" && item.sha256.is_some()));
    assert_eq!(
        fs::read(destination.path().join("A.NEF")).unwrap(),
        b"A.NEF"
    );
    assert_eq!(
        fs::read(destination.path().join("A.XMP")).unwrap(),
        b"A.XMP"
    );
    assert!(!destination.path().join("B.NEF").exists());
    assert_eq!(fs::read(card.path().join("B.NEF")).unwrap(), b"B.NEF");

    restore_journal(state.path());
    assert_eq!(ingest.history().unwrap()[0].status, "interrupted");
    let plan = ingest
        .plan(card.path(), destination.path(), "preserve", true)
        .unwrap();
    let recovered = ingest.execute(&plan.id).unwrap();
    assert_eq!(recovered.status, "completed");
    assert!(recovered.journal_error.is_none());
    assert_eq!((recovered.copied, recovered.duplicates), (1, 2));
    assert_eq!(fs::read_dir(destination.path()).unwrap().count(), 3);
}

#[test]
fn final_journal_failure_returns_the_verified_file_instead_of_an_ambiguous_error() {
    let state = tempfile::tempdir().unwrap();
    let card = tempfile::tempdir().unwrap();
    let destination = tempfile::tempdir().unwrap();
    fs::write(card.path().join("A.NEF"), b"raw").unwrap();
    let mut ingest = IngestService::open(state.path()).unwrap();
    let plan = ingest
        .plan(card.path(), destination.path(), "preserve", true)
        .unwrap();
    let progress = |event: ImportProgress| {
        if event.done_items == 1 && event.status == "running" {
            block_journal(state.path());
        }
    };
    let result = ingest
        .execute_with_options(
            &plan.id,
            ExecuteOptions {
                progress: Some(&progress),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(result.status, "partial");
    assert_eq!((result.total, result.copied, result.failed), (1, 1, 0));
    assert!(result.journal_error.is_some());
    assert_eq!(fs::read(&result.items[0].destination).unwrap(), b"raw");
    assert_eq!(fs::read(card.path().join("A.NEF")).unwrap(), b"raw");
}
