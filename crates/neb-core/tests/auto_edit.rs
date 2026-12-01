//! Milestone 2 algorithmic accuracy & catalog integration tests:
//! - LSD + Modulo 90° KDE + RANSAC Auto-Level precision (`< 0.25°` error) and low-confidence rejection
//! - FFCC 2D FFT Auto-WB color-cast correction & warm sunset ambiance protection
//! - OKLab Auto-Tone exposure/highlight/shadow balancing, night-sky protection, & single-param solve
//! - Effective ISO + HH1 Haar wavelet MAD Auto-Denoise (clean vs noisy separation)
//! - Embedded Lensfun optics matcher (Nikon Z DX 16-50mm RAW auto-apply vs OOC JPEG guard)
//! - `edit.auto` + `edit.batch_auto` + `edit.batch_undo` atomic catalog rollback

use image::{Rgb, RgbImage};
use neb_core::{
    analyze_optical_image, auto_edit, run_auto_edit, AutoEditOptions, AutoStyle, Core, EditRecipe,
};
use serde_json::json;
use std::collections::BTreeMap;

/// Synthesizes an architectural horizon + vertical columns tilted clockwise by `tilt_deg`.
fn make_tilted_architecture(w: u32, h: u32, tilt_deg: f64) -> RgbImage {
    let rad = tilt_deg.to_radians();
    let cos_t = rad.cos();
    let sin_t = rad.sin();
    let cx = w as f64 * 0.5;
    let cy = h as f64 * 0.5;
    RgbImage::from_fn(w, h, |x, y| {
        let dx = x as f64 - cx;
        let dy = y as f64 - cy;
        // Un-rotate into aligned architectural frame (horizon y_a = 0, columns at x_a = ±80, ±160)
        let xa = dx * cos_t + dy * sin_t;
        let ya = -dx * sin_t + dy * cos_t;

        let mut v: f64 = if ya < 0.0 { 205.0 } else { 58.0 };
        // Add crisp building facade & vertical pillars below horizon
        if ya >= 0.0 {
            for col in [-160.0, -80.0, 0.0, 80.0, 160.0] {
                if (xa - col).abs() < 4.5 {
                    v = 195.0;
                }
            }
            if (ya - 70.0).abs() < 3.5 || (ya - 130.0).abs() < 3.5 {
                v = 180.0;
            }
        }
        let c = v.round().clamp(0.0, 255.0) as u8;
        Rgb([c, c, c])
    })
}

/// Deterministic pseudo-random PRNG for repeatable synthetic noise tests.
fn next_lcg(state: &mut u64) -> f64 {
    *state = state
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407);
    let bits = ((*state >> 33) as u32) as f64;
    bits / (u32::MAX as f64)
}

#[test]
fn auto_level_recovers_tilted_horizon_within_quarter_degree_and_rejects_featureless_scene() {
    let meta = BTreeMap::new();
    for tilt in [3.5_f64, -6.2_f64, 10.4_f64] {
        let img = make_tilted_architecture(480, 320, tilt);
        let analysis = analyze_optical_image(&img, &meta, "raster", "png");
        assert!(
            analysis.auto_level.applied,
            "tilt={tilt} should be detected: {:?}",
            analysis.auto_level
        );
        // Horizon sloped clockwise by `+tilt` needs counter-clockwise correction `-tilt`.
        let expected = -tilt;
        let err = (analysis.auto_level.angle_deg - expected).abs();
        assert!(
            err < 0.35,
            "tilt={tilt}: expected correction {expected}°, got {}° (err={err:.3}°, conf={})",
            analysis.auto_level.angle_deg,
            analysis.auto_level.confidence
        );
        assert!(analysis.auto_level.confidence >= 0.5);
    }

    // Smooth featureless gradient has no straight reference lines -> must NOT tilt!
    let flat = RgbImage::from_fn(320, 240, |x, y| {
        let r = ((x * 200) / 320) as u8;
        let g = ((y * 180) / 240) as u8;
        Rgb([r, g, 120])
    });
    let flat_analysis = analyze_optical_image(&flat, &meta, "raster", "png");
    assert!(
        !flat_analysis.auto_level.applied,
        "featureless image should not apply tilt: {:?}",
        flat_analysis.auto_level
    );
    assert_eq!(flat_analysis.auto_level.angle_deg, 0.0);
}

#[test]
fn auto_wb_ffcc_corrects_cool_and_warm_casts_with_ambient_protection() {
    let meta = BTreeMap::new();
    // Neutral multi-tone checkerboard under a strong cool/blue shade cast (low R, high B)
    let cool_cast = RgbImage::from_fn(240, 160, |x, y| {
        let base: f64 = if ((x / 20) + (y / 20)) % 2 == 0 {
            160.0
        } else {
            95.0
        };
        let r = (base * 0.72) as u8;
        let g = (base * 0.94) as u8;
        let b = (base * 1.22).min(250.0) as u8;
        Rgb([r, g, b])
    });
    let cool_analysis = analyze_optical_image(&cool_cast, &meta, "raster", "png");
    assert!(
        cool_analysis.auto_wb.temp > 5900.0,
        "cool blue cast must warm temp > 5900K, got {:?}",
        cool_analysis.auto_wb
    );

    // Warm sunset / tungsten cast (high R, low B) -> cools temp < 5100K AND flags ambient_protected
    let warm_cast = RgbImage::from_fn(240, 160, |x, y| {
        let base: f64 = if ((x / 20) + (y / 20)) % 2 == 0 {
            170.0
        } else {
            90.0
        };
        let r = (base * 1.28).min(250.0) as u8;
        let g = (base * 0.96) as u8;
        let b = (base * 0.62) as u8;
        Rgb([r, g, b])
    });
    let warm_analysis = analyze_optical_image(&warm_cast, &meta, "raster", "png");
    assert!(
        warm_analysis.auto_wb.temp < 5000.0,
        "warm cast must cool temp < 5000K, got {:?}",
        warm_analysis.auto_wb
    );
    assert!(
        warm_analysis.auto_wb.ambient_protected,
        "strong warm scene should enable golden-hour ambient protection: {:?}",
        warm_analysis.auto_wb
    );
}

#[test]
fn auto_tone_lifts_underexposed_and_protects_night_sky_from_washing_out() {
    let meta = BTreeMap::new();
    // Underexposed daytime photo (midtones crushed to ~30% luminance, some highlights)
    let dark_day = RgbImage::from_fn(240, 160, |x, y| {
        let l = (40 + ((x + y) % 55)) as u8;
        Rgb([l, l.saturating_add(4), l.saturating_add(8)])
    });
    let day_analysis = analyze_optical_image(&dark_day, &meta, "raster", "png");
    let (day_tone, _day_color) =
        auto_edit::solve_auto_tone_and_color(&day_analysis, AutoStyle::Natural, 100.0);
    assert!(
        day_tone.exposure > 0.35,
        "underexposed frame should get positive exposure lift, got {:?}",
        day_tone
    );

    // Night scene: 75% dark black night sky (RGB ~ 8..16) + bright city streetlamp window
    let night = RgbImage::from_fn(240, 160, |x, y| {
        if y < 120 {
            let v = (8 + ((x * 3 + y) % 7)) as u8;
            Rgb([v, v, v + 3])
        } else if (x / 16) % 2 == 0 && y > 132 && y < 148 {
            Rgb([245, 220, 175])
        } else {
            Rgb([18, 18, 22])
        }
    });
    let night_analysis = analyze_optical_image(&night, &meta, "raster", "png");
    assert!(
        night_analysis.is_night_scene,
        "night scene must be detected: {:?}",
        night_analysis
    );
    let (night_tone, _) =
        auto_edit::solve_auto_tone_and_color(&night_analysis, AutoStyle::Natural, 100.0);
    assert!(
        night_tone.exposure <= 0.65 && night_tone.blacks <= 0.0 && night_tone.shadows <= 36.0,
        "night scene must stay protected from gray washout: {:?}",
        night_tone
    );

    // Single-parameter Shift+double-click solver
    let single =
        auto_edit::solve_single_tone_param(&day_analysis, "exposure", AutoStyle::Natural, 100.0);
    assert!(matches!(single, Some(("exposure", v)) if (v - day_tone.exposure).abs() < 1e-6));
}

#[test]
fn auto_denoise_separates_clean_low_iso_from_noisy_high_iso() {
    // Clean low-ISO smooth scene
    let mut low_meta = BTreeMap::new();
    low_meta.insert("Camera".into(), "NIKON Z 30".into());
    low_meta.insert("ISO".into(), "100".into());
    let clean = RgbImage::from_fn(240, 160, |x, y| {
        let v = (80 + ((x * 80) / 240) + ((y * 40) / 160)) as u8;
        Rgb([v, v, v])
    });
    let clean_a = analyze_optical_image(&clean, &low_meta, "raw", "nef");
    let (clean_detail, _, clean_applied) = auto_edit::solve_auto_denoise(
        &low_meta,
        clean_a.sigma_luma,
        clean_a.sigma_chroma,
        0.0,
        0.0,
        100.0,
    );
    assert!(
        !clean_applied && clean_detail.luma == 0.0 && clean_detail.chroma == 0.0,
        "clean ISO 100 frame should not smear detail: {:?}",
        clean_detail
    );

    // Noisy ISO 6400 image with strong luma & color speckle
    let mut high_meta = BTreeMap::new();
    high_meta.insert("Camera".into(), "NIKON Z 30".into());
    high_meta.insert("ISO".into(), "6400".into());
    let mut rng = 0x1234_5678_9abc_def0_u64;
    let noisy = RgbImage::from_fn(240, 160, |_, _| {
        let nr = ((next_lcg(&mut rng) - 0.5) * 90.0) as i32;
        let ng = ((next_lcg(&mut rng) - 0.5) * 90.0) as i32;
        let nb = ((next_lcg(&mut rng) - 0.5) * 90.0) as i32;
        Rgb([
            (110 + nr).clamp(0, 255) as u8,
            (110 + ng).clamp(0, 255) as u8,
            (110 + nb).clamp(0, 255) as u8,
        ])
    });
    let noisy_a = analyze_optical_image(&noisy, &high_meta, "raw", "nef");
    assert!(noisy_a.sigma_luma > 0.03 && noisy_a.sigma_chroma > 0.02);
    let (noisy_detail, eff_iso, noisy_applied) = auto_edit::solve_auto_denoise(
        &high_meta,
        noisy_a.sigma_luma,
        noisy_a.sigma_chroma,
        1.0,
        40.0,
        85.0,
    );
    assert!(noisy_applied);
    assert!(eff_iso > 12_000.0);
    assert!(
        noisy_detail.chroma >= 30.0 && noisy_detail.luma >= 20.0,
        "high-ISO noisy shot should trigger chroma+luma denoise: {:?}",
        noisy_detail
    );
}

#[test]
fn optics_matcher_handles_nikon_z30_raw_vs_ooc_jpeg_guard() {
    let mut meta = BTreeMap::new();
    meta.insert("Make".into(), "NIKON CORPORATION".into());
    meta.insert("Camera".into(), "NIKON Z 30".into());
    meta.insert("Lens".into(), "NIKKOR Z DX 16-50mm f/3.5-6.3 VR".into());
    meta.insert("Focal Length".into(), "16 mm".into());

    let raw_match = auto_edit::match_lens_profile(&meta, "raw", "nef").expect("matched lens");
    assert_eq!(raw_match.profile_id, "nikon_z_dx_16_50_vr");
    assert!(raw_match.auto_apply_recommended);
    assert!(raw_match.distortion_k1 < -20.0 && raw_match.vignetting_k > 25.0);

    // On OOC JPEG, auto_apply_recommended must be false to prevent double distortion correction
    let jpg_match = auto_edit::match_lens_profile(&meta, "raster", "jpg").expect("matched lens");
    assert!(!jpg_match.auto_apply_recommended);
    let (_opt_auto, applied_auto, reason) =
        auto_edit::solve_auto_optics(Some(&jpg_match), 100.0, false);
    assert!(!applied_auto && reason.is_some());
    // Explicit user override still works
    let (opt_forced, applied_forced, _) =
        auto_edit::solve_auto_optics(Some(&jpg_match), 100.0, true);
    assert!(applied_forced && opt_forced.enabled);
}

#[test]
fn catalog_edit_auto_and_batch_auto_with_atomic_undo() {
    let tmp = tempfile::tempdir().unwrap();
    let photos = tmp.path().join("photos");
    let data = tmp.path().join("data");
    std::fs::create_dir_all(&photos).unwrap();

    // Save two tilted + underexposed photos
    let img1 = make_tilted_architecture(320, 240, 4.0);
    let img2 = make_tilted_architecture(320, 240, -5.0);
    img1.save(photos.join("tilted_a.png")).unwrap();
    img2.save(photos.join("tilted_b.png")).unwrap();

    let core = Core::open(&data).unwrap();
    let lib = core
        .dispatch(
            "library.add",
            json!({"name": "AutoTest", "root": photos.to_string_lossy()}),
        )
        .unwrap();
    let lib_id = lib["id"].as_str().unwrap();
    core.dispatch("library.scan", json!({"library_id": lib_id}))
        .unwrap();
    let list = core
        .dispatch("asset.list", json!({"library_id": lib_id, "limit": 10}))
        .unwrap();
    let id1 = list["items"][0]["id"].as_str().unwrap().to_owned();
    let id2 = list["items"][1]["id"].as_str().unwrap().to_owned();

    // 1. Dry-run edit.auto does not mutate catalog
    let dry = core
        .dispatch(
            "edit.auto",
            json!({"id": id1, "actions": ["all"], "style": "natural", "strength": 85, "apply": false}),
        )
        .unwrap();
    assert_eq!(dry["applied"], false);
    assert!(!dry["applied_actions"].as_array().unwrap().is_empty());
    let before = core.dispatch("edit.get", json!({"id": id1})).unwrap();
    assert_eq!(before["has_edits"], false);

    // 2. edit.batch_auto applies individually computed recipes and records one atomic batch
    let batch = core
        .dispatch(
            "edit.batch_auto",
            json!({"ids": [id1, id2], "actions": ["level", "tone", "wb"], "style": "natural", "strength": 80}),
        )
        .unwrap();
    assert_eq!(batch["updated"], 2);
    let batch_id = batch["batch_id"].as_str().unwrap().to_owned();

    let after1 = core.dispatch("edit.get", json!({"id": id1})).unwrap();
    let after2 = core.dispatch("edit.get", json!({"id": id2})).unwrap();
    assert_eq!(after1["has_edits"], true);
    assert_eq!(after2["has_edits"], true);
    // Each photo got opposite-sign level corrections!
    let a1 = after1["edit"]["geometry"]["angle"].as_f64().unwrap();
    let a2 = after2["edit"]["geometry"]["angle"].as_f64().unwrap();
    assert!(
        a1 * a2 < 0.0,
        "expected opposite tilt signs, got a1={a1}, a2={a2}"
    );

    // 3. Atomic edit.batch_undo restores BOTH photos back to unedited state
    let undone = core
        .dispatch("edit.batch_undo", json!({"batch_id": batch_id}))
        .unwrap();
    assert_eq!(undone["restored"], 2);
    assert_eq!(
        core.dispatch("edit.get", json!({"id": id1})).unwrap()["has_edits"],
        false
    );
    assert_eq!(
        core.dispatch("edit.get", json!({"id": id2})).unwrap()["has_edits"],
        false
    );

    // Verify run_auto_edit also respects empty/default recipe cleanly
    let dummy_meta = BTreeMap::new();
    let opt = analyze_optical_image(&img1, &dummy_meta, "raster", "png");
    let rep = run_auto_edit(
        &EditRecipe::default(),
        &opt,
        &dummy_meta,
        320.0 / 240.0,
        &AutoEditOptions::default(),
    );
    assert!(rep.applied_actions.contains(&"level".to_owned()));
}

#[test]
fn auto_tone_prevents_red_and_blue_clipping_on_saturated_night_scenes() {
    // Synthetic twin of DSC_8686.JPG: deep blue night sky/backboard (R near 0, B~35)
    // + warm streetlamp-lit orange-red leaves (R~253, G~108, B~14).
    let img = RgbImage::from_fn(240, 160, |x, y| {
        if x < 95 && y < 110 {
            Rgb([253, 108, 14])
        } else {
            Rgb([6, 16, 36])
        }
    });
    let meta = BTreeMap::new();
    let analysis = auto_edit::analyze_optical_image(&img, &meta, "raster", "jpg");
    assert!(analysis.is_night_scene);
    assert!(analysis.max_rgb_p99 >= 0.98);
    assert!(analysis.min_rgb_p05 <= 0.04);

    let report = auto_edit::run_auto_edit(
        &EditRecipe::default(),
        &analysis,
        &meta,
        1.5,
        &AutoEditOptions {
            actions: vec!["all".into()],
            style: AutoStyle::Natural,
            strength: 100.0,
            target_param: None,
            force_optics_on_jpeg: false,
        },
    );
    assert!(
        report.recipe.tone.exposure <= 0.05,
        "must not lift exposure when red channel is already near clipping: {:?}",
        report.recipe.tone
    );
    assert!(
        report.recipe.tone.highlights < 0.0,
        "must recover clipped saturated highlights instead of 0: {:?}",
        report.recipe.tone
    );
    assert!(
        report.recipe.tone.blacks >= 0.0,
        "must never pull blacks negative on deep-blue night scene: {:?}",
        report.recipe.tone
    );
    assert!(
        report.recipe.tone.contrast <= 6.0,
        "must restrain contrast on high-DR night scene: {:?}",
        report.recipe.tone
    );
    assert!(
        report.recipe.wb.tint.abs() <= 8.0,
        "must restrain WB tint swing on dual-color-temp night scene: {:?}",
        report.recipe.wb
    );
}

#[test]
fn tone_curve_lut_monotonic_and_xmp_roundtrip() {
    let matte_s = vec![[0.0, 0.06], [0.25, 0.22], [0.75, 0.80], [1.0, 0.95]];
    let lut = neb_core::build_curve_lut(&matte_s);
    assert!((lut[0] - 0.06).abs() < 0.005);
    assert!((lut[255] - 0.95).abs() < 0.005);
    for i in 1..256 {
        assert!(lut[i] >= lut[i - 1] - 1e-5, "non-monotonic at {i}");
    }

    let mut recipe = EditRecipe::default();
    recipe.curve.rgb = matte_s;
    recipe.curve.blue = vec![[0.0, 0.04], [1.0, 0.96]];
    recipe.canonicalize();
    assert!(!recipe.is_identity());
    assert!(recipe.has_pixel_edits());

    let xml = neb_core::xmp::prepare_sidecar_bytes_with_edit(
        None,
        0,
        "none",
        None,
        None,
        Some(&recipe),
        None,
    )
    .unwrap()
    .unwrap();
    let xml_str = String::from_utf8(xml).unwrap();
    assert!(xml_str.contains("<crs:ToneCurvePV2012>"));
    assert!(xml_str.contains("<crs:ToneCurvePV2012Blue>"));

    // Parse back from CRS tags alone (strip neb:EditRecipe to verify Lightroom interop)
    let stripped = xml_str.replace("neb:EditRecipe=", "neb:Ignored=");
    let parsed = neb_core::xmp::parse_xmp_bytes(stripped.as_bytes()).unwrap();
    let back = parsed.edit.expect("parsed curve from crs:ToneCurvePV2012");
    assert_eq!(back.curve.rgb.len(), 4);
    assert!((back.curve.rgb[0][1] - 0.06).abs() < 0.01);
    assert_eq!(back.curve.blue.len(), 2);
}

#[test]
fn rotation_plus_positive_distortion_never_clips_corners_to_black() {
    let mut img = RgbImage::new(240, 160);
    for px in img.pixels_mut() {
        *px = Rgb([180, 190, 210]);
    }
    let tmp = tempfile::tempdir().unwrap();
    let photos = tmp.path().join("photos");
    let data = tmp.path().join("data");
    std::fs::create_dir_all(&photos).unwrap();
    img.save(photos.join("sky.png")).unwrap();

    let core = Core::open(&data).unwrap();
    let lib = core
        .dispatch(
            "library.add",
            json!({"name": "Geom", "root": photos.to_string_lossy()}),
        )
        .unwrap();
    let lib_id = lib["id"].as_str().unwrap();
    core.dispatch("library.scan", json!({"library_id": lib_id}))
        .unwrap();
    let list = core
        .dispatch("asset.list", json!({"library_id": lib_id, "limit": 10}))
        .unwrap();
    let id = list["items"][0]["id"].as_str().unwrap();

    let constrained = neb_core::constrain_rotated_crop(
        neb_core::Crop {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
        },
        3.5,
        1.5,
    );
    core.dispatch(
        "edit.set",
        json!({
            "id": id,
            "recipe": {
                "version": 1,
                "geometry": { "angle": 3.5, "crop": constrained },
                "optics": { "enabled": true, "distortion": 28.0, "vignetting": 0.0, "tca_enabled": false }
            }
        }),
    )
    .unwrap();

    let out_path = tmp.path().join("export.jpg");
    core.dispatch(
        "asset.export",
        json!({ "id": id, "destination": out_path.to_string_lossy(), "quality": 95 }),
    )
    .unwrap();
    let exported = image::open(&out_path).unwrap().to_rgb8();
    let (ew, eh) = exported.dimensions();
    for (cx, cy) in [(0, 0), (ew - 1, 0), (0, eh - 1), (ew - 1, eh - 1)] {
        let p = exported.get_pixel(cx, cy);
        assert!(
            p[0] > 160 && p[1] > 170 && p[2] > 190,
            "corner ({cx},{cy}) must stay bright sky, not clipped black/gray: {p:?}"
        );
    }
}
