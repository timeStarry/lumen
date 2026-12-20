//! Metadata-only catalog tests. No remote server or real credentials.
use std::fs;

use neb_core::Core;
use rusqlite::Connection;
use serde_json::json;

fn fixture() -> (tempfile::TempDir, Core, String) {
    let temp = tempfile::tempdir().unwrap();
    let cache = temp.path().join("remote");
    fs::create_dir(&cache).unwrap();
    let core = Core::open(temp.path()).unwrap();
    let library = core
        .add_library_with_options("Remote", &cache, true)
        .unwrap();
    core.bind_storage(&library.id, "test-source", "album")
        .unwrap();
    (temp, core, library.id)
}

#[test]
fn folder_filters_are_literal_and_case_sensitive_and_pairs_respond_to_marks() {
    let (_temp, core, lib) = fixture();
    let mut ids = vec![];
    for (idx, key) in [
        "album/Day_1%/DSC001.nef",
        "album/Day_1%/DSC001.jpg",
        "album/day_1%/DSC001.jpg",
        "album/DayX1Y/DSC001.jpg",
        "album/Day_1%/sub/DSC002.png",
        "album/Day_1%0/other.jpg",
    ]
    .iter()
    .enumerate()
    {
        let asset = core
            .register_remote_asset(&lib, key, &format!("cached-{idx}"), 512)
            .unwrap();
        ids.push(asset.id);
    }
    let tree = core
        .dispatch("library.folders", json!({"library_id":lib}))
        .unwrap();
    assert_eq!(tree["total"], 5);
    let folders = tree["folders"].as_array().unwrap();
    assert_eq!(folders.len(), 4);
    for folder in folders {
        let list = core
            .dispatch(
                "asset.list",
                json!({"library_id":lib,"folder":folder["path"]}),
            )
            .unwrap();
        assert_eq!(list["total"], folder["count"]);
    }
    let params = json!({"library_id":lib,"folder":"Day_1%","rating":4});
    assert_eq!(
        core.dispatch("asset.ids", params.clone()).unwrap()["total"],
        0
    );
    let marked = core
        .dispatch(
            "asset.mark_batch",
            json!({"ids":[ids[1],ids[1]],"rating":4,"color_label":"red"}),
        )
        .unwrap();
    assert_eq!(marked["updated"], 2);
    assert_eq!(core.asset(&ids[0]).unwrap().rating, 4);
    assert_eq!(core.asset(&ids[1]).unwrap().color_label, "red");
    assert_eq!(core.asset(&ids[2]).unwrap().rating, 0);
    let matches = core.dispatch("asset.ids", params).unwrap();
    assert_eq!(matches["ids"], json!([ids[1]]));
    assert_eq!(matches["file_total"], 2);

    // A third candidate makes the stem ambiguous even when filtering it out.
    let other = core
        .register_remote_asset(&lib, "album/Day_1%/DSC001.arw", "other", 512)
        .unwrap();
    core.dispatch("asset.flag", json!({"id":ids[1],"flag":"pick"}))
        .unwrap();
    assert_eq!(core.asset(&other.id).unwrap().flag, "none");
    assert_eq!(core.asset(&ids[0]).unwrap().flag, "none");
    assert_eq!(core.asset(&ids[1]).unwrap().flag, "pick");
    let matched = core
        .dispatch("asset.list", json!({"library_id":lib,"rating":4}))
        .unwrap();
    assert_eq!(matched["total"], 2);
    assert!(matched["items"][0].get("variants").is_none());
}

#[test]
fn remote_missing_pass_rolls_back_on_error_and_repeated_passes_are_idempotent() {
    let (temp, core, lib) = fixture();
    let first = core
        .register_remote_asset(&lib, "album/a.jpg", "a", 100)
        .unwrap();
    let second = core
        .register_remote_asset(&lib, "album/b.jpg", "b", 200)
        .unwrap();
    let db = Connection::open(temp.path().join("catalog.sqlite3")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER reject_second BEFORE UPDATE OF availability ON assets
         WHEN NEW.availability='missing' AND EXISTS(SELECT 1 FROM assets WHERE availability='missing')
         BEGIN SELECT RAISE(ABORT, 'injected remote failure'); END;",
    ).unwrap();
    assert!(core.finish_remote_scan(&lib, &[]).is_err());
    assert_eq!(core.asset(&first.id).unwrap().availability, "remote");
    assert_eq!(core.asset(&second.id).unwrap().availability, "remote");
    db.execute_batch("DROP TRIGGER reject_second;").unwrap();
    core.finish_remote_scan(&lib, &[]).unwrap();
    assert_eq!(core.asset(&first.id).unwrap().availability, "missing");
    assert_eq!(core.asset(&second.id).unwrap().availability, "missing");
    // Remote records can still refer to offline snapshots.
    assert_eq!(
        core.dispatch("asset.ids", json!({"library_id":lib}))
            .unwrap()["total"],
        2
    );
    let revision = || {
        db.query_row("SELECT value FROM catalog_revision WHERE id=1", [], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap()
    };
    let after = revision();
    core.finish_remote_scan(&lib, &[]).unwrap();
    assert_eq!(revision(), after);
}
