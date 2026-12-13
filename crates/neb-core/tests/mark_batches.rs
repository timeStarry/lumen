use neb_core::Core;
use rusqlite::Connection;
use serde_json::{json, Value};

fn catalog(count: usize) -> (tempfile::TempDir, Core, Connection, Value) {
    let dir = tempfile::tempdir().unwrap();
    let core = Core::open(dir.path()).unwrap();
    let root = dir.path().join("photos");
    std::fs::create_dir(&root).unwrap();
    let library = core
        .dispatch("library.add", json!({"name":"test","root":root}))
        .unwrap()["id"]
        .clone();
    core.set_xmp_auto_write(false).unwrap();
    let db = Connection::open(dir.path().join("catalog.sqlite3")).unwrap();
    db.execute(
        "WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM seq WHERE n<?1)
         INSERT INTO assets(id,library_id,path,path_key,filename,extension,kind,size,modified_at,modified_stamp,availability)
         SELECT 'id-'||n,?2,'photo-'||n,'photo-'||n,n||'.jpg','jpg','raster',1,'','1','available' FROM seq",
        rusqlite::params![count,library.as_str().unwrap()],
    ).unwrap();
    (dir, core, db, library)
}

#[test]
fn select_all_and_undo_cover_ten_thousand_ids_with_only_one_page_loaded() {
    let (_dir, core, _db, library) = catalog(10_000);
    let page = core
        .dispatch("asset.list", json!({"library_id":library,"limit":200}))
        .unwrap();
    assert_eq!(page["items"].as_array().unwrap().len(), 200);
    let all = core
        .dispatch("asset.ids", json!({"library_id":library,"limit":200}))
        .unwrap();
    let ids = all["ids"].as_array().unwrap();
    assert_eq!(ids.len(), 10_000);
    let mut undo = Vec::new();
    for chunk in ids.chunks(1000) {
        let result = core
            .dispatch(
                "asset.mark_batch",
                json!({"ids":chunk,"rating_delta":1,"return_changes":true}),
            )
            .unwrap();
        assert_eq!(result["updated"], 1000);
        assert_eq!(result["changes"].as_array().unwrap().len(), 1000);
        undo.push(json!({"ids":chunk,"restore":result["changes"]}));
    }
    let rated = || {
        core.dispatch("asset.ids", json!({"library_id":library,"rating":1}))
            .unwrap()["total"]
            .clone()
    };
    assert_eq!(rated(), 10_000);
    core.dispatch("asset.flag", json!({"id":ids[9654],"flag":"pick"}))
        .unwrap();
    for chunk in undo.into_iter().rev() {
        assert_eq!(
            core.dispatch("asset.mark_batch", chunk).unwrap(),
            json!({"updated":1000})
        );
    }
    assert_eq!(rated(), 0);
    assert_eq!(
        core.asset(ids[9654].as_str().unwrap()).unwrap().flag,
        "pick"
    );
}

#[test]
fn a_late_sql_failure_or_removed_asset_does_not_partially_restore() {
    let (_dir, core, db, library) = catalog(2);
    let ids = ["id-1", "id-2"];
    let command = "asset.mark_batch";
    let mark = json!({"ids":ids,"rating":3,"flag":"pick","return_changes":true});
    let changes = core.dispatch(command, mark).unwrap()["changes"].clone();
    let undo = json!({"ids":ids,"restore":changes});
    db.execute_batch(
        "CREATE TRIGGER abort_restore BEFORE UPDATE OF rating ON assets WHEN old.id='id-2'
         BEGIN SELECT RAISE(ABORT,'simulated mark failure'); END;",
    )
    .unwrap();
    assert!(core
        .dispatch(command, undo.clone())
        .unwrap_err()
        .to_string()
        .contains("simulated mark failure"));
    for id in ids {
        assert_eq!(core.asset(id).unwrap().rating, 3);
    }
    db.execute_batch(
        "DROP TRIGGER abort_restore; UPDATE assets SET trashed_at='now' WHERE id='id-2'",
    )
    .unwrap();
    assert_eq!(
        core.local_asset_ids(library.as_str().unwrap()).unwrap(),
        ["id-1"]
    );
    assert!(core
        .dispatch(command, undo.clone())
        .unwrap_err()
        .to_string()
        .starts_with("E_NOT_FOUND"));
    db.execute_batch("DELETE FROM assets WHERE id='id-2'")
        .unwrap();
    assert!(core
        .dispatch(command, undo)
        .unwrap_err()
        .to_string()
        .starts_with("E_NOT_FOUND"));
    assert_eq!(core.asset("id-1").unwrap().flag, "pick");
}
