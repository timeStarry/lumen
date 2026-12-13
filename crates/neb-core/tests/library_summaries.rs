//! The library home reads indexed file rows, even in paired-photo mode.
use neb_core::Core;
use rusqlite::{params, Connection};
use serde_json::json;

#[test]
fn library_summaries_and_filter_facets_exclude_recycled_files() {
    let tmp = tempfile::tempdir().unwrap();
    let app = Core::open(tmp.path()).unwrap();
    let add = |name: &str| {
        let root = tmp.path().join(name);
        std::fs::create_dir(&root).unwrap();
        app.add_library(name, &root).unwrap().id
    };
    let library = add("album");
    let empty = add("recycled");
    let db = Connection::open(tmp.path().join("catalog.sqlite3")).unwrap();
    db.execute("UPDATE libraries SET pair_raw_jpeg=1", [])
        .unwrap();
    // A normal trash action also sets availability to missing. Model older
    // or externally reconciled rows where these two attributes disagree.
    for (owner, file, date, availability, recycled) in [
        (&library, "deleted.jpg", "2026-12-12", "available", true),
        (&library, "absent.jpg", "2026-12-11", "missing", false),
        (&library, "pair.jpg", "2026-12-10", "available", false),
        (&library, "pair.nef", "2026-12-10", "available", false),
        (&library, "remote.jpg", "2026-12-09", "remote", false),
        (&library, "fourth.jpg", "2026-12-08", "available", false),
        (&library, "older.jpg", "2026-12-07", "available", false),
        (&library, "opaque.heic", "2026-12-06", "unsupported", false),
        (&empty, "trashed.jpg", "2026-12-13", "remote", true),
    ] {
        let extension = file.rsplit_once('.').unwrap().1;
        let kind = if extension == "nef" { "raw" } else { "raster" };
        db.execute(
            "INSERT INTO assets(id,library_id,path,path_key,filename,extension,kind,size,
                                modified_at,modified_stamp,availability,captured_at,trashed_at,
                                metadata_json)
             VALUES (?1,?2,?1,?1,?1,?3,?4,1,'','1',?5,?6,?7,?8)",
            params![
                file,
                owner,
                extension,
                kind,
                availability,
                date,
                recycled.then_some("2026-12-13"),
                if recycled || availability == "missing" {
                    json!({"Camera":"Backup", "Lens":"50 mm"})
                } else {
                    json!({"Camera":"Main", "Lens":"35 mm"})
                }
                .to_string()
            ],
        )
        .unwrap();
    }

    let current = app.library_summaries().unwrap();
    let facets = |id: &str| {
        app.dispatch("asset.facets", json!({"library_id": id}))
            .unwrap()
    };
    assert!(!current.contains_key(&empty));
    assert_eq!(
        facets(&empty),
        json!({"cameras": [], "lenses": [], "captured": {"first": null, "last": null}})
    );
    assert_eq!(
        facets(&library),
        json!({
            "cameras": [{"value": "Main", "count": 6}],
            "lenses": [{"value": "35 mm", "count": 6}],
            "captured": {"first": "2026-12-06", "last": "2026-12-10"},
        })
    );
    assert_eq!(
        current[&library],
        json!({
            "asset_count": 6,
            "latest_capture": "2026-12-10",
            "cover_asset_ids": ["pair.jpg", "pair.nef", "remote.jpg", "fourth.jpg"],
        })
    );

    db.execute(
        "UPDATE assets SET trashed_at=NULL WHERE id='deleted.jpg'",
        [],
    )
    .unwrap();
    let restored = app.library_summaries().unwrap();
    let restored_facets = facets(&library);
    assert_eq!(
        restored_facets["cameras"][1],
        json!({"value":"Backup", "count":1})
    );
    assert_eq!(
        restored_facets["lenses"][1],
        json!({"value":"50 mm", "count":1})
    );
    assert_eq!(restored_facets["captured"]["last"], "2026-12-12");
    assert_eq!(
        restored[&library],
        json!({
            "asset_count": 7,
            "latest_capture": "2026-12-12",
            "cover_asset_ids": ["deleted.jpg", "pair.jpg", "pair.nef", "remote.jpg"],
        })
    );
}
