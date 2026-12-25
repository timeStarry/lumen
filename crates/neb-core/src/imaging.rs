use std::{
    collections::BTreeMap,
    fs::File,
    io::{BufReader, BufWriter, Cursor, Read, Seek, SeekFrom, Write},
    path::Path,
};

#[cfg(test)]
mod edited_preview_tests;
mod export_folder;
mod export_sink;
mod raw_color;
mod raw_tone;
pub use export_sink::{export_original_file, export_original_from_reader, OriginalIntegrity};

use anyhow::{anyhow, bail, ensure, Context, Result};
use exif::{In, Tag};
#[cfg(test)]
use image::Rgb;
use image::{
    codecs::jpeg::JpegEncoder, metadata::Orientation, DynamicImage, ImageDecoder, ImageEncoder,
    ImageReader, RgbImage,
};
use serde_json::{json, Value};

use crate::{
    pipeline::{self, AiProxyProfile, ImageAnalysis},
    Crop, EditRecipe, PreviewImage, PreviewTier,
};

pub const MAX_FILE_BYTES: u64 = 512 * 1024 * 1024;
pub const MAX_PIXELS: u64 = 160_000_000;
const IO_BUF_CAPACITY: usize = 512 * 1024;
const IN_MEMORY_RASTER_LIMIT: u64 = 32 * 1024 * 1024;
const JPEG_PASSTHROUGH_MAX_BYTES: usize = 24 * 1024 * 1024;

#[derive(Debug)]
pub struct Inspection {
    pub width: u32,
    pub height: u32,
    pub metadata: BTreeMap<String, String>,
}

pub fn kind(extension: &str) -> Option<&'static str> {
    match extension {
        "jpg" | "jpeg" | "png" | "webp" | "gif" | "tif" | "tiff" | "bmp" | "ico" | "ppm"
        | "pgm" | "pnm" | "heic" | "heif" | "avif" => Some("raster"),
        "dng" | "cr2" | "cr3" | "nef" | "nrw" | "arw" | "srf" | "sr2" | "raf" | "orf" | "rw2"
        | "rwl" | "pef" | "srw" | "raw" | "3fr" | "fff" | "iiq" | "kdc" | "dcr" | "mos" | "mef"
        | "erf" | "x3f" => Some("raw"),
        "mp4" | "mov" | "m4v" | "webm" | "avi" | "mkv" | "mts" | "m2ts" | "3gp" => Some("video"),
        _ => None,
    }
}

fn check_file_len(path: &Path) -> Result<u64> {
    let info = path
        .metadata()
        .with_context(|| format!("E_OFFLINE: Cannot read {}", path.display()))?;
    ensure!(info.is_file(), "E_INVALID: Image is not a regular file");
    ensure!(
        info.len() <= MAX_FILE_BYTES,
        "E_LIMIT: Image exceeds the 512 MiB decode limit"
    );
    Ok(info.len())
}

fn check_file(path: &Path) -> Result<()> {
    let _ = check_file_len(path)?;
    Ok(())
}

fn oriented_dimensions(width: u32, height: u32, orientation: Orientation) -> (u32, u32) {
    match orientation {
        Orientation::Rotate90
        | Orientation::Rotate270
        | Orientation::Rotate90FlipH
        | Orientation::Rotate270FlipH => (height, width),
        _ => (width, height),
    }
}

fn check_dimensions(width: u32, height: u32) -> Result<()> {
    ensure!(
        width > 0 && height > 0 && u64::from(width) * u64::from(height) <= MAX_PIXELS,
        "E_LIMIT: Image dimensions exceed the 120 megapixel decode limit"
    );
    Ok(())
}

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|v| v.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

pub fn read_exif(path: &Path) -> BTreeMap<String, String> {
    read_parsed_exif(path)
        .map(|exif| exif_metadata(&exif))
        .unwrap_or_default()
}

fn read_parsed_exif(path: &Path) -> Option<exif::Exif> {
    let file = File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let mut reader = BufReader::with_capacity(IO_BUF_CAPACITY, file);
    if extension(path) == "nef" {
        // kamadak-exif reads a whole TIFF container into a Vec. Use the bounded
        // public-field reader for this adapter, retaining other cameras' path.
        if let Ok(Some(exif)) = crate::remote_exif::read(&mut reader, len) {
            if crate::nikon_raw::supports(&exif) {
                return Some(exif);
            }
        }
        reader.seek(SeekFrom::Start(0)).ok()?;
    }
    if let Ok(Some(merged)) = crate::cr3::merged_exif_tiff(&mut reader, len) {
        return exif::Reader::new()
            .continue_on_error(true)
            .read_raw(merged)
            .or_else(|e| e.distill_partial_result(|_| {}))
            .ok();
    }
    reader.seek(SeekFrom::Start(0)).ok()?;
    exif::Reader::new()
        .continue_on_error(true)
        .read_from_container(&mut reader)
        .or_else(|e| e.distill_partial_result(|_| {}))
        .ok()
}

fn is_file_adobe_rgb(path: &Path) -> bool {
    read_parsed_exif(path).is_some_and(|exif| crate::icc::is_adobe_rgb_exif(&exif))
}

fn is_bytes_adobe_rgb(bytes: &[u8]) -> bool {
    let mut cursor = Cursor::new(bytes);
    exif::Reader::new()
        .continue_on_error(true)
        .read_from_container(&mut cursor)
        .or_else(|e| e.distill_partial_result(|_| {}))
        .ok()
        .is_some_and(|exif| crate::icc::is_adobe_rgb_exif(&exif))
}

#[cfg(test)]
mod nikon_metadata_tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn local_and_streamed_z5ii_exif_retain_only_bounded_metadata() {
        let make = b"NIKON CORPORATION\0";
        let model = b"NIKON Z5_2\0";
        let mut bytes = b"II\x2a\x00\x08\x00\x00\x00".to_vec();
        bytes.extend(3u16.to_le_bytes());
        for (tag, kind, count, value) in [
            (271u16, 2u16, make.len() as u32, 50u32),
            (272, 2, model.len() as u32, 50 + make.len() as u32),
            (274, 3, 1, 8),
        ] {
            bytes.extend(tag.to_le_bytes());
            bytes.extend(kind.to_le_bytes());
            bytes.extend(count.to_le_bytes());
            bytes.extend(value.to_le_bytes());
        }
        bytes.extend(0u32.to_le_bytes());
        bytes.extend(make);
        bytes.extend(model);
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("sparse.nef");
        let mut file = File::create(&path).unwrap();
        file.write_all(&bytes).unwrap();
        file.set_len(256 * 1024 * 1024).unwrap();
        drop(file);
        let local = read_parsed_exif(&path).unwrap();
        bytes.resize(1024 * 1024, 0);
        let streamed = read_parsed_exif_bytes(&bytes, "nef").unwrap();
        for exif in [local, streamed] {
            assert!(crate::nikon_raw::supports(&exif));
            assert_eq!(
                exif.get_field(Tag::Orientation, In::PRIMARY)
                    .unwrap()
                    .value
                    .get_uint(0),
                Some(8)
            );
            assert!(
                exif.buf().len() < 128 * 1024,
                "must not retain the full TIFF container"
            );
        }
    }
}

fn exif_metadata(exif: &exif::Exif) -> BTreeMap<String, String> {
    let mut metadata = BTreeMap::new();
    for (tag, label) in [
        (Tag::Make, "Make"),
        (Tag::Model, "Camera"),
        (Tag::LensModel, "Lens"),
        (Tag::ExposureTime, "Exposure"),
        (Tag::FNumber, "Aperture"),
        (Tag::PhotographicSensitivity, "ISO"),
        (Tag::FocalLength, "Focal Length"),
        (Tag::FocalLengthIn35mmFilm, "Focal Length (35 mm)"),
        (Tag::DateTimeOriginal, "Captured"),
        (Tag::SubSecTimeOriginal, "Capture Subsecond"),
        (Tag::OffsetTimeOriginal, "Capture Time Zone"),
        (Tag::Orientation, "Orientation"),
        (Tag::ExposureBiasValue, "Exposure Bias"),
        (Tag::ExposureProgram, "Exposure Program"),
        (Tag::MeteringMode, "Metering"),
        (Tag::Flash, "Flash"),
        (Tag::WhiteBalance, "White Balance"),
        (Tag::ColorSpace, "Color Space"),
        (Tag::Copyright, "Copyright"),
        (Tag::Artist, "Artist"),
        (Tag::Software, "Software"),
    ] {
        if let Some(field) = exif.get_field(tag, In::PRIMARY) {
            if let Some(value) = format_exif_field(field, exif, 2048) {
                metadata.insert(label.to_owned(), value);
            }
        }
    }
    // Preserve discoverable EXIF fields alongside the common human-readable labels.
    // Do not flatten private MakerNote blobs into the catalog.
    for field in exif.fields().take(256) {
        if field.tag == Tag::MakerNote || field.tag == Tag::UserComment {
            continue;
        }
        let name = format!("EXIF {}", field.tag);
        if let Some(value) = format_exif_field(field, exif, 512) {
            metadata.entry(name).or_insert(value);
        }
    }
    metadata
}

fn format_exif_field(field: &exif::Field, exif: &exif::Exif, limit: usize) -> Option<String> {
    let value = if let exif::Value::Ascii(values) = &field.value {
        values
            .iter()
            .filter_map(|bytes| {
                let decoded = String::from_utf8_lossy(bytes);
                let text = decoded.trim_matches(|c: char| c == '\0' || c.is_whitespace());
                (!text.is_empty()).then(|| text.to_owned())
            })
            .collect::<Vec<_>>()
            .join("; ")
    } else {
        field.display_value().with_unit(exif).to_string()
    };
    (!value.trim().is_empty()).then(|| value.chars().take(limit).collect())
}

pub fn inspect(path: &Path) -> Result<Inspection> {
    let extension = extension(path);
    if kind(&extension) == Some("video") {
        return crate::video::inspect_path(path);
    }
    check_file(path)?;
    let parsed_exif = read_parsed_exif(path);
    let adobe_rgb = parsed_exif
        .as_ref()
        .is_some_and(crate::icc::is_adobe_rgb_exif);
    let mut metadata = parsed_exif.as_ref().map(exif_metadata).unwrap_or_default();
    metadata.insert("Format".into(), extension.to_ascii_uppercase());
    if adobe_rgb {
        metadata
            .entry("Color Profile".into())
            .or_insert_with(|| "Adobe RGB (1998)".into());
    }
    let (mut width, mut height, orientation) = if kind(&extension) == Some("raw") {
        let raw = match raw_header_with_exif(path, parsed_exif.as_ref()) {
            Ok(raw) => raw,
            Err(raw_error) => {
                let preview = crate::embedded_preview::read_embedded(path).with_context(|| {
                    format!("RAW metadata unavailable ({raw_error:#}); embedded preview fallback failed")
                })?;
                if preview.icc.is_some() {
                    metadata
                        .entry("Color Profile".into())
                        .or_insert_with(|| "Embedded ICC".into());
                }
                metadata.insert("Decoder".into(), "相机内嵌预览 · RAW 原始解码不可用".into());
                metadata.insert("Preview Source".into(), "embedded_jpeg".into());
                metadata.insert(
                    "Preview Dimensions".into(),
                    format!("{} × {}", preview.image.width(), preview.image.height()),
                );
                metadata.insert(
                    "Decode Status".into(),
                    format!("RAW 原始解码不可用：{raw_error:#}"),
                );
                return Ok(Inspection {
                    width: preview.image.width(),
                    height: preview.image.height(),
                    metadata,
                });
            }
        };
        metadata.insert(
            "Camera".into(),
            format!("{} {}", raw.clean_make, raw.clean_model)
                .trim()
                .to_owned(),
        );
        metadata.insert(
            "Sensor Dimensions".into(),
            format!("{} × {}", raw.width, raw.height),
        );
        metadata.insert("CFA".into(), raw.cfa.name.clone());
        metadata.insert("Decoder".into(), raw_decoder_label(path, &raw).into());
        let (width, height) = raw_dimensions(&raw)?;
        (
            width,
            height,
            Orientation::from_exif(raw.orientation.to_u16() as u8)
                .unwrap_or(Orientation::NoTransforms),
        )
    } else {
        #[cfg(target_os = "macos")]
        if matches!(extension.as_str(), "heic" | "heif" | "avif") {
            let (w, h, orient, profile) = crate::macos_imageio::inspect(path)?;
            metadata.insert("Decoder".into(), "macOS ImageIO".into());
            if let Some(profile) = profile {
                metadata.insert("Color Profile".into(), profile);
            }
            let orientation = Orientation::from_exif(orient).unwrap_or(Orientation::NoTransforms);
            let (mut width, mut height) = (w, h);
            check_dimensions(width, height)?;
            if matches!(
                orientation,
                Orientation::Rotate90
                    | Orientation::Rotate270
                    | Orientation::Rotate90FlipH
                    | Orientation::Rotate270FlipH
            ) {
                std::mem::swap(&mut width, &mut height);
            }
            return Ok(Inspection {
                width,
                height,
                metadata,
            });
        }
        let mut decoder = image_reader(path)?
            .into_decoder()
            .context("E_UNSUPPORTED_CODEC: Image header cannot be decoded")?;
        let dims = decoder.dimensions();
        let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
        if decoder.icc_profile().ok().flatten().is_some() {
            metadata
                .entry("Color Profile".into())
                .or_insert_with(|| "Embedded ICC".into());
        }
        metadata.insert(
            "Pixel Format".into(),
            format!("{:?}", decoder.original_color_type()),
        );
        (dims.0, dims.1, orientation)
    };
    check_dimensions(width, height)?;
    if matches!(
        orientation,
        Orientation::Rotate90
            | Orientation::Rotate270
            | Orientation::Rotate90FlipH
            | Orientation::Rotate270FlipH
    ) {
        std::mem::swap(&mut width, &mut height);
    }
    Ok(Inspection {
        width,
        height,
        metadata,
    })
}

fn image_limits() -> image::Limits {
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(65_536);
    limits.max_image_height = Some(65_536);
    limits.max_alloc = Some(MAX_PIXELS * 8);
    limits
}

fn image_reader(path: &Path) -> Result<ImageReader<BufReader<File>>> {
    let file = File::open(path)?;
    let buffered = BufReader::with_capacity(IO_BUF_CAPACITY, file);
    let mut reader = ImageReader::new(buffered).with_guessed_format()?;
    reader.limits(image_limits());
    Ok(reader)
}

fn image_reader_from_bytes(bytes: &[u8]) -> Result<ImageReader<Cursor<&[u8]>>> {
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    reader.limits(image_limits());
    Ok(reader)
}

// rawloader's metadata-only pass avoids allocating a full sensor plane while
// indexing, and supplies dimensions before the full decode's allocation.
fn raw_header(path: &Path) -> Result<rawloader::RawImage> {
    let exif = (extension(path) == "nef")
        .then(|| read_parsed_exif(path))
        .flatten();
    raw_header_with_exif(path, exif.as_ref())
}

fn raw_header_with_exif(path: &Path, exif: Option<&exif::Exif>) -> Result<rawloader::RawImage> {
    if extension(path) == "cr3" {
        bail!("E_UNSUPPORTED_CODEC: Canon CR3 decoding is not available in this build");
    }
    if let Some(exif) =
        exif.filter(|exif| extension(path) == "nef" && crate::nikon_raw::supports(exif))
    {
        return crate::nikon_raw::decode_path(path, exif, true).map(|(raw, _)| raw);
    }
    let mut file = File::open(path)?;
    let raw = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        rawloader::decode_dummy(&mut file)
    }))
    .map_err(|_| anyhow!("E_UNSUPPORTED_CODEC: RAW metadata decoder rejected this file"))?
    .context(
        "E_UNSUPPORTED_CODEC: RAW camera or compression is unsupported or the file is damaged",
    )?;
    check_dimensions(u32::try_from(raw.width)?, u32::try_from(raw.height)?)?;
    raw_dimensions(&raw)?;
    Ok(raw)
}

fn raw_decoder_label(path: &Path, raw: &rawloader::RawImage) -> &'static str {
    if extension(path) == "nef" && crate::nikon_raw::is_supported_model(&raw.model) {
        crate::nikon_raw::DECODER
    } else {
        "rawloader 0.37.2 · basic sensor rendering"
    }
}

fn raw_dimensions(raw: &rawloader::RawImage) -> Result<(u32, u32)> {
    let [top, right, bottom, left] = raw.crops;
    let width = raw
        .width
        .checked_sub(left)
        .and_then(|v| v.checked_sub(right))
        .filter(|v| *v > 0)
        .context("E_DECODE: Invalid RAW active area width")?;
    let height = raw
        .height
        .checked_sub(top)
        .and_then(|v| v.checked_sub(bottom))
        .filter(|v| *v > 0)
        .context("E_DECODE: Invalid RAW active area height")?;
    Ok((u32::try_from(width)?, u32::try_from(height)?))
}

pub fn render(
    path: &Path,
    crop: Option<Crop>,
    max_side: Option<u32>,
) -> Result<(DynamicImage, &'static str)> {
    let frame = render_frame(path, crop, max_side, max_side.is_some(), false)?;
    Ok((frame.image, frame.source))
}

#[derive(serde::Serialize, serde::Deserialize)]
struct CoordinateMapping {
    orientation: u8,
    full_width: u32,
    full_height: u32,
    crop: Crop,
}

struct RenderedFrame {
    image: DynamicImage,
    source: &'static str,
    coordinate_mapping: CoordinateMapping,
    /// Source ICC profile, embedded in previews and exports so a color-managed
    /// viewer shows wide-gamut photos correctly. RAW development yields sRGB.
    icc: Option<Vec<u8>>,
}

fn scaled_decode_limit(max_side: Option<u32>, crop: Option<Crop>) -> Option<u32> {
    max_side.map(|limit| {
        let fraction = crop.map(|crop| crop.width.min(crop.height)).unwrap_or(1.0);
        (f64::from(limit) / fraction.max(1e-9))
            .ceil()
            .min(f64::from(u32::MAX)) as u32
    })
}

fn should_upgrade_embedded_to_sensor(path: &Path, emb_long: u32, max_side: Option<u32>) -> bool {
    let Some(limit) = max_side else {
        return false;
    };
    if limit <= 1024 {
        return false;
    }
    let min_emb = if limit > 2560 { 2560 } else { 1280 };
    if emb_long >= min_emb {
        return false;
    }
    raw_header(path)
        .ok()
        .and_then(|raw_hdr| raw_dimensions(&raw_hdr).ok())
        .is_some_and(|(sw, sh)| sw.max(sh) > emb_long.saturating_mul(2))
}

fn render_frame(
    path: &Path,
    crop: Option<Crop>,
    max_side: Option<u32>,
    prefers_embedded: bool,
    force_raw_sensor: bool,
) -> Result<RenderedFrame> {
    let file_len = check_file_len(path)?;
    let ext = extension(path);
    if kind(&ext) == Some("raw") {
        // Keep enough full-frame pixels that a small saved crop can still fill
        // the requested preview. Exports pass None and render all sensor pixels.
        let raw_limit = scaled_decode_limit(max_side, crop);
        if force_raw_sensor {
            let (image, orientation, full_w, full_h) = render_sensor(path, raw_limit)
                .context("此 RAW 格式暂不支持传感器原始显影，请使用相机内嵌预览模式查看。")?;
            return finish_frame_with_full_dims(
                image,
                full_w,
                full_h,
                "raw_demosaic",
                orientation,
                crop,
                None,
            );
        }
        let mut embedded = if prefers_embedded && max_side.is_some() {
            let emb_limit = crop.is_none().then_some(max_side).flatten();
            crate::embedded_preview::read_embedded_for_tier(path, emb_limit, false)
                .ok()
                .and_then(|result| match result {
                    crate::embedded_preview::EmbeddedPreviewResult::Decoded(emb) => Some(emb),
                    crate::embedded_preview::EmbeddedPreviewResult::Passthrough(_) => None,
                })
        } else {
            None
        };
        // If a RAW file only embeds a tiny thumbnail (e.g. 160x120 or half-size)
        // while sensor decoding is available at much higher resolution, upgrade
        // viewer/full tiers to sensor development automatically.
        if let Some(emb) = &embedded {
            if should_upgrade_embedded_to_sensor(
                path,
                emb.full_width.max(emb.full_height),
                max_side,
            ) {
                embedded = None;
            }
        }
        if let Some(emb) = embedded {
            let icc = emb
                .icc
                .or_else(|| is_file_adobe_rgb(path).then(crate::icc::adobe_rgb_1998_icc));
            return finish_frame_with_full_dims(
                emb.image,
                emb.full_width,
                emb.full_height,
                "embedded_jpeg",
                emb.orientation,
                crop,
                icc,
            );
        }
        return match render_sensor(path, raw_limit) {
            Ok((image, orientation, full_w, full_h)) => finish_frame_with_full_dims(
                image,
                full_w,
                full_h,
                "raw_demosaic",
                orientation,
                crop,
                None,
            ),
            Err(raw_error) if max_side.is_some() => {
                let emb = crate::embedded_preview::read_embedded(path).with_context(|| {
                    format!("RAW sensor decoding unavailable ({raw_error:#}); embedded preview fallback failed")
                })?;
                let icc = emb
                    .icc
                    .or_else(|| is_file_adobe_rgb(path).then(crate::icc::adobe_rgb_1998_icc));
                finish_frame_with_full_dims(
                    emb.image,
                    emb.full_width,
                    emb.full_height,
                    "embedded_jpeg",
                    emb.orientation,
                    crop,
                    icc,
                )
            }
            Err(error) => Err(error
                .context("RAW 原始解码不可用，不能导出原始分辨率 JPEG；相机内嵌预览仅用于查看。")),
        };
    }

    #[cfg(target_os = "macos")]
    if matches!(ext.as_str(), "heic" | "heif" | "avif") {
        let decode_limit = scaled_decode_limit(max_side, crop);
        let (image, orientation, icc) = crate::macos_imageio::decode(path, decode_limit)?;
        let icc = icc.or_else(|| is_file_adobe_rgb(path).then(crate::icc::adobe_rgb_1998_icc));
        return finish_frame(image, "raster", orientation, crop, icc);
    }

    let (mut image, full_w, full_h, orientation, icc) = if file_len <= IN_MEMORY_RASTER_LIMIT {
        // Single sequential read maximizes SMB throughput and avoids a second
        // File::open when checking EXIF Adobe RGB metadata.
        let bytes = std::fs::read(path)
            .with_context(|| format!("E_OFFLINE: Cannot read {}", path.display()))?;
        let mut decoder = image_reader_from_bytes(&bytes)?
            .into_decoder()
            .context("E_UNSUPPORTED_CODEC: Image codec unavailable or invalid file")?;
        let (width, height) = decoder.dimensions();
        check_dimensions(width, height)?;
        let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
        let icc = decoder
            .icc_profile()
            .ok()
            .flatten()
            .or_else(|| is_bytes_adobe_rgb(&bytes).then(crate::icc::adobe_rgb_1998_icc));
        let image =
            DynamicImage::from_decoder(decoder).context("E_DECODE: Image decoding failed")?;
        let (full_w, full_h) = oriented_dimensions(width, height, orientation);
        (image, full_w, full_h, orientation, icc)
    } else {
        let mut decoder = image_reader(path)?
            .into_decoder()
            .context("E_UNSUPPORTED_CODEC: Image codec unavailable or invalid file")?;
        let (width, height) = decoder.dimensions();
        check_dimensions(width, height)?;
        let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
        let icc = decoder
            .icc_profile()
            .ok()
            .flatten()
            .or_else(|| is_file_adobe_rgb(path).then(crate::icc::adobe_rgb_1998_icc));
        let image =
            DynamicImage::from_decoder(decoder).context("E_DECODE: Image decoding failed")?;
        let (full_w, full_h) = oriented_dimensions(width, height, orientation);
        (image, full_w, full_h, orientation, icc)
    };

    // For uncropped previews, downsample BEFORE rotating/flipping so portrait
    // photos transform only the target preview buffer rather than the full 20+ MP frame.
    if crop.is_none() {
        if let Some(limit) = max_side {
            image = downsample(image, limit);
        }
    }
    image.apply_orientation(orientation);
    finish_frame_with_full_dims(
        image,
        full_w,
        full_h,
        "raster",
        orientation.to_exif(),
        crop,
        icc,
    )
}

fn finish_frame(
    image: DynamicImage,
    source: &'static str,
    orientation: u8,
    crop: Option<Crop>,
    icc: Option<Vec<u8>>,
) -> Result<RenderedFrame> {
    let (full_width, full_height) = (image.width(), image.height());
    finish_frame_with_full_dims(
        image,
        full_width,
        full_height,
        source,
        orientation,
        crop,
        icc,
    )
}

fn finish_frame_with_full_dims(
    mut image: DynamicImage,
    full_width: u32,
    full_height: u32,
    source: &'static str,
    orientation: u8,
    crop: Option<Crop>,
    icc: Option<Vec<u8>>,
) -> Result<RenderedFrame> {
    let mut coordinate_mapping = CoordinateMapping {
        orientation,
        full_width,
        full_height,
        crop: Crop {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
        },
    };
    if let Some(crop) = crop {
        crop.validate()?;
        let (width, height) = (image.width(), image.height());
        let x = ((crop.x * f64::from(width)).floor() as u32).min(width - 1);
        let y = ((crop.y * f64::from(height)).floor() as u32).min(height - 1);
        let right = (((crop.x + crop.width) * f64::from(width)).ceil() as u32).clamp(x + 1, width);
        let bottom =
            (((crop.y + crop.height) * f64::from(height)).ceil() as u32).clamp(y + 1, height);
        coordinate_mapping.crop = Crop {
            x: f64::from(x) / f64::from(width),
            y: f64::from(y) / f64::from(height),
            width: f64::from(right - x) / f64::from(width),
            height: f64::from(bottom - y) / f64::from(height),
        };
        image = image.crop_imm(x, y, right - x, bottom - y);
    }
    Ok(RenderedFrame {
        image,
        source,
        coordinate_mapping,
        icc,
    })
}

fn render_sensor(path: &Path, max_side: Option<u32>) -> Result<(DynamicImage, u8, u32, u32)> {
    let exif = (extension(path) == "nef")
        .then(|| read_parsed_exif(path))
        .flatten();
    let (raw, meter) = if let Some(exif) = exif
        .as_ref()
        .filter(|exif| extension(path) == "nef" && crate::nikon_raw::supports(exif))
    {
        crate::nikon_raw::decode_path(path, exif, false)?
    } else {
        raw_header_with_exif(path, exif.as_ref())?;
        let sensor = std::panic::catch_unwind(|| rawloader::decode_file(path))
            .map_err(|_| anyhow!("E_DECODE: RAW sensor decoder rejected this file"))?
            .context("E_UNSUPPORTED_CODEC: RAW decoding failed; this camera or compression may be unsupported")?;
        (sensor, None)
    };
    let (raw_w, raw_h) = raw_dimensions(&raw)?;
    let orient_enum =
        Orientation::from_exif(raw.orientation.to_u16() as u8).unwrap_or(Orientation::NoTransforms);
    let (full_w, full_h) = oriented_dimensions(raw_w, raw_h, orient_enum);
    let orientation = orient_enum.to_exif();
    Ok((
        develop_raw(&raw, max_side, meter.as_ref())?,
        orientation,
        full_w,
        full_h,
    ))
}

fn srgb_encode_lut() -> &'static [u8; 4097] {
    static LUT: std::sync::OnceLock<[u8; 4097]> = std::sync::OnceLock::new();
    LUT.get_or_init(|| {
        let mut table = [0_u8; 4097];
        for (i, slot) in table.iter_mut().enumerate() {
            let linear = (i as f32) / 4096.0;
            let encoded = if linear <= 0.0031308 {
                12.92 * linear
            } else {
                1.055 * linear.powf(1.0 / 2.4) - 0.055
            };
            *slot = (encoded * 255.0).round().clamp(0.0, 255.0) as u8;
        }
        table
    })
}

/// Shared sensor pipeline for local and streamed previews and exports. Meter
/// the uncropped sensor once so changing output size cannot change its tone.
fn develop_raw(
    raw: &rawloader::RawImage,
    max_side: Option<u32>,
    meter: Option<&RgbImage>,
) -> Result<DynamicImage> {
    let (full_width, full_height) = raw_dimensions(raw)?;
    check_dimensions(full_width, full_height)?;
    let scale = max_side
        .map(|limit| (f64::from(limit) / f64::from(full_width.max(full_height))).min(1.0))
        .unwrap_or(1.0);
    let width = (f64::from(full_width) * scale).round().max(1.0) as u32;
    let height = (f64::from(full_height) * scale).round().max(1.0) as u32;
    ensure!(
        matches!(raw.cpp, 1 | 3),
        "E_UNSUPPORTED_CODEC: RAW sensor component layout is unsupported"
    );
    ensure!(
        raw.cpp == 3 || raw.is_monochrome() || (raw.cfa.width > 0 && raw.cfa.height > 0),
        "E_UNSUPPORTED_CODEC: RAW color filter pattern is unavailable"
    );
    let sample_count = raw
        .width
        .checked_mul(raw.height)
        .and_then(|n| n.checked_mul(raw.cpp))
        .context("E_LIMIT: RAW dimensions overflow")?;
    let data_len = match &raw.data {
        rawloader::RawImageData::Integer(v) => v.len(),
        rawloader::RawImageData::Float(v) => v.len(),
    };
    ensure!(
        data_len >= sample_count,
        "E_DECODE: RAW sensor data is truncated"
    );
    let monochrome = raw.is_monochrome();
    // Validate CFA plane indices up front so the parallel pixel loop stays branch-minimal.
    if raw.cpp != 3 && !monochrome {
        for cy in 0..raw.cfa.height {
            for cx in 0..raw.cfa.width {
                ensure!(
                    raw.cfa.color_at(cy, cx) < 4,
                    "E_UNSUPPORTED_CODEC: RAW color plane is unsupported"
                );
            }
        }
    }
    let calibration = raw_color::Calibration::new(raw);
    let tone = meter.and_then(|thumb| raw_tone::ToneCurve::meter(raw, &calibration, thumb));
    let radius = if raw.cfa.width > 2 || raw.cfa.height > 2 {
        3
    } else {
        1
    };
    let [top, _, _, left] = raw.crops;
    let lut = srgb_encode_lut();
    let w_usize = width as usize;
    let h_usize = height as usize;
    let row_bytes = w_usize * 3;
    let mut buf = vec![0_u8; row_bytes * h_usize];

    let process_rows = |start_y: usize, slice: &mut [u8]| {
        let sample = |row: usize, col: usize, channel: usize| -> f32 {
            let index =
                (row * raw.width + col) * raw.cpp + if raw.cpp == 3 { channel.min(2) } else { 0 };
            let value = match &raw.data {
                rawloader::RawImageData::Integer(v) => f32::from(v[index]),
                rawloader::RawImageData::Float(v) => v[index],
            };
            calibration.sample(value, channel)
        };
        for (local_y, out_row) in slice.chunks_exact_mut(row_bytes).enumerate() {
            let y = (start_y + local_y) as u32;
            let row = ((u64::from(y) * u64::from(full_height)) / u64::from(height)) as usize + top;
            let sy_min = row.saturating_sub(radius);
            let sy_max = (row + radius).min(raw.height - 1);
            for x in 0..width {
                let col =
                    ((u64::from(x) * u64::from(full_width)) / u64::from(width)) as usize + left;
                let camera = if raw.cpp == 3 {
                    [
                        sample(row, col, 0),
                        sample(row, col, 1),
                        sample(row, col, 2),
                        0.0,
                    ]
                } else if monochrome {
                    [sample(row, col, 0); 4]
                } else {
                    let mut sum = [0.0_f32; 4];
                    let mut count = [0.0_f32; 4];
                    let sx_min = col.saturating_sub(radius);
                    let sx_max = (col + radius).min(raw.width - 1);
                    for sy in sy_min..=sy_max {
                        for sx in sx_min..=sx_max {
                            let channel = raw.cfa.color_at(sy, sx);
                            sum[channel] += sample(sy, sx, channel);
                            count[channel] += 1.0;
                        }
                    }
                    for channel in 0..4 {
                        if count[channel] > 0.0 {
                            sum[channel] /= count[channel];
                        }
                    }
                    let own = raw.cfa.color_at(row, col);
                    sum[own] = sample(row, col, own);
                    sum
                };
                let mut rgb = if monochrome {
                    [camera[0]; 3]
                } else {
                    calibration.rgb(camera)
                };
                if let Some(curve) = &tone {
                    rgb = curve.apply(rgb);
                }
                let dst = (x as usize) * 3;
                for (channel, linear) in rgb.into_iter().enumerate() {
                    let idx = (linear.clamp(0.0, 1.0) * 4096.0 + 0.5) as usize;
                    out_row[dst + channel] = lut[idx.min(4096)];
                }
            }
        }
    };

    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .min(16);
    if threads > 1 && h_usize >= 64 {
        let rows_per_chunk = h_usize.div_ceil(threads);
        let chunk_bytes = rows_per_chunk * row_bytes;
        std::thread::scope(|s| {
            for (chunk_idx, chunk) in buf.chunks_mut(chunk_bytes).enumerate() {
                let start_y = chunk_idx * rows_per_chunk;
                s.spawn(move || process_rows(start_y, chunk));
            }
        });
    } else {
        process_rows(0, &mut buf);
    }

    let output = RgbImage::from_raw(width, height, buf)
        .ok_or_else(|| anyhow!("E_DECODE: RAW output buffer size mismatch"))?;
    let mut image = DynamicImage::ImageRgb8(output);
    image.apply_orientation(
        Orientation::from_exif(raw.orientation.to_u16() as u8).unwrap_or(Orientation::NoTransforms),
    );
    Ok(image)
}

#[cfg(test)]
pub fn preview(path: &Path, crop: Option<Crop>, tier: PreviewTier) -> Result<PreviewImage> {
    preview_with_options(path, crop, tier, false)
}

fn passthrough_preview(
    jpeg: Vec<u8>,
    width: u32,
    height: u32,
    orientation: u8,
    source: &'static str,
) -> Result<PreviewImage> {
    let coordinate_mapping = CoordinateMapping {
        orientation,
        full_width: width,
        full_height: height,
        crop: Crop {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
        },
    };
    Ok(PreviewImage {
        jpeg,
        width,
        height,
        source: source.to_owned(),
        coordinate_mapping: Some(serde_json::to_value(&coordinate_mapping)?),
        extras: serde_json::Map::new(),
    })
}

pub fn preview_with_options(
    path: &Path,
    crop: Option<Crop>,
    tier: PreviewTier,
    prefer_raw: bool,
) -> Result<PreviewImage> {
    let ext = extension(path);
    if kind(&ext) == Some("video") {
        return video_preview(path, tier);
    }
    // Fast path for uncropped local JPEGs: read once sequentially into memory
    // (maximizing SMB throughput). For viewer/full tiers that don't require
    // synthesized Adobe RGB ICC injection, return the original JPEG bytes
    // directly so WebView2's hardware-accelerated SIMD decoder handles decoding
    // with zero Rust decode/downsample/re-encode overhead.
    if crop.is_none() && matches!(ext.as_str(), "jpg" | "jpeg") {
        let file_len = check_file_len(path)?;
        if file_len <= IN_MEMORY_RASTER_LIMIT {
            let bytes = std::fs::read(path)
                .with_context(|| format!("E_OFFLINE: Cannot read {}", path.display()))?;
            let inspected = {
                let mut reader =
                    ImageReader::with_format(Cursor::new(&bytes), image::ImageFormat::Jpeg);
                reader.limits(image_limits());
                match reader.into_decoder() {
                    Ok(mut decoder) => {
                        let (raw_w, raw_h) = decoder.dimensions();
                        check_dimensions(raw_w, raw_h)?;
                        let orientation =
                            decoder.orientation().unwrap_or(Orientation::NoTransforms);
                        let icc = decoder.icc_profile().ok().flatten();
                        let needs_adobe_icc = icc.is_none() && is_bytes_adobe_rgb(&bytes);
                        let (full_w, full_h) = oriented_dimensions(raw_w, raw_h, orientation);
                        if matches!(tier, PreviewTier::P2560 | PreviewTier::Full)
                            && !needs_adobe_icc
                            && bytes.len() <= JPEG_PASSTHROUGH_MAX_BYTES
                        {
                            Some(Ok((full_w, full_h, orientation.to_exif())))
                        } else {
                            let final_icc = icc
                                .or_else(|| needs_adobe_icc.then(crate::icc::adobe_rgb_1998_icc));
                            let mut image = DynamicImage::from_decoder(decoder)
                                .context("E_DECODE: Image decoding failed")?;
                            image = downsample(image, tier.pixels());
                            image.apply_orientation(orientation);
                            let frame = finish_frame_with_full_dims(
                                image,
                                full_w,
                                full_h,
                                "raster",
                                orientation.to_exif(),
                                None,
                                final_icc,
                            )?;
                            Some(Err(encode_preview_tier_owned(frame, tier)?))
                        }
                    }
                    Err(_) => None,
                }
            };
            match inspected {
                Some(Ok((full_w, full_h, orient_exif))) => {
                    return passthrough_preview(bytes, full_w, full_h, orient_exif, "raster");
                }
                Some(Err(preview)) => return Ok(preview),
                None => {}
            }
        }
    }
    // Fast path for uncropped RAW embedded previews at viewer/full tiers: when
    // the camera's embedded JPEG is self-oriented, large enough, and doesn't
    // need container-synthesized Adobe RGB ICC, return it with zero re-encoding.
    if crop.is_none()
        && !prefer_raw
        && kind(&ext) == Some("raw")
        && tier.prefers_embedded()
        && matches!(tier, PreviewTier::P2560 | PreviewTier::Full)
    {
        check_file(path)?;
        if let Ok(embedded) =
            crate::embedded_preview::read_embedded_for_tier(path, Some(tier.pixels()), true)
        {
            match embedded {
                crate::embedded_preview::EmbeddedPreviewResult::Passthrough(pass) => {
                    if !should_upgrade_embedded_to_sensor(
                        path,
                        pass.width.max(pass.height),
                        Some(tier.pixels()),
                    ) {
                        if pass.has_icc || !is_file_adobe_rgb(path) {
                            return passthrough_preview(
                                pass.jpeg,
                                pass.width,
                                pass.height,
                                pass.orientation,
                                "embedded_jpeg",
                            );
                        }
                        // Container EXIF indicates Adobe RGB without embedded ICC:
                        // decode the already-read embedded JPEG bytes in memory and
                        // attach synthesized Adobe RGB ICC without re-reading the RAW.
                        let mut reader = ImageReader::with_format(
                            Cursor::new(&pass.jpeg),
                            image::ImageFormat::Jpeg,
                        );
                        reader.limits(image_limits());
                        if let Ok(decoder) = reader.into_decoder() {
                            if let Ok(mut image) = DynamicImage::from_decoder(decoder) {
                                image = downsample(image, tier.pixels());
                                image.apply_orientation(
                                    Orientation::from_exif(pass.orientation)
                                        .unwrap_or(Orientation::NoTransforms),
                                );
                                let frame = finish_frame_with_full_dims(
                                    image,
                                    pass.width,
                                    pass.height,
                                    "embedded_jpeg",
                                    pass.orientation,
                                    None,
                                    Some(crate::icc::adobe_rgb_1998_icc()),
                                )?;
                                return encode_preview_tier_owned(frame, tier);
                            }
                        }
                    }
                }
                crate::embedded_preview::EmbeddedPreviewResult::Decoded(emb) => {
                    if !should_upgrade_embedded_to_sensor(
                        path,
                        emb.full_width.max(emb.full_height),
                        Some(tier.pixels()),
                    ) {
                        let icc = emb.icc.or_else(|| {
                            is_file_adobe_rgb(path).then(crate::icc::adobe_rgb_1998_icc)
                        });
                        let frame = finish_frame_with_full_dims(
                            emb.image,
                            emb.full_width,
                            emb.full_height,
                            "embedded_jpeg",
                            emb.orientation,
                            None,
                            icc,
                        )?;
                        return encode_preview_tier_owned(frame, tier);
                    }
                }
            }
        }
    }
    let frame = render_frame(
        path,
        crop,
        Some(tier.pixels()),
        !prefer_raw && tier.prefers_embedded(),
        prefer_raw,
    )?;
    encode_preview_tier_owned(frame, tier)
}

/// Preview entry point supporting full `EditRecipe`.
/// When `edit` is `None`, identity, or axis-aligned crop only, delegates directly
/// to `preview_with_options` so the v0.2.7 SMB zero-reencode passthrough path stays 100% untouched.
pub fn preview_with_edit(
    path: &Path,
    edit: Option<&EditRecipe>,
    tier: PreviewTier,
    prefer_raw: bool,
) -> Result<PreviewImage> {
    preview_with_edit_ai(path, edit, tier, prefer_raw, None)
}

pub fn preview_with_edit_ai(
    path: &Path,
    edit: Option<&EditRecipe>,
    tier: PreviewTier,
    prefer_raw: bool,
    ai_packs: Option<&crate::ai_packs::AiPackManager>,
) -> Result<PreviewImage> {
    let Some(recipe) = edit.filter(|r| !r.is_identity()) else {
        return preview_with_options(path, None, tier, prefer_raw);
    };
    let ext = extension(path);
    if kind(&ext) == Some("video") {
        return video_preview(path, tier);
    }
    if !recipe.has_non_crop_edits() {
        // Keep crop-only RAW edits WYSIWYG with Darkroom true-RAW preview (safe embedded fallback).
        if kind(&ext) == Some("raw") && recipe.geometry.crop.is_some() {
            let mut frame = render_frame(
                path,
                recipe.geometry.crop,
                Some(tier.pixels()),
                false,
                prefer_raw,
            )?;
            frame.image = downsample(frame.image, tier.pixels());
            return encode_preview_tier_owned(frame, tier);
        }
        return preview_with_options(path, recipe.geometry.crop, tier, prefer_raw);
    }

    // If super-resolution is enabled on this recipe and a warm L1/L2 super-res base exists,
    // reuse it on viewer/full tiers (`allow_compute = false` — never cold-run ONNX in previews).
    if recipe.super_res.scale > 1 && matches!(tier, PreviewTier::P2560 | PreviewTier::Full) {
        if let Some(packs) = ai_packs {
            let source_fp = crate::denoise_ai::fingerprint_for_path(path);
            if let Some(sr) =
                crate::super_res::lookup_super_res_base(&source_fp, recipe.super_res.scale, packs)
            {
                let src_gamut = crate::super_res::gamut_from_tag(&sr.meta.gamut);
                let icc = match src_gamut {
                    crate::icc::KnownGamut::Srgb => Some(crate::icc::srgb_icc()),
                    crate::icc::KnownGamut::DisplayP3 => Some(crate::icc::display_p3_icc()),
                    crate::icc::KnownGamut::AdobeRgb => Some(crate::icc::adobe_rgb_1998_icc()),
                };
                let max_preview = if tier == PreviewTier::Full {
                    crate::super_res::MAX_SR_OUTPUT_EDGE
                } else {
                    if let Some(crop) = recipe.geometry.crop {
                        let min_scale = crop.width.min(crop.height).max(0.2);
                        ((f64::from(tier.pixels()) / min_scale).ceil() as u32)
                            .clamp(tier.pixels(), 4096)
                    } else {
                        tier.pixels()
                    }
                };
                let working_rgb = resize_rgb_if_needed(&sr.image, max_preview);
                let decode_src = match sr.meta.decode_source.as_str() {
                    "raw_demosaic" => "raw",
                    "embedded_jpeg" => "embedded",
                    _ => "raster",
                };
                let sr_ai_ctx = crate::denoise_ai::AiDenoiseContext {
                    ai_packs: packs,
                    source_fingerprint: format!("{source_fp}:sr{}", recipe.super_res.scale),
                    tier_tag: match tier {
                        PreviewTier::Full => "full",
                        PreviewTier::P2560 => "p2560",
                        PreviewTier::T1024 => "t1024",
                        PreviewTier::T512 => "t512",
                        PreviewTier::T256 => "t256",
                    },
                    decode_source: decode_src,
                    allow_compute: true,
                };
                let sem_targets = recipe.referenced_semantic_targets();
                let sem_res = if !sem_targets.is_empty() {
                    let sctx = crate::semantic_mask::AiSemanticMaskContext {
                        ai_packs: packs,
                        source_fingerprint: source_fp.clone(),
                        decode_source: decode_src,
                        allow_compute: matches!(tier, PreviewTier::P2560 | PreviewTier::Full),
                    };
                    Some(crate::semantic_mask::resolve_semantic_masks_for_targets(
                        &working_rgb,
                        &sem_targets,
                        &sctx,
                    ))
                } else {
                    None
                };
                let sem_opt = sem_res
                    .as_ref()
                    .filter(|r| !r.maps.is_empty())
                    .map(|r| &r.maps);
                let edited = pipeline::apply_edit_recipe_with_semantic_masks(
                    &working_rgb,
                    recipe,
                    src_gamut,
                    src_gamut,
                    Some(&sr_ai_ctx),
                    None,
                    sem_opt,
                );
                let frame = RenderedFrame {
                    image: DynamicImage::ImageRgb8(edited),
                    source: if sr.meta.decode_source == "raw_demosaic" {
                        "raw_demosaic"
                    } else if sr.meta.decode_source == "embedded_jpeg" {
                        "embedded_jpeg"
                    } else {
                        "raster"
                    },
                    coordinate_mapping: CoordinateMapping {
                        orientation: sr.meta.orientation,
                        full_width: sr.meta.width,
                        full_height: sr.meta.height,
                        crop: recipe.geometry.crop.unwrap_or(Crop {
                            x: 0.0,
                            y: 0.0,
                            width: 1.0,
                            height: 1.0,
                        }),
                    },
                    icc,
                };
                if tier == PreviewTier::Full {
                    return encode_preview_custom_cap(
                        frame,
                        crate::super_res::MAX_SR_OUTPUT_EDGE,
                        tier.jpeg_quality(),
                    );
                }
                return encode_preview_tier_owned(frame, tier);
            }
        }
    }

    // Decode uncropped source at sufficient resolution so crops stay sharp after resampling.
    let decode_cap = if let Some(crop) = recipe.geometry.crop {
        let min_scale = crop.width.min(crop.height).max(0.2);
        // Full already exceeds the interactive crop budget. Never lower its cap.
        ((f64::from(tier.pixels()) / min_scale).ceil() as u32)
            .clamp(tier.pixels(), tier.pixels().max(4096))
    } else {
        tier.pixels()
    };
    // For edited RAWs, use true RAW sensor demosaic (`prefers_embedded = false`) with automatic
    // embedded fallback (`force_raw_sensor = false`) so exiting Edit mode matches Darkroom & Export WYSIWYG.
    let use_embedded = if kind(&ext) == Some("raw") && recipe.has_non_crop_edits() {
        false
    } else {
        !prefer_raw && tier.prefers_embedded()
    };
    let mut frame = render_frame(path, None, Some(decode_cap), use_embedded, prefer_raw)?;
    let src_gamut =
        crate::icc::detect_gamut(frame.icc.as_deref()).unwrap_or(crate::icc::KnownGamut::Srgb);
    let rgb = frame.image.to_rgb8();
    let decode_source = match frame.source {
        "raw_demosaic" => "raw",
        "embedded_jpeg" => "embedded",
        _ => "raster",
    };
    let ai_ctx = ai_packs.map(|packs| crate::denoise_ai::AiDenoiseContext {
        ai_packs: packs,
        source_fingerprint: crate::denoise_ai::fingerprint_for_path(path),
        tier_tag: match tier {
            PreviewTier::Full => "full",
            PreviewTier::P2560 => "p2560",
            _ => "thumb",
        },
        decode_source,
        // Never trigger cold ONNX denoise on gallery small thumbnails while scrolling.
        allow_compute: matches!(tier, PreviewTier::P2560 | PreviewTier::Full),
    });
    let sem_targets = recipe.referenced_semantic_targets();
    let sem_res = if let Some(packs) = ai_packs.filter(|_| !sem_targets.is_empty()) {
        let sctx = crate::semantic_mask::AiSemanticMaskContext {
            ai_packs: packs,
            source_fingerprint: crate::denoise_ai::fingerprint_for_path(path),
            decode_source,
            allow_compute: matches!(tier, PreviewTier::P2560 | PreviewTier::Full),
        };
        Some(crate::semantic_mask::resolve_semantic_masks_for_targets(
            &rgb,
            &sem_targets,
            &sctx,
        ))
    } else {
        None
    };
    let sem_opt = sem_res
        .as_ref()
        .filter(|r| !r.maps.is_empty())
        .map(|r| &r.maps);
    let edited = pipeline::apply_edit_recipe_with_semantic_masks(
        &rgb,
        recipe,
        src_gamut,
        src_gamut,
        ai_ctx.as_ref(),
        None,
        sem_opt,
    );
    frame.image = DynamicImage::ImageRgb8(edited);
    if let Some(crop) = recipe.geometry.crop {
        frame.coordinate_mapping.crop = crop;
    }
    encode_preview_tier_owned(frame, tier)
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct PreparedSuperResBase {
    pub cached: bool,
    pub source_width: u32,
    pub source_height: u32,
    pub width: u32,
    pub height: u32,
    pub scale: u8,
    pub engine: String,
    pub execution_provider: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fallback_reason: Option<String>,
}

fn decode_full_source_for_super_res(path: &Path) -> Result<RenderedFrame> {
    // Prefer true full-res RAW sensor decode; if a RAW codec is unsupported (e.g. CR3 / HE*),
    // fall back gracefully to full-res embedded preview so non-destructive edit matches darkroom view.
    match render_frame(path, None, None, false, false) {
        Ok(frame) => Ok(frame),
        Err(err) if kind(&extension(path)) == Some("raw") => {
            let emb = crate::embedded_preview::read_embedded(path).with_context(|| {
                format!("RAW 原始解码不可用（{err:#}），且未能读取相机内嵌预览")
            })?;
            let icc = emb
                .icc
                .or_else(|| is_file_adobe_rgb(path).then(crate::icc::adobe_rgb_1998_icc));
            finish_frame_with_full_dims(
                emb.image,
                emb.full_width,
                emb.full_height,
                "embedded_jpeg",
                emb.orientation,
                None,
                icc,
            )
        }
        Err(err) => Err(err),
    }
}

/// Prepares (or probes) the managed cached super-resolution base for a local image file.
/// On L1/L2 cache hit, returns immediately (`cached: true`) without emitting progress events or decoding RAW.
pub fn prepare_super_res_base_for_path<P>(
    path: &Path,
    scale: u8,
    check_only: bool,
    ai_packs: &crate::ai_packs::AiPackManager,
    cancel: Option<&std::sync::atomic::AtomicBool>,
    mut on_progress: P,
) -> Result<PreparedSuperResBase>
where
    P: FnMut(crate::super_res::SuperResProgress),
{
    let source_fp = crate::denoise_ai::fingerprint_for_path(path);
    if let Some(meta) = crate::super_res::probe_super_res_cache_meta(&source_fp, scale, ai_packs) {
        return Ok(PreparedSuperResBase {
            cached: true,
            source_width: meta.source_width,
            source_height: meta.source_height,
            width: meta.width,
            height: meta.height,
            scale: meta.scale,
            engine: meta.engine,
            execution_provider: meta.execution_provider,
            fallback_reason: meta.fallback_reason,
        });
    }
    if check_only {
        bail!("E_CACHE_MISS: 超分辨率底图尚未生成");
    }
    if cancel.is_some_and(|c| c.load(std::sync::atomic::Ordering::Acquire)) {
        bail!("E_CANCELLED: 已取消超分辨率重建");
    }
    on_progress(crate::super_res::SuperResProgress {
        phase: "decode".to_owned(),
        completed_tiles: 0,
        total_tiles: 0,
        percent: 2,
        engine: ai_packs.active_engine_for(crate::ai_packs::AiPackCategory::SuperRes),
        execution_provider: ai_packs
            .resolved_runtime()
            .map(|(_, _, ep)| ep)
            .unwrap_or_else(|| "builtin".to_owned()),
    });

    let frame = decode_full_source_for_super_res(path)?;
    if cancel.is_some_and(|c| c.load(std::sync::atomic::Ordering::Acquire)) {
        bail!("E_CANCELLED: 已取消超分辨率重建");
    }
    let source_gamut =
        crate::icc::detect_gamut(frame.icc.as_deref()).unwrap_or(crate::icc::KnownGamut::Srgb);
    let src_rgb = frame.image.to_rgb8();
    let ctx = crate::super_res::SuperResBaseContext {
        ai_packs,
        source_fingerprint: source_fp,
        decode_source: frame.source,
        orientation: frame.coordinate_mapping.orientation,
        scale,
        allow_compute: true,
    };
    let outcome = crate::super_res::resolve_super_res_base(
        &src_rgb,
        source_gamut,
        &ctx,
        cancel,
        &mut on_progress,
    )?
    .ok_or_else(|| anyhow!("E_INTERNAL: 超分辨率底图准备未返回结果"))?;
    Ok(PreparedSuperResBase {
        cached: outcome.cache_hit,
        source_width: outcome.meta.source_width,
        source_height: outcome.meta.source_height,
        width: outcome.meta.width,
        height: outcome.meta.height,
        scale: outcome.meta.scale,
        engine: outcome.meta.engine,
        execution_provider: outcome.meta.execution_provider,
        fallback_reason: outcome.meta.fallback_reason,
    })
}

/// Serves an uncropped super-resolution base preview strictly from L1/L2 managed cache (`allow_compute = false`).
/// Returns `E_CACHE_MISS` if uncached so protocol threads never block on cold ONNX inference.
pub fn preview_super_res_base_cached(
    path: &Path,
    scale: u8,
    tier: PreviewTier,
    max_edge_cap: Option<u32>,
    ai_packs: &crate::ai_packs::AiPackManager,
) -> Result<PreviewImage> {
    let source_fp = crate::denoise_ai::fingerprint_for_path(path);
    let Some(outcome) = crate::super_res::lookup_super_res_base(&source_fp, scale, ai_packs) else {
        bail!("E_CACHE_MISS: 超分辨率缓存底图未就绪，请重新准备");
    };
    let gamut = crate::super_res::gamut_from_tag(&outcome.meta.gamut);
    let icc = match gamut {
        crate::icc::KnownGamut::Srgb => Some(crate::icc::srgb_icc()),
        crate::icc::KnownGamut::DisplayP3 => Some(crate::icc::display_p3_icc()),
        crate::icc::KnownGamut::AdobeRgb => Some(crate::icc::adobe_rgb_1998_icc()),
    };
    let target_cap = if tier == PreviewTier::Full {
        max_edge_cap
            .unwrap_or(crate::super_res::MAX_SR_OUTPUT_EDGE)
            .clamp(256, crate::super_res::MAX_SR_OUTPUT_EDGE)
    } else {
        let base = tier.pixels();
        max_edge_cap.map(|c| base.min(c.max(256))).unwrap_or(base)
    };
    // Avoid cloning a 150 MP Arc<RgbImage> when downscaling to preview dimensions.
    let preview_rgb = resize_rgb_if_needed(&outcome.image, target_cap);
    let frame = RenderedFrame {
        image: DynamicImage::ImageRgb8(preview_rgb),
        source: if outcome.meta.decode_source == "raw_demosaic" {
            "raw_demosaic"
        } else if outcome.meta.decode_source == "embedded_jpeg" {
            "embedded_jpeg"
        } else {
            "raster"
        },
        coordinate_mapping: CoordinateMapping {
            orientation: outcome.meta.orientation,
            full_width: outcome.meta.width,
            full_height: outcome.meta.height,
            crop: Crop {
                x: 0.0,
                y: 0.0,
                width: 1.0,
                height: 1.0,
            },
        },
        icc,
    };
    encode_preview_custom_cap(frame, target_cap, tier.jpeg_quality())
}

fn resize_rgb_if_needed(src: &image::RgbImage, max_edge: u32) -> image::RgbImage {
    let (w, h) = src.dimensions();
    let longest = w.max(h);
    if longest <= max_edge || max_edge == 0 {
        return src.clone();
    }
    let scale = f64::from(max_edge) / f64::from(longest);
    let nw = ((f64::from(w) * scale).round() as u32).max(1);
    let nh = ((f64::from(h) * scale).round() as u32).max(1);
    image::imageops::resize(src, nw, nh, image::imageops::FilterType::CatmullRom)
}

/// Applies an `EditRecipe` onto an already-rendered JPEG preview (e.g., remote cached base preview).
pub fn render_edited_rgb_from_jpeg(
    jpeg: &[u8],
    edit: &EditRecipe,
    to_srgb: bool,
) -> Result<(RgbImage, Option<Vec<u8>>)> {
    let edited = edit_preview_pixels(jpeg, edit, to_srgb)?;
    Ok((edited.rgb, edited.icc))
}

struct EditedPixels {
    rgb: RgbImage,
    icc: Option<Vec<u8>>,
    mapping: CoordinateMapping,
}

fn edit_preview_pixels(jpeg: &[u8], edit: &EditRecipe, to_srgb: bool) -> Result<EditedPixels> {
    edit.validate()?;
    let mut reader = ImageReader::with_format(Cursor::new(jpeg), image::ImageFormat::Jpeg);
    reader.limits(image_limits());
    let mut decoder = reader
        .into_decoder()
        .context("E_DECODE: Preview JPEG is unreadable")?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let icc = decoder.icc_profile().ok().flatten();
    let mut img = DynamicImage::from_decoder(decoder).context("E_DECODE: Failed to decode JPEG")?;
    img.apply_orientation(orientation);
    let mapping = CoordinateMapping {
        orientation: orientation.to_exif(),
        full_width: img.width(),
        full_height: img.height(),
        crop: Crop {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
        },
    };
    let src_gamut =
        crate::icc::detect_gamut(icc.as_deref()).unwrap_or(crate::icc::KnownGamut::Srgb);
    let dst_gamut = if to_srgb {
        crate::icc::KnownGamut::Srgb
    } else {
        src_gamut
    };
    let edited = pipeline::apply_edit_recipe(&img.into_rgb8(), edit, src_gamut, dst_gamut);
    let out_icc = if to_srgb {
        Some(crate::icc::srgb_icc())
    } else {
        icc
    };
    Ok(EditedPixels {
        rgb: edited,
        icc: out_icc,
        mapping,
    })
}

impl PreviewImage {
    /// Apply a recipe to an uncropped preview. JPEG passthrough still carries
    /// EXIF, while re-encoded tiers already have upright pixels. Retain the
    /// original coordinate space independently of that encoding detail.
    pub fn with_edit(&self, edit: &EditRecipe, tier: PreviewTier) -> Result<Self> {
        let edited = edit_preview_pixels(&self.jpeg, edit, false)?;
        let mut mapping = match &self.coordinate_mapping {
            Some(value) => serde_json::from_value::<CoordinateMapping>(value.clone())
                .context("E_CACHE: Invalid preview coordinate mapping")?,
            None => edited.mapping,
        };
        ensure!(
            (1..=8).contains(&mapping.orientation)
                && mapping.full_width > 0
                && mapping.full_height > 0
                && mapping.crop
                    == (Crop {
                        x: 0.0,
                        y: 0.0,
                        width: 1.0,
                        height: 1.0
                    }),
            "E_CACHE: Edits require an uncropped preview with valid dimensions and orientation"
        );
        // Older range JPEGs reported the embedded thumbnail's dimensions
        // in their mapping. Inspection retained the oriented main image size.
        if let Some(inspection) = self.extras.get("inspection") {
            let dimension = |name: &str| {
                inspection[name]
                    .as_u64()
                    .and_then(|n| u32::try_from(n).ok())
            };
            if let (Some(w), Some(h)) = (dimension("width"), dimension("height")) {
                if w >= mapping.full_width && h >= mapping.full_height {
                    mapping.full_width = w;
                    mapping.full_height = h;
                }
            }
        }
        if let Some(crop) = edit.geometry.crop {
            mapping.crop = crop;
        }
        let image = downsample(DynamicImage::ImageRgb8(edited.rgb), tier.pixels()).into_rgb8();
        let jpeg = encode_preview_rgb(&image, tier.jpeg_quality(), edited.icc)?;
        Ok(Self {
            jpeg,
            width: image.width(),
            height: image.height(),
            source: self.source.clone(),
            coordinate_mapping: Some(serde_json::to_value(mapping)?),
            extras: self
                .extras
                .iter()
                .filter(|(key, _)| key.as_str() != "histogram")
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
        })
    }
}

pub fn encode_srgb_jpeg(rgb: &RgbImage, quality: u8) -> Result<Vec<u8>> {
    encode_preview_rgb(rgb, quality, Some(crate::icc::srgb_icc()))
}

fn encode_preview_rgb(rgb: &RgbImage, quality: u8, icc: Option<Vec<u8>>) -> Result<Vec<u8>> {
    let mut bytes = Cursor::new(Vec::new());
    let mut encoder = JpegEncoder::new_with_quality(&mut bytes, quality.clamp(30, 100));
    if let Some(icc) = icc {
        encoder.set_icc_profile(icc)?;
    }
    encoder.encode_image(rgb)?;
    Ok(bytes.into_inner())
}

/// Applies an `EditRecipe` onto an already-rendered JPEG preview and re-encodes preserving ICC.
pub fn apply_edit_to_preview_jpeg(
    jpeg: &[u8],
    edit: &EditRecipe,
    quality: u8,
) -> Result<(Vec<u8>, u32, u32)> {
    let (edited_rgb, out_icc) = render_edited_rgb_from_jpeg(jpeg, edit, false)?;
    let jpeg = encode_preview_rgb(&edited_rgb, quality, out_icc)?;
    Ok((jpeg, edited_rgb.width(), edited_rgb.height()))
}

/// Renders an AI Vision Proxy from an already-fetched JPEG (for remote assets).
#[allow(clippy::too_many_arguments)]
pub fn render_ai_proxy_from_jpeg(
    jpeg: &[u8],
    source_kind: impl Into<String>,
    base_edit: Option<&EditRecipe>,
    sandbox_edit: Option<&EditRecipe>,
    profile: AiProxyProfile,
    compare_before: bool,
    metadata: &BTreeMap<String, String>,
    focus_center: Option<(f64, f64)>,
) -> Result<AiProxyRender> {
    render_ai_proxy_from_jpeg_ext(
        jpeg,
        source_kind,
        base_edit,
        sandbox_edit,
        profile,
        compare_before,
        false,
        None,
        false,
        metadata,
        focus_center,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn render_ai_proxy_from_jpeg_ext(
    jpeg: &[u8],
    source_kind: impl Into<String>,
    base_edit: Option<&EditRecipe>,
    sandbox_edit: Option<&EditRecipe>,
    profile: AiProxyProfile,
    compare_before: bool,
    compare_original: bool,
    show_mask: Option<&str>,
    clip_overlay: bool,
    metadata: &BTreeMap<String, String>,
    focus_center: Option<(f64, f64)>,
) -> Result<AiProxyRender> {
    render_ai_proxy_from_jpeg_with_semantic(
        jpeg,
        source_kind,
        base_edit,
        sandbox_edit,
        profile,
        compare_before,
        compare_original,
        show_mask,
        clip_overlay,
        metadata,
        focus_center,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn render_ai_proxy_from_jpeg_with_semantic(
    jpeg: &[u8],
    source_kind: impl Into<String>,
    base_edit: Option<&EditRecipe>,
    sandbox_edit: Option<&EditRecipe>,
    profile: AiProxyProfile,
    compare_before: bool,
    compare_original: bool,
    show_mask: Option<&str>,
    clip_overlay: bool,
    metadata: &BTreeMap<String, String>,
    focus_center: Option<(f64, f64)>,
    semantic_ctx: Option<&crate::semantic_mask::AiSemanticMaskContext<'_>>,
) -> Result<AiProxyRender> {
    let mut reader = ImageReader::with_format(Cursor::new(jpeg), image::ImageFormat::Jpeg);
    reader.limits(image_limits());
    let mut decoder = reader
        .into_decoder()
        .context("E_DECODE: Preview JPEG is unreadable")?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let icc = decoder.icc_profile().ok().flatten();
    let mut img = DynamicImage::from_decoder(decoder).context("E_DECODE: Failed to decode JPEG")?;
    img.apply_orientation(orientation);
    let src_gamut =
        crate::icc::detect_gamut(icc.as_deref()).unwrap_or(crate::icc::KnownGamut::Srgb);
    let full_rgb = img.to_rgb8();
    finish_ai_proxy_from_rgb(
        full_rgb,
        src_gamut,
        source_kind.into(),
        base_edit,
        sandbox_edit,
        profile,
        compare_before,
        compare_original,
        show_mask,
        clip_overlay,
        metadata,
        focus_center,
        semantic_ctx,
    )
}

/// Renders a numbered sRGB contact sheet (up to 16 tiles) from preview JPEGs.
pub fn render_contact_sheet_from_jpegs(
    tiles: &[(usize, Vec<u8>)],
    tile_size: u32,
) -> Result<(Vec<u8>, u32, u32)> {
    let mut decoded = Vec::with_capacity(tiles.len().min(16));
    for (idx, jpeg) in tiles.iter().take(16) {
        let mut reader = ImageReader::with_format(Cursor::new(jpeg), image::ImageFormat::Jpeg);
        reader.limits(image_limits());
        let mut decoder = reader
            .into_decoder()
            .context("E_DECODE: Tile JPEG is unreadable")?;
        let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
        let icc = decoder.icc_profile().ok().flatten();
        let mut img =
            DynamicImage::from_decoder(decoder).context("E_DECODE: Tile decode failed")?;
        img.apply_orientation(orientation);
        let src_gamut =
            crate::icc::detect_gamut(icc.as_deref()).unwrap_or(crate::icc::KnownGamut::Srgb);
        let mut rgb = img.to_rgb8();
        if src_gamut != crate::icc::KnownGamut::Srgb {
            crate::icc::convert_rgb_image(&mut rgb, src_gamut, crate::icc::KnownGamut::Srgb);
        }
        decoded.push((*idx, rgb));
    }
    let sheet = pipeline::render_contact_sheet(&decoded, tile_size);
    let jpeg = encode_srgb_jpeg(&sheet, 80)?;
    Ok((jpeg, sheet.width(), sheet.height()))
}

#[derive(Debug, Clone)]
pub struct AiProxyRender {
    pub jpeg: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub detail_crop_jpeg: Option<Vec<u8>>,
    pub detail_crop_size: Option<(u32, u32)>,
    pub analysis: ImageAnalysis,
    /// Relative-delta physical Critic + decoupled aesthetic diagnostics (geometry-aligned original vs graded).
    pub critic: Option<crate::critic::CriticReport>,
    /// Mask IDs rendered in ruby overlay when `show_mask` was requested.
    pub shown_masks: Vec<String>,
    /// Semantic AI pack IDs referenced by the recipe but not installed locally.
    pub missing_semantic_packs: Vec<String>,
    /// Actual decode pipeline used for the base pixels (`raw_demosaic`, `embedded_jpeg`, `embedded_fallback`, `raster`, etc.).
    pub source_kind: String,
}

/// Renders a token-efficient sRGB color-managed proxy for multimodal AI agents,
/// supporting sandbox recipe evaluation (`--recipe`), Before/After comparison sprites,
/// and 1:1 focus/center detail crops (`ai-detail`).
#[allow(clippy::too_many_arguments)]
pub fn render_ai_proxy(
    path: &Path,
    base_edit: Option<&EditRecipe>,
    sandbox_edit: Option<&EditRecipe>,
    profile: AiProxyProfile,
    source_mode: crate::pipeline::AiProxySource,
    compare_before: bool,
    metadata: &BTreeMap<String, String>,
    focus_center: Option<(f64, f64)>,
) -> Result<AiProxyRender> {
    render_ai_proxy_ext(
        path,
        base_edit,
        sandbox_edit,
        profile,
        source_mode,
        compare_before,
        false,
        None,
        false,
        metadata,
        focus_center,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn render_ai_proxy_ext(
    path: &Path,
    base_edit: Option<&EditRecipe>,
    sandbox_edit: Option<&EditRecipe>,
    profile: AiProxyProfile,
    source_mode: crate::pipeline::AiProxySource,
    compare_before: bool,
    compare_original: bool,
    show_mask: Option<&str>,
    clip_overlay: bool,
    metadata: &BTreeMap<String, String>,
    focus_center: Option<(f64, f64)>,
) -> Result<AiProxyRender> {
    render_ai_proxy_with_semantic(
        path,
        base_edit,
        sandbox_edit,
        profile,
        source_mode,
        compare_before,
        compare_original,
        show_mask,
        clip_overlay,
        metadata,
        focus_center,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn render_ai_proxy_with_semantic(
    path: &Path,
    base_edit: Option<&EditRecipe>,
    sandbox_edit: Option<&EditRecipe>,
    profile: AiProxyProfile,
    source_mode: crate::pipeline::AiProxySource,
    compare_before: bool,
    compare_original: bool,
    show_mask: Option<&str>,
    clip_overlay: bool,
    metadata: &BTreeMap<String, String>,
    focus_center: Option<(f64, f64)>,
    semantic_ctx: Option<&crate::semantic_mask::AiSemanticMaskContext<'_>>,
) -> Result<AiProxyRender> {
    let prefers_embedded = source_mode.prefers_embedded(profile);
    let decode_cap = match profile {
        AiProxyProfile::AiDetail if !prefers_embedded => None, // Native sensor pixels for 1:1 512px crop
        AiProxyProfile::AiDetail => Some(9600), // Embedded full-size preview if explicitly requested
        AiProxyProfile::AiEdit => Some(2048),
        AiProxyProfile::AiTriage => Some(1024),
    };
    let frame = match render_frame(path, None, decode_cap, prefers_embedded, false) {
        Ok(frame) => frame,
        Err(_) if decode_cap.is_none() => {
            // Gracefully fall back to embedded preview for unsupported RAW formats (e.g. CR3 / Nikon HE*) on ai-detail.
            render_frame(path, None, Some(9600), true, false)?
        }
        Err(err) => return Err(err),
    };
    let source_kind = frame.source.to_owned();
    let src_gamut =
        crate::icc::detect_gamut(frame.icc.as_deref()).unwrap_or(crate::icc::KnownGamut::Srgb);
    finish_ai_proxy_from_rgb(
        frame.image.to_rgb8(),
        src_gamut,
        source_kind,
        base_edit,
        sandbox_edit,
        profile,
        compare_before,
        compare_original,
        show_mask,
        clip_overlay,
        metadata,
        focus_center,
        semantic_ctx,
    )
}

#[allow(clippy::too_many_arguments)]
fn finish_ai_proxy_from_rgb(
    full_rgb: RgbImage,
    src_gamut: crate::icc::KnownGamut,
    source_kind: String,
    base_edit: Option<&EditRecipe>,
    sandbox_edit: Option<&EditRecipe>,
    profile: AiProxyProfile,
    compare_before: bool,
    compare_original: bool,
    show_mask: Option<&str>,
    clip_overlay: bool,
    metadata: &BTreeMap<String, String>,
    focus_center: Option<(f64, f64)>,
    semantic_ctx: Option<&crate::semantic_mask::AiSemanticMaskContext<'_>>,
) -> Result<AiProxyRender> {
    let src_w = full_rgb.width() as usize;
    let src_h = full_rgb.height() as usize;
    let effective = sandbox_edit.or(base_edit);

    // Resolve any ONNX semantic masks referenced by the recipe (plus `person` for Critic when mask-scene is ready).
    let mut missing_semantic_packs: Vec<String> = Vec::new();
    let mut resolved_semantic_maps = BTreeMap::new();
    if let Some(sctx) = semantic_ctx {
        let mut req_targets = effective
            .map(EditRecipe::referenced_semantic_targets)
            .unwrap_or_default();
        if let Some(base) = base_edit.filter(|_| compare_before) {
            for t in base.referenced_semantic_targets() {
                if !req_targets.contains(&t) {
                    req_targets.push(t);
                }
            }
        }
        let scene_ready_for_critic = effective.is_some_and(|r| !r.is_identity())
            && sctx
                .ai_packs
                .resolved_runtime_and_model(crate::semantic_mask::PACK_MASK_SCENE)
                .is_some();
        if scene_ready_for_critic
            && !req_targets.contains(&crate::semantic_mask::SemanticMaskTarget::Person)
        {
            req_targets.push(crate::semantic_mask::SemanticMaskTarget::Person);
        }
        if !req_targets.is_empty() {
            let res = crate::semantic_mask::resolve_semantic_masks_for_targets(
                &full_rgb,
                &req_targets,
                sctx,
            );
            resolved_semantic_maps = res.maps;
            missing_semantic_packs = res.missing_packs;
        }
    }
    let sem_opt = (!resolved_semantic_maps.is_empty()).then_some(&resolved_semantic_maps);

    let mut after_full = if let Some(recipe) = effective.filter(|r| !r.is_identity()) {
        pipeline::apply_edit_recipe_with_semantic_masks(
            &full_rgb,
            recipe,
            src_gamut,
            crate::icc::KnownGamut::Srgb,
            None,
            None,
            sem_opt,
        )
    } else if src_gamut != crate::icc::KnownGamut::Srgb {
        let mut converted = full_rgb.clone();
        crate::icc::convert_rgb_image(&mut converted, src_gamut, crate::icc::KnownGamut::Srgb);
        converted
    } else {
        full_rgb.clone()
    };

    let analysis = pipeline::analyze_rgb_image(&after_full, metadata);

    // Geometry-aligned original frame for relative-delta Physical Critic + Aesthetic Diagnostics
    let aligned_orig = effective.filter(|r| !r.is_identity()).map(|recipe| {
        let geom_only = EditRecipe {
            geometry: recipe.geometry.clone(),
            ..EditRecipe::default()
        };
        if !geom_only.is_identity() {
            pipeline::apply_edit_recipe(
                &full_rgb,
                &geom_only,
                src_gamut,
                crate::icc::KnownGamut::Srgb,
            )
        } else if src_gamut != crate::icc::KnownGamut::Srgb {
            let mut converted = full_rgb.clone();
            crate::icc::convert_rgb_image(&mut converted, src_gamut, crate::icc::KnownGamut::Srgb);
            converted
        } else {
            full_rgb.clone()
        }
    });
    let person_for_critic = effective
        .filter(|r| r.geometry.is_identity())
        .and_then(|_| resolved_semantic_maps.get("person").map(|m| m.as_ref()));
    let critic = match (
        effective.filter(|r| !r.is_identity()),
        aligned_orig.as_ref(),
    ) {
        (Some(recipe), Some(orig)) => Some(crate::critic::evaluate_critic_with_person_mask(
            orig,
            &after_full,
            recipe,
            metadata,
            person_for_critic,
        )),
        _ => None,
    };

    let shown_masks = if let (Some(sel), Some(recipe)) = (show_mask, effective) {
        pipeline::apply_mask_overlay_srgb_with_semantic(
            &mut after_full,
            src_w,
            src_h,
            recipe,
            sel,
            sem_opt,
        )
    } else {
        Vec::new()
    };
    if clip_overlay {
        pipeline::apply_clip_overlay_srgb(&mut after_full);
    }

    let (detail_crop_jpeg, detail_crop_size) = if profile == AiProxyProfile::AiDetail {
        let w = after_full.width();
        let h = after_full.height();
        let crop_dim = 512_u32.min(w).min(h).max(1);
        let (cx_norm, cy_norm) = focus_center.unwrap_or((0.5, 0.5));
        let cx = (cx_norm.clamp(0.0, 1.0) * f64::from(w)).round() as u32;
        let cy = (cy_norm.clamp(0.0, 1.0) * f64::from(h)).round() as u32;
        let x0 = cx
            .saturating_sub(crop_dim / 2)
            .min(w.saturating_sub(crop_dim));
        let y0 = cy
            .saturating_sub(crop_dim / 2)
            .min(h.saturating_sub(crop_dim));
        let sub = image::imageops::crop_imm(&after_full, x0, y0, crop_dim, crop_dim).to_image();
        let bytes = encode_srgb_jpeg(&sub, profile.jpeg_quality())?;
        (Some(bytes), Some((sub.width(), sub.height())))
    } else {
        (None, None)
    };

    let main_rgb = if compare_original {
        let orig_srgb = if let Some(orig) = aligned_orig {
            orig
        } else if src_gamut != crate::icc::KnownGamut::Srgb {
            let mut converted = full_rgb;
            crate::icc::convert_rgb_image(&mut converted, src_gamut, crate::icc::KnownGamut::Srgb);
            converted
        } else {
            full_rgb
        };
        pipeline::render_before_after_sprite(&orig_srgb, &after_full, profile.max_edge())
    } else if compare_before {
        let before_srgb = if let Some(recipe) = base_edit.filter(|r| !r.is_identity()) {
            pipeline::apply_edit_recipe_with_semantic_masks(
                &full_rgb,
                recipe,
                src_gamut,
                crate::icc::KnownGamut::Srgb,
                None,
                None,
                sem_opt,
            )
        } else if src_gamut != crate::icc::KnownGamut::Srgb {
            let mut converted = full_rgb;
            crate::icc::convert_rgb_image(&mut converted, src_gamut, crate::icc::KnownGamut::Srgb);
            converted
        } else {
            full_rgb
        };
        pipeline::render_before_after_sprite(&before_srgb, &after_full, profile.max_edge())
    } else {
        DynamicImage::ImageRgb8(after_full)
            .thumbnail(profile.max_edge(), profile.max_edge())
            .to_rgb8()
    };

    let width = main_rgb.width();
    let height = main_rgb.height();
    let jpeg = encode_srgb_jpeg(&main_rgb, profile.jpeg_quality())?;
    Ok(AiProxyRender {
        jpeg,
        width,
        height,
        detail_crop_jpeg,
        detail_crop_size,
        analysis,
        critic,
        shown_masks,
        missing_semantic_packs,
        source_kind,
    })
}

/// Inspects installed ONNX semantic mask packs and computes per-target coverage & bounding boxes.
pub fn detect_semantic_masks_file(
    path: &Path,
    source_mode: crate::pipeline::AiProxySource,
    ctx: &crate::semantic_mask::AiSemanticMaskContext<'_>,
) -> Result<(crate::semantic_mask::SemanticMasksReport, String)> {
    let prefers_embedded = source_mode == crate::pipeline::AiProxySource::Embedded;
    let frame = render_frame(path, None, Some(1024), prefers_embedded, false)?;
    let source_kind = frame.source.to_owned();
    let rgb = frame.image.to_rgb8();
    let report = crate::semantic_mask::detect_semantic_masks_summary(&rgb, ctx);
    Ok((report, source_kind))
}

pub fn detect_semantic_masks_from_jpeg(
    jpeg: &[u8],
    source_kind: impl Into<String>,
    ctx: &crate::semantic_mask::AiSemanticMaskContext<'_>,
) -> Result<(crate::semantic_mask::SemanticMasksReport, String)> {
    let mut reader = ImageReader::with_format(Cursor::new(jpeg), image::ImageFormat::Jpeg);
    reader.limits(image_limits());
    let mut decoder = reader
        .into_decoder()
        .context("E_DECODE: Preview JPEG is unreadable")?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut img = DynamicImage::from_decoder(decoder).context("E_DECODE: Failed to decode JPEG")?;
    img.apply_orientation(orientation);
    let rgb = img.to_rgb8();
    let report = crate::semantic_mask::detect_semantic_masks_summary(&rgb, ctx);
    Ok((report, source_kind.into()))
}

/// Inspects 1..=4 normalized regions at native 1:1 resolution for a local photo file.
pub fn render_inspect_regions(
    path: &Path,
    base_edit: Option<&EditRecipe>,
    sandbox_edit: Option<&EditRecipe>,
    source_mode: crate::pipeline::AiProxySource,
    specs: &[crate::critic::InspectRegionSpec],
    build_sheet: bool,
) -> Result<crate::critic::InspectRegionsRender> {
    let prefers_embedded = source_mode == crate::pipeline::AiProxySource::Embedded;
    let decode_cap = if prefers_embedded { Some(9600) } else { None };
    let frame = match render_frame(path, None, decode_cap, prefers_embedded, false) {
        Ok(frame) => frame,
        Err(_) if decode_cap.is_none() => render_frame(path, None, Some(9600), true, false)?,
        Err(err) => return Err(err),
    };
    let source_kind = frame.source.to_owned();
    let src_gamut =
        crate::icc::detect_gamut(frame.icc.as_deref()).unwrap_or(crate::icc::KnownGamut::Srgb);
    finish_inspect_regions_from_rgb(
        frame.image.to_rgb8(),
        src_gamut,
        source_kind,
        base_edit,
        sandbox_edit,
        specs,
        build_sheet,
    )
}

/// Inspects 1..=4 normalized regions from a pre-fetched JPEG (for remote assets).
pub fn render_inspect_regions_from_jpeg(
    jpeg: &[u8],
    source_kind: impl Into<String>,
    base_edit: Option<&EditRecipe>,
    sandbox_edit: Option<&EditRecipe>,
    specs: &[crate::critic::InspectRegionSpec],
    build_sheet: bool,
) -> Result<crate::critic::InspectRegionsRender> {
    let mut reader = ImageReader::with_format(Cursor::new(jpeg), image::ImageFormat::Jpeg);
    reader.limits(image_limits());
    let mut decoder = reader
        .into_decoder()
        .context("E_DECODE: Preview JPEG is unreadable")?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let icc = decoder.icc_profile().ok().flatten();
    let mut img = DynamicImage::from_decoder(decoder).context("E_DECODE: Failed to decode JPEG")?;
    img.apply_orientation(orientation);
    let src_gamut =
        crate::icc::detect_gamut(icc.as_deref()).unwrap_or(crate::icc::KnownGamut::Srgb);
    finish_inspect_regions_from_rgb(
        img.to_rgb8(),
        src_gamut,
        source_kind.into(),
        base_edit,
        sandbox_edit,
        specs,
        build_sheet,
    )
}

fn finish_inspect_regions_from_rgb(
    full_rgb: RgbImage,
    src_gamut: crate::icc::KnownGamut,
    source_kind: String,
    base_edit: Option<&EditRecipe>,
    sandbox_edit: Option<&EditRecipe>,
    specs: &[crate::critic::InspectRegionSpec],
    build_sheet: bool,
) -> Result<crate::critic::InspectRegionsRender> {
    let effective = sandbox_edit.or(base_edit);
    let after_full = if let Some(recipe) = effective.filter(|r| !r.is_identity()) {
        pipeline::apply_edit_recipe(&full_rgb, recipe, src_gamut, crate::icc::KnownGamut::Srgb)
    } else if src_gamut != crate::icc::KnownGamut::Srgb {
        let mut converted = full_rgb.clone();
        crate::icc::convert_rgb_image(&mut converted, src_gamut, crate::icc::KnownGamut::Srgb);
        converted
    } else {
        full_rgb.clone()
    };

    let before_aligned = if let Some(recipe) = effective.filter(|r| !r.geometry.is_identity()) {
        let geom_only = EditRecipe {
            geometry: recipe.geometry.clone(),
            ..EditRecipe::default()
        };
        pipeline::apply_edit_recipe(
            &full_rgb,
            &geom_only,
            src_gamut,
            crate::icc::KnownGamut::Srgb,
        )
    } else if src_gamut != crate::icc::KnownGamut::Srgb {
        let mut converted = full_rgb;
        crate::icc::convert_rgb_image(&mut converted, src_gamut, crate::icc::KnownGamut::Srgb);
        converted
    } else {
        full_rgb
    };

    let (regions, contrast_ratios, sheet) =
        crate::critic::inspect_regions_rgb(&before_aligned, &after_full, specs, build_sheet)?;
    let (sheet_jpeg, sheet_width, sheet_height) = if let Some(img) = sheet {
        let w = img.width();
        let h = img.height();
        let bytes = encode_srgb_jpeg(&img, 86)?;
        (Some(bytes), Some(w), Some(h))
    } else {
        (None, None, None)
    };

    Ok(crate::critic::InspectRegionsRender {
        sheet_jpeg,
        sheet_width,
        sheet_height,
        regions,
        contrast_ratios,
        source_kind,
    })
}

/// Samples a normalized point `(px, py)` with neighborhood `radius` on a local photo (with optional edit).
pub fn render_point_sample(
    path: &Path,
    edit: Option<&EditRecipe>,
    source_mode: crate::pipeline::AiProxySource,
    px: f64,
    py: f64,
    radius: f64,
) -> Result<(crate::critic::PointSampleResult, String)> {
    let prefers_embedded = source_mode == crate::pipeline::AiProxySource::Embedded;
    let frame = render_frame(path, None, Some(2048), prefers_embedded, false)?;
    let source_kind = frame.source.to_owned();
    let src_gamut =
        crate::icc::detect_gamut(frame.icc.as_deref()).unwrap_or(crate::icc::KnownGamut::Srgb);
    let rgb = frame.image.to_rgb8();
    let sample = finish_point_sample_from_rgb(&rgb, src_gamut, edit, px, py, radius)?;
    Ok((sample, source_kind))
}

pub fn render_point_sample_from_jpeg(
    jpeg: &[u8],
    source_kind: impl Into<String>,
    edit: Option<&EditRecipe>,
    px: f64,
    py: f64,
    radius: f64,
) -> Result<(crate::critic::PointSampleResult, String)> {
    let mut reader = ImageReader::with_format(Cursor::new(jpeg), image::ImageFormat::Jpeg);
    reader.limits(image_limits());
    let mut decoder = reader
        .into_decoder()
        .context("E_DECODE: Preview JPEG is unreadable")?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let icc = decoder.icc_profile().ok().flatten();
    let mut img = DynamicImage::from_decoder(decoder).context("E_DECODE: Failed to decode JPEG")?;
    img.apply_orientation(orientation);
    let src_gamut =
        crate::icc::detect_gamut(icc.as_deref()).unwrap_or(crate::icc::KnownGamut::Srgb);
    let rgb = img.to_rgb8();
    let sample = finish_point_sample_from_rgb(&rgb, src_gamut, edit, px, py, radius)?;
    Ok((sample, source_kind.into()))
}

fn finish_point_sample_from_rgb(
    rgb: &RgbImage,
    src_gamut: crate::icc::KnownGamut,
    edit: Option<&EditRecipe>,
    px: f64,
    py: f64,
    radius: f64,
) -> Result<crate::critic::PointSampleResult> {
    let graded = if let Some(recipe) = edit.filter(|r| !r.is_identity()) {
        pipeline::apply_edit_recipe(rgb, recipe, src_gamut, crate::icc::KnownGamut::Srgb)
    } else if src_gamut != crate::icc::KnownGamut::Srgb {
        let mut converted = rgb.clone();
        crate::icc::convert_rgb_image(&mut converted, src_gamut, crate::icc::KnownGamut::Srgb);
        converted
    } else {
        rgb.clone()
    };
    crate::critic::sample_point_rgb(&graded, px, py, radius)
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct VariantEvalItem {
    pub index: usize,
    pub label: String,
    pub edit_hash: Option<String>,
    pub analysis: ImageAnalysis,
    pub critic: Option<crate::critic::CriticReport>,
}

#[derive(Debug, Clone)]
pub struct VariantsGridRender {
    pub jpeg: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub source_kind: String,
    pub variants: Vec<VariantEvalItem>,
}

/// Renders Original (`0`) + `1..=3` candidate recipes into a 2x2 badged comparison grid JPEG
/// with per-variant Critic and ImageAnalysis metrics in a single decode pass.
pub fn render_variants_grid_file(
    path: &Path,
    candidates: &[(String, EditRecipe)],
    source_mode: crate::pipeline::AiProxySource,
    tile_max: u32,
    metadata: &BTreeMap<String, String>,
) -> Result<VariantsGridRender> {
    let prefers_embedded = source_mode == crate::pipeline::AiProxySource::Embedded;
    let frame = render_frame(path, None, Some(2048), prefers_embedded, false)?;
    let source_kind = frame.source.to_owned();
    let src_gamut =
        crate::icc::detect_gamut(frame.icc.as_deref()).unwrap_or(crate::icc::KnownGamut::Srgb);
    finish_variants_grid_from_rgb(
        frame.image.to_rgb8(),
        src_gamut,
        source_kind,
        candidates,
        tile_max,
        metadata,
    )
}

pub fn render_variants_grid_from_jpeg(
    jpeg: &[u8],
    source_kind: impl Into<String>,
    candidates: &[(String, EditRecipe)],
    tile_max: u32,
    metadata: &BTreeMap<String, String>,
) -> Result<VariantsGridRender> {
    let mut reader = ImageReader::with_format(Cursor::new(jpeg), image::ImageFormat::Jpeg);
    reader.limits(image_limits());
    let mut decoder = reader
        .into_decoder()
        .context("E_DECODE: Preview JPEG is unreadable")?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let icc = decoder.icc_profile().ok().flatten();
    let mut img = DynamicImage::from_decoder(decoder).context("E_DECODE: Failed to decode JPEG")?;
    img.apply_orientation(orientation);
    let src_gamut =
        crate::icc::detect_gamut(icc.as_deref()).unwrap_or(crate::icc::KnownGamut::Srgb);
    finish_variants_grid_from_rgb(
        img.to_rgb8(),
        src_gamut,
        source_kind.into(),
        candidates,
        tile_max,
        metadata,
    )
}

fn finish_variants_grid_from_rgb(
    full_rgb: RgbImage,
    src_gamut: crate::icc::KnownGamut,
    source_kind: String,
    candidates: &[(String, EditRecipe)],
    tile_max: u32,
    metadata: &BTreeMap<String, String>,
) -> Result<VariantsGridRender> {
    ensure!(
        (1..=3).contains(&candidates.len()),
        "E_INVALID: variants expects 1 to 3 candidate recipes/patches"
    );
    let orig_srgb = if src_gamut != crate::icc::KnownGamut::Srgb {
        let mut converted = full_rgb.clone();
        crate::icc::convert_rgb_image(&mut converted, src_gamut, crate::icc::KnownGamut::Srgb);
        converted
    } else {
        full_rgb.clone()
    };

    let mut tiles: Vec<(String, RgbImage)> = Vec::with_capacity(candidates.len() + 1);
    let mut evals: Vec<VariantEvalItem> = Vec::with_capacity(candidates.len() + 1);
    let orig_analysis = pipeline::analyze_rgb_image(&orig_srgb, metadata);
    evals.push(VariantEvalItem {
        index: 0,
        label: "original".into(),
        edit_hash: None,
        analysis: orig_analysis,
        critic: None,
    });
    tiles.push(("0".into(), orig_srgb.clone()));

    for (idx, (label, recipe)) in candidates.iter().enumerate() {
        let graded = if !recipe.is_identity() {
            pipeline::apply_edit_recipe(&full_rgb, recipe, src_gamut, crate::icc::KnownGamut::Srgb)
        } else {
            orig_srgb.clone()
        };
        let aligned_orig = if !recipe.geometry.is_identity() {
            let geom_only = EditRecipe {
                geometry: recipe.geometry.clone(),
                ..EditRecipe::default()
            };
            pipeline::apply_edit_recipe(
                &full_rgb,
                &geom_only,
                src_gamut,
                crate::icc::KnownGamut::Srgb,
            )
        } else {
            orig_srgb.clone()
        };
        let analysis = pipeline::analyze_rgb_image(&graded, metadata);
        let critic = (!recipe.is_identity())
            .then(|| crate::critic::evaluate_critic(&aligned_orig, &graded, recipe, metadata));
        let num = idx + 1;
        evals.push(VariantEvalItem {
            index: num,
            label: label.clone(),
            edit_hash: (!recipe.is_identity()).then(|| recipe.stable_hash()),
            analysis,
            critic,
        });
        tiles.push((num.to_string(), graded));
    }

    let grid = pipeline::render_variants_grid(&tiles, tile_max);
    let width = grid.width();
    let height = grid.height();
    let jpeg = encode_srgb_jpeg(&grid, 84)?;
    Ok(VariantsGridRender {
        jpeg,
        width,
        height,
        source_kind,
        variants: evals,
    })
}

pub fn analyze_image_file(
    path: &Path,
    edit: Option<&EditRecipe>,
    metadata: &BTreeMap<String, String>,
) -> Result<ImageAnalysis> {
    let frame = render_frame(path, None, Some(1024), false, false)?;
    let src_gamut =
        crate::icc::detect_gamut(frame.icc.as_deref()).unwrap_or(crate::icc::KnownGamut::Srgb);
    let rgb = frame.image.to_rgb8();
    let processed = if let Some(recipe) = edit.filter(|r| !r.is_identity()) {
        pipeline::apply_edit_recipe(&rgb, recipe, src_gamut, crate::icc::KnownGamut::Srgb)
    } else if src_gamut != crate::icc::KnownGamut::Srgb {
        let mut converted = rgb;
        crate::icc::convert_rgb_image(&mut converted, src_gamut, crate::icc::KnownGamut::Srgb);
        converted
    } else {
        rgb
    };
    Ok(pipeline::analyze_rgb_image(&processed, metadata))
}

/// Decodes a `<= 640px` unedited sRGB proxy from a local image file and runs the unified
/// Milestone 2 optical diagnostic engine (`OpticalAnalysis`).
pub fn analyze_optical_file(
    path: &Path,
    metadata: &BTreeMap<String, String>,
    asset_kind: &str,
    extension: &str,
) -> Result<crate::OpticalAnalysis> {
    let frame = render_frame(path, None, Some(640), true, false)?;
    let src_gamut =
        crate::icc::detect_gamut(frame.icc.as_deref()).unwrap_or(crate::icc::KnownGamut::Srgb);
    let mut rgb = frame.image.to_rgb8();
    if src_gamut != crate::icc::KnownGamut::Srgb {
        crate::icc::convert_rgb_image(&mut rgb, src_gamut, crate::icc::KnownGamut::Srgb);
    }
    Ok(crate::auto_edit::analyze_optical_image(
        &rgb, metadata, asset_kind, extension,
    ))
}

/// Decodes a remote/cached preview JPEG in memory and runs the unified Milestone 2 optical
/// diagnostic engine (`OpticalAnalysis`) without downloading the original RAW file.
pub fn analyze_optical_jpeg(
    jpeg_bytes: &[u8],
    metadata: &BTreeMap<String, String>,
    asset_kind: &str,
    extension: &str,
) -> Result<crate::OpticalAnalysis> {
    let mut reader = ImageReader::with_format(Cursor::new(jpeg_bytes), image::ImageFormat::Jpeg);
    reader.limits(image_limits());
    let mut decoder = reader
        .into_decoder()
        .context("E_DECODE: Preview JPEG decode failed")?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let icc = decoder.icc_profile().ok().flatten();
    let mut image =
        DynamicImage::from_decoder(decoder).context("E_DECODE: Preview JPEG decode failed")?;
    image = downsample(image, 640);
    image.apply_orientation(orientation);
    let src_gamut =
        crate::icc::detect_gamut(icc.as_deref()).unwrap_or(crate::icc::KnownGamut::Srgb);
    let mut rgb = image.to_rgb8();
    if src_gamut != crate::icc::KnownGamut::Srgb {
        crate::icc::convert_rgb_image(&mut rgb, src_gamut, crate::icc::KnownGamut::Srgb);
    }
    Ok(crate::auto_edit::analyze_optical_image(
        &rgb, metadata, asset_kind, extension,
    ))
}

fn video_preview(path: &Path, tier: PreviewTier) -> Result<PreviewImage> {
    let info = crate::video::inspect_path(path)?;
    #[cfg(target_os = "macos")]
    if let Ok((image, icc)) = crate::macos_video::extract_poster_frame(path, tier.pixels()) {
        let frame = finish_frame(image, "video_frame", 1, None, icc)?;
        return encode_preview_tier_owned(frame, tier);
    }
    if let Some((image, icc)) = crate::video::extract_embedded_cover_path(path, tier.pixels()) {
        let frame = finish_frame(image, "video_embedded_jpeg", 1, None, icc)?;
        return encode_preview_tier_owned(frame, tier);
    }
    let slate = crate::video::render_slate_poster(info.width, info.height, tier.pixels());
    let frame = finish_frame(slate, "video_slate", 1, None, None)?;
    encode_preview_tier_owned(frame, tier)
}

fn encode_preview_tier_owned(frame: RenderedFrame, tier: PreviewTier) -> Result<PreviewImage> {
    encode_preview_custom_cap(frame, tier.pixels(), tier.jpeg_quality())
}

fn encode_preview_custom_cap(
    frame: RenderedFrame,
    max_edge: u32,
    quality: u8,
) -> Result<PreviewImage> {
    let image = downsample(frame.image, max_edge).into_rgb8();
    Ok(PreviewImage {
        jpeg: encode_preview_rgb(&image, quality, frame.icc)?,
        width: image.width(),
        height: image.height(),
        source: frame.source.to_owned(),
        coordinate_mapping: Some(serde_json::to_value(&frame.coordinate_mapping)?),
        extras: serde_json::Map::new(),
    })
}

fn encode_preview_tier(frame: &RenderedFrame, tier: PreviewTier) -> Result<PreviewImage> {
    // Range/stream may emit both a grid tier and P2560 from the same
    // frame. Only allocate a new buffer for a resize or pixel conversion.
    let cap = tier.pixels();
    let converted;
    let image = if frame.image.width().max(frame.image.height()) > cap {
        converted = frame.image.thumbnail(cap, cap).into_rgb8();
        &converted
    } else if let Some(rgb) = frame.image.as_rgb8() {
        rgb
    } else {
        converted = frame.image.to_rgb8();
        &converted
    };
    Ok(PreviewImage {
        jpeg: encode_preview_rgb(image, tier.jpeg_quality(), frame.icc.clone())?,
        width: image.width(),
        height: image.height(),
        source: frame.source.to_owned(),
        coordinate_mapping: Some(serde_json::to_value(&frame.coordinate_mapping)?),
        extras: serde_json::Map::new(),
    })
}

/// Downsamples an already-rendered higher-tier preview (e.g. `P2560` or `T1024`)
/// in memory into a smaller grid tier (`T256` / `T512` / `T1024`), preserving
/// its ICC profile, EXIF orientation, coordinate mapping, source, and inspection
/// metadata without touching the original file or remote network.
pub fn downsample_preview(higher: &PreviewImage, tier: PreviewTier) -> Result<PreviewImage> {
    let mut reader = ImageReader::with_format(Cursor::new(&higher.jpeg), image::ImageFormat::Jpeg);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(65_536);
    limits.max_image_height = Some(65_536);
    limits.max_alloc = Some(MAX_PIXELS * 4);
    reader.limits(limits);
    let mut decoder = reader
        .into_decoder()
        .context("E_DECODE: Cached higher-tier preview is not a readable JPEG")?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let icc = decoder.icc_profile().ok().flatten();
    let decoded = DynamicImage::from_decoder(decoder)
        .context("E_DECODE: Failed to decode higher-tier preview")?;
    let mut scaled = downsample(decoded, tier.pixels());
    scaled.apply_orientation(orientation);
    let scaled = scaled.into_rgb8();
    Ok(PreviewImage {
        jpeg: encode_preview_rgb(&scaled, tier.jpeg_quality(), icc)?,
        width: scaled.width(),
        height: scaled.height(),
        source: higher.source.clone(),
        coordinate_mapping: higher.coordinate_mapping.clone(),
        extras: higher.extras.clone(),
    })
}

pub fn histogram(path: &Path, crop: Option<Crop>) -> Result<Value> {
    let (image, source) = render(path, crop, Some(2048))?;
    histogram_image(&image, source)
}

pub fn histogram_with_edit(path: &Path, edit: Option<&EditRecipe>) -> Result<Value> {
    let Some(recipe) = edit.filter(|r| !r.is_identity()) else {
        return histogram(path, None);
    };
    if !recipe.has_non_crop_edits() {
        return histogram(path, recipe.geometry.crop);
    }
    let frame = render_frame(path, None, Some(2048), true, false)?;
    let src_gamut =
        crate::icc::detect_gamut(frame.icc.as_deref()).unwrap_or(crate::icc::KnownGamut::Srgb);
    let edited =
        pipeline::apply_edit_recipe(&frame.image.into_rgb8(), recipe, src_gamut, src_gamut);
    histogram_image(&DynamicImage::ImageRgb8(edited), frame.source)
}

/// Histogram of an already rendered preview JPEG, so a cached tier answers
/// without decoding the original again.
pub fn histogram_from_jpeg(jpeg: &[u8], source: &str) -> Result<Value> {
    let image = image::load_from_memory_with_format(jpeg, image::ImageFormat::Jpeg)
        .context("E_DECODE: Cached preview is not a readable JPEG")?;
    histogram_image(&image, source)
}

fn histogram_image(image: &DynamicImage, source: &str) -> Result<Value> {
    use image::GenericImageView;
    let width = image.width() as usize;
    let height = image.height() as usize;
    let max_dim = width.max(height);
    let step = if max_dim > 2048 {
        max_dim.div_ceil(2048)
    } else {
        1
    };
    // Borrow RGB storage. On other formats convert only sampled pixels,
    // without materializing another full-resolution RGB frame.
    let rgb = image.as_rgb8();
    let mut red = vec![0_u64; 256];
    let mut green = vec![0_u64; 256];
    let mut blue = vec![0_u64; 256];
    let mut luminance = vec![0_u64; 256];
    let mut pixels = 0_u64;
    for y in (0..height).step_by(step) {
        for x in (0..width).step_by(step) {
            let [r, g, b] = if let Some(rgb) = rgb {
                rgb.get_pixel(x as u32, y as u32).0
            } else {
                let [r, g, b, _] = image.get_pixel(x as u32, y as u32).0;
                [r, g, b]
            };
            red[r as usize] += 1;
            green[g as usize] += 1;
            blue[b as usize] += 1;
            let luma = (0.2126 * f64::from(r) + 0.7152 * f64::from(g) + 0.0722 * f64::from(b))
                .round() as usize;
            luminance[luma.min(255)] += 1;
            pixels += 1;
        }
    }
    Ok(
        json!({"red": red, "green": green, "blue": blue, "luminance": luminance,
        "pixels": pixels, "source": source}),
    )
}

/// Uses a caller-owned bounded seekable reader. No full-file fallback occurs here.
pub fn remote_preview<R: Read + Seek>(
    input: &mut R,
    length: u64,
    crop: Option<Crop>,
    tier: PreviewTier,
) -> Result<PreviewImage> {
    Ok(remote_preview_bundle(input, length, "raw", crop, tier)?.0)
}

/// Bounded HTTP Range preview for RAW, TIFF, and Camera JPEGs (MPF / EXIF).
/// When `tier.is_grid()` and the decoded embedded image has sufficient resolution
/// for `P2560`, also returns `Some(p2560_preview)` encoded from the same decoded
/// pixels so opening the viewer needs zero additional network requests.
pub fn remote_preview_bundle<R: Read + Seek>(
    input: &mut R,
    length: u64,
    ext: &str,
    crop: Option<Crop>,
    tier: PreviewTier,
) -> Result<(PreviewImage, Option<PreviewImage>)> {
    let ext_lower = ext.to_ascii_lowercase();
    if kind(&ext_lower) == Some("video") {
        let target_max = if tier.is_grid() {
            PreviewTier::T1024.pixels()
        } else {
            tier.pixels()
        };
        let (info, cover, icc, source) =
            crate::video::extract_remote_poster_and_inspect(input, length, &ext_lower, target_max)?;
        let frame = finish_frame(cover, source, 1, None, icc)?;
        let inspection =
            json!({"width": info.width, "height": info.height, "metadata": info.metadata});
        let mut primary = encode_preview_tier(&frame, tier)?;
        primary
            .extras
            .insert("inspection".into(), inspection.clone());
        let companion = if tier.is_grid() {
            let mut p2560 = encode_preview_tier(&frame, PreviewTier::P2560)?;
            p2560.extras.insert("inspection".into(), inspection);
            Some(p2560)
        } else {
            None
        };
        return Ok((primary, companion));
    }
    if matches!(ext_lower.as_str(), "jpg" | "jpeg") {
        let jpg = crate::jpeg_range::read_jpeg_range_preview(input, length, tier)?;
        let mut metadata = jpg
            .parsed_exif
            .as_ref()
            .map(exif_metadata)
            .unwrap_or_default();
        metadata.insert("Format".into(), ext_lower.to_ascii_uppercase());
        if jpg.icc.is_some() {
            metadata
                .entry("Color Profile".into())
                .or_insert_with(|| "Embedded ICC".into());
        }
        metadata.insert("Preview Source".into(), "remote_embedded_jpeg".into());
        metadata.insert("Decoder".into(), "相机内嵌预览".into());
        let p2560_min = crate::jpeg_range::min_long_side_for_tier(
            PreviewTier::P2560,
            jpg.full_width.max(jpg.full_height),
        );
        let can_emit_p2560 = tier.is_grid() && jpg.embedded_long_side >= p2560_min;
        let frame = finish_frame_with_full_dims(
            jpg.image,
            jpg.full_width,
            jpg.full_height,
            "remote_embedded_jpeg",
            jpg.orientation,
            crop,
            jpg.icc,
        )?;
        let histogram = histogram_image(&frame.image, frame.source)?;
        let inspection =
            json!({"width": jpg.full_width, "height": jpg.full_height, "metadata": metadata});
        let mut primary = encode_preview_tier(&frame, tier)?;
        primary
            .extras
            .insert("inspection".into(), inspection.clone());
        primary.extras.insert("histogram".into(), histogram.clone());
        let companion = if can_emit_p2560 {
            let mut p2560 = encode_preview_tier(&frame, PreviewTier::P2560)?;
            p2560.extras.insert("inspection".into(), inspection);
            p2560.extras.insert("histogram".into(), histogram);
            Some(p2560)
        } else {
            None
        };
        return Ok((primary, companion));
    }

    input.seek(SeekFrom::Start(0))?;
    let embedded = crate::embedded_preview::read_embedded_from(&mut *input, length)?;
    // Decode first: an EXIF parser's optional failure must never swallow a broken
    // transport or cause a malformed range response to become a full download.
    let parsed_exif = crate::remote_exif::read(input, length)?;
    let icc = embedded.icc.or_else(|| {
        parsed_exif
            .as_ref()
            .is_some_and(crate::icc::is_adobe_rgb_exif)
            .then(crate::icc::adobe_rgb_1998_icc)
    });
    let mut metadata = parsed_exif.as_ref().map(exif_metadata).unwrap_or_default();
    if icc.is_some() {
        metadata
            .entry("Color Profile".into())
            .or_insert_with(|| "Adobe RGB (1998)".into());
    }
    metadata.insert("Preview Source".into(), "remote_embedded_jpeg".into());
    metadata.insert("Decoder".into(), "相机内嵌预览".into());
    let width = embedded.full_width;
    let height = embedded.full_height;
    let emb_long = embedded.image.width().max(embedded.image.height());
    let frame = finish_frame_with_full_dims(
        embedded.image,
        width,
        height,
        "remote_embedded_jpeg",
        embedded.orientation,
        crop,
        icc,
    )?;
    let histogram = histogram_image(&frame.image, frame.source)?;
    let inspection = json!({"width": width, "height": height, "metadata": metadata});
    let mut preview = encode_preview_tier(&frame, tier)?;
    preview
        .extras
        .insert("inspection".into(), inspection.clone());
    preview.extras.insert("histogram".into(), histogram.clone());
    let companion = if tier.is_grid() && emb_long >= 1280 {
        let mut p2560 = encode_preview_tier(&frame, PreviewTier::P2560)?;
        p2560.extras.insert("inspection".into(), inspection);
        p2560.extras.insert("histogram".into(), histogram);
        Some(p2560)
    } else {
        None
    };
    Ok((preview, companion))
}

fn read_parsed_exif_bytes(bytes: &[u8], ext: &str) -> Option<exif::Exif> {
    let len = bytes.len() as u64;
    let mut cursor = Cursor::new(bytes);
    if ext == "nef" {
        if let Ok(Some(exif)) = crate::remote_exif::read(&mut cursor, len) {
            if crate::nikon_raw::supports(&exif) {
                return Some(exif);
            }
        }
        cursor.set_position(0);
    }
    if let Ok(Some(merged)) = crate::cr3::merged_exif_tiff(&mut cursor, len) {
        return exif::Reader::new()
            .continue_on_error(true)
            .read_raw(merged)
            .or_else(|e| e.distill_partial_result(|_| {}))
            .ok();
    }
    cursor.set_position(0);
    exif::Reader::new()
        .continue_on_error(true)
        .read_from_container(&mut cursor)
        .or_else(|e| e.distill_partial_result(|_| {}))
        .ok()
}

/// Neutral poster frame for remote videos when the server lacks HTTP Range
/// support or manual download mode forbids pulling large video originals.
/// Never fabricates unknown dimensions or metadata in the catalog.
pub fn fallback_video_slate(
    ext: &str,
    tier: PreviewTier,
) -> Result<(PreviewImage, Option<PreviewImage>)> {
    let _ = ext;
    let target_max = if tier.is_grid() {
        PreviewTier::P2560.pixels()
    } else {
        tier.pixels()
    };
    let slate = crate::video::render_slate_poster(1920, 1080, target_max);
    let frame = finish_frame(slate, "video_slate", 1, None, None)?;
    let primary = encode_preview_tier(&frame, tier)?;
    let companion = if tier.is_grid() {
        Some(encode_preview_tier(&frame, PreviewTier::P2560)?)
    } else {
        None
    };
    Ok((primary, companion))
}

/// Pure in-memory decode & inspection for streamed remote files (`stream_preview`
/// and `memory_only` modes). Never writes temporary or original files to disk.
/// When `tier.is_grid()` and `!prefer_raw`, decodes at viewer resolution so both
/// the requested grid thumbnail and `P2560` viewer tier are produced in one pass.
pub fn stream_preview_from_bytes(
    bytes: &[u8],
    ext: &str,
    crop: Option<Crop>,
    tier: PreviewTier,
    prefer_raw: bool,
) -> Result<(PreviewImage, Option<PreviewImage>)> {
    let ext = ext.to_ascii_lowercase();
    if kind(&ext) == Some("video") {
        ensure!(!bytes.is_empty(), "E_UNSUPPORTED_CODEC: Empty video stream");
        let len = bytes.len() as u64;
        let target_max = if tier.is_grid() {
            PreviewTier::T1024.pixels()
        } else {
            tier.pixels()
        };
        let (info, cover, icc, source) = crate::video::extract_remote_poster_and_inspect(
            &mut Cursor::new(bytes),
            len,
            &ext,
            target_max,
        )?;
        let frame = finish_frame(cover, source, 1, None, icc)?;
        let inspection =
            json!({"width": info.width, "height": info.height, "metadata": info.metadata});
        let mut primary = encode_preview_tier(&frame, tier)?;
        primary
            .extras
            .insert("inspection".into(), inspection.clone());
        let companion = if tier.is_grid() {
            let mut p2560 = encode_preview_tier(&frame, PreviewTier::P2560)?;
            p2560.extras.insert("inspection".into(), inspection);
            Some(p2560)
        } else {
            None
        };
        return Ok((primary, companion));
    }
    ensure!(
        !bytes.is_empty() && u64::try_from(bytes.len()).unwrap_or(u64::MAX) <= MAX_FILE_BYTES,
        "E_LIMIT: Streamed image exceeds the 512 MiB decode limit"
    );
    let parsed_exif = read_parsed_exif_bytes(bytes, &ext);
    let adobe_rgb = parsed_exif
        .as_ref()
        .is_some_and(crate::icc::is_adobe_rgb_exif);
    let mut metadata = parsed_exif.as_ref().map(exif_metadata).unwrap_or_default();
    metadata.insert("Format".into(), ext.to_ascii_uppercase());
    if adobe_rgb {
        metadata
            .entry("Color Profile".into())
            .or_insert_with(|| "Adobe RGB (1998)".into());
    }

    let emit_p2560 = tier.is_grid() && !prefer_raw;
    let target_max = if emit_p2560 {
        PreviewTier::P2560.pixels()
    } else {
        tier.pixels()
    };

    let (full_width, full_height, frame) = if kind(&ext) == Some("raw") {
        let modern_nikon =
            ext == "nef" && parsed_exif.as_ref().is_some_and(crate::nikon_raw::supports);
        let decoder_label = if modern_nikon {
            crate::nikon_raw::DECODER
        } else {
            "rawloader 0.37.2 · basic sensor rendering"
        };
        let raw_limit = scaled_decode_limit(Some(target_max), crop);
        let render_mem_sensor = |limit: Option<u32>| -> Result<(DynamicImage, u8, u32, u32)> {
            if ext == "cr3" {
                bail!("E_UNSUPPORTED_CODEC: Canon CR3 decoding is not available in this build");
            }
            let (raw, meter) = if modern_nikon {
                crate::nikon_raw::decode_bytes(bytes, parsed_exif.as_ref().unwrap(), false)?
            } else {
                let sensor = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let mut reader = Cursor::new(bytes);
                    rawloader::decode(&mut reader)
                }))
                .map_err(|_| anyhow!("E_DECODE: RAW sensor decoder rejected streamed file"))?
                .context("E_UNSUPPORTED_CODEC: Streamed RAW decoding failed")?;
                (sensor, None)
            };
            let (mut fw, mut fh) = raw_dimensions(&raw)?;
            let orient_enum = Orientation::from_exif(raw.orientation.to_u16() as u8)
                .unwrap_or(Orientation::NoTransforms);
            if matches!(
                orient_enum,
                Orientation::Rotate90
                    | Orientation::Rotate270
                    | Orientation::Rotate90FlipH
                    | Orientation::Rotate270FlipH
            ) {
                std::mem::swap(&mut fw, &mut fh);
            }
            Ok((
                develop_raw(&raw, limit, meter.as_ref())?,
                orient_enum.to_exif(),
                fw,
                fh,
            ))
        };

        if prefer_raw {
            let (img, orient, fw, fh) = render_mem_sensor(raw_limit)
                .context("此 RAW 格式暂不支持传感器原始显影，请使用相机内嵌预览模式查看。")?;
            metadata.insert("Decoder".into(), decoder_label.into());
            (
                fw,
                fh,
                finish_frame_with_full_dims(img, fw, fh, "raw_demosaic", orient, crop, None)?,
            )
        } else if let Ok(emb) =
            crate::embedded_preview::read_embedded_from(Cursor::new(bytes), bytes.len() as u64)
        {
            let icc = emb
                .icc
                .or_else(|| adobe_rgb.then(crate::icc::adobe_rgb_1998_icc));
            let fw = emb.full_width;
            let fh = emb.full_height;
            metadata.insert("Preview Source".into(), "embedded_jpeg".into());
            metadata.insert("Decoder".into(), "相机内嵌预览".into());
            if modern_nikon {
                if let Err(error) =
                    crate::nikon_raw::decode_bytes(bytes, parsed_exif.as_ref().unwrap(), true)
                {
                    metadata.insert(
                        "Decode Status".into(),
                        format!("RAW 原始解码不可用：{error:#}"),
                    );
                }
            }
            (
                fw,
                fh,
                finish_frame_with_full_dims(
                    emb.image,
                    fw,
                    fh,
                    "embedded_jpeg",
                    emb.orientation,
                    crop,
                    icc,
                )?,
            )
        } else {
            let (img, orient, fw, fh) = render_mem_sensor(raw_limit)?;
            metadata.insert("Decoder".into(), decoder_label.into());
            (
                fw,
                fh,
                finish_frame_with_full_dims(img, fw, fh, "raw_demosaic", orient, crop, None)?,
            )
        }
    } else {
        #[cfg(target_os = "macos")]
        if matches!(ext.as_str(), "heic" | "heif" | "avif") {
            let (raw_w, raw_h, orient_raw, profile) = crate::macos_imageio::inspect_bytes(bytes)?;
            metadata.insert("Decoder".into(), "macOS ImageIO".into());
            if let Some(profile) = profile {
                metadata.insert("Color Profile".into(), profile);
            }
            let decode_limit = scaled_decode_limit(Some(target_max), crop);
            let (image, orientation, icc) =
                crate::macos_imageio::decode_bytes(bytes, decode_limit)?;
            let icc = icc.or_else(|| adobe_rgb.then(crate::icc::adobe_rgb_1998_icc));
            let (mut fw, mut fh) = (raw_w, raw_h);
            if matches!(
                Orientation::from_exif(orient_raw).unwrap_or(Orientation::NoTransforms),
                Orientation::Rotate90
                    | Orientation::Rotate270
                    | Orientation::Rotate90FlipH
                    | Orientation::Rotate270FlipH
            ) {
                std::mem::swap(&mut fw, &mut fh);
            }
            let frame =
                finish_frame_with_full_dims(image, fw, fh, "raster", orientation, crop, icc)?;
            let histogram = histogram_image(&frame.image, frame.source)?;
            let inspection = json!({"width": fw, "height": fh, "metadata": metadata});
            let mut primary = encode_preview_tier(&frame, tier)?;
            primary
                .extras
                .insert("inspection".into(), inspection.clone());
            primary.extras.insert("histogram".into(), histogram.clone());
            let companion = if emit_p2560 {
                let mut p2560 = encode_preview_tier(&frame, PreviewTier::P2560)?;
                p2560.extras.insert("inspection".into(), inspection);
                p2560.extras.insert("histogram".into(), histogram);
                Some(p2560)
            } else {
                None
            };
            return Ok((primary, companion));
        }

        let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(65_536);
        limits.max_image_height = Some(65_536);
        limits.max_alloc = Some(MAX_PIXELS * 8);
        reader.limits(limits);
        let mut decoder = reader
            .into_decoder()
            .context("E_UNSUPPORTED_CODEC: Streamed image codec unavailable or invalid file")?;
        let (mut fw, mut fh) = decoder.dimensions();
        check_dimensions(fw, fh)?;
        let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
        let icc = decoder
            .icc_profile()
            .ok()
            .flatten()
            .or_else(|| adobe_rgb.then(crate::icc::adobe_rgb_1998_icc));
        if icc.is_some() {
            metadata
                .entry("Color Profile".into())
                .or_insert_with(|| "Embedded ICC".into());
        }
        metadata.insert(
            "Pixel Format".into(),
            format!("{:?}", decoder.original_color_type()),
        );
        let mut image = DynamicImage::from_decoder(decoder)
            .context("E_DECODE: Streamed image decoding failed")?;
        image.apply_orientation(orientation);
        if matches!(
            orientation,
            Orientation::Rotate90
                | Orientation::Rotate270
                | Orientation::Rotate90FlipH
                | Orientation::Rotate270FlipH
        ) {
            std::mem::swap(&mut fw, &mut fh);
        }
        (
            fw,
            fh,
            finish_frame(image, "raster", orientation.to_exif(), crop, icc)?,
        )
    };

    let histogram = histogram_image(&frame.image, frame.source)?;
    let inspection = json!({"width": full_width, "height": full_height, "metadata": metadata});
    let mut primary = encode_preview_tier(&frame, tier)?;
    primary
        .extras
        .insert("inspection".into(), inspection.clone());
    primary.extras.insert("histogram".into(), histogram.clone());
    let companion = if emit_p2560 {
        let mut p2560 = encode_preview_tier(&frame, PreviewTier::P2560)?;
        p2560.extras.insert("inspection".into(), inspection);
        p2560.extras.insert("histogram".into(), histogram);
        Some(p2560)
    } else {
        None
    };
    Ok((primary, companion))
}

fn downsample(image: DynamicImage, max_side: u32) -> DynamicImage {
    if image.width() > max_side || image.height() > max_side {
        image.thumbnail(max_side, max_side)
    } else {
        image
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportColorSpace {
    #[default]
    Preserve,
    Srgb,
    DisplayP3,
    AdobeRgb,
}

impl ExportColorSpace {
    pub fn parse(raw: Option<&str>) -> Option<Self> {
        match raw
            .unwrap_or("preserve")
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "" | "preserve" => Some(Self::Preserve),
            "srgb" => Some(Self::Srgb),
            "display_p3" | "p3" => Some(Self::DisplayP3),
            "adobe_rgb" | "adobergb" => Some(Self::AdobeRgb),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Preserve => "preserve",
            Self::Srgb => "srgb",
            Self::DisplayP3 => "display_p3",
            Self::AdobeRgb => "adobe_rgb",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ExportOptions {
    pub max_edge: Option<u32>,
    pub quality: u8,
    pub color_space: ExportColorSpace,
    pub create_parent_dir: bool,
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self {
            max_edge: None,
            quality: 95,
            color_space: ExportColorSpace::Preserve,
            create_parent_dir: false,
        }
    }
}

#[allow(dead_code)]
pub fn export(path: &Path, crop: Option<Crop>, destination: &Path) -> Result<Value> {
    export_with_options(path, crop, destination, ExportOptions::default())
}

pub fn export_with_options(
    path: &Path,
    crop: Option<Crop>,
    destination: &Path,
    options: ExportOptions,
) -> Result<Value> {
    let edit = crop.map(EditRecipe::from_crop);
    export_with_edit(path, edit.as_ref(), destination, options)
}

/// Decodes full-resolution upright image, applies optional non-destructive `EditRecipe` (including
/// optional managed-cache Super-Resolution + 1× NAFNet residual AI denoise) + `Crop`, and converts
/// into the requested `ExportColorSpace`, returning `(rgb8, out_icc, target_gamut)`.
pub(crate) fn render_edited_rgb_for_export_ai(
    path: &Path,
    edit: Option<&EditRecipe>,
    color_space: ExportColorSpace,
    ai_packs: Option<&crate::ai_packs::AiPackManager>,
) -> Result<(RgbImage, Option<Vec<u8>>, crate::icc::KnownGamut)> {
    let has_non_crop = edit.is_some_and(EditRecipe::has_non_crop_edits);
    let legacy_crop = if has_non_crop {
        None
    } else {
        edit.and_then(|e| e.geometry.crop)
    };
    let frame = render_frame(path, legacy_crop, None, false, false)?;
    let source_gamut =
        crate::icc::detect_gamut(frame.icc.as_deref()).unwrap_or(crate::icc::KnownGamut::Srgb);
    let (target_gamut, out_icc) = match color_space {
        ExportColorSpace::Preserve => (source_gamut, frame.icc),
        ExportColorSpace::Srgb => (crate::icc::KnownGamut::Srgb, Some(crate::icc::srgb_icc())),
        ExportColorSpace::DisplayP3 => (
            crate::icc::KnownGamut::DisplayP3,
            Some(crate::icc::display_p3_icc()),
        ),
        ExportColorSpace::AdobeRgb => (
            crate::icc::KnownGamut::AdobeRgb,
            Some(crate::icc::adobe_rgb_1998_icc()),
        ),
    };
    let decode_source = match frame.source {
        "raw_demosaic" => "raw",
        "embedded_jpeg" => "embedded",
        _ => "raster",
    };
    let rgb = if let Some(recipe) = edit.filter(|r| r.has_non_crop_edits()) {
        let orig_rgb = frame.image.to_rgb8();
        let source_fp = crate::denoise_ai::fingerprint_for_path(path);
        let ai_denoise_ctx = ai_packs.map(|packs| crate::denoise_ai::AiDenoiseContext {
            ai_packs: packs,
            source_fingerprint: source_fp.clone(),
            tier_tag: "full",
            decode_source,
            allow_compute: true,
        });
        if recipe.super_res.scale > 1 {
            let sr_img: std::sync::Arc<RgbImage> = if let Some(packs) = ai_packs {
                let sr_ctx = crate::super_res::SuperResBaseContext {
                    ai_packs: packs,
                    source_fingerprint: source_fp,
                    decode_source: frame.source,
                    orientation: frame.coordinate_mapping.orientation,
                    scale: recipe.super_res.scale,
                    allow_compute: true,
                };
                crate::super_res::resolve_super_res_base(
                    &orig_rgb,
                    source_gamut,
                    &sr_ctx,
                    None,
                    |_| {},
                )?
                .ok_or_else(|| anyhow!("E_INTERNAL: Super-resolution base unavailable"))?
                .image
            } else {
                // Fallback without AiPackManager (e.g. standalone unit tests): direct builtin upscale.
                let scale_u32 = u32::from(recipe.super_res.scale);
                crate::super_res::validate_output_bounds(
                    orig_rgb.width(),
                    orig_rgb.height(),
                    scale_u32,
                )?;
                let up = crate::super_res::upscale_rgb_tiled(
                    &orig_rgb,
                    scale_u32,
                    crate::super_res::SR_TILE_SIZE,
                    crate::super_res::SR_TILE_OVERLAP,
                    None,
                    |tile, tw, th| {
                        Ok(crate::super_res::builtin::upscale_tile(
                            tile,
                            tw,
                            th,
                            scale_u32,
                            source_gamut,
                        ))
                    },
                    |_, _| {},
                )?;
                std::sync::Arc::new(up)
            };

            // If AI denoise is also active, run NAFNet at 1× (4×–16× faster & reuses 1× cache)
            // and transfer the linear denoising residual onto the cached super-res base.
            let pre_denoise_outcome = if recipe.detail.denoise_mode == "ai"
                && (recipe.detail.chroma > 0.0 || recipe.detail.luma > 0.0)
            {
                ai_denoise_ctx.as_ref().and_then(|ctx| {
                    crate::denoise_ai::resolve_ai_denoised_base(&orig_rgb, source_gamut, ctx)
                })
            } else {
                None
            };
            let pre_pair = pre_denoise_outcome
                .as_ref()
                .map(|o| pipeline::PrecomputedAiDenoise {
                    orig_1x: &orig_rgb,
                    clean_1x: o.clean_rgb.as_ref(),
                });
            let sem_targets = recipe.referenced_semantic_targets();
            let sem_res = if let Some(packs) = ai_packs.filter(|_| !sem_targets.is_empty()) {
                let sctx = crate::semantic_mask::AiSemanticMaskContext {
                    ai_packs: packs,
                    source_fingerprint: crate::denoise_ai::fingerprint_for_path(path),
                    decode_source,
                    allow_compute: true,
                };
                Some(crate::semantic_mask::resolve_semantic_masks_for_targets(
                    &orig_rgb,
                    &sem_targets,
                    &sctx,
                ))
            } else {
                None
            };
            let sem_opt = sem_res
                .as_ref()
                .filter(|r| !r.maps.is_empty())
                .map(|r| &r.maps);
            let edited = pipeline::apply_edit_recipe_with_semantic_masks(
                sr_img.as_ref(),
                recipe,
                source_gamut,
                target_gamut,
                None,
                pre_pair.as_ref(),
                sem_opt,
            );
            drop(pre_denoise_outcome);
            drop(orig_rgb);
            edited
        } else {
            let sem_targets = recipe.referenced_semantic_targets();
            let sem_res = if let Some(packs) = ai_packs.filter(|_| !sem_targets.is_empty()) {
                let sctx = crate::semantic_mask::AiSemanticMaskContext {
                    ai_packs: packs,
                    source_fingerprint: crate::denoise_ai::fingerprint_for_path(path),
                    decode_source,
                    allow_compute: true,
                };
                Some(crate::semantic_mask::resolve_semantic_masks_for_targets(
                    &orig_rgb,
                    &sem_targets,
                    &sctx,
                ))
            } else {
                None
            };
            let sem_opt = sem_res
                .as_ref()
                .filter(|r| !r.maps.is_empty())
                .map(|r| &r.maps);
            pipeline::apply_edit_recipe_with_semantic_masks(
                &orig_rgb,
                recipe,
                source_gamut,
                target_gamut,
                ai_denoise_ctx.as_ref(),
                None,
                sem_opt,
            )
        }
    } else {
        let mut rgb = frame.image.to_rgb8();
        if source_gamut != target_gamut {
            crate::icc::convert_rgb_image(&mut rgb, source_gamut, target_gamut);
        }
        rgb
    };
    Ok((rgb, out_icc, target_gamut))
}

pub fn export_with_edit(
    path: &Path,
    edit: Option<&EditRecipe>,
    destination: &Path,
    options: ExportOptions,
) -> Result<Value> {
    export_with_edit_ai(path, edit, destination, options, None)
}

pub fn export_with_edit_ai(
    path: &Path,
    edit: Option<&EditRecipe>,
    destination: &Path,
    options: ExportOptions,
    ai_packs: Option<&crate::ai_packs::AiPackManager>,
) -> Result<Value> {
    ensure!(
        matches!(extension(destination).as_str(), "jpg" | "jpeg"),
        "E_INVALID: Export destination must end in .jpg or .jpeg"
    );
    ensure!(
        (30..=100).contains(&options.quality),
        "E_INVALID: Export JPEG quality must be between 30 and 100"
    );
    if let Some(edge) = options.max_edge {
        ensure!(
            (256..=16_384).contains(&edge),
            "E_INVALID: Export max_edge must be between 256 and 16384"
        );
    }
    let parent = export_sink::parent(destination)?;
    let automatic = options
        .create_parent_dir
        .then(|| export_folder::AutoFolder::prepare(parent))
        .transpose()?;
    let check_folder = || {
        automatic
            .as_ref()
            .map_or(Ok(()), export_folder::AutoFolder::check)
    };
    export_sink::check_name(destination)?;
    ensure!(
        parent.is_dir(),
        "E_NOT_FOUND: Export destination folder does not exist"
    );
    let (edited, out_icc, _target_gamut) =
        render_edited_rgb_for_export_ai(path, edit, options.color_space, ai_packs)?;
    let rgb = match options.max_edge {
        Some(edge) if edited.width() > edge || edited.height() > edge => {
            DynamicImage::ImageRgb8(edited)
                .resize(edge, edge, image::imageops::FilterType::Lanczos3)
                .to_rgb8()
        }
        _ => edited,
    };

    let width = rgb.width();
    let height = rgb.height();
    check_folder()?;
    let mut temp = tempfile::NamedTempFile::new_in(parent).context("E_IO: Cannot stage export")?;
    {
        // The encoder emits small writes. Finish and check the buffer while
        // the output is still a private temporary file, before publication.
        let mut writer = BufWriter::with_capacity(256 * 1024, temp.as_file_mut());
        let mut encoder = JpegEncoder::new_with_quality(&mut writer, options.quality);
        if let Some(icc) = out_icc {
            encoder.set_icc_profile(icc)?;
        }
        encoder
            .encode_image(&rgb)
            .context("E_IO: Cannot encode JPEG export")?;
        writer.flush().context("E_IO: Cannot flush JPEG export")?;
    }
    let display_path = export_sink::commit(temp, destination, check_folder)?;
    Ok(json!({
        "path": display_path.to_string_lossy(),
        "width": width,
        "height": height,
        "quality": options.quality,
        "color_space": options.color_space.as_str(),
    }))
}

#[cfg(test)]
mod coordinate_tests {
    use super::*;

    #[test]
    fn full_preview_accepts_crop_and_tone_in_the_same_edit() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("edited.png");
        RgbImage::from_pixel(100, 80, Rgb([40, 90, 120]))
            .save(&path)
            .unwrap();
        let mut edit = EditRecipe::default();
        edit.tone.exposure = 0.5;
        edit.geometry.crop = Some(Crop {
            x: 0.25,
            y: 0.25,
            width: 0.5,
            height: 0.5,
        });
        let meta = preview_with_edit(&path, Some(&edit), PreviewTier::Full, false)
            .unwrap()
            .meta();
        assert_eq!(meta["width"], 50);
        assert_eq!(meta["height"], 40);
        assert_eq!(meta["coordinate_mapping"]["full_width"], 100);
    }

    #[test]
    fn preview_reports_actual_crop_rounding_and_full_frame_before_downsample() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("grid.png");
        RgbImage::from_pixel(70, 50, Rgb([30, 90, 120]))
            .save(&path)
            .unwrap();
        let crop = Crop {
            x: 0.13,
            y: 0.22,
            width: 0.32,
            height: 0.5,
        };
        let cropped = preview(&path, Some(crop), PreviewTier::T256)
            .unwrap()
            .meta();
        let mapping = &cropped["coordinate_mapping"];
        assert_eq!(mapping["orientation"], 1);
        assert_eq!(mapping["full_width"], 70);
        assert_eq!(mapping["full_height"], 50);
        assert_eq!(mapping["crop"]["x"], 9.0 / 70.0);
        assert_eq!(mapping["crop"]["y"], 11.0 / 50.0);
        assert_eq!(mapping["crop"]["width"], 23.0 / 70.0);
        assert_eq!(mapping["crop"]["height"], 25.0 / 50.0);
        let uncropped = preview(&path, None, PreviewTier::T256).unwrap().meta();
        assert_eq!(uncropped["coordinate_mapping"]["full_width"], 70);
        assert_eq!(uncropped["coordinate_mapping"]["crop"]["width"], 1.0);
        assert_eq!(uncropped["width"], 70);
    }

    #[test]
    fn uncropped_jpeg_p2560_passes_through_oriented_bytes_and_cascades_upright_thumbnail() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("portrait.jpg");
        // Encode a 400x200 landscape buffer and tag it with EXIF Orientation 6 (90° CW -> 200x400).
        let mut raw_jpeg = Vec::new();
        JpegEncoder::new_with_quality(&mut raw_jpeg, 90)
            .encode_image(&RgbImage::from_pixel(400, 200, Rgb([40, 120, 200])))
            .unwrap();
        let mut tiff = vec![0_u8; 8 + 2 + 12 + 4];
        tiff[0..4].copy_from_slice(b"II\x2a\x00");
        tiff[4..8].copy_from_slice(&8_u32.to_le_bytes());
        tiff[8..10].copy_from_slice(&1_u16.to_le_bytes());
        tiff[10..12].copy_from_slice(&0x0112_u16.to_le_bytes()); // Orientation
        tiff[12..14].copy_from_slice(&3_u16.to_le_bytes()); // SHORT
        tiff[14..18].copy_from_slice(&1_u32.to_le_bytes());
        tiff[18..20].copy_from_slice(&6_u16.to_le_bytes()); // Rotate90
        let mut app1 = Vec::new();
        app1.extend_from_slice(&[0xff, 0xe1]);
        let seg_len = (2 + 6 + tiff.len()) as u16;
        app1.extend_from_slice(&seg_len.to_be_bytes());
        app1.extend_from_slice(b"Exif\0\0");
        app1.extend_from_slice(&tiff);
        let mut oriented_jpeg = Vec::new();
        oriented_jpeg.extend_from_slice(&raw_jpeg[..2]);
        oriented_jpeg.extend_from_slice(&app1);
        oriented_jpeg.extend_from_slice(&raw_jpeg[2..]);
        std::fs::write(&path, &oriented_jpeg).unwrap();

        let p2560 = preview(&path, None, PreviewTier::P2560).unwrap();
        // Zero-reencode passthrough preserves exact source JPEG bytes while reporting oriented dims.
        assert_eq!(p2560.jpeg, oriented_jpeg);
        assert_eq!((p2560.width, p2560.height), (200, 400));
        let mapping = p2560.coordinate_mapping.as_ref().unwrap();
        assert_eq!(mapping["orientation"], 6);
        assert_eq!(mapping["full_width"], 200);
        assert_eq!(mapping["full_height"], 400);

        // A cached JPEG may still carry EXIF rotation. Bake it once, then
        // retain the same original space as direct local development.
        let mut recipe = EditRecipe::default();
        recipe.tone.exposure = 0.5;
        recipe.geometry.crop = Some(Crop {
            x: 0.25,
            y: 0.0,
            width: 0.5,
            height: 0.25,
        });
        let direct = preview_with_edit(&path, Some(&recipe), PreviewTier::T256, false).unwrap();
        let edited = p2560.with_edit(&recipe, PreviewTier::T256).unwrap();
        assert_eq!((edited.width, edited.height), (100, 100));
        assert_eq!(edited.coordinate_mapping, direct.coordinate_mapping);
        let mut legacy = p2560.clone();
        legacy.coordinate_mapping = None;
        assert_eq!(
            legacy.with_edit(&recipe, PreviewTier::T256).unwrap(),
            edited
        );

        // Cascading P2560 -> T256 must apply EXIF orientation so the re-encoded thumbnail is upright.
        let thumb = downsample_preview(&p2560, PreviewTier::T256).unwrap();
        assert_eq!((thumb.width, thumb.height), (128, 256));
        let decoded = image::load_from_memory(&thumb.jpeg).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (128, 256));

        // Direct T256 decode also produces upright 128x256 with full_width=200, full_height=400.
        let direct_thumb = preview(&path, None, PreviewTier::T256).unwrap();
        assert_eq!((direct_thumb.width, direct_thumb.height), (128, 256));
        let direct_mapping = direct_thumb.coordinate_mapping.as_ref().unwrap();
        assert_eq!(direct_mapping["full_width"], 200);
        assert_eq!(direct_mapping["full_height"], 400);
    }
}

#[cfg(test)]
mod remote_metadata_tests {
    use super::*;
    use std::io;

    struct BudgetReader {
        input: Cursor<Vec<u8>>,
        bytes: usize,
        exceeded: bool,
        fail_at: Option<u64>,
        reads: Vec<(u64, usize)>,
    }

    impl BudgetReader {
        fn new(bytes: Vec<u8>) -> Self {
            Self {
                input: Cursor::new(bytes),
                bytes: 0,
                exceeded: false,
                fail_at: None,
                reads: Vec::new(),
            }
        }
    }

    impl Read for BudgetReader {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            let position = self.input.position();
            if self.fail_at == Some(position) {
                return Err(io::Error::other("synthetic remote transport failure"));
            }
            if self.bytes + buffer.len() > 64 * 1024 {
                self.exceeded = true;
                return Err(io::Error::other("synthetic remote read budget exceeded"));
            }
            let count = self.input.read(buffer)?;
            self.bytes += count;
            self.reads.push((position, count));
            Ok(count)
        }
    }

    impl Seek for BudgetReader {
        fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
            self.input.seek(position)
        }
    }

    fn put16(bytes: &mut [u8], offset: usize, value: u16, little: bool) {
        bytes[offset..offset + 2].copy_from_slice(&if little {
            value.to_le_bytes()
        } else {
            value.to_be_bytes()
        });
    }

    fn put32(bytes: &mut [u8], offset: usize, value: u32, little: bool) {
        bytes[offset..offset + 4].copy_from_slice(&if little {
            value.to_le_bytes()
        } else {
            value.to_be_bytes()
        });
    }

    fn directory(bytes: &mut [u8], offset: usize, entries: &[(u16, u16, u32, u32)], little: bool) {
        put16(bytes, offset, entries.len() as u16, little);
        for (index, &(tag, kind, count, value)) in entries.iter().enumerate() {
            let start = offset + 2 + index * 12;
            put16(bytes, start, tag, little);
            put16(bytes, start + 2, kind, little);
            put32(bytes, start + 4, count, little);
            if kind == 3 && count == 1 {
                put16(bytes, start + 8, value as u16, little);
            } else {
                put32(bytes, start + 8, value, little);
            }
        }
    }

    fn padded_raw(little: bool) -> Vec<u8> {
        let mut jpeg = Vec::new();
        JpegEncoder::new_with_quality(&mut jpeg, 95)
            .encode_image(&RgbImage::from_pixel(12, 8, Rgb([200, 60, 20])))
            .unwrap();
        let mut bytes = vec![0; 30 * 1024 * 1024];
        bytes[..2].copy_from_slice(if little { b"II" } else { b"MM" });
        put16(&mut bytes, 2, 42, little);
        put32(&mut bytes, 4, 8, little);
        let exif_offset = 20 * 1024 * 1024;
        let lens_offset = 24 * 1024 * 1024;
        directory(
            &mut bytes,
            8,
            &[
                (0x010f, 2, 6, 256),
                (0x0110, 2, 10, 272),
                (0x0112, 3, 1, 6),
                (0x0201, 4, 1, 512),
                (0x0202, 4, 1, jpeg.len() as u32),
                (0x8769, 4, 1, exif_offset as u32),
                // The remote metadata reader must not follow GPS or MakerNotes.
                (0x8825, 4, 1, 28 * 1024 * 1024),
            ],
            little,
        );
        directory(
            &mut bytes,
            exif_offset,
            &[
                (0x829a, 5, 1, 304),
                (0x8827, 3, 1, 200),
                (0x9003, 2, 20, 320),
                (0x9011, 2, 7, 352),
                (0x927c, 7, 2 * 1024 * 1024, 26 * 1024 * 1024),
                (0x9291, 2, 4, if little { 0x00333231 } else { 0x31323300 }),
                (0xa434, 2, 14, lens_offset as u32),
                (0x9286, 7, 2 * 1024 * 1024, 26 * 1024 * 1024),
            ],
            little,
        );
        bytes[256..262].copy_from_slice(b"NIKON\0");
        bytes[272..282].copy_from_slice(b"NIKON Z30\0");
        put32(&mut bytes, 304, 1, little);
        put32(&mut bytes, 308, 125, little);
        bytes[320..340].copy_from_slice(b"2026:10:19 12:34:56\0");
        bytes[352..359].copy_from_slice(b"+08:00\0");
        bytes[lens_offset..lens_offset + 14].copy_from_slice(b"NIKKOR 16-50\0\0");
        bytes[512..512 + jpeg.len()].copy_from_slice(&jpeg);
        bytes
    }

    #[test]
    fn remote_preview_reads_sparse_raw_metadata_without_reading_the_container() {
        for little in [true, false] {
            let bytes = padded_raw(little);
            let length = bytes.len() as u64;
            let mut reader = BudgetReader::new(bytes);
            let value = remote_preview(&mut reader, length, None, PreviewTier::T256)
                .unwrap()
                .meta();
            assert!(!reader.exceeded, "optional EXIF attempted a full RAW read");
            assert!(reader.bytes < 8 * 1024, "reads: {}", reader.bytes);
            assert!(reader
                .reads
                .iter()
                .all(|(offset, _)| *offset < 26 * 1024 * 1024));
            let metadata = &value["inspection"]["metadata"];
            assert_eq!(metadata["Make"], "NIKON");
            assert_eq!(metadata["Camera"], "NIKON Z30");
            assert_eq!(metadata["Lens"], "NIKKOR 16-50");
            assert_eq!(metadata["Exposure"], "1/125 s");
            assert_eq!(metadata["ISO"], "200");
            assert_eq!(metadata["Captured"], "2026:10:19 12:34:56");
            assert_eq!(metadata["Capture Subsecond"], "123");
            assert_eq!(metadata["Capture Time Zone"], "+08:00");
            assert_eq!(value["coordinate_mapping"]["orientation"], 6);
            assert_eq!(value["width"], 8);
            assert_eq!(value["height"], 12);
            assert_eq!(value["histogram"]["pixels"], 96);
            assert_eq!(
                value["histogram"]["red"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|v| v.as_u64().unwrap())
                    .sum::<u64>(),
                96
            );
            assert!(metadata
                .as_object()
                .unwrap()
                .keys()
                .all(|name| !name.contains("MakerNote")
                    && !name.contains("UserComment")
                    && !name.contains("GPS")));
        }
    }

    #[test]
    fn remote_preview_preserves_transport_failure_from_optional_exif_reads() {
        let bytes = padded_raw(true);
        let length = bytes.len() as u64;
        let mut reader = BudgetReader::new(bytes);
        reader.fail_at = Some(24 * 1024 * 1024);
        let error = remote_preview(&mut reader, length, None, PreviewTier::T256).unwrap_err();
        assert!(format!("{error:#}").contains("synthetic remote transport failure"));
        assert!(!reader.exceeded);
    }

    #[test]
    fn remote_preview_omits_oversized_or_malformed_optional_metadata() {
        for malformed_directory in [false, true] {
            let mut bytes = padded_raw(true);
            if malformed_directory {
                put16(&mut bytes, 20 * 1024 * 1024, 513, true);
            } else {
                // The lens value is validly located but too large for remote metadata.
                put32(&mut bytes, 20 * 1024 * 1024 + 2 + 6 * 12 + 4, 5000, true);
            }
            let length = bytes.len() as u64;
            let mut reader = BudgetReader::new(bytes);
            let value = remote_preview(&mut reader, length, None, PreviewTier::T256)
                .unwrap()
                .meta();
            let metadata = &value["inspection"]["metadata"];
            assert_eq!(metadata["Camera"], "NIKON Z30");
            assert!(metadata.get("Lens").is_none());
            assert_eq!(value["histogram"]["pixels"], 96);
            assert!(!reader.exceeded);
            assert!(reader.bytes < 8 * 1024);
        }
    }
}

#[cfg(test)]
mod color_profile_tests {
    use super::*;

    fn gradient(width: u32, height: u32) -> RgbImage {
        RgbImage::from_fn(width, height, |x, y| {
            Rgb([(x % 256) as u8, (y % 256) as u8, ((x + y) % 256) as u8])
        })
    }

    fn jpeg(image: &RgbImage, icc: Option<&[u8]>) -> Vec<u8> {
        let mut bytes = Cursor::new(Vec::new());
        let mut encoder = JpegEncoder::new_with_quality(&mut bytes, 90);
        if let Some(icc) = icc {
            encoder.set_icc_profile(icc.to_vec()).unwrap();
        }
        encoder.encode_image(image).unwrap();
        bytes.into_inner()
    }

    fn embedded_icc(bytes: &[u8]) -> Option<Vec<u8>> {
        image::codecs::jpeg::JpegDecoder::new(Cursor::new(bytes))
            .unwrap()
            .icc_profile()
            .unwrap()
    }

    #[test]
    fn previews_keep_tier_size_crop_coverage_and_the_source_color_profile() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("wide.jpg");
        let icc = b"nebulume-test-profile".repeat(8);
        std::fs::write(&path, jpeg(&gradient(2000, 1200), Some(&icc))).unwrap();
        let preview = preview(&path, None, PreviewTier::T256).unwrap();
        assert_eq!((preview.width, preview.height), (256, 154));
        assert_eq!(embedded_icc(&preview.jpeg).as_deref(), Some(&icc[..]));
        // A quarter-width crop still fills the tier.
        let crop = Crop {
            x: 0.0,
            y: 0.0,
            width: 0.25,
            height: 1.0,
        };
        let cropped = super::preview(&path, Some(crop), PreviewTier::T256).unwrap();
        assert_eq!(cropped.height, 256);
        let output = temp.path().join("export.jpg");
        export(&path, None, &output).unwrap();
        let exported = std::fs::read(&output).unwrap();
        assert_eq!(image::load_from_memory(&exported).unwrap().width(), 2000);
        assert_eq!(embedded_icc(&exported).as_deref(), Some(&icc[..]));
    }

    #[test]
    fn photos_without_a_profile_stay_without_one() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("plain.jpg");
        std::fs::write(&path, jpeg(&gradient(640, 480), None)).unwrap();
        let preview = preview(&path, None, PreviewTier::T256).unwrap();
        assert_eq!(embedded_icc(&preview.jpeg), None);
    }
}
