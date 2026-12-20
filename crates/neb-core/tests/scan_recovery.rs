//! Scan retries must not turn a rename into a copy or attach marks to one
//! arbitrary file when more than one old identity could match.
use std::{
    fs,
    sync::atomic::{AtomicBool, Ordering},
};

use neb_core::Core;
use rusqlite::Connection;
use serde_json::json;

#[path = "support/recycle_receipt.rs"]
mod recycle_receipt;

const PHOTO: &[u8] = b"P6\n2 1\n255\n\xff\x00\x00\x00\xff\x00";

fn fixture(names: &[&str]) -> (tempfile::TempDir, Core, String, Vec<String>) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("photos");
    fs::create_dir(&root).unwrap();
    for name in names {
        fs::write(root.join(name), PHOTO).unwrap();
    }
    let core = Core::open(temp.path()).unwrap();
    core.set_xmp_auto_write(false).unwrap();
    let library = core.add_library("Recovery", &root).unwrap();
    core.scan(&library.id).unwrap();
    let listed = core
        .dispatch(
            "asset.ids",
            json!({
                "library_id":library.id, "sort_by":"filename", "sort_direction":"asc"
            }),
        )
        .unwrap();
    let ids = serde_json::from_value(listed["ids"].clone()).unwrap();
    (temp, core, library.id, ids)
}

#[test]
fn cancellation_after_indexing_never_publishes_a_temporary_new_identity() {
    let (temp, core, lib, ids) = fixture(&["before.ppm"]);
    let root = temp.path().join("photos");
    core.dispatch("asset.rate", json!({"id":ids[0],"rating":5}))
        .unwrap();
    fs::rename(root.join("before.ppm"), root.join("after.ppm")).unwrap();
    let cancel = AtomicBool::new(false);
    let stopped = core
        .scan_with_progress(&lib, Some(&cancel), |progress| {
            if progress.phase == "indexing" && progress.processed > 0 {
                cancel.store(true, Ordering::Release);
            }
        })
        .unwrap();
    assert!(stopped.cancelled);
    let during = core
        .dispatch("asset.ids", json!({"library_id":lib}))
        .unwrap();
    assert_eq!(during["ids"], json!(ids));
    drop(core);
    let reopened = Core::open(temp.path()).unwrap();
    let mut phases = vec![];
    reopened
        .scan_changed_dirs(&lib, None, |progress| phases.push(progress.phase))
        .unwrap();
    assert!(phases.iter().any(|phase| phase == "finalizing"));
    let after = reopened
        .dispatch("asset.list", json!({"library_id":lib}))
        .unwrap();
    assert_eq!(after["total"], 1);
    assert_eq!(after["items"][0]["id"], ids[0]);
    assert_eq!(after["items"][0]["filename"], "after.ppm");
    assert_eq!(after["items"][0]["rating"], 5);
    let mut again = false;
    reopened
        .scan_changed_dirs(&lib, None, |_| again = true)
        .unwrap();
    assert!(!again, "a successful retry must restore the fast path");
}

#[test]
fn two_missing_copies_do_not_randomly_lend_their_marks_to_one_new_file() {
    let (temp, core, lib, ids) = fixture(&["a.ppm", "b.ppm"]);
    let root = temp.path().join("photos");
    for (id, rating) in ids.iter().zip([4, 5]) {
        core.dispatch("asset.rate", json!({"id":id,"rating":rating}))
            .unwrap();
    }
    fs::rename(root.join("a.ppm"), root.join("c.ppm")).unwrap();
    fs::remove_file(root.join("b.ppm")).unwrap();
    for _ in 0..2 {
        assert_eq!(core.scan(&lib).unwrap().moved, 0);
        for (id, rating) in ids.iter().zip([4, 5]) {
            let asset = core.asset(id).unwrap();
            assert_eq!(asset.availability, "missing");
            assert_eq!(asset.rating, rating);
        }
        let fresh = core
            .dispatch("asset.list", json!({"library_id":lib, "query":"c"}))
            .unwrap();
        assert_eq!(fresh["total"], 1);
        assert_eq!(fresh["items"][0]["rating"], 0);
    }
}

#[test]
fn package_cleanup_keeps_edits_snapshots_and_reset_history() {
    let (temp, core, lib, ids) = fixture(&["a.ppm", "b.ppm", "c.ppm", "d.ppm"]);
    for id in [&ids[0], &ids[2]] {
        core.dispatch(
            "edit.set",
            json!({"id":id,"patch":{"tone":{"exposure":0.25}}}),
        )
        .unwrap();
    }
    core.dispatch(
        "edit.snapshot.create",
        json!({"asset_id":ids[1],"name":"Saved"}),
    )
    .unwrap();
    let reset = core
        .dispatch("edit.batch_apply", json!({"ids":[ids[2]],"recipe":null}))
        .unwrap();
    let root = std::path::PathBuf::from(core.library(&lib).unwrap().root);
    let bundle = root.join("Old.photoslibrary");
    fs::create_dir(&bundle).unwrap();
    let db = Connection::open(temp.path().join("catalog.sqlite3")).unwrap();
    for id in &ids {
        let name = core.asset(id).unwrap().filename;
        let path = bundle.join(&name);
        fs::rename(root.join(&name), &path).unwrap();
        db.execute(
            "UPDATE assets SET path=?1,path_key=?1,key=?2 WHERE id=?3",
            rusqlite::params![
                path.to_str().unwrap(),
                format!("Old.photoslibrary/{name}"),
                id
            ],
        )
        .unwrap();
    }
    core.scan(&lib).unwrap();
    let saved = core.asset(&ids[0]).unwrap();
    assert_eq!(saved.availability, "missing");
    assert_eq!(saved.edit.unwrap().tone.exposure, 0.25);
    let snapshots = core
        .dispatch("edit.snapshot.list", json!({"asset_id":ids[1]}))
        .unwrap();
    assert_eq!(snapshots[0]["name"], "Saved");
    core.dispatch("edit.batch_undo", json!({"batch_id":reset["batch_id"]}))
        .unwrap();
    assert_eq!(
        core.asset(&ids[2]).unwrap().edit.unwrap().tone.exposure,
        0.25
    );
    assert!(
        core.asset(&ids[3]).is_err(),
        "unmarked legacy row is removed"
    );
    assert_eq!(fs::read(bundle.join("d.ppm")).unwrap(), PHOTO);
}

#[test]
fn finalization_checks_for_cancel_and_volume_removal_before_marking_missing() {
    let (temp, core, lib, ids) = fixture(&["a.ppm"]);
    let root = temp.path().join("photos");
    fs::remove_file(root.join("a.ppm")).unwrap();
    let cancel = AtomicBool::new(false);
    let cancelled = core
        .scan_with_progress(&lib, Some(&cancel), |progress| {
            if progress.phase == "finalizing" {
                cancel.store(true, Ordering::Release);
            }
        })
        .unwrap();
    assert!(cancelled.cancelled);
    assert_eq!(cancelled.missing, 0);
    assert_eq!(core.asset(&ids[0]).unwrap().availability, "available");
    let offline = core
        .scan_with_progress(&lib, None, |progress| {
            if progress.phase == "finalizing" {
                fs::rename(&root, temp.path().join("disconnected")).unwrap();
            }
        })
        .unwrap_err();
    assert!(offline.to_string().starts_with("E_OFFLINE"));
    assert_eq!(core.asset(&ids[0]).unwrap().availability, "available");
    assert_eq!(
        core.dispatch("asset.ids", json!({"library_id":lib}))
            .unwrap()["ids"],
        json!(ids)
    );
    fs::rename(temp.path().join("disconnected"), &root).unwrap();
    core.scan_changed_dirs(&lib, None, |_| {}).unwrap();
    assert_eq!(core.asset(&ids[0]).unwrap().availability, "missing");
}

#[test]
fn quick_scan_removes_only_absent_files_from_views_and_restores_their_membership() {
    let (temp, core, lib, ids) = fixture(&["a.ppm", "b.ppm"]);
    let root = temp.path().join("photos");
    let folder = root.join("day");
    fs::create_dir(&folder).unwrap();
    fs::rename(root.join("a.ppm"), folder.join("a.ppm")).unwrap();
    assert_eq!(core.scan(&lib).unwrap().moved, 1);
    let scope = json!({"library_id":lib});
    let read = |command| core.dispatch(command, scope.clone()).unwrap();
    core.dispatch(
        "collection.create",
        json!({
            "library_id":lib, "name":"Favorites", "kind":"manual", "asset_ids":[ids[0]]
        }),
    )
    .unwrap();
    core.dispatch("asset.keywords.set", json!({"ids":[ids[0]],"add":["Day"]}))
        .unwrap();
    assert_eq!(read("asset.list")["total"], 2);
    assert_eq!(read("library.folders")["folders"][0]["count"], 1);

    // Removing the empty directory too makes this independent of mtime precision.
    fs::remove_file(folder.join("a.ppm")).unwrap();
    fs::remove_dir(&folder).unwrap();
    let report = core.scan_changed_dirs(&lib, None, |_| {}).unwrap();
    assert_eq!((report.indexed, report.moved, report.missing), (0, 0, 1));
    let page = core
        .dispatch(
            "asset.list",
            json!({
                "library_id":lib, "limit":1, "sort_by":"filename", "sort_direction":"asc"
            }),
        )
        .unwrap();
    assert_eq!(page["items"][0]["id"], ids[1]);
    assert_eq!(page["total"], 1);
    assert_eq!(page["file_total"], 1);
    assert_eq!(read("asset.ids")["ids"], json!([ids[1]]));
    assert_eq!(read("asset.stats")["files"], 1);
    assert_eq!(read("library.folders")["folders"], json!([]));
    assert_eq!(read("collection.list")[0]["item_count"], 0);
    assert_eq!(read("library.keywords"), json!([]));
    let workflow = json!({"library_id":lib, "name":"Review", "folder":"day", "stages":["Pick"]});
    assert!(core
        .dispatch("workflow.create", workflow.clone())
        .unwrap_err()
        .to_string()
        .starts_with("E_NOT_FOUND"));
    assert_eq!(
        core.scan_changed_dirs(&lib, None, |_| {}).unwrap().missing,
        0
    );

    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("a.ppm"), PHOTO).unwrap();
    core.scan_changed_dirs(&lib, None, |_| {}).unwrap();
    assert_eq!(read("asset.list")["total"], 2);
    assert_eq!(read("collection.list")[0]["item_count"], 1);
    assert_eq!(read("library.keywords")[0]["count"], 1);
    core.dispatch("workflow.create", workflow).unwrap();
    assert_eq!(core.asset(&ids[0]).unwrap().availability, "available");
}

#[test]
fn failed_rename_rolls_back_the_path_key_and_quick_scan_can_retry() {
    let (temp, core, lib, ids) = fixture(&["old.ppm"]);
    let root = temp.path().join("photos");
    fs::rename(root.join("old.ppm"), root.join("new.ppm")).unwrap();
    let db = Connection::open(temp.path().join("catalog.sqlite3")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER reject_rename BEFORE UPDATE OF filename ON assets
         BEGIN SELECT RAISE(ABORT, 'injected rename failure'); END;",
    )
    .unwrap();
    let error = core.scan(&lib).unwrap_err();
    assert!(format!("{error:#}").contains("injected rename failure"));
    let key: String = db
        .query_row("SELECT path_key FROM assets", [], |r| r.get(0))
        .unwrap();
    assert!(key.ends_with("old.ppm"));
    assert_eq!(core.asset(&ids[0]).unwrap().filename, "old.ppm");
    db.execute_batch("DROP TRIGGER reject_rename;").unwrap();
    let retried = core.scan_changed_dirs(&lib, None, |_| {}).unwrap();
    assert_eq!(retried.moved, 1);
    assert_eq!(core.asset(&ids[0]).unwrap().filename, "new.ppm");
}

#[test]
fn a_concurrent_trash_is_not_undone_by_stale_scan_results() {
    let (temp, core, lib, ids) = fixture(&["a.ppm"]);
    let path = temp.path().join("photos/a.ppm");
    fs::write(&path, b"P6\n1 1\n255\n\x12\x34\x56").unwrap();
    let trashed = temp.path().join("trashed.ppm");
    let db = Connection::open(temp.path().join("catalog.sqlite3")).unwrap();
    let result = core.scan_with_progress(&lib, None, |progress| {
        if progress.phase == "indexing" && progress.processed == 0 {
            // Model a second writer and a file moved outside the library,
            // without using the user's actual system Trash. The final rescan
            // must prove the returned file is the original, not a namesake.
            let receipt = recycle_receipt::for_file(&path);
            fs::rename(&path, &trashed).unwrap();
            db.execute(
                "UPDATE assets SET availability='missing', trashed_at=datetime('now'),trash_path=?2 WHERE id=?1",
                rusqlite::params![ids[0],receipt],
            )
            .unwrap();
        }
    });
    assert!(result.unwrap_err().to_string().starts_with("E_CONFLICT"));
    assert_eq!(
        core.dispatch("asset.ids", json!({"library_id":lib}))
            .unwrap()["total"],
        0
    );
    fs::rename(&trashed, &path).unwrap();
    core.scan(&lib).unwrap();
    assert_eq!(
        core.dispatch("asset.ids", json!({"library_id":lib}))
            .unwrap()["ids"],
        json!(ids)
    );
}
