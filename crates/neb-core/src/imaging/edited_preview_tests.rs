use super::*;
use image::{GrayImage, ImageBuffer, Luma, Rgba, RgbaImage};

#[test]
fn borrowed_histograms_preserve_sampling_and_native_pixel_conversion() {
    let (w, h) = (2051, 7);
    let images = [
        DynamicImage::ImageLuma8(GrayImage::from_fn(w, h, |x, y| Luma([(x + y) as u8]))),
        DynamicImage::ImageRgba8(RgbaImage::from_fn(w, h, |x, y| {
            Rgba([x as u8, y as u8, (x + y) as u8, (x * y) as u8])
        })),
        DynamicImage::ImageRgb16(ImageBuffer::from_fn(w, h, |x, y| {
            Rgb([(x * 31) as u16, (y * 8_000) as u16, (x + y) as u16])
        })),
        DynamicImage::ImageRgba32F(ImageBuffer::from_fn(w, h, |x, y| {
            Rgba([x as f32 / w as f32, y as f32 / h as f32, 0.33, 0.5])
        })),
    ];
    for image in images {
        let expected = histogram_image(&DynamicImage::ImageRgb8(image.to_rgb8()), "test").unwrap();
        let actual = histogram_image(&image, "test").unwrap();
        assert_eq!(actual["pixels"], 1026 * 4);
        assert_eq!(actual, expected, "{:?}", image.color());
    }
}

fn camera_base() -> PreviewImage {
    let rgb = RgbImage::from_pixel(180, 240, Rgb([60, 70, 80]));
    PreviewImage {
        jpeg: encode_srgb_jpeg(&rgb, 90).unwrap(),
        width: 180,
        height: 240,
        source: "remote_embedded_jpeg".into(),
        coordinate_mapping: Some(json!({
            "orientation": 6, "full_width": 180, "full_height": 240,
            "crop": {"x":0.0, "y":0.0, "width":1.0, "height":1.0}
        })),
        extras: serde_json::from_value(json!({
            "inspection": {"width": 3000, "height": 4000, "metadata":{"Make":"Synthetic"}},
            "histogram": {"pixels": 43200, "source": "remote_embedded_jpeg"}
        }))
        .unwrap(),
    }
}

#[test]
fn editing_a_legacy_range_base_repairs_dimensions_and_discards_the_original_histogram() {
    let base = camera_base();
    let mut recipe = EditRecipe::default();
    recipe.geometry.rotate_90 = 90;
    recipe.geometry.crop = Some(Crop {
        x: 0.25,
        y: 0.0,
        width: 0.5,
        height: 1.0,
    });
    recipe.tone.exposure = 1.0;
    let image = base.with_edit(&recipe, PreviewTier::T256).unwrap();
    assert_eq!((image.width, image.height), (120, 180));
    let mapping = image.coordinate_mapping.as_ref().unwrap();
    assert_eq!(mapping["orientation"], 6);
    assert_eq!(mapping["full_width"], 3000);
    assert_eq!(mapping["full_height"], 4000);
    assert_eq!(mapping["crop"], json!(recipe.geometry.crop));
    assert_eq!(image.source, base.source);
    assert_eq!(image.extras["inspection"], base.extras["inspection"]);
    assert!(!image.extras.contains_key("histogram"));
    assert!(base.extras.contains_key("histogram"));
    let histogram = histogram_from_jpeg(&image.jpeg, &image.source).unwrap();
    assert_eq!(histogram["pixels"], 120 * 180);
    assert_eq!(
        PreviewImage::from_envelope(&image.to_envelope()).unwrap(),
        image
    );
}

#[test]
fn invalid_recipe_jpeg_or_already_cropped_base_is_never_returned_as_an_edit() {
    let mut recipe = EditRecipe::default();
    recipe.tone.exposure = 1.0;
    let base = camera_base();
    let edited = |base: &PreviewImage| base.with_edit(&recipe, PreviewTier::T256);
    for (name, value) in [
        ("orientation", json!(0)),
        ("full_height", json!(0)),
        ("full_width", json!(-1)),
        ("crop", json!({"x":0.0,"y":0.0,"width":0.5,"height":1.0})),
    ] {
        let mut bad = base.clone();
        bad.coordinate_mapping.as_mut().unwrap()[name] = value;
        assert!(edited(&bad).is_err(), "{name}");
    }
    let mut bad = base.clone();
    bad.jpeg.truncate(4);
    assert!(edited(&bad).is_err());
    recipe.version += 1;
    assert!(base.with_edit(&recipe, PreviewTier::P2560).is_err());
}
