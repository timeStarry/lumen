use super::*;
use crate::icc::{xyz_d65_to_rgb, KnownGamut};
use image::Rgb;

// Eight flat patches with half-stop intervals, a four-pixel sensor border and
// a letterboxed 4:3 thumbnail. A small reference tint must not affect RGB.
fn chart() -> (RawImage, RgbImage) {
    let mut thumb = RgbImage::new(96, 72);
    let width = 96 * 4 + 8;
    let height = 64 * 4 + 8;
    let mut data = vec![0; width * height];
    for x in 0..96 {
        let level = (-5.25 + (x / 12) as f32 * 0.5).exp2();
        let reference = 1.0 / (1.0 + (0.16 / level).powf(1.8));
        let code = (255.0 * linear_to_srgb(reference)).round() as u8;
        for y in 0..64 {
            thumb.put_pixel(x, y + 4, Rgb([code - 2, code, code + 2]));
            for row in (y as usize * 4 + 4)..(y as usize * 4 + 8) {
                let i = row * width + x as usize * 4 + 4;
                data[i..i + 4].fill((level * 16000.0).round() as u16 + 128);
            }
        }
    }
    let [r, g, b] = xyz_d65_to_rgb(KnownGamut::Srgb);
    let raw = RawImage {
        make: String::new(),
        model: String::new(),
        clean_make: String::new(),
        clean_model: String::new(),
        width,
        height,
        cpp: 1,
        wb_coeffs: [1.0; 4],
        whitelevels: [16128; 4],
        blacklevels: [128; 4],
        xyz_to_cam: [r, g, b, [0.0; 3]],
        cfa: rawloader::CFA::new("RGGB"),
        crops: [4; 4],
        blackareas: Vec::new(),
        orientation: rawloader::Orientation::from_u16(8),
        data: RawImageData::Integer(data),
    };
    (raw, thumb)
}

#[test]
fn metered_development_is_sensor_based_and_independent_of_render_size() {
    use super::super::develop_raw;
    let (mut raw, thumb) = chart();
    // This bright detail exists in the sensor plane only.
    if let RawImageData::Integer(data) = &mut raw.data {
        for y in 20..28 {
            let pos = y * raw.width + 20;
            data[pos..pos + 8].fill(14500);
        }
    }
    let full = develop_raw(&raw, None, Some(&thumb)).unwrap().into_rgb8();
    let preview = develop_raw(&raw, Some(192), Some(&thumb))
        .unwrap()
        .into_rgb8();
    assert_eq!(full.dimensions(), (256, 384));
    assert_eq!(preview.dimensions(), (128, 192));
    // Undo EXIF orientation 8 for comparisons in sensor coordinates.
    let full = image::imageops::rotate90(&full);
    let preview = image::imageops::rotate90(&preview);
    for (x, y, pixel) in preview.enumerate_pixels() {
        assert_eq!(pixel, full.get_pixel(2 * x, 2 * y));
    }
    for patch in 0..8 {
        let x = patch * 12 + 6;
        let rgb = full.get_pixel(x * 4, 128).0;
        assert!(range(rgb.map(f32::from)) <= 1.0);
        assert!(rgb[1].abs_diff(thumb.get_pixel(x, 36)[1]) <= 2);
    }
    assert!(full.get_pixel(20, 20)[0] > 245);
    // Unmetered decoders keep their linear sensor exposure and sRGB transfer.
    let plain = develop_raw(&raw, Some(192), None).unwrap().into_rgb8();
    let plain = image::imageops::rotate90(&plain);
    let expected = (linear_to_srgb((-1.75_f32).exp2()) * 255.0).round() as u8;
    assert!(plain.get_pixel(180, 64)[0].abs_diff(expected) <= 1);
    assert!(preview.get_pixel(180, 64)[0] > expected + 40);
}

#[test]
fn rejects_misalignment_monochrome_filters_low_key_and_clipped_references() {
    let (raw, thumb) = chart();
    let cal = Calibration::new(&raw);
    let meter = |rgb: &RgbImage| ToneCurve::meter(&raw, &cal, rgb);
    assert!(meter(&thumb).is_some());
    assert!(meter(&RgbImage::new(32, 24)).is_none());
    assert!(meter(&image::imageops::flip_horizontal(&thumb)).is_none());
    assert!(meter(&image::imageops::rotate90(&thumb)).is_none());
    let mut unaligned = thumb.clone();
    unaligned.put_pixel(1, 0, Rgb([128; 3]));
    assert!(meter(&unaligned).is_none());
    for mode in 0..4 {
        let mut modified = thumb.clone();
        for pixel in modified.pixels_mut().filter(|pixel| pixel[1] > 0) {
            let g = pixel[1];
            *pixel = match mode {
                0 => Rgb([g; 3]),
                1 => Rgb([g - 18, g, g + 18]),
                2 => Rgb([g / 4, g / 4 + 2, g / 4 + 4]),
                _ => Rgb([248, 252, 255]),
            };
        }
        assert!(meter(&modified).is_none(), "mode {mode}");
    }
}

#[test]
fn mapping_rolls_off_highlights_with_a_monotone_toe_and_preserves_hue() {
    let curve = ToneCurve::new(1.8, 0.16);
    assert_eq!(curve.apply([0.0; 3]), [0.0; 3]);
    let mut previous = 0.0;
    for i in 1..=8192 {
        let x = i as f32 / 4096.0;
        let rgb = curve.apply([x; 3]);
        assert!(rgb[0] > previous && rgb[0] < 1.0);
        assert_eq!(rgb, [rgb[0]; 3]);
        previous = rgb[0];
    }
    let src = [0.3, 0.15, 0.06];
    let mapped = curve.apply(src);
    assert!((mapped[0] / mapped[1] - 2.0).abs() < 1e-5);
}

#[test]
fn primaries_and_mixed_highlights_keep_channel_ratios_and_shadow_steps() {
    let steep = ToneCurve::new(2.6, 0.4);
    let curve = ToneCurve::new(1.8, 0.16);
    for color in [
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, 0.0, 1.0],
        [1.0, 0.2, 0.01],
        [0.4, 0.1, 1.0],
        [0.91, 0.95, 1.0],
    ] {
        let dim = steep.apply(color.map(|c| c / 2048.0));
        let code = (dim.into_iter().fold(0.0_f32, f32::max) * 4096.0).round() as usize;
        assert_ne!(super::super::srgb_encode_lut()[code], 0);
        let mut previous = 0.0;
        for i in 1..=2048 {
            let mapped = curve.apply(color.map(|c| c * i as f32 / 1024.0));
            let peak = mapped.into_iter().fold(0.0_f32, f32::max);
            assert!(peak > previous && peak <= 1.0);
            for c in 0..3 {
                assert!((mapped[c] / peak - color[c]).abs() < 1e-5);
            }
            previous = peak;
        }
    }
}
