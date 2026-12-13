use super::super::{
    encode_test_jpeg, inject_jpeg_segment_after_soi, remote_library, stats, Server,
};
use neb_core::{histogram_from_jpeg, EditRecipe, PreviewImage, PreviewTier};
use neb_service::Service;
use serde_json::{json, Value};
use std::sync::atomic::Ordering;

fn portrait() -> Vec<u8> {
    // EXIF Orientation 6 on a landscape buffer. The upright frame is 480x640.
    let exif = b"Exif\0\0II\x2A\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
    inject_jpeg_segment_after_soi(encode_test_jpeg(640, 480, [75, 60, 48]), 0xE1, exif)
}

fn recipe(x: f64, exposure: f64) -> Value {
    json!({
        "version": 1,
        "geometry": {"crop": {"x": x, "y": 0.25, "width": 0.5, "height": 0.5}},
        "tone": {"exposure": exposure},
    })
}

fn assert_space(image: &PreviewImage, x: f64) {
    let mapping = image.coordinate_mapping.as_ref().unwrap();
    assert_eq!(mapping["orientation"], 6);
    assert_eq!(mapping["full_width"], 480);
    assert_eq!(mapping["full_height"], 640);
    assert_eq!(mapping["crop"], recipe(x, 1.0)["geometry"]["crop"]);
    assert!(!image.extras.contains_key("histogram"));
}

fn assert_histogram(service: &Service, id: &str, uncropped: bool, preview: &PreviewImage) {
    let histogram = service
        .execute("asset.histogram", json!({"id": id, "uncropped": uncropped}))
        .unwrap();
    let expected = histogram_from_jpeg(&preview.jpeg, &preview.source).unwrap();
    for field in ["red", "green", "blue", "luminance", "pixels", "source"] {
        assert_eq!(histogram[field], expected[field], "{field}");
    }
}

#[test]
fn cold_stream_warm_edit_and_offline_restart_keep_separate_bases_and_histograms() {
    let data = tempfile::tempdir().unwrap();
    let server = Server::new();
    *server.filename.lock().unwrap() = "portrait.jpg".into();
    *server.photo.lock().unwrap() = portrait();
    let service = Service::open(data.path()).unwrap();
    service
        .execute(
            "cache.policy.set",
            json!({"preview_policy": "stream_preview"}),
        )
        .unwrap();
    let (_, asset) = remote_library(&service, &server);
    let id = asset["id"].as_str().unwrap();
    service
        .execute("edit.set", json!({"id": id, "recipe": recipe(0.125, 1.0)}))
        .unwrap();
    let tag = service.preview_etag(id, PreviewTier::T256, false).unwrap();
    let base_tag = service.preview_etag(id, PreviewTier::T256, true).unwrap();
    assert_ne!(tag, base_tag);

    // Cold grid should use the larger companion before cropping. Applying a
    // half-frame crop to the already encoded tile would only give 96x128.
    let tile = service.preview_image(id, PreviewTier::T256, false).unwrap();
    assert_eq!((tile.width, tile.height), (192, 256));
    assert_space(&tile, 0.125);
    assert_eq!(server.full_gets(), 1);
    let requests = server.count();
    server.offline.store(true, Ordering::SeqCst);
    let viewer = service
        .preview_image(id, PreviewTier::P2560, false)
        .unwrap();
    let base = service.preview_image(id, PreviewTier::P2560, true).unwrap();
    assert_eq!((viewer.width, viewer.height), (240, 320));
    assert_eq!((base.width, base.height), (480, 640));
    assert_space(&viewer, 0.125);
    assert_eq!(base.extras["histogram"]["pixels"], 480 * 640);
    assert_eq!(
        base.coordinate_mapping.as_ref().unwrap()["crop"]["width"],
        1.0
    );
    assert_histogram(&service, id, false, &viewer);
    assert_histogram(&service, id, true, &base);

    service
        .execute("edit.set", json!({"id": id, "recipe": recipe(0.375, -1.0)}))
        .unwrap();
    assert_ne!(
        tag,
        service.preview_etag(id, PreviewTier::T256, false).unwrap()
    );
    assert_eq!(
        base_tag,
        service.preview_etag(id, PreviewTier::T256, true).unwrap()
    );
    let updated = service.preview_image(id, PreviewTier::T256, false).unwrap();
    assert_space(&updated, 0.375);
    assert_ne!(updated.jpeg, tile.jpeg);
    let viewer = service
        .preview_image(id, PreviewTier::P2560, false)
        .unwrap();
    assert_space(&viewer, 0.375);
    assert_histogram(&service, id, false, &viewer);
    assert_histogram(&service, id, true, &base);
    assert_eq!(stats(&service)["usage"]["originals_bytes"], 0);
    drop(service);

    let reopened = Service::open(data.path()).unwrap();
    assert_eq!(
        reopened
            .preview_image(id, PreviewTier::T256, false)
            .unwrap(),
        updated
    );
    assert_eq!(
        reopened
            .preview_image(id, PreviewTier::P2560, true)
            .unwrap(),
        base
    );
    assert_histogram(&reopened, id, false, &viewer);
    assert_histogram(&reopened, id, true, &base);
    assert_eq!(
        server.count(),
        requests,
        "warm edits must not fetch the source"
    );
}

#[test]
fn failed_cold_edit_never_publishes_unedited_pixels_under_an_edit_key() {
    let data = tempfile::tempdir().unwrap();
    let server = Server::new();
    let service = Service::open(data.path()).unwrap();
    service
        .execute(
            "cache.policy.set",
            json!({"preview_policy":"stream_preview"}),
        )
        .unwrap();
    let (_, asset) = remote_library(&service, &server);
    let id = asset["id"].as_str().unwrap();
    // Model an otherwise readable catalog from a newer app. The public
    // edit.set command correctly refuses to create such a recipe itself.
    let mut future = recipe(0.125, 1.0);
    future["version"] = json!(2);
    let db = rusqlite::Connection::open(data.path().join("catalog/catalog.sqlite3")).unwrap();
    db.execute(
        "UPDATE assets SET edit_json=?1 WHERE id=?2",
        [future.to_string().as_str(), id],
    )
    .unwrap();
    drop(db);
    for _ in 0..2 {
        let err = service
            .preview_image(id, PreviewTier::T512, false)
            .unwrap_err();
        assert_eq!(err.code, "E_INVALID");
        super::assert_miss(&service, id, None);
    }
    assert!(server.full_gets() > 0);
    let original = service.preview_image(id, PreviewTier::P2560, true).unwrap();
    assert_eq!((original.width, original.height), (2, 1));
    let err = service
        .preview_image(id, PreviewTier::P2560, false)
        .unwrap_err();
    assert_eq!(err.code, "E_INVALID");
    super::assert_miss(&service, id, None);
}

#[test]
fn local_grid_reuses_the_upright_camera_base_without_a_second_encode() {
    let data = tempfile::tempdir().unwrap();
    let source = tempfile::tempdir().unwrap();
    let path = source.path().join("portrait.jpg");
    std::fs::write(&path, portrait()).unwrap();
    let service = Service::open(data.path()).unwrap();
    let asset = service.execute("file.open", json!({"path":path})).unwrap();
    let id = asset["id"].as_str().unwrap();
    let edit: EditRecipe = serde_json::from_value(recipe(0.25, 0.75)).unwrap();
    service
        .execute("edit.set", json!({"id":id, "recipe":edit}))
        .unwrap();
    let base = service.preview_image(id, PreviewTier::P2560, true).unwrap();
    let tile = service.preview_image(id, PreviewTier::T256, false).unwrap();
    assert_space(&tile, 0.25);
    assert_eq!(*tile, base.with_edit(&edit, PreviewTier::T256).unwrap());
    assert_eq!((tile.width, tile.height), (192, 256));
}

#[test]
fn an_in_flight_histogram_cannot_publish_old_pixels_under_a_new_recipe() {
    let data = tempfile::tempdir().unwrap();
    let server = Server::new();
    *server.filename.lock().unwrap() = "portrait.jpg".into();
    *server.photo.lock().unwrap() = portrait();
    let service = std::sync::Arc::new(Service::open(data.path()).unwrap());
    service
        .execute(
            "cache.policy.set",
            json!({"preview_policy":"stream_preview"}),
        )
        .unwrap();
    let (_, asset) = remote_library(&service, &server);
    let id = asset["id"].as_str().unwrap();
    service
        .execute("edit.set", json!({"id":id, "recipe":recipe(0.125, 1.0)}))
        .unwrap();

    server.pause_original();
    let request = {
        let view = service.clone();
        let id = id.to_owned();
        std::thread::spawn(move || view.execute("asset.histogram", json!({"id":id})))
    };
    server.wait_for_original();
    // Simulate another catalog writer without taking this process's
    // download/asset lock. The raw source revision is unchanged.
    let update = recipe(0.375, -1.0);
    let db = rusqlite::Connection::open(data.path().join("catalog/catalog.sqlite3")).unwrap();
    db.execute(
        "UPDATE assets SET edit_json=?1,crop_json=?2 WHERE id=?3",
        rusqlite::params![
            update.to_string(),
            update["geometry"]["crop"].to_string(),
            id
        ],
    )
    .unwrap();
    drop(db);
    server.resume_original();
    let initial = request.join().unwrap().unwrap();
    server.offline.store(true, Ordering::SeqCst);
    let fresh = service
        .preview_image(id, PreviewTier::P2560, false)
        .unwrap();
    assert_space(&fresh, 0.375);
    let updated = service
        .execute("asset.histogram", json!({"id":id}))
        .unwrap();
    assert_ne!(initial["luminance"], updated["luminance"]);
    assert_histogram(&service, id, false, &fresh);
    assert_eq!(server.full_gets(), 1);
}
