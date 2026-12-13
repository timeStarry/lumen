//! Search, full selection, statistics and smart collections must agree on scope.
//! Only the temporary catalog is populated. No originals or network are needed.
use neb_core::Core;
use serde_json::{json, Value};
use std::fs;

fn fixture() -> (tempfile::TempDir, Core, String, [String; 3]) {
    let data = tempfile::tempdir().unwrap();
    let core = Core::open(data.path()).unwrap();
    let root = data.path().join("photos");
    fs::create_dir(&root).unwrap();
    let lib = core.add_library("Photos", &root).unwrap();
    core.bind_storage(&lib.id, "test-source", "album").unwrap();
    let ids = [
        ("album/alpha📷.jpg", "a"),
        ("album/beta_%.jpg", "b"),
        ("album/zeta.jpg", "z"),
    ]
    .map(|(key, cache)| {
        core.register_remote_asset(&lib.id, key, cache, 1024)
            .unwrap()
            .id
    });
    (data, core, lib.id, ids)
}

fn assert_scope(core: &Core, mut args: Value, expected: &[&str]) {
    args["sort_by"] = json!("filename");
    args["sort_direction"] = json!("asc");
    let ids = core.dispatch("asset.ids", args.clone()).unwrap();
    let list = core.dispatch("asset.list", args.clone()).unwrap();
    let stats = core.dispatch("asset.stats", args.clone()).unwrap();
    let page: Vec<_> = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids["ids"], json!(expected), "{args}");
    assert_eq!(page, expected, "{args}");
    for result in [&ids, &list] {
        assert_eq!(result["total"], expected.len(), "{args}");
        assert_eq!(result["file_total"], expected.len(), "{args}");
    }
    assert_eq!(stats["photos"], expected.len(), "{args}");
    assert_eq!(stats["files"], expected.len(), "{args}");
}

#[test]
fn literal_search_never_widens_a_symbol_to_select_all() {
    let (_data, core, lib, [a, b, z]) = fixture();
    core.dispatch(
        "asset.keywords.set",
        json!({"ids":[z],"add":["Gear > 📷", "\\", "DealXY"]}),
    )
    .unwrap();
    core.dispatch("asset.keywords.set", json!({"ids":[a],"add":["Deal_%"]}))
        .unwrap();
    let search = |query: &str, expected: &[&str]| {
        assert_scope(&core, json!({"library_id":lib,"query":query}), expected);
    };
    search("  📷  ", &[&a, &z]);
    search("_", &[&a, &b]);
    search("%", &[&a, &b]);
    search("_%", &[&a, &b]);
    search("\\", &[&z]);
    search("🔎", &[]);
    search("\"*", &[]);
    search("📷", &[&a, &z]);
    // Existing prefix FTS, escaped keyword LIKE and blank search stay intact.
    search("AlPh", &[&a]);
    search("Deal_%", &[&a]);
    search(" \t ", &[&a, &b, &z]);
}

#[test]
fn literal_smart_search_observes_keyword_changes_across_catalog_connections() {
    let (data, core, lib, [a, b, _]) = fixture();
    let other_root = data.path().join("other");
    fs::create_dir(&other_root).unwrap();
    let other = core.add_library("Other", &other_root).unwrap();
    core.bind_storage(&other.id, "test-source", "other")
        .unwrap();
    core.register_remote_asset(&other.id, "other/🎞.jpg", "other-photo", 10)
        .unwrap();
    let smart = core
        .dispatch(
            "collection.create",
            json!({
                "library_id":lib, "name":"Film", "kind":"smart", "rules":{"query":"🎞"}
            }),
        )
        .unwrap();
    let check = |expected: &[&str]| {
        assert_scope(&core, json!({"library_id":lib, "query":"🎞"}), expected);
        // The collection itself supplies its library scope.
        assert_scope(&core, json!({"collection_id":smart["id"]}), expected);
        let refreshed = core
            .dispatch("collection.get", json!({"id":smart["id"]}))
            .unwrap();
        assert_eq!(refreshed["item_count"], expected.len());
    };
    assert_eq!(smart["item_count"], 0);
    check(&[]);
    let writer = Core::open(data.path()).unwrap();
    writer
        .dispatch("asset.keywords.set", json!({"ids":[b], "add":["Film > 🎞"]}))
        .unwrap();
    check(&[&b]);
    writer
        .dispatch("asset.keywords.set", json!({"ids":[a], "add":["🎞"]}))
        .unwrap();
    check(&[&a, &b]);
    writer
        .dispatch(
            "asset.keywords.set",
            json!({"ids":[b], "remove":["Film|🎞"]}),
        )
        .unwrap();
    check(&[&a]);
}

#[test]
fn hierarchical_keyword_filter_preserves_case_and_literal_path_boundaries() {
    let (_data, core, lib, [a, b, z]) = fixture();
    for (id, tags) in [
        (&a, ["Trip > Day_1% > Sun", "Trip"]),
        (&b, ["trip > Day_1% > Sun", "Triptych"]),
        (&z, ["Trip > DayX1Y > Sun", "Trip > DAY_1% > Moon"]),
    ] {
        core.dispatch("asset.keywords.set", json!({"ids":[id], "add":tags}))
            .unwrap();
    }
    let filter = |path: &str, expected: &[&str]| {
        assert_scope(&core, json!({"library_id":lib, "keyword":path}), expected);
    };
    filter("Trip", &[&a, &z]);
    filter("trip", &[&b]);
    filter("TRIP", &[]);
    filter("Trip | Day_1%", &[&a]);
    filter("Trip > DAY_1%", &[&z]);
    filter("trip > Day_1%", &[&b]);
    filter("Trip > Day", &[]);
    filter("Triptych", &[&b]);
}

fn check_overview_links(core: &Core, scope: Value) -> Value {
    let stats = core.dispatch("asset.stats", scope.clone()).unwrap();
    let check = |args: Value, count: &Value| {
        let list = core.dispatch("asset.ids", args.clone()).unwrap();
        assert_eq!(&list["total"], count, "{args} {stats}");
    };
    for key in ["iso", "focal"] {
        for bin in stats[key].as_array().unwrap() {
            if bin["count"] == 0 {
                continue;
            }
            let mut args = scope.clone();
            args[format!("{key}_min")] = bin["min"].clone();
            args[format!("{key}_max")] = bin["max"].clone();
            check(args, &bin["count"]);
        }
    }
    for (key, field) in [("cameras", "camera"), ("lenses", "lens")] {
        for row in stats[key].as_array().unwrap() {
            let mut args = scope.clone();
            args[field] = row["name"].clone();
            check(args, &row["count"]);
        }
    }
    for row in stats["days"].as_array().unwrap() {
        let mut args = scope.clone();
        args["captured_from"] = row["day"].clone();
        args["captured_to"] = row["day"].clone();
        check(args, &row["count"]);
    }
    stats
}

#[test]
fn overview_counts_each_pair_once_per_matching_bin_in_the_filtered_scope() {
    let data = tempfile::tempdir().unwrap();
    let core = Core::open(data.path()).unwrap();
    let root = data.path().join("cache");
    fs::create_dir(&root).unwrap();
    let lib = core.add_library_with_options("Pairs", &root, true).unwrap();
    core.bind_storage(&lib.id, "test-source", "album").unwrap();
    let db = rusqlite::Connection::open(data.path().join("catalog.sqlite3")).unwrap();
    let first = "2024-01-01";
    let second = "2024-01-02";
    for (name, focal, iso, camera, lens, day) in [
        ("A.nef", 50, 400, "Cam A", "Lens A", first),
        ("A.jpg", 0, 0, "", "", ""),
        ("B.nef", 30, 125, "Cam A", "Lens B", first),
        ("B.jpg", 85, 1600, "Cam B", "Lens B", second),
        ("C.nef", 35, 160, "Cam B", "Lens B", second),
        ("C.jpg", 33, 180, "Cam B", "Lens B", second),
        ("Other.jpg", 33, 180, "Other", "Other", first),
    ] {
        let folder = if name == "Other.jpg" {
            "outside"
        } else {
            "pairs"
        };
        let asset = core
            .register_remote_asset(&lib.id, &format!("album/{folder}/{name}"), name, 10)
            .unwrap();
        if focal != 0 {
            let metadata = json!({
                "Focal Length":focal.to_string(), "ISO":iso.to_string(), "Camera":camera, "Lens":lens
            });
            db.execute(
                "UPDATE assets SET metadata_json=?1,captured_at=?2 WHERE id=?3",
                rusqlite::params![metadata.to_string(), day, asset.id],
            )
            .unwrap();
        }
    }
    let scope = json!({"library_id":lib.id, "folder":"pairs"});
    let overview = check_overview_links(&core, scope.clone());
    assert_eq!(overview["photos"], 3);
    assert_eq!(overview["files"], 6);
    assert_eq!(overview["bytes"], 60);
    assert_eq!(overview["unprocessed"], 3);
    assert_eq!(overview["undated"], 0);
    assert_eq!(
        overview["timeline_overlaps"],
        json!({"week":{"2024-01-01":1},"month":{"2024-01":1}})
    );
    // A contributes only RAW metadata. B hits two distinct bins. C's
    // different EXIF values fall into one bin and must count only once.
    assert_eq!(overview["focal"][1]["count"], 2);
    assert_eq!(overview["focal"][2]["count"], 1);
    assert_eq!(overview["focal"][3]["count"], 1);
    assert_eq!(overview["iso"][1]["count"], 2);
    assert_eq!(overview["iso"][2]["count"], 1);
    assert_eq!(overview["iso"][4]["count"], 1);
    assert_eq!(
        overview["days"],
        json!([{"day":first,"count":2},{"day":second,"count":2}])
    );
    assert_eq!(
        overview["cameras"],
        json!([{"name":"Cam A","count":2},{"name":"Cam B","count":2}])
    );
    assert_eq!(
        overview["lenses"],
        json!([{"name":"Lens B","count":2},{"name":"Lens A","count":1}])
    );

    let mut jpeg = scope.clone();
    jpeg["format"] = json!("jpeg");
    let jpeg = check_overview_links(&core, jpeg);
    assert_eq!(jpeg["files"], 3);
    assert_eq!(jpeg["undated"], 1);
    assert!(jpeg.get("timeline_overlaps").is_none());
    assert_eq!(jpeg["focal"][1]["count"], 1);
    assert_eq!(jpeg["focal"][2]["count"], 0);
    assert_eq!(jpeg["iso"][2]["count"], 0);

    let mut narrow = scope.clone();
    narrow["focal_min"] = json!(34.0);
    narrow["focal_max"] = json!(35.5);
    let narrow = check_overview_links(&core, narrow);
    assert_eq!(narrow["photos"], 1);
    assert_eq!(narrow["files"], 1);
    assert_eq!(narrow["focal"][1]["min"], 34.0);
    assert_eq!(narrow["focal"][1]["max"], 35.5);

    // Historical marks can disagree if pairing was enabled after culling.
    // A warm list snapshot still reports exactly one stage per displayed photo.
    db.execute_batch(
        "UPDATE assets SET flag='pick' WHERE filename='B.nef';
         UPDATE assets SET flag='reject' WHERE filename='B.jpg';",
    )
    .unwrap();
    let funnel = core.dispatch("asset.stats", scope).unwrap();
    assert_eq!(funnel["photos"], 3);
    assert_eq!(funnel["picks"], 0);
    assert_eq!(funnel["rejects"], 1);
    assert_eq!(funnel["rated"], 0);
    assert_eq!(funnel["unprocessed"], 2);
}
