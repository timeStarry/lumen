//! Moving originals to the real system Trash and back. Each test uses its own
//! temporary folder, so it only ever trashes files it created.
use neb_service::Service;
use serde_json::{json, Value};
use std::fs;

const PHOTO: &[u8] = b"P6\n2 1\n255\n\xff\x00\x00\x00\xff\x00";

fn listed(svc: &Service, library: &str) -> Vec<String> {
    let mut names: Vec<String> = svc
        .execute("asset.list", json!({"library_id":library}))
        .unwrap()["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["filename"].as_str().unwrap().to_owned())
        .collect();
    names.sort();
    names
}

fn id_of(svc: &Service, library: &str, filename: &str) -> Value {
    svc.execute("asset.list", json!({"library_id":library}))
        .unwrap()["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["filename"] == filename)
        .unwrap()["id"]
        .clone()
}

fn library(svc: &Service, root: &std::path::Path) -> String {
    let library = svc
        .execute("library.add", json!({"name":"相册","root":root}))
        .unwrap();
    let id = library["id"].as_str().unwrap().to_owned();
    svc.execute("library.scan", json!({"library_id":id}))
        .unwrap();
    id
}

#[test]
fn trashing_moves_a_raw_jpeg_pair_hides_it_and_undo_restores_marks() {
    let data = tempfile::tempdir().unwrap();
    let photos = tempfile::tempdir().unwrap();
    fs::write(photos.path().join("keep.ppm"), PHOTO).unwrap();
    fs::write(photos.path().join("DSC_1.nef"), b"not really raw").unwrap();
    fs::write(photos.path().join("DSC_1.jpg"), b"not really jpeg").unwrap();
    let svc = Service::open(data.path()).unwrap();
    let library = library(&svc, photos.path());
    svc.execute("library.update", json!({"id":library,"pair_raw_jpeg":true}))
        .unwrap();
    let jpeg = id_of(&svc, &library, "DSC_1.jpg");
    svc.execute("asset.rate", json!({"id":jpeg,"rating":4}))
        .unwrap();
    svc.execute("asset.flag", json!({"id":jpeg,"flag":"reject"}))
        .unwrap();

    let result = svc.execute("asset.trash", json!({"ids":[jpeg]})).unwrap();
    assert_eq!(result["trashed"].as_array().unwrap().len(), 2, "{result}");
    assert!(!photos.path().join("DSC_1.nef").exists());
    assert!(!photos.path().join("DSC_1.jpg").exists());
    assert_eq!(listed(&svc, &library), ["keep.ppm"]);
    // A rescan neither revives nor re-matches the trashed rows.
    svc.execute("library.scan", json!({"library_id":library}))
        .unwrap();
    assert_eq!(listed(&svc, &library), ["keep.ppm"]);

    let ids = result["trashed"].clone();
    let restored = svc.execute("asset.restore", json!({"ids":ids})).unwrap();
    assert_eq!(
        restored["restored"].as_array().unwrap().len(),
        2,
        "{restored}"
    );
    assert_eq!(
        fs::read(photos.path().join("DSC_1.jpg")).unwrap(),
        b"not really jpeg"
    );
    assert_eq!(listed(&svc, &library), ["DSC_1.jpg", "keep.ppm"]);
    assert_eq!(
        fs::read(photos.path().join("DSC_1.nef")).unwrap(),
        b"not really raw"
    );
    let back = svc.execute("asset.get", json!({"id":jpeg})).unwrap();
    assert_eq!(
        (back["rating"].as_u64(), back["flag"].as_str()),
        (Some(4), Some("reject"))
    );
}

#[test]
fn a_file_put_back_outside_the_app_returns_on_the_next_scan() {
    let data = tempfile::tempdir().unwrap();
    let photos = tempfile::tempdir().unwrap();
    fs::write(photos.path().join("a.ppm"), PHOTO).unwrap();
    let svc = Service::open(data.path()).unwrap();
    let library = library(&svc, photos.path());
    let id = id_of(&svc, &library, "a.ppm");
    svc.execute("asset.rate", json!({"id":id,"rating":5}))
        .unwrap();
    let moved = svc.execute("asset.trash", json!({"ids":[id]})).unwrap();
    assert_eq!(moved["trashed"], json!([id]));
    assert!(listed(&svc, &library).is_empty());

    // A copy is not a system restore even when its bytes match. Preserve
    // both the new file and the original receipt until the user resolves it.
    let original = photos.path().join("a.ppm");
    fs::write(&original, PHOTO).unwrap();
    let conflict = svc
        .execute("library.scan", json!({"library_id":library}))
        .unwrap();
    assert!(conflict["errors"][0]["message"]
        .as_str()
        .is_some_and(|message| message.starts_with("E_CONFLICT")));
    assert!(listed(&svc, &library).is_empty());
    assert_eq!(fs::read(&original).unwrap(), PHOTO);
    let copy = data.path().join("copy.ppm");
    fs::rename(&original, &copy).unwrap();

    // Ask the OS to put back the real original without updating the catalog.
    // Private receipts must never travel through the public service response.
    let db = rusqlite::Connection::open_with_flags(
        data.path().join("catalog/catalog.sqlite3"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let receipt: String = db
        .query_row(
            "SELECT trash_path FROM assets WHERE id=?1 AND trashed_at IS NOT NULL",
            [id.as_str().unwrap()],
            |row| row.get(0),
        )
        .unwrap();
    neb_core::recycle::put_back(&original, Some(std::path::Path::new(&receipt))).unwrap();
    let restored = svc
        .execute("library.scan", json!({"library_id":library}))
        .unwrap();
    assert_eq!(restored["errors"], json!([]));
    assert_eq!(fs::read(&original).unwrap(), PHOTO);
    assert_eq!(fs::read(&copy).unwrap(), PHOTO);
    assert_eq!(listed(&svc, &library), ["a.ppm"]);
    let back = svc.execute("asset.get", json!({"id":id})).unwrap();
    assert_eq!(back["rating"], 5);
}

#[test]
fn unknown_photos_are_refused() {
    let data = tempfile::tempdir().unwrap();
    let svc = Service::open(data.path()).unwrap();
    let error = svc
        .execute("asset.trash", json!({"ids":["no-such-photo"]}))
        .unwrap_err();
    assert_eq!(error.code, "E_NOT_FOUND");
}

#[test]
fn stale_undo_cannot_reverse_a_later_move_of_the_same_original() {
    let data = tempfile::tempdir().unwrap();
    let photos = tempfile::tempdir().unwrap();
    let original = photos.path().join("a.ppm");
    fs::write(&original, PHOTO).unwrap();
    let first = Service::open(data.path()).unwrap();
    let library = library(&first, photos.path());
    let id = id_of(&first, &library, "a.ppm");
    let old = first.execute("asset.trash", json!({"ids":[id]})).unwrap();
    let second = Service::open(data.path()).unwrap();
    let restore = |client: &Service, expected: &Value| {
        client.execute("asset.restore", json!({"ids":[id], "expected":expected}))
    };
    assert_eq!(restore(&second, &json!({})).unwrap_err().code, "E_INVALID");
    assert!(!original.exists());
    assert_eq!(
        restore(&second, &old["tokens"]).unwrap()["restored"],
        json!([id])
    );
    let current = second.execute("asset.trash", json!({"ids":[id]})).unwrap();
    assert_ne!(old["tokens"], current["tokens"]);
    let stale = restore(&first, &old["tokens"]).unwrap();
    assert_eq!(stale["restored"], json!([]));
    assert!(stale["failed"][0]["message"]
        .as_str()
        .unwrap()
        .contains("E_CONFLICT"));
    assert!(!original.exists());
    assert_eq!(
        restore(&second, &current["tokens"]).unwrap()["restored"],
        json!([id])
    );
    assert_eq!(fs::read(original).unwrap(), PHOTO);
}

#[test]
fn permanent_delete_removes_pair_from_disk_and_catalog_without_undo_tokens() {
    let data = tempfile::tempdir().unwrap();
    let photos = tempfile::tempdir().unwrap();
    let raw_path = photos.path().join("IMG_0606.cr3");
    let jpg_path = photos.path().join("IMG_0606.jpg");
    fs::write(&raw_path, PHOTO).unwrap();
    fs::write(&jpg_path, PHOTO).unwrap();
    let svc = Service::open(data.path()).unwrap();
    let library = library(&svc, photos.path());
    svc.execute(
        "library.update",
        json!({"id": library, "pair_raw_jpeg": true}),
    )
    .unwrap();
    let jpg_id = id_of(&svc, &library, "IMG_0606.jpg");

    // permanent is refused on asset.restore
    let err = svc
        .execute(
            "asset.restore",
            json!({"ids": [&jpg_id], "permanent": true}),
        )
        .unwrap_err();
    assert_eq!(err.code, "E_INVALID");

    // permanent delete removes both paired files from disk and catalog, returning empty tokens
    let result = svc
        .execute("asset.trash", json!({"ids": [&jpg_id], "permanent": true}))
        .unwrap();
    assert_eq!(result["permanent"], json!(true));
    assert_eq!(result["failed"], json!([]));
    assert_eq!(result["tokens"], json!({}));
    assert_eq!(result["trashed"].as_array().unwrap().len(), 2);
    assert!(!raw_path.exists());
    assert!(!jpg_path.exists());
    assert!(listed(&svc, &library).is_empty());
    // Permanently deleted items are removed from assets, not left in trash
    assert!(svc.execute("asset.get", json!({"id": &jpg_id})).is_err());
}
