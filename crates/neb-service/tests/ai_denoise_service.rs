//! Service-level end-to-end test verifying:
//! 1. `Service::open(data_dir)` shares the exact same `AiPackManager(data_dir)` with `Core`
//!    (never diverging into `<data_dir>/catalog/ai-packs`).
//! 2. Installing/removing `nafnet-denoise` invalidates preview fingerprints/ETags and runs
//!    real ONNX AI denoise on `asset.preview` (`p2560`), writing cache under `<data_dir>/cache/ai-denoise/`.

use image::{Rgb, RgbImage};
use neb_core::PreviewTier;
use neb_service::Service;
use serde_json::json;
use std::fs;
use tempfile::tempdir;

fn pb_varint(out: &mut Vec<u8>, mut v: u64) {
    loop {
        let mut b = (v & 0x7f) as u8;
        v >>= 7;
        if v != 0 {
            b |= 0x80;
        }
        out.push(b);
        if v == 0 {
            break;
        }
    }
}
fn pb_varint_field(out: &mut Vec<u8>, field: u32, v: u64) {
    pb_varint(out, (field as u64) << 3);
    pb_varint(out, v);
}
fn pb_bytes_field(out: &mut Vec<u8>, field: u32, bytes: &[u8]) {
    pb_varint(out, ((field as u64) << 3) | 2);
    pb_varint(out, bytes.len() as u64);
    out.extend_from_slice(bytes);
}
fn pb_str_field(out: &mut Vec<u8>, field: u32, s: &str) {
    pb_bytes_field(out, field, s.as_bytes());
}
fn pb_vi_nchw(name: &str) -> Vec<u8> {
    let mut shape = Vec::new();
    for (fixed, sym) in [
        (Some(1i64), None),
        (Some(3), None),
        (None, Some("H")),
        (None, Some("W")),
    ] {
        let mut d = Vec::new();
        if let Some(v) = fixed {
            pb_varint_field(&mut d, 1, v as u64);
        } else if let Some(s) = sym {
            pb_str_field(&mut d, 2, s);
        }
        pb_bytes_field(&mut shape, 1, &d);
    }
    let mut tt = Vec::new();
    pb_varint_field(&mut tt, 1, 1); // FLOAT
    pb_bytes_field(&mut tt, 2, &shape);
    let mut tp = Vec::new();
    pb_bytes_field(&mut tp, 1, &tt);
    let mut vi = Vec::new();
    pb_str_field(&mut vi, 1, name);
    pb_bytes_field(&mut vi, 2, &tp);
    vi
}
fn build_identity_1x_onnx() -> Vec<u8> {
    let mut node = Vec::new();
    pb_str_field(&mut node, 1, "input");
    pb_str_field(&mut node, 2, "output");
    pb_str_field(&mut node, 3, "id");
    pb_str_field(&mut node, 4, "Identity");
    let mut graph = Vec::new();
    pb_bytes_field(&mut graph, 1, &node);
    pb_str_field(&mut graph, 2, "service_test_denoise");
    pb_bytes_field(&mut graph, 11, &pb_vi_nchw("input"));
    pb_bytes_field(&mut graph, 12, &pb_vi_nchw("output"));
    let mut opset = Vec::new();
    pb_varint_field(&mut opset, 2, 17);
    let mut model = Vec::new();
    pb_varint_field(&mut model, 1, 8);
    pb_bytes_field(&mut model, 7, &graph);
    pb_bytes_field(&mut model, 8, &opset);
    model
}

#[test]
fn service_shares_ai_packs_with_core_and_invalidates_preview_etag_on_install_remove() {
    let dir = tempdir().unwrap();
    let data_dir = dir.path().join("data");
    let lib_dir = dir.path().join("photos");
    fs::create_dir_all(&lib_dir).unwrap();

    let photo = lib_dir.join("sample.jpg");
    RgbImage::from_pixel(64, 48, Rgb([120, 130, 140]))
        .save(&photo)
        .unwrap();

    let service = Service::open(&data_dir).unwrap();
    let snap = service
        .execute(
            "ai.packs.list",
            json!({ "verify": false, "implemented_only": true }),
        )
        .unwrap();
    let rt_available = snap["runtime"]["runtime_available"]
        .as_bool()
        .unwrap_or(false);
    if !rt_available {
        return;
    }

    let lib = service
        .execute(
            "library.add",
            json!({ "root": lib_dir.to_string_lossy(), "name": "Test" }),
        )
        .unwrap();
    let lib_id = lib["id"].as_str().unwrap().to_owned();
    service
        .execute("library.scan", json!({ "library_id": lib_id }))
        .unwrap();
    let list = service
        .execute("asset.list", json!({ "library_id": lib_id, "limit": 10 }))
        .unwrap();
    let asset_id = list["items"][0]["id"].as_str().unwrap().to_owned();

    // Save recipe with AI denoise enabled
    service
        .execute(
            "edit.set",
            json!({
                "id": asset_id,
                "recipe": {
                    "version": 1,
                    "detail": { "denoise_mode": "ai", "chroma": 25, "luma": 40, "detail": 50 }
                }
            }),
        )
        .unwrap();

    // Preview + ETag before installing NAFNet (fallback)
    let before_etag = service
        .preview_etag(&asset_id, PreviewTier::P2560, false)
        .unwrap();
    let _ = service
        .preview_image(&asset_id, PreviewTier::P2560, false)
        .unwrap();
    assert!(!data_dir.join("cache/ai-denoise").exists());

    // Install NAFNet via Service -> Core must immediately see it under data_dir (NOT data_dir/catalog)
    let model_file = dir.path().join("nafnet.onnx");
    fs::write(&model_file, build_identity_1x_onnx()).unwrap();
    service
        .execute(
            "ai.packs.install",
            json!({ "id": "nafnet-denoise", "path": model_file.to_string_lossy() }),
        )
        .unwrap();

    let after_etag = service
        .preview_etag(&asset_id, PreviewTier::P2560, false)
        .unwrap();
    assert_ne!(
        before_etag, after_etag,
        "ETag must change after installing nafnet-denoise so browsers/WebView do not serve stale 304"
    );
    let _ = service
        .preview_image(&asset_id, PreviewTier::P2560, false)
        .unwrap();
    assert!(
        data_dir.join("cache/ai-denoise").exists(),
        "Core preview must execute ONNX NAFNet and populate <data_dir>/cache/ai-denoise"
    );
    assert!(
        !data_dir.join("catalog/cache/ai-denoise").exists(),
        "Core must never write AI cache under <data_dir>/catalog/"
    );

    // Removing NAFNet flips ETag back to fallback and removes disk cache
    service
        .execute("ai.packs.remove", json!({ "id": "nafnet-denoise" }))
        .unwrap();
    let after_remove_etag = service
        .preview_etag(&asset_id, PreviewTier::P2560, false)
        .unwrap();
    assert_eq!(before_etag, after_remove_etag);
    assert!(!data_dir.join("cache/ai-denoise").exists());
}
