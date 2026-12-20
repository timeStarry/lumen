//! Exercise the same payloads as "New collection and add" against SQLite.
use neb_core::Core;
use rusqlite::{params, Connection};
use serde_json::{json, Value};

struct Catalog {
    core: Core,
    db: Connection,
    library: String,
    _dir: tempfile::TempDir,
}

impl Catalog {
    fn new(count: usize) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path()).unwrap();
        let photos = dir.path().join("photos");
        std::fs::create_dir(&photos).unwrap();
        let library = core.add_library("我的图库", &photos).unwrap().id;
        core.set_xmp_auto_write(false).unwrap();
        let db = Connection::open(dir.path().join("catalog.sqlite3")).unwrap();
        db.execute(
            "UPDATE libraries SET pair_raw_jpeg=1 WHERE id=?1",
            [&library],
        )
        .unwrap();
        db.execute(
            "WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM seq WHERE n<?1)
             INSERT INTO assets(id,library_id,path,path_key,filename,extension,kind,size,modified_at,modified_stamp,availability)
             SELECT 'id-'||n,?2,n||'.jpg',n||'.jpg',n||'.jpg','jpg','raster',1,'','1','available' FROM seq",
            params![count, library],
        ).unwrap();
        Self {
            core,
            db,
            library,
            _dir: dir,
        }
    }

    fn pair(&self) {
        self.db
            .execute(
                "UPDATE assets SET path='1.nef',path_key='1.nef',filename='1.nef',
            kind='raw',extension='nef' WHERE id='id-2'",
                [],
            )
            .unwrap();
    }

    fn list(&self) -> Value {
        self.core
            .dispatch("collection.list", json!({"library_id":self.library}))
            .unwrap()
    }

    fn create(&self, ids: &Value) -> Value {
        self.core.dispatch("collection.create",
            json!({"name":"精选交付","library_id":self.library,"kind":"manual","asset_ids":ids})
        ).unwrap()
    }
}

#[test]
fn missing_local_variant_is_not_selectable_and_cannot_resolve_an_ambiguous_group() {
    let c = Catalog::new(3);
    c.pair();
    let read = || {
        c.core
            .dispatch("asset.list", json!({"library_id":c.library, "query":"1"}))
            .unwrap()
    };
    assert_eq!(read()["items"][0]["variants"].as_array().unwrap().len(), 2);
    c.db.execute(
        "UPDATE assets SET availability='missing' WHERE id='id-2'",
        [],
    )
    .unwrap();
    let single = read();
    assert_eq!(single["file_total"], 1);
    assert_eq!(single["items"][0]["id"], "id-1");
    assert!(single["items"][0].get("variants").is_none());
    c.db.execute(
        "UPDATE assets SET path='1.cr3',path_key='1.cr3',filename='1.cr3',
         kind='raw',extension='cr3' WHERE id='id-3'",
        [],
    )
    .unwrap();
    assert_eq!(read()["total"], 2);
    assert_eq!(
        c.core.expand_pair_members(&["id-1".into()]).unwrap(),
        ["id-1"]
    );
}

#[test]
fn create_with_the_full_selection_is_atomic_and_not_limited_to_the_first_page() {
    let c = Catalog::new(10_000);
    let ids = c
        .core
        .dispatch("asset.ids", json!({"library_id":c.library,"limit":200}))
        .unwrap()["ids"]
        .clone();
    let album = c.create(&ids);
    assert_eq!(album["item_count"], 10_000);
    let listing = json!({"library_id":c.library,"collection_id":album["id"]});
    let count = || c.core.dispatch("asset.ids", listing.clone()).unwrap()["total"].clone();
    assert_eq!(count(), 10_000);
    let change = |command| {
        c.core
            .dispatch(command, json!({"id":album["id"],"asset_ids":ids}))
            .unwrap()
    };
    assert_eq!(change("collection.add_assets")["added"], 0);
    assert_eq!(change("collection.remove_assets")["removed"], 10_000);
    assert_eq!(count(), 0);
    assert_eq!(change("collection.add_assets")["added"], 10_000);
    assert_eq!(count(), 10_000);
    assert_eq!(c.list()[0]["item_count"], 10_000);
}

#[test]
fn raw_and_jpeg_are_one_photo_but_two_links_and_duplicates_are_idempotent() {
    let c = Catalog::new(3);
    c.pair();
    let album = c.create(&json!(["id-1", "id-1", "id-2"]));
    assert_eq!(album["item_count"], 1);
    let query = json!({"library_id":c.library,"collection_id":album["id"]});
    let selected = c.core.dispatch("asset.ids", query.clone()).unwrap();
    assert_eq!(selected["file_total"], 2);
    assert_eq!(selected["total"], 1);
    let change = |command| {
        c.core
            .dispatch(command, json!({"id":album["id"],"asset_ids":["id-2"]}))
            .unwrap()
    };
    assert_eq!(change("collection.remove_assets")["removed"], 2);
    assert_eq!(change("collection.add_assets")["added"], 2);
    assert_eq!(change("collection.add_assets")["added"], 0);
    c.db.execute("UPDATE libraries SET pair_raw_jpeg=0", [])
        .unwrap();
    assert_eq!(c.list()[0]["item_count"], 2);
    assert_eq!(c.core.dispatch("asset.ids", query).unwrap()["total"], 2);
}

#[test]
fn a_bad_seed_or_sql_failure_cannot_leave_an_empty_or_partial_album() {
    let c = Catalog::new(4);
    let other = tempfile::tempdir().unwrap();
    let library = c.core.add_library("其他图库", other.path()).unwrap();
    c.db.execute(
        "UPDATE assets SET library_id=?1 WHERE id='id-3'",
        [library.id],
    )
    .unwrap();
    c.db.execute("UPDATE assets SET trashed_at='now' WHERE id='id-4'", [])
        .unwrap();
    c.db.execute_batch(
        "CREATE TRIGGER fail_link BEFORE INSERT ON collection_items
        WHEN NEW.asset_id='id-2' BEGIN SELECT RAISE(ABORT,'injected'); END;",
    )
    .unwrap();
    for invalid in ["absent", "id-3", "id-4", "id-2"] {
        assert!(c
            .core
            .dispatch(
                "collection.create",
                json!({"name":"不应出现","library_id":c.library,"asset_ids":["id-1",invalid]})
            )
            .is_err());
        assert_eq!(c.list(), json!([]));
    }
    let album = c.create(&json!([]));
    for invalid in ["absent", "id-3", "id-4", "id-2"] {
        assert!(c
            .core
            .dispatch(
                "collection.add_assets",
                json!({"id":album["id"],"asset_ids":["id-1",invalid]})
            )
            .is_err());
        assert_eq!(c.list()[0]["item_count"], 0);
    }
    assert_eq!(
        c.core
            .dispatch("asset.ids", json!({"library_id":c.library}))
            .unwrap()["total"],
        2
    );
}

#[test]
fn invalid_smart_rules_never_turn_into_all_and_can_be_repaired() {
    let c = Catalog::new(3);
    let smart = |rules| {
        c.core.dispatch(
            "collection.create",
            json!({"library_id":c.library,"kind":"smart","name":"五星","rules":rules}),
        )
    };
    for rules in [
        json!({"ratings":5}),
        json!({"rating":8}),
        json!({"library_id":"other"}),
        json!({"collection_id":"x"}),
        json!({"limit":1}),
        json!({"offset":10}),
    ] {
        assert!(smart(rules).is_err());
    }
    assert!(c
        .core
        .dispatch(
            "collection.create",
            json!({"library_id":c.library,"kind":"smart",
        "name":"不能指定成员","rules":{},"asset_ids":["id-1"]})
        )
        .is_err());
    let good = c.create(&json!(["id-1"]));
    let album = smart(json!({"rating":5})).unwrap();
    c.core
        .dispatch("asset.rate", json!({"id":"id-1","rating":5}))
        .unwrap();
    let query = json!({"collection_id":album["id"],"library_id":c.library});
    assert_eq!(
        c.core.dispatch("asset.ids", query.clone()).unwrap()["total"],
        1
    );
    for broken in ["{", "null", r#"{"ratings":5}"#, r#"{"rating":9}"#] {
        c.db.execute(
            "UPDATE collections SET rules_json=?1 WHERE kind='smart'",
            [broken],
        )
        .unwrap();
        assert!(c.core.dispatch("asset.ids", query.clone()).is_err());
        let both = c.list();
        assert_eq!(both[1], good);
        assert!(both[0]["rule_error"].is_string());
        assert_eq!(both[0]["item_count"], 0);
    }
    let fixed = c
        .core
        .dispatch(
            "collection.update",
            json!({"id":album["id"],"rules":{"rating":5}}),
        )
        .unwrap();
    assert_eq!(fixed["item_count"], 1);
    assert!(fixed.get("rule_error").is_none());
    assert_eq!(c.core.dispatch("asset.ids", query).unwrap()["total"], 1);
}

#[test]
fn keyword_counts_match_parent_filters_even_when_siblings_share_a_group() {
    let c = Catalog::new(4);
    c.pair();
    let set = |ids, add| {
        c.core
            .dispatch("asset.keywords.set", json!({"ids":ids,"add":add}))
            .unwrap()
    };
    set(json!(["id-1"]), json!(["风景 > 山", "风景 | 水", "风景"]));
    set(json!(["id-3", "id-4"]), json!(["风景 > 水"]));
    c.db.execute(
        "UPDATE assets SET trashed_at='now',availability='missing' WHERE id='id-4'",
        [],
    )
    .unwrap();
    let keywords = || {
        c.core
            .dispatch("library.keywords", json!({"library_id":c.library}))
            .unwrap()
    };
    let rows = keywords();
    assert_eq!(
        rows,
        json!([{"path":"风景","count":2},{"path":"风景 > 水","count":2},{"path":"风景 > 山","count":1}])
    );
    for row in rows.as_array().unwrap() {
        let hit = c
            .core
            .dispatch(
                "asset.ids",
                json!({"library_id":c.library,"keyword":row["path"]}),
            )
            .unwrap();
        assert_eq!(hit["total"], row["count"]);
    }
    c.db.execute("UPDATE libraries SET pair_raw_jpeg=0", [])
        .unwrap();
    assert_eq!(keywords()[0]["count"], 3);
}

#[test]
fn stale_ids_cannot_mutate_or_read_another_photo_and_no_ops_do_not_queue_xmp() {
    let c = Catalog::new(2);
    let keys = json!({"ids":["id-1"],"add":["山"]});
    assert_eq!(
        c.core.set_keywords_with_effects(keys.clone()).unwrap().1,
        ["id-1"]
    );
    let (noop, sync) = c.core.set_keywords_with_effects(keys).unwrap();
    assert!(sync.is_empty());
    assert_eq!(noop["updated"], 0);
    c.db.execute("UPDATE assets SET trashed_at='now' WHERE id='id-2'", [])
        .unwrap();
    for request in [
        json!({"ids":["id-1"]}),
        json!({"ids":["id-1"],"remove":[">"]}),
        json!({"ids":["id-1","id-2"],"replace":[]}),
        json!({"ids":["id-1"],"add":["山"],"remove":["山"]}),
    ] {
        assert!(c.core.dispatch("asset.keywords.set", request).is_err());
    }
    assert_eq!(c.core.asset("id-1").unwrap().keywords, ["山"]);
    assert!(c.core.asset("id-2").is_err());
    assert!(c
        .core
        .dispatch("asset.xmp.write", json!({"ids":["id-2"]}))
        .is_err());
    assert!(c
        .core
        .dispatch(
            "edit.batch_apply",
            json!({"ids":["id-1","id-2"],"recipe":{"tone":{"exposure":1.0}}})
        )
        .is_err());
    assert!(c.core.asset("id-1").unwrap().edit.is_none());
}
