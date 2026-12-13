//! Check the handoff boundary without launching any external application.
use neb_service::Service;
use serde_json::json;
use std::fs;

const PHOTO: &[u8] = b"P6\n2 1\n255\n\xff\x00\x00\x00\xff\x00";

#[test]
fn only_the_matching_explicit_editor_with_sync_enabled_writes_a_sidecar() {
    let data = tempfile::tempdir().unwrap();
    let photos = tempfile::tempdir().unwrap();
    let path = photos.path().join("IMG 01.ppm");
    let other = photos.path().join("IMG 02.ppm");
    let sidecar = path.with_extension("xmp");
    fs::write(&path, PHOTO).unwrap();
    fs::write(&other, PHOTO).unwrap();
    let service = Service::open(data.path()).unwrap();
    let lib = service
        .execute("library.add", json!({"name":"交接","root":photos.path()}))
        .unwrap();
    let params = json!({"library_id":lib["id"]});
    service.execute("library.scan", params.clone()).unwrap();
    let list = service.execute("asset.list", params).unwrap();
    let id = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["filename"] == "IMG 01.ppm")
        .unwrap()["id"]
        .as_str()
        .unwrap();
    let policy = |enabled| {
        service
            .execute("xmp.policy.set", json!({"auto_write":enabled}))
            .unwrap();
    };
    policy(false);
    service
        .execute("asset.rate", json!({"id":id,"rating":4}))
        .unwrap();
    let canonical = path.canonicalize().unwrap();
    service.prepare_external(id, &canonical, true).unwrap();
    assert!(!sidecar.exists());

    policy(true);
    service.prepare_external(id, &canonical, false).unwrap();
    assert!(!sidecar.exists());
    for editor in [false, true] {
        let error = service.prepare_external(id, &other, editor).unwrap_err();
        assert_eq!(error.code, "E_CONFLICT");
    }
    assert!(!sidecar.exists());
    assert!(!other.with_extension("xmp").exists());

    service.prepare_external(id, &canonical, true).unwrap();
    let written = fs::read(&sidecar).unwrap();
    let rating = neb_core::xmp::parse_xmp_str(std::str::from_utf8(&written).unwrap())
        .unwrap()
        .rating;
    assert_eq!(rating, Some(4));

    policy(false);
    service
        .execute("asset.rate", json!({"id":id,"rating":2}))
        .unwrap();
    service.prepare_external(id, &canonical, true).unwrap();
    assert_eq!(fs::read(&sidecar).unwrap(), written);

    // An unsafe sidecar stops an editor handoff, but never blocks a read-only viewer.
    fs::write(&sidecar, b"not an XMP document").unwrap();
    policy(true);
    let error = service.prepare_external(id, &canonical, true).unwrap_err();
    assert!(error.message.contains("未能同步 .xmp"));
    service.prepare_external(id, &canonical, false).unwrap();
    assert_eq!(fs::read(&sidecar).unwrap(), b"not an XMP document");
    assert_eq!(fs::read(&path).unwrap(), PHOTO);
    assert_eq!(fs::read(&other).unwrap(), PHOTO);
}
