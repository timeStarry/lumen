//! Exercise only a temporary SQLite catalog. The remote rows are registered
//! directly, without a storage adapter, credentials or a connection.
use neb_core::{Core, ImportBatch};
use serde_json::{json, Value};

struct Fixture {
    data: tempfile::TempDir,
    core: Core,
    library: String,
}

impl Fixture {
    fn new() -> Self {
        let data = tempfile::tempdir().unwrap();
        let core = Core::open(data.path()).unwrap();
        let root = data.path().join("cache");
        std::fs::create_dir(&root).unwrap();
        let library = core
            .add_library_with_options("Pairs", &root, true)
            .unwrap()
            .id;
        core.bind_storage(&library, "test-source", "album").unwrap();
        Self {
            data,
            core,
            library,
        }
    }

    fn add(&self, name: &str) -> String {
        self.core
            .register_remote_asset(&self.library, &format!("album/{name}"), name, 10)
            .unwrap()
            .id
    }

    fn batch(&self, id: &str, names: &[&str]) {
        let rows: Vec<_> = names
            .iter()
            .map(|name| (format!("album/{name}"), "0".repeat(64)))
            .collect();
        let batch = ImportBatch {
            id: id.into(),
            library_id: self.library.clone(),
            card_id: None,
            source: "fixture".into(),
            rules: json!({}),
            status: "completed".into(),
            started_at: "2026-12-06T06:12:00Z".into(),
            finished_at: None,
            copied: rows.len() as u64,
            duplicates: 0,
            failed: 0,
            asset_count: 0,
        };
        let recorded = self.core.record_import_batch(&batch, &rows).unwrap();
        assert_eq!(recorded.asset_count as usize, rows.len());
    }

    fn read(&self, command: &str, mut params: Value) -> Value {
        params["library_id"] = json!(self.library);
        self.core.dispatch(command, params).unwrap()
    }
}

#[test]
fn registration_invalidates_warm_pairs_and_does_not_expand_a_batch_to_another_import() {
    let files = Fixture::new();
    let raw = files.add("A.nef");
    let jpg = files.add("A.jpg");
    let scope = json!({"include_companions":true});
    // The original directory scan observed two untagged files.
    let initial = files.read("asset.ids", scope.clone());
    assert_eq!(initial["ids"], json!([jpg]));
    assert_eq!(initial["companions"][&jpg], raw);
    files.batch("first", &["A.nef"]);
    assert_eq!(files.read("asset.ids", scope.clone())["total"], 2);
    files.batch("second", &["A.jpg"]);
    let filtered = json!({"import_batch_id":"second","include_companions":true});
    let ids = files.read("asset.ids", filtered.clone());
    assert_eq!(ids["ids"], json!([jpg]));
    assert_eq!(ids["companions"], json!({}));
    assert_eq!(files.read("asset.stats", filtered.clone())["files"], 1);
    let second = files.read("asset.list", filtered);
    assert!(second["items"][0].get("variants").is_none());
    assert!(files
        .core
        .dispatch("asset.get", json!({"id":jpg}))
        .unwrap()
        .get("variants")
        .is_none());
    assert_eq!(
        files
            .core
            .expand_pair_members(std::slice::from_ref(&jpg))
            .unwrap(),
        vec![jpg.clone()]
    );
    let marked = files
        .core
        .dispatch(
            "asset.mark_batch",
            json!({"ids":[jpg],"rating":5,"flag":"pick"}),
        )
        .unwrap();
    assert_eq!(marked["updated"], 1);
    assert_eq!(files.core.asset(&raw).unwrap().rating, 0);
    let saved = files.read(
        "collection.create",
        json!({
            "name":"Second","kind":"smart","rules":{"import_batch_id":"second"}
        }),
    );
    assert_eq!(saved["item_count"], 1);
    assert_eq!(
        files.read("asset.ids", json!({"collection_id":saved["id"]}))["ids"],
        json!([jpg])
    );
    let second_raw = files.add("B.nef");
    let second_jpg = files.add("B.jpg");
    files.batch("third", &["B.nef", "B.jpg"]);
    let together = files.read(
        "asset.ids",
        json!({"import_batch_id":"third","include_companions":true}),
    );
    assert_eq!(together["ids"], json!([second_jpg]));
    assert_eq!(together["companions"][&second_jpg], second_raw);
    assert_eq!(files.read("asset.list", json!({}))["total"], 3);
}

#[test]
fn overview_categories_partition_representatives_without_losing_the_original_scope() {
    let files = Fixture::new();
    let raw = files.add("A.nef");
    let jpeg = files.add("A.jpg");
    let left = files.add("B.jpg");
    files.add("C.jpg");
    files.add("D.jpg");
    files.batch("one", &["A.nef", "A.jpg", "B.jpg", "C.jpg", "D.jpg"]);
    files.add("Outside.jpg");
    let base = json!({"import_batch_id":"one"});
    assert_eq!(files.read("asset.stats", base.clone())["unprocessed"], 4);
    let db = rusqlite::Connection::open(files.data.path().join("catalog.sqlite3")).unwrap();
    // A catalog that had marks before pairing was turned on.
    db.execute_batch(
        "UPDATE assets SET flag='pick' WHERE filename='A.jpg';
         UPDATE assets SET flag='reject' WHERE filename='C.jpg';
         UPDATE assets SET rating=5 WHERE filename='D.jpg';",
    )
    .unwrap();
    let overview = files.read("asset.stats", base.clone());
    for (state, metric, count) in [
        ("pick", "picks", 2),
        ("reject", "rejects", 1),
        ("rated", "rated", 1),
        ("unmarked", "unprocessed", 1),
    ] {
        let mut query = base.clone();
        query["review_state"] = json!(state);
        let list = files.read("asset.list", query.clone());
        let ids = files.read("asset.ids", query.clone());
        let stats = files.read("asset.stats", query);
        assert_eq!(overview[metric], 1);
        assert_eq!(ids["total"], overview[metric]);
        assert_eq!(list["total"], overview[metric]);
        assert_eq!(stats["photos"], overview[metric]);
        assert_eq!(stats["files"], count);
        assert_eq!(stats["bytes"], count * 10);
        assert_eq!(stats[metric], 1);
        if state == "unmarked" {
            assert_eq!(ids["ids"], json!([left]));
        }
        if state == "pick" {
            assert_eq!(ids["ids"], json!([jpeg]));
        }
    }
    let raw_only = json!({"import_batch_id":"one","format":"raw","review_state":"unmarked"});
    assert_eq!(
        files.read("asset.ids", raw_only.clone())["ids"],
        json!([raw])
    );
    assert_eq!(files.read("asset.stats", raw_only)["files"], 1);
    let next = json!({"import_batch_id":"one","review_state":"unmarked"});
    files
        .core
        .dispatch("asset.rate", json!({"id":left,"rating":3}))
        .unwrap();
    assert_eq!(files.read("asset.ids", next.clone())["total"], 0);
    assert_eq!(files.read("asset.stats", next)["bytes"], 0);
    assert!(files
        .core
        .dispatch("asset.list", json!({"review_state":"unknown"}))
        .is_err());
}
