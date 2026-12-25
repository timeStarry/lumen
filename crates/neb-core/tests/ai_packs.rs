use neb_core::{AiPackCategory, AiPackManager, AiPackStatus};
use std::fs;
use tempfile::tempdir;

#[test]
fn ai_packs_lifecycle_install_verify_tamper_and_remove() {
    let dir = tempdir().unwrap();
    let data_dir = dir.path().join("data");
    let src_dir = dir.path().join("downloads");
    fs::create_dir_all(&src_dir).unwrap();

    let manager = AiPackManager::open(&data_dir);
    let initial = manager.snapshot(false).unwrap();
    assert_eq!(initial.packs.len(), 7);
    let implemented_only = manager.snapshot_filtered(false, true).unwrap();
    assert_eq!(implemented_only.packs.len(), 5);
    assert!(implemented_only.packs.iter().all(|p| p.implemented
        && matches!(
            p.category,
            AiPackCategory::SuperRes | AiPackCategory::Denoise | AiPackCategory::Segmentation
        )));
    assert_eq!(initial.runtime.installed_count, 0);
    assert_eq!(initial.runtime.total_installed_bytes, 0);
    assert!(initial
        .packs
        .iter()
        .all(|p| p.status == AiPackStatus::NotInstalled));
    assert_eq!(
        manager.active_engine_for(AiPackCategory::Level),
        "builtin:lsd"
    );
    assert_eq!(
        manager.active_engine_for(AiPackCategory::Denoise),
        "builtin:haar_mad"
    );

    // Prepare a synthetic .onnx payload for a non-image unimplemented slot (`geocalib-level`)
    // to exercise SHA-256 lifecycle & tamper detection independently of ONNX Runtime presence,
    // while `onnx_real_e2e.rs` verifies full ONNX protobuf signature validation on wired slots.
    let model_src = src_dir.join("geocalib_v1.onnx");
    let payload = b"ONNX-SYNTHETIC-WEIGHTS-V1-0123456789abcdef";
    fs::write(&model_src, payload).unwrap();

    // Reject wrong expected checksum without leaving partial files
    let bad = manager.install_from_file("geocalib-level", &model_src, Some("0000deadbeef"));
    assert!(bad.is_err());
    assert!(bad.unwrap_err().to_string().contains("E_CHECKSUM"));
    assert!(!data_dir
        .join("ai-packs/geocalib-level/geocalib_level_v1.onnx")
        .exists());

    // Valid local install succeeds and computes SHA-256
    let installed = manager
        .install_from_file("geocalib-level", &model_src, None)
        .unwrap();
    assert_eq!(installed.status, AiPackStatus::Installed);
    assert_eq!(installed.installed_bytes, Some(payload.len() as u64));
    assert!(installed.sha256.as_ref().is_some_and(|h| h.len() == 64));

    // Verified snapshot passes cleanly
    let verified = manager.snapshot(true).unwrap();
    assert_eq!(verified.runtime.installed_count, 1);
    assert_eq!(verified.runtime.total_installed_bytes, payload.len() as u64);
    let level_view = verified
        .packs
        .iter()
        .find(|p| p.id == "geocalib-level")
        .unwrap();
    assert_eq!(level_view.status, AiPackStatus::Installed);

    // Tampering with model bytes is detected on verify
    let installed_path = data_dir.join("ai-packs/geocalib-level/geocalib_level_v1.onnx");
    let mut tampered = payload.to_vec();
    tampered[0] ^= 0xff;
    fs::write(&installed_path, &tampered).unwrap();
    let after_tamper = manager.snapshot(true).unwrap();
    let tampered_view = after_tamper
        .packs
        .iter()
        .find(|p| p.id == "geocalib-level")
        .unwrap();
    assert_eq!(tampered_view.status, AiPackStatus::Corrupted);
    assert!(tampered_view.issue.is_some());

    let removed = manager.remove("geocalib-level").unwrap();
    assert_eq!(removed.status, AiPackStatus::NotInstalled);
    assert!(!installed_path.exists());
}

#[test]
fn ai_packs_rejects_unknown_ids_path_traversal_and_bad_extensions() {
    let dir = tempdir().unwrap();
    let manager = AiPackManager::open(dir.path());
    let bad_ext = dir.path().join("notes.txt");
    fs::write(&bad_ext, b"hello").unwrap();
    let no_ext = dir.path().join("model_without_ext");
    fs::write(&no_ext, b"hello").unwrap();

    assert!(manager
        .install_from_file("../escape", &bad_ext, None)
        .is_err());
    let ext_err = manager
        .install_from_file("geocalib-level", &bad_ext, None)
        .unwrap_err()
        .to_string();
    assert!(ext_err.contains("E_INVALID"));
    let no_ext_err = manager
        .install_from_file("geocalib-level", &no_ext, None)
        .unwrap_err()
        .to_string();
    assert!(no_ext_err.contains("E_INVALID"));
}
