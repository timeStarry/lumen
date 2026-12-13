//! Scale check for `asset.list` on a large synthetic catalog. Ignored by default:
//! `cargo test -p neb-core --release --test list_scale -- --ignored --nocapture`.
use neb_core::Core;
use serde_json::json;
use std::time::Instant;

#[test]
#[ignore]
fn list_pages_on_a_hundred_thousand_photos() {
    let data = tempfile::tempdir().unwrap();
    let photos = tempfile::tempdir().unwrap();
    std::fs::write(photos.path().join("seed.jpg"), b"not really a jpeg").unwrap();
    let core = Core::open(data.path()).unwrap();
    let library = core
        .dispatch(
            "library.add",
            json!({"name":"big","root":photos.path(),"pair_raw_jpeg":true}),
        )
        .unwrap();
    let id = library["id"].as_str().unwrap().to_owned();
    core.dispatch("library.scan", json!({"library_id":id}))
        .unwrap();
    let db = rusqlite::Connection::open(data.path().join("catalog.sqlite3")).unwrap();
    db.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
    let columns: Vec<String> = db
        .prepare("PRAGMA table_info(assets)")
        .unwrap()
        .query_map([], |row| row.get::<_, String>(1))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let select: Vec<String> = columns
        .iter()
        .map(|column| match column.as_str() {
            "id" => "'synthetic-'||n".into(),
            "path" => format!(
                "'{}/d'||(n/500)||'/IMG_'||(n/2)||(CASE WHEN n%2=0 THEN '.nef' ELSE '.jpg' END)",
                photos.path().display()
            ),
            "path_key" => "'synthetic-key-'||n".into(),
            "key" => {
                "'year/day-'||(n/20)||'/IMG_'||(n/2)||(CASE WHEN n%2=0 THEN '.nef' ELSE '.jpg' END)"
                    .into()
            }
            "filename" => "'IMG_'||(n/2)||(CASE WHEN n%2=0 THEN '.nef' ELSE '.jpg' END)".into(),
            "extension" => "CASE WHEN n%2=0 THEN 'nef' ELSE 'jpg' END".into(),
            "kind" => "CASE WHEN n%2=0 THEN 'raw' ELSE 'raster' END".into(),
            "captured_at" => "printf('2025-%02d-%02dT10:00:00', 1+n%12, 1+n%28)".into(),
            "rating" => "n%6".into(),
            other => other.into(),
        })
        .collect();
    let started = Instant::now();
    db.execute_batch(&format!(
        "BEGIN; WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM seq WHERE n<100000)
         INSERT INTO assets({}) SELECT {} FROM seq, (SELECT * FROM assets LIMIT 1); COMMIT;",
        columns.join(","),
        select.join(",")
    ))
    .unwrap();
    println!("insert 100k: {:?}", started.elapsed());
    for (label, params) in [
        ("first page", json!({"library_id":id,"limit":200})),
        (
            "deep page",
            json!({"library_id":id,"limit":200,"offset":49000}),
        ),
        (
            "rating sort",
            json!({"library_id":id,"limit":200,"sort_by":"rating"}),
        ),
        (
            "search",
            json!({"library_id":id,"limit":200,"query":"IMG_9"}),
        ),
        (
            "4 stars up",
            json!({"library_id":id,"limit":200,"rating":4}),
        ),
        ("first page again", json!({"library_id":id,"limit":200})),
        (
            "next page",
            json!({"library_id":id,"limit":200,"offset":200}),
        ),
        (
            "deep page again",
            json!({"library_id":id,"limit":200,"offset":49000}),
        ),
    ] {
        let started = Instant::now();
        let result = core.dispatch("asset.list", params).unwrap();
        let elapsed = started.elapsed();
        assert_eq!(result["items"].as_array().unwrap().len(), 200);
        println!(
            "{label}: {:?} (total {}, files {})",
            elapsed, result["total"], result["file_total"]
        );
    }
    let started = Instant::now();
    let folders = core
        .dispatch("library.folders", json!({"library_id": id}))
        .unwrap();
    println!("5k folders: {:?}", started.elapsed());
    assert_eq!(
        folders["folders"][0]["children"].as_array().unwrap().len(),
        5001
    );

    let started = Instant::now();
    let all = core
        .dispatch(
            "asset.ids",
            json!({"library_id":id,"include_companions":true}),
        )
        .unwrap();
    println!("select all with companions: {:?}", started.elapsed());
    assert_eq!(all["total"], 50_002);
    assert_eq!(all["companions"].as_object().unwrap().len(), 49_999);
    let started = Instant::now();
    let queue = core
        .index_queue(&id, neb_core::IndexKind::Fingerprint)
        .unwrap();
    println!(
        "fingerprint queue: {:?} ({} candidates)",
        started.elapsed(),
        queue.len()
    );
    assert_eq!(queue.len(), 100_001);
    drop(queue);

    core.set_xmp_auto_write(false).unwrap();
    let ids = (1..=1000)
        .map(|n| format!("synthetic-{}", n * 2))
        .collect::<Vec<_>>();
    let started = Instant::now();
    let marked = core
        .dispatch("asset.mark_batch", json!({"ids": ids, "rating": 5}))
        .unwrap();
    println!("mark 1k pairs (catalog only): {:?}", started.elapsed());
    assert_eq!(marked["updated"], 2000);
}
