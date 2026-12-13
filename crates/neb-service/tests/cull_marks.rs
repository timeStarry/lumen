//! Exercise the same read-only dispatch used by Tauri and the CLI with a
//! temporary catalog only. Neither the library directories nor photos exist.
use neb_service::Service;
use rusqlite::{params, Connection};
use serde_json::{json, Value};

struct Fixture {
    service: Service,
    db: Connection,
    _data: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        let data = tempfile::tempdir().unwrap();
        let service = Service::open(data.path()).unwrap();
        let db = Connection::open(data.path().join("catalog/catalog.sqlite3")).unwrap();
        for library in ["first", "second"] {
            let root = data.path().join(library);
            db.execute(
                "INSERT INTO libraries(id,name,root,root_key,created_at,pair_raw_jpeg)
                 VALUES (?1,?1,?2,?2,'',1)",
                params![library, root.to_str().unwrap()],
            )
            .unwrap();
        }
        Self {
            service,
            db,
            _data: data,
        }
    }

    fn add(&self, library: &str, id: &str, filename: &str, flag: &str, batch: Option<&str>) {
        let ext = filename.rsplit_once('.').unwrap().1;
        let kind = if ext == "nef" { "raw" } else { "raster" };
        self.db
            .execute(
                "INSERT INTO assets(id,library_id,path,path_key,filename,extension,kind,size,
                     modified_at,modified_stamp,availability,flag,import_batch_id)
             SELECT ?1,id,root || '/' || ?3,?3,?3,?4,?5,123,'','','available',?6,?7
             FROM libraries WHERE id=?2",
                params![id, library, filename, ext, kind, flag, batch],
            )
            .unwrap();
    }

    fn query(&self, args: Value) -> Value {
        self.service.execute("asset.cull_marks", args).unwrap()
    }

    fn revision(&self) -> i64 {
        self.db
            .query_row("SELECT value FROM catalog_revision WHERE id=1", [], |r| {
                r.get(0)
            })
            .unwrap()
    }
}

#[test]
fn share_metadata_is_identified_without_looking_up_an_original() {
    let f = Fixture::new();
    f.add("first", "shared", "photo.jpg", "reject", None);
    f.db.execute(
        "UPDATE assets SET path=?1 WHERE id='shared'",
        [r"\\?\UNC\example.invalid\photos\photo.jpg"],
    )
    .unwrap();
    let revision = f.revision();
    let page = f
        .service
        .execute("asset.list", json!({"library_id":"first"}))
        .unwrap();
    assert_eq!(page["items"][0]["network_path"], true);
    let review = f.query(json!({"ids":["shared"], "include_items":true}));
    assert_eq!(review["items"][0]["network_path"], true);
    assert_eq!(f.revision(), revision);
}

#[test]
fn sparse_results_keep_input_order_and_distinguish_offline_from_trash() {
    let f = Fixture::new();
    f.add("first", "p", "p.jpg", "pick", None);
    f.add("first", "rated", "rated.jpg", "none", None);
    f.add("second", "r", "r.jpg", "reject", None);
    f.add("second", "offline", "offline.nef", "pick", None);
    f.add("first", "trash", "trash.jpg", "reject", None);
    // An unreadable recipe catches attempts to hydrate rows in the thin query
    // or hydrate unmarked rows in the details query.
    f.db.execute_batch(
        "UPDATE assets SET crop_json='bad' WHERE id IN ('p','rated');
         UPDATE assets SET rating=5 WHERE id='rated';
         UPDATE assets SET availability='missing',source_key='offline.nef' WHERE id='offline';
         UPDATE assets SET availability='missing',trashed_at=datetime('now') WHERE id='trash';",
    )
    .unwrap();
    let ids = ["absent", "r", "rated", "trash", "p", "offline", "gone"];
    let revision = f.revision();
    let thin = f.query(json!({"ids":ids}));
    assert_eq!(
        thin,
        json!({
            "checked":7,
            "marks":[{"id":"r","flag":"reject"},{"id":"p","flag":"pick"},{"id":"offline","flag":"pick"}],
            "missing":["absent","trash","gone"]
        })
    );
    assert_eq!(f.revision(), revision);

    f.db.execute("UPDATE assets SET crop_json=NULL WHERE id='p'", [])
        .unwrap();
    let revision = f.revision();
    let details = f.query(json!({"ids":ids,"include_items":true}));
    assert_eq!(details["marks"], thin["marks"]);
    assert_eq!(details["missing"], thin["missing"]);
    let items = details["items"].as_array().unwrap();
    assert_eq!(items.len(), 3);
    for (item, mark) in items.iter().zip(details["marks"].as_array().unwrap()) {
        assert_eq!(item["id"], mark["id"]);
        assert_eq!(item["flag"], mark["flag"]);
    }
    assert_eq!(items[2]["availability"], "missing");
    assert_eq!(items[2]["source_key"], "offline.nef");
    assert_eq!(f.revision(), revision);
    assert_eq!(
        f.query(json!({"ids":["rated","gone"],"include_items":true})),
        json!({"checked":2,"marks":[],"missing":["gone"],"items":[]})
    );
}

#[test]
fn details_preserve_both_supplied_ids_and_reuse_the_current_library_pairing_rules() {
    let f = Fixture::new();
    f.add("first", "raw", "a.nef", "reject", Some("batch"));
    f.add("first", "camera", "a.jpg", "pick", Some("batch"));
    f.add("first", "older", "b.nef", "pick", Some("old"));
    f.add("first", "newer", "b.jpg", "pick", Some("new"));
    f.add("second", "ambiguous", "a.jpg", "reject", None);
    f.add("second", "other", "a.jpeg", "none", None);
    f.add("second", "third", "a.nef", "none", None);
    f.db.execute_batch(
        "INSERT INTO keywords(id,library_id,path,created_at) VALUES ('k','first','City','');
         INSERT INTO asset_keywords(asset_id,keyword_id) VALUES ('camera','k');
         UPDATE assets SET metadata_json='{\"model\":\"test\"}' WHERE id='camera';",
    )
    .unwrap();

    let ids = ["camera", "ambiguous", "raw", "newer", "older"];
    let result = f.query(json!({"ids":ids,"include_items":true}));
    let items = result["items"].as_array().unwrap();
    assert_eq!(items.len(), ids.len());
    for (item, id) in items.iter().zip(ids) {
        assert_eq!(item["id"], id);
        if matches!(id, "raw" | "camera") {
            assert_eq!(item["variants"][0]["id"], "raw");
            assert_eq!(item["variants"][1]["id"], "camera");
            let format = if id == "raw" { "raw" } else { "jpeg" };
            let page = f
                .service
                .execute("asset.list", json!({"library_id":"first","format":format}))
                .unwrap();
            let expected = page["items"]
                .as_array()
                .unwrap()
                .iter()
                .find(|a| a["id"] == id)
                .unwrap();
            assert_eq!(item, expected);
        } else {
            assert!(item.get("variants").is_none());
        }
    }
    assert_eq!(items[0]["keywords"], json!(["City"]));

    f.db.execute("UPDATE libraries SET pair_raw_jpeg=0 WHERE id='first'", [])
        .unwrap();
    f.db.execute("UPDATE assets SET flag='none' WHERE id='raw'", [])
        .unwrap();
    let changed = f.query(json!({"ids":["raw","camera"],"include_items":true}));
    assert_eq!(changed["marks"], json!([{"id":"camera","flag":"pick"}]));
    assert_eq!(changed["items"].as_array().unwrap().len(), 1);
    assert!(changed["items"][0].get("variants").is_none());
}

#[test]
fn accepts_one_thousand_unique_ids_and_rejects_malformed_or_ambiguous_requests() {
    let f = Fixture::new();
    let mut ids: Vec<_> = (0..1000).map(|n| format!("id-{n}")).collect();
    let result = f.query(json!({"ids":ids,"include_items":false}));
    assert_eq!(result["checked"], 1000);
    assert_eq!(result["missing"], json!(ids));
    assert!(result.get("items").is_none());
    ids.push("overflow".to_owned());
    for args in [
        json!({}),
        json!({"ids":[]}),
        json!({"ids":ids}),
        json!({"ids":["first","second","first"]}),
        json!({"ids":[""]}),
        json!({"ids":[" "]}),
        json!({"ids":["x\ny"]}),
        json!({"ids":["a/b"]}),
        json!({"ids":["a".repeat(65)]}),
        json!({"ids":[3]}),
        json!({"ids":["first"], "include_items":null}),
        json!({"ids":["first"], "include_items":"true"}),
        json!({"ids":["first"], "flag":"reject"}),
    ] {
        let error = f.service.execute("asset.cull_marks", args).unwrap_err();
        assert_eq!(error.code, "E_INVALID");
    }
}
