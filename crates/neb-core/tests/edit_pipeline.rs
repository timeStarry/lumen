use neb_core::Core;
use serde_json::json;
use std::fs;

fn make_test_png(path: &std::path::Path, w: u32, h: u32, rgb: [u8; 3]) {
    let img = image::RgbImage::from_pixel(w, h, image::Rgb(rgb));
    img.save(path).unwrap();
}

#[test]
fn edit_commands_snapshots_presets_batch_undo_and_export_work_end_to_end() {
    let temp = tempfile::tempdir().unwrap();
    let photos = temp.path().join("photos");
    let exports = temp.path().join("exports");
    fs::create_dir_all(&photos).unwrap();
    fs::create_dir_all(&exports).unwrap();

    let p1 = photos.join("a.png");
    let p2 = photos.join("b.png");
    make_test_png(&p1, 120, 80, [100, 100, 100]);
    make_test_png(&p2, 120, 80, [80, 90, 100]);
    let orig_p1_bytes = fs::read(&p1).unwrap();

    let core = Core::open(temp.path().join("catalog")).unwrap();
    let lib = core.add_library("Test", &photos).unwrap();
    core.scan(&lib.id).unwrap();
    let list = core
        .dispatch("asset.list", json!({"library_id": lib.id}))
        .unwrap();
    let items = list["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    let id1 = items[0]["id"].as_str().unwrap().to_owned();
    let id2 = items[1]["id"].as_str().unwrap().to_owned();

    // 1. Patch edit & verify edit.get + legacy crop sync
    let updated = core
        .dispatch(
            "edit.set",
            json!({
                "id": id1,
                "patch": {
                    "tone": { "exposure": 1.0, "contrast": 15.0 },
                    "geometry": { "crop": { "x": 0.1, "y": 0.1, "width": 0.5, "height": 0.5 }, "rotate_90": 90 }
                }
            }),
        )
        .unwrap();
    assert_eq!(updated["has_edits"], true);
    assert!((updated["crop"]["width"].as_f64().unwrap() - 0.5).abs() < 1e-6);
    assert!((updated["edit"]["tone"]["exposure"].as_f64().unwrap() - 1.0).abs() < 1e-6);
    assert_eq!(updated["edit"]["geometry"]["rotate_90"], 90);

    // 2. Snapshot create, modify, restore
    let snap = core
        .dispatch(
            "edit.snapshot.create",
            json!({"asset_id": id1, "name": "初版调色", "source": "user"}),
        )
        .unwrap();
    let snap_id = snap["id"].as_str().unwrap().to_owned();
    core.dispatch(
        "edit.set",
        json!({"id": id1, "patch": {"tone": {"exposure": -1.5}}}),
    )
    .unwrap();
    let restored = core
        .dispatch("edit.snapshot.restore", json!({"id": snap_id}))
        .unwrap();
    assert!((restored["edit"]["tone"]["exposure"].as_f64().unwrap() - 1.0).abs() < 1e-6);

    // 3. Export edited photo and confirm dimensions (120x80 rot 90 -> 80x120 -> 0.5x0.5 -> 40x60) & brighter pixels
    let out_jpg = exports.join("edited.jpg");
    let exp = core
        .dispatch(
            "asset.export",
            json!({"id": id1, "destination": out_jpg, "quality": 95}),
        )
        .unwrap();
    assert_eq!(exp["width"], 40);
    assert_eq!(exp["height"], 60);
    let decoded = image::open(&out_jpg).unwrap().to_rgb8();
    let center = decoded.get_pixel(20, 30);
    assert!(
        center[0] > 130,
        "expected brighter exported pixel, got {:?}",
        center
    );
    // Original file is strictly untouched!
    assert_eq!(fs::read(&p1).unwrap(), orig_p1_bytes);

    // 4. Analyze returns structured metrics
    let analysis = core.dispatch("edit.analyze", json!({"id": id1})).unwrap();
    assert!(analysis["analysis"]["mean_luma"].as_f64().unwrap() > 0.4);

    // 5. Preset save/list/delete
    let preset = core
        .dispatch(
            "edit.preset.save",
            json!({
                "name": "暖调胶片",
                "category": "人像",
                "recipe": { "tone": { "exposure": 0.4 }, "color": { "vibrance": 20.0 } },
                "sections": ["tone", "color"]
            }),
        )
        .unwrap();
    let preset_id = preset["id"].as_str().unwrap().to_owned();
    let presets = core.dispatch("edit.preset.list", json!({})).unwrap();
    assert_eq!(presets.as_array().unwrap().len(), 1);
    core.dispatch("edit.preset.delete", json!({"id": preset_id}))
        .unwrap();

    // 6. Batch apply + atomic batch undo
    let batch = core
        .dispatch(
            "edit.batch_apply",
            json!({
                "ids": [id1, id2],
                "patch": { "color": { "saturation": 35.0 } },
                "label": "批量加饱和",
                "source": "ai"
            }),
        )
        .unwrap();
    let batch_id = batch["batch_id"].as_str().unwrap().to_owned();
    assert_eq!(batch["updated"], 2);
    assert_eq!(
        core.asset(&id2).unwrap().edit.unwrap().color.saturation,
        35.0
    );

    let undo = core
        .dispatch("edit.batch_undo", json!({"batch_id": batch_id}))
        .unwrap();
    assert_eq!(undo["restored"], 2);
    assert!(core.asset(&id2).unwrap().edit.is_none());
    assert!((core.asset(&id1).unwrap().edit.unwrap().tone.exposure - 1.0).abs() < 1e-6);

    // 7. Partial section reset keeps other sections intact
    let after_partial = core
        .dispatch("edit.reset", json!({"id": id1, "sections": ["geometry"]}))
        .unwrap();
    assert!(after_partial["crop"].is_null());
    assert!((after_partial["edit"]["tone"]["exposure"].as_f64().unwrap() - 1.0).abs() < 1e-6);
}

#[test]
fn hsl_color_mixer_targets_specific_hues_and_preserves_neutral_snow() {
    use neb_core::{EditRecipe, KnownGamut};

    // 3 vertical bands: left = red berry, middle = yellow leaf, right = neutral white snow
    let mut src = image::RgbImage::new(90, 30);
    for y in 0..30 {
        for x in 0..90 {
            let px = if x < 30 {
                image::Rgb([180, 45, 45])
            } else if x < 60 {
                image::Rgb([195, 185, 45])
            } else {
                image::Rgb([220, 220, 220])
            };
            src.put_pixel(x, y, px);
        }
    }

    let mut recipe = EditRecipe::default();
    recipe.hsl.red.l = 60.0; // make red berries brighter & more translucent
    recipe.hsl.red.s = 35.0;
    recipe.hsl.yellow.h = -70.0; // shift yellow leaves warmer (toward orange/red)
    recipe.canonicalize();
    recipe.validate().unwrap();

    let out = neb_core::pipeline::apply_edit_recipe_with_ai(
        &src,
        &recipe,
        KnownGamut::Srgb,
        KnownGamut::Srgb,
        None,
    );

    // Red band got significantly brighter in true linear Rec.709 luminance (monotonic even with +S +L on saturated red!)
    let srgb_to_lin = |c: u8| -> f64 {
        let v = f64::from(c) / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    let lin_luma = |rgb: [u8; 3]| -> f64 {
        0.2126 * srgb_to_lin(rgb[0]) + 0.7152 * srgb_to_lin(rgb[1]) + 0.0722 * srgb_to_lin(rgb[2])
    };
    let red_out = out.get_pixel(15, 15);
    let orig_y = lin_luma([180, 45, 45]);
    let out_y = lin_luma(red_out.0);
    assert!(
        red_out[0] > 210 && out_y > orig_y * 1.25,
        "expected monotonically brighter red berry in linear luminance (orig_y={orig_y:.4}, out_y={out_y:.4}), got {:?}",
        red_out
    );

    // Yellow band shifted warmer (higher R - G delta than original [195, 185, 45])
    let yellow_out = out.get_pixel(45, 15);
    assert!(
        i32::from(yellow_out[0]) - i32::from(yellow_out[1]) > 20,
        "expected warmer yellow leaf, got {:?}",
        yellow_out
    );

    // Neutral white snow stays completely neutral & untouched (within ±1 rounding)
    let snow_out = out.get_pixel(75, 15);
    assert!(
        (i32::from(snow_out[0]) - 220).abs() <= 1
            && (i32::from(snow_out[1]) - 220).abs() <= 1
            && (i32::from(snow_out[2]) - 220).abs() <= 1,
        "expected neutral snow untouched, got {:?}",
        snow_out
    );
}

#[test]
fn parametric_local_masks_isolate_foreground_trees_from_mist_and_sky() {
    use neb_core::{EditRecipe, KnownGamut, MaskAdjustments, MaskLayer, MaskShape};

    // Fog-tower synthetic scene (90x90):
    // Top third (y 0..30): bright soft sky (210, 215, 225)
    // Bottom-left (y 60..90, x 0..45): dark foreground trees (60, 70, 55)
    // Bottom-right (y 60..90, x 45..90): bright low mist (200, 205, 210)
    let mut src = image::RgbImage::new(90, 90);
    for y in 0..90 {
        for x in 0..90 {
            let px = if y < 30 {
                image::Rgb([210, 215, 225])
            } else if y >= 60 && x < 45 {
                image::Rgb([60, 70, 55])
            } else {
                image::Rgb([200, 205, 210])
            };
            src.put_pixel(x, y, px);
        }
    }

    // Bottom linear gradient INTERSECT dark luma range -> darkens foreground trees ONLY!
    let mut recipe = EditRecipe::default();
    recipe.masks.push(MaskLayer {
        id: "fg-trees".into(),
        name: "前景暗树".into(),
        enabled: true,
        invert: false,
        opacity: 100.0,
        shapes: vec![
            MaskShape::Linear {
                op: "add".into(),
                invert: false,
                x0: 0.5,
                y0: 0.95,
                x1: 0.5,
                y1: 0.45,
            },
            MaskShape::LumaRange {
                op: "intersect".into(),
                invert: false,
                min: 0.0,
                max: 0.45,
                feather: 0.12,
            },
        ],
        adjustments: MaskAdjustments {
            exposure: -1.5,
            ..MaskAdjustments::default()
        },
    });
    recipe.canonicalize();
    recipe.validate().unwrap();

    let out = neb_core::pipeline::apply_edit_recipe_with_ai(
        &src,
        &recipe,
        KnownGamut::Srgb,
        KnownGamut::Srgb,
        None,
    );

    let sky = out.get_pixel(45, 10);
    let mist = out.get_pixel(70, 80);
    let trees = out.get_pixel(20, 80);

    // Sky & bright mist remain untouched while dark foreground trees darken strongly
    assert!(
        (i32::from(sky[0]) - 210).abs() <= 2,
        "sky should stay untouched, got {:?}",
        sky
    );
    assert!(
        (i32::from(mist[0]) - 200).abs() <= 2,
        "bright mist should be excluded by luma_range intersect, got {:?}",
        mist
    );
    assert!(
        trees[1] < 48,
        "foreground dark trees should darken strongly, got {:?}",
        trees
    );
}

#[test]
fn heterogeneous_batch_apply_commits_per_asset_recipes_under_single_atomic_batch_id() {
    let temp = tempfile::tempdir().unwrap();
    let photos = temp.path().join("photos");
    fs::create_dir_all(&photos).unwrap();

    make_test_png(&photos.join("01.png"), 64, 48, [100, 100, 100]);
    make_test_png(&photos.join("02.png"), 64, 48, [110, 110, 110]);
    make_test_png(&photos.join("03.png"), 64, 48, [120, 120, 120]);

    let core = Core::open(temp.path().join("catalog")).unwrap();
    let lib = core.add_library("BatchItems", &photos).unwrap();
    core.scan(&lib.id).unwrap();
    let list = core
        .dispatch(
            "asset.list",
            json!({"library_id": lib.id, "sort_by": "filename", "sort_direction": "asc"}),
        )
        .unwrap();
    let arr = list["items"].as_array().unwrap();
    let id1 = arr[0]["id"].as_str().unwrap().to_owned();
    let id2 = arr[1]["id"].as_str().unwrap().to_owned();
    let id3 = arr[2]["id"].as_str().unwrap().to_owned();

    // Commit 3 completely different recipes (HSL, Masks, Tone) in ONE atomic batch!
    let batch = core
        .dispatch(
            "edit.batch_apply",
            json!({
                "items": [
                    { "id": id1, "patch": { "tone": { "exposure": 0.5 }, "hsl": { "red": { "l": 20.0 } } } },
                    { "id": id2, "patch": { "tone": { "exposure": -0.4 }, "masks": [{
                        "name": "暗角压深",
                        "shapes": [{ "kind": "radial", "cx": 0.5, "cy": 0.5, "rx": 0.35, "ry": 0.35, "feather": 50.0 }],
                        "invert": true,
                        "adjustments": { "exposure": -0.8 }
                    }] } },
                    { "id": id3, "patch": { "wb": { "mode": "custom", "temp": 4800.0, "tint": 4.0 } } }
                ],
                "label": "三张独立精修",
                "source": "ai"
            }),
        )
        .unwrap();

    let batch_id = batch["batch_id"].as_str().unwrap().to_owned();
    assert_eq!(batch["updated"], 3);
    assert_eq!(core.asset(&id1).unwrap().edit.unwrap().hsl.red.l, 20.0);
    assert_eq!(core.asset(&id2).unwrap().edit.unwrap().masks.len(), 1);
    assert_eq!(core.asset(&id3).unwrap().edit.unwrap().wb.temp, 4800.0);

    // One single batch_undo restores ALL 3 photos atomically!
    let undo = core
        .dispatch("edit.batch_undo", json!({"batch_id": batch_id}))
        .unwrap();
    assert_eq!(undo["restored"], 3);
    assert!(core.asset(&id1).unwrap().edit.is_none());
    assert!(core.asset(&id2).unwrap().edit.is_none());
    assert!(core.asset(&id3).unwrap().edit.is_none());

    // Explicit `"recipe": null` reset works in both `ids` and heterogeneous `items` modes
    core.dispatch(
        "edit.set",
        json!({"id": id1, "patch": {"tone": {"exposure": 0.7}}}),
    )
    .unwrap();
    core.dispatch(
        "edit.set",
        json!({"id": id2, "patch": {"tone": {"exposure": -0.5}}}),
    )
    .unwrap();
    let reset_items = core
        .dispatch(
            "edit.batch_apply",
            json!({
                "items": [
                    { "id": id1, "recipe": null },
                    { "id": id2, "patch": { "tone": { "exposure": 0.25 } } }
                ],
                "label": "混合重置与调整",
                "source": "ai"
            }),
        )
        .unwrap();
    assert_eq!(reset_items["updated"], 2);
    assert!(core.asset(&id1).unwrap().edit.is_none());
    assert_eq!(core.asset(&id2).unwrap().edit.unwrap().tone.exposure, 0.25);

    let reset_ids = core
        .dispatch(
            "edit.batch_apply",
            json!({"ids": [id2], "recipe": null, "label": "整组清空"}),
        )
        .unwrap();
    assert_eq!(reset_ids["updated"], 1);
    assert!(core.asset(&id2).unwrap().edit.is_none());
}

#[test]
fn ai_proxy_source_auto_aligns_ai_edit_and_ai_detail_with_sensor_raw() {
    use neb_core::{AiProxyProfile, AiProxySource};

    assert!(AiProxySource::Auto.prefers_embedded(AiProxyProfile::AiTriage));
    assert!(!AiProxySource::Auto.prefers_embedded(AiProxyProfile::AiEdit));
    assert!(!AiProxySource::Auto.prefers_embedded(AiProxyProfile::AiDetail));
    assert!(!AiProxySource::Raw.prefers_embedded(AiProxyProfile::AiTriage));
    assert!(AiProxySource::Embedded.prefers_embedded(AiProxyProfile::AiEdit));
}

#[test]
fn xmp_bidirectional_hsl_and_masks_roundtrip() {
    let temp = tempfile::tempdir().unwrap();
    let img_path = temp.path().join("berries.jpg");
    make_test_png(&img_path, 32, 32, [180, 50, 50]);

    let mut recipe = neb_core::EditRecipe::default();
    recipe.hsl.red.s = 22.0;
    recipe.hsl.red.l = 16.0;
    recipe.hsl.yellow.h = -15.0;
    recipe.masks.push(neb_core::MaskLayer {
        id: "m1".into(),
        name: "前景树".into(),
        enabled: true,
        invert: false,
        opacity: 100.0,
        shapes: vec![neb_core::MaskShape::Linear {
            op: "add".into(),
            invert: false,
            x0: 0.5,
            y0: 0.9,
            x1: 0.5,
            y1: 0.4,
        }],
        adjustments: neb_core::MaskAdjustments {
            exposure: -0.6,
            clarity: 20.0,
            ..neb_core::MaskAdjustments::default()
        },
    });
    recipe.canonicalize();

    let xmp_path = neb_core::xmp::write_sidecar_for_image_with_edit(
        &img_path,
        0,
        "none",
        None,
        None,
        Some(&recipe),
        None,
    )
    .unwrap()
    .expect("xmp written");
    let xml = fs::read_to_string(&xmp_path).unwrap();
    assert!(xml.contains("crs:SaturationAdjustmentRed=\"+22\""));
    assert!(xml.contains("crs:LuminanceAdjustmentRed=\"+16\""));
    assert!(xml.contains("crs:HueAdjustmentYellow=\"-15\""));

    let parsed = neb_core::xmp::read_sidecar_for_image(&img_path)
        .unwrap()
        .expect("xmp read");
    let back = parsed.edit.expect("edit roundtrip");
    assert_eq!(back.hsl.red.s, 22.0);
    assert_eq!(back.hsl.red.l, 16.0);
    assert_eq!(back.hsl.yellow.h, -15.0);
    assert_eq!(back.masks.len(), 1);
    assert_eq!(back.masks[0].adjustments.exposure, -0.6);
}
