//! Regression coverage for restoring remote libraries without source access.
mod edits;

use super::{encode_test_jpeg, remote_library, stats, Server, CHANGED_PHOTO};
use neb_core::PreviewTier;
use neb_service::{PreviewProtocolResponse, Service};
use serde_json::json;
use std::sync::atomic::Ordering;

fn assert_miss(service: &Service, id: &str, validator: Option<&str>) {
    let miss = service.cached_remote_preview_response(id, PreviewTier::T512, validator);
    assert_eq!(
        miss.err().expect("expected a cold miss").code,
        "E_CACHE_MISS"
    );
}

#[test]
fn cold_even_with_a_validator_or_a_pinned_original_never_contacts_the_source() {
    let data = tempfile::tempdir().unwrap();
    let server = Server::new();
    let service = Service::open(data.path()).unwrap();
    let (_, asset) = remote_library(&service, &server);
    let id = asset["id"].as_str().unwrap();
    let baseline = server.count();
    let tag = service.preview_etag(id, PreviewTier::T512, false).unwrap();
    for validator in [None, Some("*"), Some(tag.as_str())] {
        assert_miss(&service, id, validator);
    }
    for tier in [PreviewTier::P2560, PreviewTier::Full] {
        let err = service
            .cached_remote_preview_response(id, tier, None)
            .err()
            .unwrap();
        assert_eq!(err.code, "E_INVALID");
    }
    assert_eq!(server.count(), baseline);
    assert_eq!(stats(&service)["usage"]["originals_bytes"], 0);

    // Explicitly pinning the source is a separate, authorized network operation.
    service
        .execute("asset.offline.set", json!({"id":id,"pinned":true}))
        .unwrap();
    assert!(server.full_gets() > 0);
    let after_pin = server.count();
    assert_miss(&service, id, None);
    assert_miss(&service, id, Some("*"));
    assert_eq!(stats(&service)["usage"]["previews_bytes"], 0);
    assert_eq!(server.count(), after_pin);
}

#[test]
fn memory_and_disk_hits_revalidate_and_downsample_offline_without_publishing_new_entries() {
    let data = tempfile::tempdir().unwrap();
    let server = Server::new();
    *server.filename.lock().unwrap() = "sunrise.jpg".into();
    *server.photo.lock().unwrap() = encode_test_jpeg(1024, 768, [112, 32, 221]);
    let service = Service::open(data.path()).unwrap();
    service
        .execute(
            "cache.policy.set",
            json!({"preview_policy":"stream_preview"}),
        )
        .unwrap();
    let (_, asset) = remote_library(&service, &server);
    let id = asset["id"].as_str().unwrap();
    let rendered = service.preview_image(id, PreviewTier::T512, false).unwrap();
    let tag = service.preview_etag(id, PreviewTier::T512, false).unwrap();
    let cached_bytes = stats(&service)["usage"]["previews_bytes"].clone();
    assert!(cached_bytes.as_u64().unwrap() > 0);
    assert_eq!(server.full_gets(), 1);
    let baseline = server.count();
    server.offline.store(true, Ordering::SeqCst);

    let verify = |service: &Service| {
        let response = service
            .cached_remote_preview_response(id, PreviewTier::T512, Some("\"stale\""))
            .unwrap();
        let PreviewProtocolResponse::Image { image, etag } = response else {
            panic!("expected an image")
        };
        assert_eq!(etag, tag);
        assert_eq!(image.jpeg, rendered.jpeg);
        let list = format!("\"stale\", {tag}");
        for header in [tag.as_str(), "*", &list] {
            let response = service
                .cached_remote_preview_response(id, PreviewTier::T512, Some(header))
                .unwrap();
            assert!(
                matches!(response, PreviewProtocolResponse::NotModified { etag } if etag == tag)
            );
        }
        let response = service
            .cached_remote_preview_response(id, PreviewTier::T256, None)
            .unwrap();
        let PreviewProtocolResponse::Image { image, etag } = response else {
            panic!("expected downsample")
        };
        assert_eq!((image.width, image.height), (256, 192));
        assert_ne!(etag, tag);
        let cached = service
            .cached_remote_preview_response(id, PreviewTier::T256, Some(&etag))
            .unwrap();
        assert!(matches!(
            cached,
            PreviewProtocolResponse::NotModified { .. }
        ));
        assert_eq!(stats(service)["usage"]["previews_bytes"], cached_bytes);
        assert_eq!(stats(service)["usage"]["originals_bytes"], 0);
        assert_eq!(server.count(), baseline);
    };
    verify(&service);
    drop(service);
    // Reopen with an empty memory cache and no session credentials.
    let reopened = Service::open(data.path()).unwrap();
    verify(&reopened);
    drop(reopened);

    // Disk entries were valid just above. A memory-only session must ignore
    // them without asking the source for a replacement.
    let memory_only = Service::open(data.path()).unwrap();
    memory_only
        .execute("cache.policy.set", json!({"preview_policy":"memory_only"}))
        .unwrap();
    assert_miss(&memory_only, id, Some(&tag));
    assert_eq!(server.count(), baseline);
}

#[test]
fn memory_only_never_resurrects_stale_previews_after_a_rescan_or_restart() {
    let data = tempfile::tempdir().unwrap();
    let server = Server::new();
    let service = Service::open(data.path()).unwrap();
    service
        .execute("cache.policy.set", json!({"preview_policy":"memory_only"}))
        .unwrap();
    let (library, asset) = remote_library(&service, &server);
    let id = asset["id"].as_str().unwrap();
    let rendered = service.preview_image(id, PreviewTier::T512, false).unwrap();
    let baseline = server.count();
    let cached = service
        .cached_remote_preview_response(id, PreviewTier::T512, None)
        .unwrap();
    let PreviewProtocolResponse::Image { image, etag } = cached else {
        panic!("expected a memory hit")
    };
    assert_eq!(image.jpeg, rendered.jpeg);
    assert_eq!(server.count(), baseline);
    assert_eq!(stats(&service)["usage"]["previews_bytes"], 0);

    *server.photo.lock().unwrap() = CHANGED_PHOTO.to_vec();
    service
        .execute("library.scan", json!({"library_id":library["id"]}))
        .unwrap();
    let after_scan = server.count();
    assert_miss(&service, id, Some(&etag));
    drop(service);
    let reopened = Service::open(data.path()).unwrap();
    assert_miss(&reopened, id, None);
    assert_eq!(server.count(), after_scan);
}
