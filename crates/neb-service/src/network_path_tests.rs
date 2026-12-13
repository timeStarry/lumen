//! Directory shares keep local file semantics, but restore is catalog-only.
use super::Service;
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::fs;

fn row<'a>(rows: &'a Value, id: &str) -> &'a Value {
    rows.as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == id)
        .unwrap()
}

#[test]
fn restore_lists_share_metadata_without_existence_probes_or_creation_time_backfill() {
    let data = tempfile::tempdir().unwrap();
    let photos = tempfile::tempdir().unwrap();
    let disk = tempfile::tempdir().unwrap();
    let service = Service::open(data.path()).unwrap();
    let share = service.core.add_library("share", photos.path()).unwrap();
    let local = service.core.add_library("disk", disk.path()).unwrap();
    let index = |folder: &std::path::Path| {
        let path = folder.join("photo.ppm");
        fs::write(&path, b"P6\n2 1\n255\n\xff\x00\x00\x00\xff\x00").unwrap();
        service.core.open_file(&path).unwrap()
    };
    let first = index(photos.path());
    let second = index(disk.path());
    let db = Connection::open(data.path().join("catalog/catalog.sqlite3")).unwrap();
    // The mock UNC strings only exist in SQLite. No mount or probe is needed.
    let root = r"\\?\UNC\mock.invalid\photos";
    let path = format!(r"{root}\photo.ppm");
    db.execute(
        "UPDATE libraries SET root=?1 WHERE id=?2",
        params![root, share.id],
    )
    .unwrap();
    db.execute(
        "UPDATE locations SET endpoint=?1 WHERE id=?2",
        params![root, share.location_id],
    )
    .unwrap();
    db.execute(
        "UPDATE assets SET path=?1 WHERE id=?2",
        params![path, first.id],
    )
    .unwrap();
    db.execute("UPDATE assets SET created_at='',created_at_checked=0", [])
        .unwrap();

    let libraries = service.execute("library.list", json!({})).unwrap();
    let shared = row(&libraries, &share.id);
    assert_eq!(shared["source_kind"], "local");
    assert_eq!(shared["availability"], "unchecked");
    assert_eq!(shared["network_path"], true);
    assert_eq!(shared["connected"], false);
    assert!(shared.get("relocatable_path").is_none());
    let disk = row(&libraries, &local.id);
    assert_eq!(disk["availability"], "online");
    assert_eq!(disk["connected"], true);
    assert!(disk.get("network_path").is_none());
    let locations = service.execute("location.list", json!({})).unwrap();
    let location = row(&locations, share.location_id.as_deref().unwrap());
    assert_eq!(location["availability"], "unchecked");
    assert_eq!(location["network_path"], true);

    let assets = service
        .execute("asset.list", json!({"sort_by":"created_at"}))
        .unwrap();
    assert_eq!(assets["total"], 2);
    let status = service
        .execute(
            "library.capture_index.status",
            json!({"library_id":share.id}),
        )
        .unwrap();
    assert!(status.is_object());
    let metadata = service
        .execute("asset.get", json!({"id":first.id}))
        .unwrap();
    assert_eq!(metadata["path"], path);
    let checked = |id: &str| {
        db.query_row(
            "SELECT created_at_checked FROM assets WHERE id=?1",
            [id],
            |row| row.get::<_, bool>(0),
        )
        .unwrap()
    };
    assert!(!checked(&first.id));
    assert!(checked(&second.id));

    // A normal local metadata request still refreshes changed files.
    fs::write(&second.path, b"P6\n1 1\n255\n\xff\x00\x00").unwrap();
    let fresh = service
        .execute("asset.get", json!({"id":second.id}))
        .unwrap();
    assert_eq!(fresh["width"], 1);
}
