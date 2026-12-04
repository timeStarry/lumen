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
