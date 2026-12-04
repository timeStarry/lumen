//! Real hardware ONNX Runtime (DirectML / CPU) end-to-end integration tests.
//!
//! Uses a tiny self-contained ONNX opset-17 protobuf builder (zero Python/network dependency)
//! to verify the real C-ABI FFI (`ort_runtime.rs`), Windows System32 auto-detection,
//! DirectML GPU + CPU execution, `sr-2x` / `sr-4x` tiled super-resolution, `nafnet-denoise`
//! 1x tiled U-Net alignment + two-level cache + monotonic slider blending, and negative safety guards.

use image::{Rgb, RgbImage};
use neb_core::{
    denoise_ai::{self, AiDenoiseContext},
    pipeline::apply_edit_recipe_with_ai,
    super_res_file, AiPackManager, EditRecipe, ExportColorSpace, SuperResFormat, SuperResOptions,
    SuperResOutputMode,
};
use std::fs;
use std::sync::atomic::AtomicBool;
use tempfile::tempdir;

// --- Minimal spec-compliant ONNX opset-17 protobuf encoder ---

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

fn pb_tag(out: &mut Vec<u8>, field: u32, wire: u32) {
    pb_varint(out, ((field as u64) << 3) | (wire as u64));
}

fn pb_varint_field(out: &mut Vec<u8>, field: u32, v: u64) {
    pb_tag(out, field, 0);
    pb_varint(out, v);
}

fn pb_bytes_field(out: &mut Vec<u8>, field: u32, bytes: &[u8]) {
    pb_tag(out, field, 2);
    pb_varint(out, bytes.len() as u64);
    out.extend_from_slice(bytes);
}

fn pb_str_field(out: &mut Vec<u8>, field: u32, s: &str) {
    pb_bytes_field(out, field, s.as_bytes());
}

enum DimSpec<'a> {
    Fixed(i64),
    Sym(&'a str),
}

fn pb_value_info(name: &str, elem_type: u64, dims: &[DimSpec<'_>]) -> Vec<u8> {
    let mut shape = Vec::new();
    for d in dims {
        let mut dim_msg = Vec::new();
        match *d {
            DimSpec::Fixed(v) => pb_varint_field(&mut dim_msg, 1, v as u64),
            DimSpec::Sym(s) => pb_str_field(&mut dim_msg, 2, s),
        }
        pb_bytes_field(&mut shape, 1, &dim_msg);
    }
    let mut tensor_t = Vec::new();
    pb_varint_field(&mut tensor_t, 1, elem_type);
    pb_bytes_field(&mut tensor_t, 2, &shape);

    let mut type_proto = Vec::new();
    pb_bytes_field(&mut type_proto, 1, &tensor_t);

    let mut vi = Vec::new();
    pb_str_field(&mut vi, 1, name);
    pb_bytes_field(&mut vi, 2, &type_proto);
    vi
}

fn pb_tensor_f32(name: &str, dims: &[i64], values: &[f32]) -> Vec<u8> {
    let mut t = Vec::new();
    for &d in dims {
        pb_varint_field(&mut t, 1, d as u64);
    }
    pb_varint_field(&mut t, 2, 1); // FLOAT
    pb_str_field(&mut t, 8, name);
    let mut raw = Vec::with_capacity(values.len() * 4);
    for &v in values {
        raw.extend_from_slice(&v.to_le_bytes());
    }
    pb_bytes_field(&mut t, 9, &raw);
    t
}

fn pb_attr_str(name: &str, val: &str) -> Vec<u8> {
    let mut a = Vec::new();
    pb_str_field(&mut a, 1, name);
    pb_str_field(&mut a, 4, val);
    pb_varint_field(&mut a, 20, 3); // STRING
    a
}

fn pb_attr_int(name: &str, val: i64) -> Vec<u8> {
    let mut a = Vec::new();
    pb_str_field(&mut a, 1, name);
    pb_varint_field(&mut a, 3, val as u64);
    pb_varint_field(&mut a, 20, 2); // INT
    a
}

fn pb_attr_ints(name: &str, vals: &[i64]) -> Vec<u8> {
    let mut a = Vec::new();
    pb_str_field(&mut a, 1, name);
    for &v in vals {
        pb_varint_field(&mut a, 8, v as u64); // field 8 = ints
    }
    pb_varint_field(&mut a, 20, 7); // INTS
    a
}

fn wrap_model(graph: &[u8]) -> Vec<u8> {
    let mut opset = Vec::new();
    pb_varint_field(&mut opset, 2, 17); // opset 17

    let mut model = Vec::new();
    pb_varint_field(&mut model, 1, 8); // ir_version 8
    pb_bytes_field(&mut model, 7, graph);
    pb_bytes_field(&mut model, 8, &opset);
    model
}

/// Real opset-17 `Resize(mode="linear")` 2× or 4× super-resolution ONNX model: `[1,3,H,W] -> [1,3,H*s,W*s]`.
fn build_resize_sr_onnx(scale: f32) -> Vec<u8> {
    let scales_init = pb_tensor_f32("scales", &[4], &[1.0, 1.0, scale, scale]);
    let mut node = Vec::new();
    pb_str_field(&mut node, 1, "input");
    pb_str_field(&mut node, 1, ""); // roi (optional)
    pb_str_field(&mut node, 1, "scales");
    pb_str_field(&mut node, 2, "output");
    pb_str_field(&mut node, 3, "resize_sr");
    pb_str_field(&mut node, 4, "Resize");
    pb_bytes_field(&mut node, 5, &pb_attr_str("mode", "linear"));

    let in_vi = pb_value_info(
        "input",
        1,
        &[
            DimSpec::Fixed(1),
            DimSpec::Fixed(3),
            DimSpec::Sym("H"),
            DimSpec::Sym("W"),
        ],
    );
    let out_vi = pb_value_info(
        "output",
        1,
        &[
            DimSpec::Fixed(1),
            DimSpec::Fixed(3),
            DimSpec::Sym("OH"),
            DimSpec::Sym("OW"),
        ],
    );

    let mut graph = Vec::new();
    pb_bytes_field(&mut graph, 1, &node);
    pb_str_field(&mut graph, 2, "lumen_test_sr");
    pb_bytes_field(&mut graph, 5, &scales_init);
    pb_bytes_field(&mut graph, 11, &in_vi);
    pb_bytes_field(&mut graph, 12, &out_vi);
    wrap_model(&graph)
}

/// Real opset-17 depthwise 3×3 smoothing `Conv` 1× denoise ONNX model: `[1,3,H,W] -> [1,3,H,W]`.
fn build_conv_denoise_onnx() -> Vec<u8> {
    let w_val = 1.0_f32 / 9.0_f32;
    let weights = vec![w_val; 3 * 3 * 3];
    let w_init = pb_tensor_f32("W", &[3, 1, 3, 3], &weights);

    let mut node = Vec::new();
    pb_str_field(&mut node, 1, "input");
    pb_str_field(&mut node, 1, "W");
    pb_str_field(&mut node, 2, "output");
    pb_str_field(&mut node, 3, "conv_denoise");
    pb_str_field(&mut node, 4, "Conv");
    pb_bytes_field(&mut node, 5, &pb_attr_int("group", 3));
    pb_bytes_field(&mut node, 5, &pb_attr_ints("pads", &[1, 1, 1, 1]));

    let in_vi = pb_value_info(
        "input",
        1,
        &[
            DimSpec::Fixed(1),
            DimSpec::Fixed(3),
            DimSpec::Sym("H"),
            DimSpec::Sym("W"),
        ],
    );
    let out_vi = pb_value_info(
        "output",
        1,
        &[
            DimSpec::Fixed(1),
            DimSpec::Fixed(3),
            DimSpec::Sym("H"),
            DimSpec::Sym("W"),
        ],
    );

    let mut graph = Vec::new();
    pb_bytes_field(&mut graph, 1, &node);
    pb_str_field(&mut graph, 2, "lumen_test_denoise");
    pb_bytes_field(&mut graph, 5, &w_init);
    pb_bytes_field(&mut graph, 11, &in_vi);
    pb_bytes_field(&mut graph, 12, &out_vi);
    wrap_model(&graph)
}

/// Invalid 4-channel `[1,4,H,W]` Identity model to verify import-time signature rejection.
fn build_bad_channel_onnx() -> Vec<u8> {
    let mut node = Vec::new();
    pb_str_field(&mut node, 1, "input");
    pb_str_field(&mut node, 2, "output");
    pb_str_field(&mut node, 3, "id");
    pb_str_field(&mut node, 4, "Identity");
    let in_vi = pb_value_info(
        "input",
        1,
        &[
            DimSpec::Fixed(1),
            DimSpec::Fixed(4),
            DimSpec::Sym("H"),
            DimSpec::Sym("W"),
        ],
    );
    let out_vi = pb_value_info(
        "output",
        1,
        &[
            DimSpec::Fixed(1),
            DimSpec::Fixed(4),
            DimSpec::Sym("H"),
            DimSpec::Sym("W"),
        ],
    );
    let mut graph = Vec::new();
    pb_bytes_field(&mut graph, 1, &node);
    pb_str_field(&mut graph, 2, "lumen_bad_channels");
    pb_bytes_field(&mut graph, 11, &in_vi);
    pb_bytes_field(&mut graph, 12, &out_vi);
    wrap_model(&graph)
}

/// Static 1× `[1,3,64,64] -> [1,3,64,64]` model (must be rejected when imported into `sr-2x`).
fn build_static_1x_onnx() -> Vec<u8> {
    let mut node = Vec::new();
    pb_str_field(&mut node, 1, "input");
    pb_str_field(&mut node, 2, "output");
    pb_str_field(&mut node, 3, "id");
    pb_str_field(&mut node, 4, "Identity");
    let dims = [
        DimSpec::Fixed(1),
        DimSpec::Fixed(3),
        DimSpec::Fixed(64),
        DimSpec::Fixed(64),
    ];
    let in_vi = pb_value_info("input", 1, &dims);
    let out_vi = pb_value_info("output", 1, &dims);
    let mut graph = Vec::new();
    pb_bytes_field(&mut graph, 1, &node);
    pb_str_field(&mut graph, 2, "lumen_static_1x");
    pb_bytes_field(&mut graph, 11, &in_vi);
    pb_bytes_field(&mut graph, 12, &out_vi);
    wrap_model(&graph)
}

#[test]
fn real_onnx_runtime_super_res_and_nafnet_denoise_e2e() {
    let dir = tempdir().unwrap();
    let data_dir = dir.path().join("data");
    let models_dir = dir.path().join("models");
    let photos_dir = dir.path().join("photos");
    fs::create_dir_all(&models_dir).unwrap();
    fs::create_dir_all(&photos_dir).unwrap();

    let packs = AiPackManager::open(&data_dir);
    let snap = packs.snapshot_filtered(false, true).unwrap();
    assert_eq!(
        snap.packs.len(),
        3,
        "sr-2x, sr-4x, and nafnet-denoise must be implemented"
    );

    if !snap.runtime.runtime_available {
        eprintln!(
            "Skipping hardware ONNX e2e assertions (no local onnxruntime library on this host)"
        );
        return;
    }

    eprintln!(
        "[ONNX E2E] Detected runtime: source={} provider={} version={:?} path={:?}",
        snap.runtime.runtime_source,
        snap.runtime.provider,
        snap.runtime.runtime_version,
        snap.runtime.runtime_path
    );

    // 1. Negative import guards: reject 4-channel model, static 1x in sr-2x slot, and garbage bytes
    let bad_ch = models_dir.join("bad_ch.onnx");
    fs::write(&bad_ch, build_bad_channel_onnx()).unwrap();
    assert!(
        packs
            .install_from_file("nafnet-denoise", &bad_ch, None)
            .is_err(),
        "4-channel model must be rejected at import time"
    );

    let wrong_scale = models_dir.join("static_1x.onnx");
    fs::write(&wrong_scale, build_static_1x_onnx()).unwrap();
    assert!(
        packs
            .install_from_file("sr-2x", &wrong_scale, None)
            .is_err(),
        "static 1x model must be rejected when imported into sr-2x slot"
    );

    let corrupt = models_dir.join("corrupt.onnx");
    fs::write(&corrupt, b"NOT-A-VALID-ONNX-PROTOBUF").unwrap();
    assert!(
        packs.install_from_file("sr-2x", &corrupt, None).is_err(),
        "corrupt .onnx must be rejected at import time"
    );

    // 2. Install real opset-17 sr-2x, sr-4x, and nafnet-denoise models
    let sr2_path = models_dir.join("sr2x.onnx");
    let sr4_path = models_dir.join("sr4x.onnx");
    let dn_path = models_dir.join("nafnet.onnx");
    fs::write(&sr2_path, build_resize_sr_onnx(2.0)).unwrap();
    fs::write(&sr4_path, build_resize_sr_onnx(4.0)).unwrap();
    fs::write(&dn_path, build_conv_denoise_onnx()).unwrap();

    let v2 = packs.install_from_file("sr-2x", &sr2_path, None).unwrap();
    assert_eq!(v2.active_engine, "onnx:sr-2x");
    let v4 = packs.install_from_file("sr-4x", &sr4_path, None).unwrap();
    assert_eq!(v4.active_engine, "onnx:sr-4x");
    let vd = packs
        .install_from_file("nafnet-denoise", &dn_path, None)
        .unwrap();
    assert_eq!(vd.active_engine, "onnx:nafnet-denoise");

    // 3. Multi-tile (>512px) smooth gradient image to verify 2× real ONNX super-res & seam feathering
    let src_w = 560u32;
    let src_h = 340u32;
    let mut grad = RgbImage::new(src_w, src_h);
    for y in 0..src_h {
        for x in 0..src_w {
            let r = ((x * 255) / src_w) as u8;
            let g = ((y * 255) / src_h) as u8;
            let b = 128u8;
            grad.put_pixel(x, y, Rgb([r, g, b]));
        }
    }
    let photo_path = photos_dir.join("grad_test.png");
    grad.save(&photo_path).unwrap();

    let cancel = AtomicBool::new(false);
    let mut progress_events = 0usize;
    let sr_res = super_res_file(
        &photo_path,
        None,
        &SuperResOptions {
            scale: 2,
            format: SuperResFormat::Png,
            quality: 95,
            apply_edits: false,
            output_mode: SuperResOutputMode::Alongside,
            color_space: ExportColorSpace::Srgb,
            ..SuperResOptions::default()
        },
        Some(&packs),
        Some(&cancel),
        |_| progress_events += 1,
    )
    .unwrap();
    eprintln!(
        "[ONNX E2E] sr-2x result: engine={} ep={} dims={}x{} tiles={}",
        sr_res.engine, sr_res.execution_provider, sr_res.width, sr_res.height, sr_res.tiles,
    );
    assert_eq!(sr_res.engine, "onnx:sr-2x");
    assert_ne!(sr_res.execution_provider, "builtin");
    assert_eq!(sr_res.width, src_w * 2);
    assert_eq!(sr_res.height, src_h * 2);
    assert!(
        sr_res.tiles >= 2,
        "560px width must exercise multi-tile feathering"
    );
    assert!(progress_events >= 3);
    assert!(sr_res.fallback_reason.is_none());

    // Verify smooth gradient across tile seam (around x = 512*2 = 1024)
    let sr_out = image::open(&sr_res.path).unwrap().to_rgb8();
    let mid_y = src_h;
    for x in 940..1080 {
        let a = sr_out.get_pixel(x, mid_y).0[0] as i32;
        let b = sr_out.get_pixel(x + 1, mid_y).0[0] as i32;
        assert!(
            (b - a).abs() <= 3,
            "unexpected seam discontinuity at x={x}: {a} -> {b}"
        );
    }

    // 4. Verify 4× real ONNX super-res on a smaller image
    let small_path = photos_dir.join("small.png");
    RgbImage::from_pixel(73, 51, Rgb([60, 120, 200]))
        .save(&small_path)
        .unwrap();
    let sr4_res = super_res_file(
        &small_path,
        None,
        &SuperResOptions {
            scale: 4,
            format: SuperResFormat::Jpeg,
            quality: 94,
            apply_edits: false,
            output_mode: SuperResOutputMode::Subfolder,
            color_space: ExportColorSpace::Srgb,
            ..SuperResOptions::default()
        },
        Some(&packs),
        Some(&cancel),
        |_| {},
    )
    .unwrap();
    assert_eq!(sr4_res.engine, "onnx:sr-4x");
    assert_eq!(sr4_res.width, 73 * 4);
    assert_eq!(sr4_res.height, 51 * 4);
    assert!(sr4_res.path.contains("SuperRes"));

    // 5. Verify NAFNet 1× AI denoise with non-16 dimensions (53×41), cache hit, and monotonic blending
    let mut noisy = RgbImage::new(53, 41);
    for y in 0..41 {
        for x in 0..53 {
            let v = if (x + y) % 2 == 0 { 160u8 } else { 96u8 };
            noisy.put_pixel(x, y, Rgb([v, v, v]));
        }
    }
    let ctx = AiDenoiseContext {
        ai_packs: &packs,
        source_fingerprint: "synthetic-noisy-53x41".to_owned(),
        tier_tag: "p2560",
        decode_source: "raster",
        allow_compute: true,
    };
    let first = denoise_ai::resolve_ai_denoised_base(&noisy, neb_core::KnownGamut::Srgb, &ctx)
        .expect("real ONNX NAFNet denoise must succeed");
    assert!(!first.cache_hit);
    assert_eq!(first.clean_rgb.dimensions(), (53, 41));
    eprintln!("[ONNX E2E] nafnet-denoise provider={}", first.provider);

    // Center pixel of 3x3 box-smoothed checkerboard should converge closely to ~128
    let center_v = first.clean_rgb.get_pixel(26, 20).0[0];
    assert!(
        (center_v as i32 - 128).abs() <= 8,
        "expected smoothed center ~128, got {center_v}"
    );

    // Second call must hit cache (even with allow_compute: false!)
    let thumb_ctx = AiDenoiseContext {
        allow_compute: false,
        ..ctx.clone()
    };
    let second =
        denoise_ai::resolve_ai_denoised_base(&noisy, neb_core::KnownGamut::Srgb, &thumb_ctx)
            .expect("warm cache must serve thumbnail context without recomputing");
    assert!(second.cache_hit);

    // Monotonic slider blending via apply_edit_recipe_with_ai (luma=30 vs luma=100)
    let mut rec_low = EditRecipe::default();
    rec_low.detail.denoise_mode = "ai".to_owned();
    rec_low.detail.luma = 30.0;
    rec_low.detail.detail = 0.0;
    let out_low = apply_edit_recipe_with_ai(
        &noisy,
        &rec_low,
        neb_core::KnownGamut::Srgb,
        neb_core::KnownGamut::Srgb,
        Some(&ctx),
    );
    let mut rec_high = rec_low.clone();
    rec_high.detail.luma = 100.0;
    let out_high = apply_edit_recipe_with_ai(
        &noisy,
        &rec_high,
        neb_core::KnownGamut::Srgb,
        neb_core::KnownGamut::Srgb,
        Some(&ctx),
    );
    let diff_low =
        (out_low.get_pixel(26, 20).0[0] as i32 - out_low.get_pixel(27, 20).0[0] as i32).abs();
    let diff_high =
        (out_high.get_pixel(26, 20).0[0] as i32 - out_high.get_pixel(27, 20).0[0] as i32).abs();
    assert!(
        diff_high < diff_low,
        "higher luma slider must smooth checkerboard more strongly ({diff_high} < {diff_low})"
    );

    // 6. Removing nafnet-denoise must clean managed denoise cache directory cleanly
    assert!(data_dir.join("cache/ai-denoise").exists());
    packs.remove("nafnet-denoise").unwrap();
    assert!(!data_dir.join("cache/ai-denoise").exists());
}
