//! Only resolve SQLite rows here. Even a regression must never pass one of
//! these fictitious names to metadata, hashing, Shell or a test recycle bin.
use super::{Connection, Original, Result};
use rusqlite::params;

fn catalog(root: &str, path: &str, key: Option<&str>, trashed: bool) -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE libraries(id TEXT,root TEXT);
         CREATE TABLE assets(id TEXT,library_id TEXT,path TEXT,kind TEXT,size INTEGER,
           modified_stamp TEXT,quick_hash TEXT,sha256 TEXT,availability TEXT,
           trashed_at TEXT,trash_path TEXT,source_key TEXT);",
    )
    .unwrap();
    db.execute("INSERT INTO libraries VALUES ('lib',?1)", [root])
        .unwrap();
    db.execute(
        "INSERT INTO assets VALUES ('photo','lib',?1,'raw',32,'stamp',NULL,NULL,
           CASE WHEN ?2 THEN 'missing' ELSE 'available' END,
           CASE WHEN ?2 THEN '2026-01-01' END,NULL,?3)",
        params![path, trashed, key],
    )
    .unwrap();
    db
}

fn rejected(result: Result<Original>) {
    let Err(error) = result else {
        panic!("remote entry admitted to original-file preflight");
    };
    assert!(error.to_string().starts_with("E_REMOTE:"), "{error:#}");
}

#[test]
fn unc_in_either_catalog_column_is_rejected_for_move_and_restore() {
    for share in [
        r"\\catalog.invalid\photos",
        r"\\?\UNC\catalog.invalid\photos",
        "//catalog.invalid/photos",
        "//?/UNC/catalog.invalid/photos",
    ] {
        let remote_file = format!("{share}/a.nef");
        for trashed in [false, true] {
            for (root, file) in [
                (share, remote_file.as_str()),
                (share, "/offline/a.nef"),
                ("/offline", remote_file.as_str()),
            ] {
                let db = catalog(root, file, None, trashed);
                rejected(Original::load(&db, "photo"));
            }
        }
    }
}

#[test]
fn remote_object_key_is_rejected_before_classifying_the_local_cache_name() {
    for trashed in [false, true] {
        let db = catalog("/cache", "/cache/a.nef", Some("photos/a.nef"), trashed);
        rejected(Original::load_with(&db, "photo", &mut |_: &str| {
            panic!("unexpected drive query")
        }));
    }
}

#[test]
fn a_changed_drive_mapping_invalidates_either_name_without_opening_the_path() {
    // Inject the drive answer, never query any real drive letter. The parser's
    // normal and verbatim drive forms are covered by network_path's unit tests.
    for (root, path) in [
        (r"Z:\photos", r"Z:\photos\a.nef"),
        (r"\\?\Z:\photos", r"\\?\Z:\photos\a.nef"),
    ] {
        for trashed in [false, true] {
            let db = catalog(root, path, None, trashed);
            let original = Original::load_with(&db, "photo", &mut |_: &str| false).unwrap();
            assert_eq!(original.trashed, trashed);
            for mapped in [root, path] {
                let mut network = |value: &str| value == mapped;
                rejected(Original::load_with(&db, "photo", &mut network));
                let error = original.require_local(&mut network).unwrap_err();
                assert!(error.to_string().starts_with("E_REMOTE:"));
            }
        }
    }
}
