//! `asset.list` reuses its ordered ID list between pages; any catalog change,
//! from this or another process, must be visible on the next call.
use neb_core::Core;
use serde_json::json;
use std::fs;

const PHOTO: &[u8] = b"P6\n2 1\n255\n\xff\x00\x00\x00\xff\x00";

fn ids(core: &Core, params: serde_json::Value) -> Vec<String> {
    core.dispatch("asset.list", params).unwrap()["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["filename"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn list_pages_reflect_changes_made_between_them_here_and_elsewhere() {
    let data = tempfile::tempdir().unwrap();
    let photos = tempfile::tempdir().unwrap();
    for name in ["a", "b", "c", "d"] {
        fs::write(photos.path().join(format!("{name}.ppm")), PHOTO).unwrap();
    }
    let core = Core::open(data.path()).unwrap();
    let library = core
        .dispatch("library.add", json!({"name":"相册","root":photos.path()}))
        .unwrap();
    let id = library["id"].as_str().unwrap().to_owned();
    core.dispatch("library.scan", json!({"library_id":id}))
        .unwrap();
    let by_name = json!({"library_id":id,"sort_by":"filename","sort_direction":"asc","limit":2});
    let page = |offset: u32| {
        let mut params = by_name.clone();
        params["offset"] = json!(offset);
        params
    };
    assert_eq!(ids(&core, page(0)), ["a.ppm", "b.ppm"]);
    assert_eq!(ids(&core, page(2)), ["c.ppm", "d.ppm"]);

    // A rating made through this core changes a rating-filtered list at once.
    let rated = json!({"library_id":id,"rating":3,"sort_by":"filename","sort_direction":"asc"});
    assert!(ids(&core, rated.clone()).is_empty());
    let all = core
        .dispatch("asset.list", json!({"library_id":id}))
        .unwrap();
    let c = all["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["filename"] == "c.ppm")
        .unwrap()["id"]
        .clone();
    core.dispatch("asset.rate", json!({"id":c,"rating":4}))
        .unwrap();
    assert_eq!(ids(&core, rated.clone()), ["c.ppm"]);

    // Another process (here a second Core on the same catalog) is seen too.
    let other = Core::open(data.path()).unwrap();
    other
        .dispatch("asset.rate", json!({"id":c,"rating":0}))
        .unwrap();
    assert!(ids(&core, rated).is_empty());

    // A new file indexed elsewhere shifts the pages of an unchanged query.
    fs::write(photos.path().join("0.ppm"), PHOTO).unwrap();
    other
        .dispatch("library.scan", json!({"library_id":id}))
        .unwrap();
    assert_eq!(ids(&core, page(0)), ["0.ppm", "a.ppm"]);
    assert_eq!(core.dispatch("asset.list", by_name).unwrap()["total"], 5);
}

#[test]
fn keyword_search_cache_preserves_punctuation_that_fts_discards() {
    let data = tempfile::tempdir().unwrap();
    let photos = tempfile::tempdir().unwrap();
    for name in ["a.ppm", "b.ppm"] {
        fs::write(photos.path().join(name), PHOTO).unwrap();
    }
    let core = Core::open(data.path()).unwrap();
    let lib = core.add_library("Keywords", photos.path()).unwrap();
    core.scan(&lib.id).unwrap();
    let list = core
        .dispatch("asset.list", json!({"library_id":lib.id}))
        .unwrap();
    for asset in list["items"].as_array().unwrap() {
        let keyword = if asset["filename"] == "a.ppm" {
            "red-blue"
        } else {
            "red blue"
        };
        core.dispatch(
            "asset.keywords.set",
            json!({"ids":[asset["id"]], "add":[keyword]}),
        )
        .unwrap();
    }
    for (query, expected) in [
        ("red-blue", "a.ppm"),
        ("red blue", "b.ppm"),
        ("red-blue", "a.ppm"),
    ] {
        let args = json!({"library_id":lib.id,"query":query});
        assert_eq!(ids(&core, args.clone()), [expected]);
        let stats = core.dispatch("asset.stats", args).unwrap();
        assert_eq!(stats["photos"], 1);
    }
}

#[test]
fn paired_marks_are_atomic_and_xmp_updates_change_the_displayed_member_across_connections() {
    let data = tempfile::tempdir().unwrap();
    let photos = tempfile::tempdir().unwrap();
    for name in ["a.nef", "a.jpg"] {
        fs::write(photos.path().join(name), PHOTO).unwrap();
    }
    let core = Core::open(data.path()).unwrap();
    let lib = core
        .add_library_with_options("Pairs", photos.path(), true)
        .unwrap();
    core.scan(&lib.id).unwrap();
    let params = json!({"library_id":lib.id});
    let list = core.dispatch("asset.list", params.clone()).unwrap();
    assert_eq!(list["total"], 1);
    assert_eq!(list["items"][0]["filename"], "a.jpg");
    let raw = list["items"][0]["variants"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let jpg = list["items"][0]["id"].as_str().unwrap().to_owned();
    let other = Core::open(data.path()).unwrap();
    let db = rusqlite::Connection::open(data.path().join("catalog.sqlite3")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER fail_raw BEFORE UPDATE ON assets WHEN OLD.kind='raw'
         BEGIN SELECT RAISE(ABORT, 'cannot update raw'); END;",
    )
    .unwrap();
    for (command, args) in [
        ("asset.rate", json!({"id":jpg,"rating":4})),
        ("asset.flag", json!({"id":jpg,"flag":"pick"})),
        ("asset.label", json!({"id":jpg,"color_label":"red"})),
    ] {
        let error = other.dispatch(command, args).unwrap_err();
        assert!(format!("{error:#}").contains("cannot update raw"));
        let asset = core.asset(&jpg).unwrap();
        assert_eq!(asset.rating, 0);
        assert_eq!(asset.flag, "none");
        assert_eq!(asset.color_label, "none");
    }
    db.execute_batch("DROP TRIGGER fail_raw;").unwrap();

    let apply = |edited: bool| {
        let mut recipe = neb_core::EditRecipe::default();
        recipe.tone.exposure = 1.5;
        other
            .apply_xmp_updates(vec![neb_core::PendingXmpUpdate {
                id: raw.clone(),
                library_id: lib.id.clone(),
                rating: 0,
                flag: "none".into(),
                color_label: "none".into(),
                crop: None,
                edit: edited.then_some(recipe),
                keywords: None,
                crop_changed: true,
            }])
            .unwrap();
    };
    apply(true);
    assert_eq!(ids(&core, params.clone()), ["a.nef"]);
    assert_eq!(
        core.dispatch("asset.ids", params.clone()).unwrap()["ids"],
        json!([raw])
    );
    let sorted = json!({"library_id":lib.id,"sort_by":"filename","sort_direction":"asc"});
    assert_eq!(ids(&core, sorted.clone()), ["a.nef"]);
    apply(false);
    assert_eq!(ids(&core, params.clone()), ["a.jpg"]);
    assert_eq!(ids(&core, sorted), ["a.jpg"]);

    // An unavailable JPEG should not hide the RAW that is still on disk.
    fs::remove_file(photos.path().join("a.jpg")).unwrap();
    other.scan(&lib.id).unwrap();
    assert_eq!(ids(&core, params.clone()), ["a.nef"]);
    fs::write(photos.path().join("a.jpg"), PHOTO).unwrap();
    other.scan(&lib.id).unwrap();
    assert_eq!(ids(&core, params), ["a.jpg"]);
}

#[test]
fn repeated_root_name_is_an_actual_subfolder_even_when_the_drive_is_offline() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("Trip");
    let sub = root.join("Trip").join("Night");
    fs::create_dir_all(&sub).unwrap();
    fs::write(sub.join("a.ppm"), PHOTO).unwrap();
    let core = Core::open(temp.path().join("data")).unwrap();
    let lib = core.add_library("Trip", &root).unwrap();
    core.scan(&lib.id).unwrap();
    let tree = || {
        core.dispatch("library.folders", json!({"library_id":lib.id}))
            .unwrap()
    };
    let online = tree();
    assert_eq!(online["folders"][0]["children"][0]["path"], "Trip/Night");
    fs::rename(&root, temp.path().join("unplugged")).unwrap();
    assert_eq!(tree(), online);
    assert_eq!(
        ids(&core, json!({"library_id":lib.id, "folder":"Trip/Night"})),
        ["a.ppm"]
    );
}
