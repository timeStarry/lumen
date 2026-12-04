//! Explicit non-destructive AI Super-Resolution derived-photo pipeline.
//!
//! Design invariants:
//! - Never overwrites or mutates the source photo or its recipe.
//! - Applies current non-destructive `EditRecipe` + `Crop` before upscaling so sensor denoise,
//!   white balance, and optics run at native scale and cropping reduces RAM/compute.
//! - Runs through a unified bounded-memory row-strip `512x512` (+`32px` overlap) raised-cosine
//!   feathered tiling engine shared by both local ONNX Runtime (`ort_ffi`) and the honest pure-Rust
//!   built-in high-detail engine (`builtin:lanczos_detail`).
//! - Enforces hard safety bounds (`MAX_SR_OUTPUT_EDGE = 16384`, `MAX_SR_OUTPUT_PIXELS = 150 MP`),
//!   supports mid-tile cancellation, and writes atomically via `NamedTempFile::persist_noclobber`.

pub mod builtin;
pub mod cache;
pub mod ort_ffi;

pub use cache::{
    clear_memory_cache, gamut_from_tag, gamut_to_tag, has_memory_cache_entries,
    lookup_super_res_base, probe_super_res_cache_meta, resolve_super_res_base, SuperResBaseContext,
    SuperResBaseMeta, SuperResBaseOutcome,
};

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{anyhow, bail, ensure, Context, Result};
use image::{
    codecs::{
        jpeg::JpegEncoder,
        png::{CompressionType, FilterType as PngFilterType, PngEncoder},
        tiff::TiffEncoder,
    },
    ImageEncoder, RgbImage,
};
use serde::{Deserialize, Serialize};

use crate::{
    ai_packs::AiPackManager,
    icc::{self, KnownGamut},
    imaging::{self, ExportColorSpace},
    EditRecipe,
};

pub const MAX_SR_OUTPUT_EDGE: u32 = 16_384;
pub const MAX_SR_OUTPUT_PIXELS: u64 = 150_000_000;
pub const SR_TILE_SIZE: u32 = 512;
pub const SR_TILE_OVERLAP: u32 = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SuperResFormat {
    Jpeg,
    Png,
    Tiff,
}

impl SuperResFormat {
    pub fn parse(raw: Option<&str>) -> Result<Self> {
        match raw.unwrap_or("jpg").trim().to_ascii_lowercase().as_str() {
            "jpg" | "jpeg" => Ok(Self::Jpeg),
            "png" => Ok(Self::Png),
            "tif" | "tiff" => Ok(Self::Tiff),
            other => bail!("E_INVALID: 不支持的超分输出格式 '{other}'（可选 jpg / png / tiff）"),
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Jpeg => "jpg",
            Self::Png => "png",
            Self::Tiff => "tiff",
        }
    }

    pub fn as_str(self) -> &'static str {
        self.extension()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SuperResOutputMode {
    Alongside,
    Subfolder,
    Custom,
}

impl SuperResOutputMode {
    pub fn parse(raw: Option<&str>) -> Result<Self> {
        match raw
            .unwrap_or("alongside")
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "alongside" => Ok(Self::Alongside),
            "subfolder" => Ok(Self::Subfolder),
            "custom" => Ok(Self::Custom),
            other => bail!("E_INVALID: 不支持的保存位置模式 '{other}'"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct SuperResOptions {
    pub scale: u32,
    pub format: SuperResFormat,
    pub quality: u8,
    pub color_space: ExportColorSpace,
    pub apply_edits: bool,
    pub output_mode: SuperResOutputMode,
    pub subfolder_name: String,
    pub output_dir: Option<PathBuf>,
}

impl Default for SuperResOptions {
    fn default() -> Self {
        Self {
            scale: 2,
            format: SuperResFormat::Jpeg,
            quality: 95,
            color_space: ExportColorSpace::Preserve,
            apply_edits: true,
            output_mode: SuperResOutputMode::Alongside,
            subfolder_name: "SuperRes".to_owned(),
            output_dir: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SuperResProgress {
    pub phase: String,
    pub completed_tiles: usize,
    pub total_tiles: usize,
    pub percent: u8,
    pub engine: String,
    pub execution_provider: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SuperResRenderResult {
    pub path: String,
    pub source_width: u32,
    pub source_height: u32,
    pub width: u32,
    pub height: u32,
    pub scale: u32,
    pub format: String,
    pub engine: String,
    pub execution_provider: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fallback_reason: Option<String>,
    pub tiles: usize,
}

pub fn pack_id_for_scale(scale: u32) -> Result<&'static str> {
    match scale {
        2 => Ok("sr-2x"),
        4 => Ok("sr-4x"),
        other => bail!("E_INVALID: 超分辨率倍率仅支持 2 或 4（收到 {other}）"),
    }
}

pub fn validate_output_bounds(src_w: u32, src_h: u32, scale: u32) -> Result<(u32, u32)> {
    ensure!(
        scale == 2 || scale == 4,
        "E_INVALID: 超分辨率倍率仅支持 2× 或 4×"
    );
    ensure!(src_w > 0 && src_h > 0, "E_INVALID: 源图像尺寸无效");
    let dst_w = src_w.saturating_mul(scale);
    let dst_h = src_h.saturating_mul(scale);
    let pixels = (dst_w as u64).saturating_mul(dst_h as u64);
    ensure!(
        dst_w <= MAX_SR_OUTPUT_EDGE && dst_h <= MAX_SR_OUTPUT_EDGE && pixels <= MAX_SR_OUTPUT_PIXELS,
        "E_LIMIT: {}× 输出尺寸（{}×{}，{:.1} MP）超过安全上限（{} px / {} MP），请改用 2× 或先裁剪画面",
        scale,
        dst_w,
        dst_h,
        pixels as f64 / 1_000_000.0,
        MAX_SR_OUTPUT_EDGE,
        MAX_SR_OUTPUT_PIXELS / 1_000_000
    );
    Ok((dst_w, dst_h))
}

fn check_cancelled(cancel: Option<&AtomicBool>) -> Result<()> {
    if cancel.is_some_and(|flag| flag.load(Ordering::Acquire)) {
        bail!("E_CANCELLED: 已取消超分辨率处理");
    }
    Ok(())
}

/// Computes non-overwriting destination path: `<stem>_SR{scale}x.<ext>` or `_SR{scale}x_2.._999`.
pub fn allocate_destination_path(
    source_path: &Path,
    options: &SuperResOptions,
) -> Result<(PathBuf, bool)> {
    let stem = source_path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("photo");
    let ext = options.format.extension();

    let (target_dir, create_dir) = match options.output_mode {
        SuperResOutputMode::Alongside => {
            let parent = source_path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .ok_or_else(|| anyhow!("E_INVALID: 无法确定原片所在目录"))?;
            (parent.to_path_buf(), false)
        }
        SuperResOutputMode::Subfolder => {
            let parent = source_path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .ok_or_else(|| anyhow!("E_INVALID: 无法确定原片所在目录"))?;
            let clean_sub = options
                .subfolder_name
                .trim()
                .trim_matches(|c| c == '/' || c == '\\');
            ensure!(
                !clean_sub.is_empty()
                    && !clean_sub.contains("..")
                    && !clean_sub.contains('/')
                    && !clean_sub.contains('\\'),
                "E_INVALID: 无效的子文件夹名称"
            );
            (parent.join(clean_sub), true)
        }
        SuperResOutputMode::Custom => {
            let dir = options
                .output_dir
                .as_ref()
                .ok_or_else(|| anyhow!("E_INVALID: 自定义保存模式必须指定 output_dir"))?;
            ensure!(
                dir.is_dir(),
                "E_NOT_FOUND: 输出目录不存在：{}",
                dir.display()
            );
            (dir.clone(), false)
        }
    };

    if create_dir && !target_dir.exists() {
        fs::create_dir_all(&target_dir)
            .with_context(|| format!("E_IO: 无法创建超分输出目录 {}", target_dir.display()))?;
    }
    ensure!(
        target_dir.is_dir(),
        "E_NOT_FOUND: 超分输出目录不存在：{}",
        target_dir.display()
    );

    let first = target_dir.join(format!("{stem}_SR{}x.{ext}", options.scale));
    if !first.exists() {
        return Ok((first, create_dir));
    }
    for n in 2..=999u32 {
        let candidate = target_dir.join(format!("{stem}_SR{}x_{n}.{ext}", options.scale));
        if !candidate.exists() {
            return Ok((candidate, create_dir));
        }
    }
    bail!("E_EXISTS: 同名超分文件过多，请更换输出目录")
}

/// Bounded-memory row-strip tiled upscaler delegating to shared `ort_runtime::run_tiled_rgb`.
pub fn upscale_rgb_tiled<F, P>(
    src: &RgbImage,
    scale: u32,
    tile_max: u32,
    overlap: u32,
    cancel: Option<&AtomicBool>,
    process_tile: F,
    mut on_tile_done: P,
) -> Result<RgbImage>
where
    F: FnMut(&[u8], u32, u32) -> Result<Vec<u8>>,
    P: FnMut(usize, usize),
{
    let (src_w, src_h) = src.dimensions();
    let _ = validate_output_bounds(src_w, src_h, scale)?;
    let never_cancel = AtomicBool::new(false);
    crate::ort_runtime::run_tiled_rgb(
        src,
        scale,
        tile_max,
        overlap,
        cancel.unwrap_or(&never_cancel),
        process_tile,
        |done, total| on_tile_done(done as usize, total as usize),
    )
}

/// Runs end-to-end super-resolution on a local image file and writes the derived file atomically.
pub fn super_res_file<P>(
    source_path: &Path,
    edit: Option<&EditRecipe>,
    options: &SuperResOptions,
    ai_packs: Option<&AiPackManager>,
    cancel: Option<&AtomicBool>,
    mut on_progress: P,
) -> Result<SuperResRenderResult>
where
    P: FnMut(SuperResProgress),
{
    let pack_id = pack_id_for_scale(options.scale)?;
    ensure!(
        (30..=100).contains(&options.quality),
        "E_INVALID: JPEG 品质需在 30..=100 之间"
    );
    check_cancelled(cancel)?;

    // Determine engine up front (try ONNX if runtime + installed pack are ready, else honest fallback)
    let mut onnx_session: Option<std::sync::Arc<ort_ffi::OrtSuperResSession>> = None;
    let mut engine = builtin::BUILTIN_ENGINE_ID.to_owned();
    let mut execution_provider = "builtin".to_owned();
    let mut fallback_reason: Option<String> = None;

    if let Some(packs) = ai_packs {
        let rt_res = packs.resolved_runtime();
        let model_path = packs.resolve_installed_pack_path(pack_id);
        match (rt_res, model_path) {
            (Some((rt, load_mode, _)), Some(model)) => {
                match ort_ffi::OrtSuperResSession::open_cached(&rt, load_mode, &model) {
                    Ok(sess) => {
                        engine = format!("onnx:{pack_id}");
                        execution_provider = sess.provider().to_owned();
                        onnx_session = Some(sess);
                    }
                    Err(err) => {
                        fallback_reason = Some(format!("ONNX 初始化失败，已回退内置引擎：{err}"));
                    }
                }
            }
            (None, None) => {
                fallback_reason = Some(format!("未安装 ONNX Runtime 与 {}× 模型包", options.scale));
            }
            (None, Some(_)) => {
                fallback_reason = Some("未检测到 ONNX Runtime 运行库".to_owned());
            }
            (Some(_), None) => {
                fallback_reason = Some(format!("未安装 {}× 超分模型包", options.scale));
            }
        }
    } else {
        fallback_reason = Some("未配置 AI 模型管理器".to_owned());
    }

    on_progress(SuperResProgress {
        phase: "decode".to_owned(),
        completed_tiles: 0,
        total_tiles: 1,
        percent: 2,
        engine: engine.clone(),
        execution_provider: execution_provider.clone(),
    });

    // 1. Decode full-res upright + apply non-destructive EditRecipe & Crop
    // Clear recipe's own `super_res.scale` so CLI explicit `--scale` never double-upscales.
    let stripped_edit = options.apply_edits.then_some(edit).flatten().map(|r| {
        let mut cloned = r.clone();
        cloned.super_res.scale = 1;
        cloned
    });
    let (mut src_rgb, out_icc, target_gamut) = imaging::render_edited_rgb_for_export_ai(
        source_path,
        stripped_edit.as_ref(),
        options.color_space,
        ai_packs,
    )?;
    let (src_w, src_h) = src_rgb.dimensions();
    let (_dst_w, _dst_h) = validate_output_bounds(src_w, src_h, options.scale)?;
    check_cancelled(cancel)?;

    // 2. For ONNX models trained in sRGB, run inference in sRGB then convert back to target gamut
    let onnx_needs_gamut_roundtrip = onnx_session.is_some() && target_gamut != KnownGamut::Srgb;
    if onnx_needs_gamut_roundtrip {
        icc::convert_rgb_image(&mut src_rgb, target_gamut, KnownGamut::Srgb);
    }

    // Determine tile budget (respect fixed spatial dims on static ONNX models without clamping up!)
    let tile_max = onnx_session
        .as_ref()
        .and_then(|s| s.fixed_tile_hw())
        .map(|(fh, fw)| fh.min(fw).min(SR_TILE_SIZE))
        .unwrap_or(SR_TILE_SIZE);
    let overlap = SR_TILE_OVERLAP.min(tile_max / 4).max(4);

    // 3. Tiled super-resolution
    let mut total_tiles_done = 0usize;
    let mut dst_rgb = if let Some(sess) = &onnx_session {
        let eng_clone = engine.clone();
        let ep_clone = execution_provider.clone();
        upscale_rgb_tiled(
            &src_rgb,
            options.scale,
            tile_max,
            overlap,
            cancel,
            |tile, tw, th| sess.infer_tile(tile, tw, th, options.scale, 1),
            |done, total| {
                total_tiles_done = total;
                let pct = 5 + ((done * 87) / total.max(1)).min(87);
                on_progress(SuperResProgress {
                    phase: "upscale".to_owned(),
                    completed_tiles: done,
                    total_tiles: total,
                    percent: pct as u8,
                    engine: eng_clone.clone(),
                    execution_provider: ep_clone.clone(),
                });
            },
        )?
    } else {
        let eng_clone = engine.clone();
        let ep_clone = execution_provider.clone();
        upscale_rgb_tiled(
            &src_rgb,
            options.scale,
            tile_max,
            overlap,
            cancel,
            |tile, tw, th| {
                Ok(builtin::upscale_tile(
                    tile,
                    tw,
                    th,
                    options.scale,
                    target_gamut,
                ))
            },
            |done, total| {
                total_tiles_done = total;
                let pct = 5 + ((done * 87) / total.max(1)).min(87);
                on_progress(SuperResProgress {
                    phase: "upscale".to_owned(),
                    completed_tiles: done,
                    total_tiles: total,
                    percent: pct as u8,
                    engine: eng_clone.clone(),
                    execution_provider: ep_clone.clone(),
                });
            },
        )?
    };

    // Release source RGB & ONNX session/GPU buffers immediately before encoding to minimize peak RAM.
    drop(src_rgb);
    drop(onnx_session);

    if onnx_needs_gamut_roundtrip && options.format != SuperResFormat::Tiff {
        icc::convert_rgb_image(&mut dst_rgb, KnownGamut::Srgb, target_gamut);
    }

    // `image 0.25.6` TiffEncoder does not support `set_icc_profile`: convert wide-gamut TIFFs
    // honestly to sRGB so untagged TIFF files never render with shifted colors (ONNX output is
    // already sRGB when `onnx_needs_gamut_roundtrip` is true).
    if options.format == SuperResFormat::Tiff
        && target_gamut != KnownGamut::Srgb
        && !onnx_needs_gamut_roundtrip
    {
        icc::convert_rgb_image(&mut dst_rgb, target_gamut, KnownGamut::Srgb);
    }

    check_cancelled(cancel)?;
    on_progress(SuperResProgress {
        phase: "encode".to_owned(),
        completed_tiles: total_tiles_done,
        total_tiles: total_tiles_done.max(1),
        percent: 94,
        engine: engine.clone(),
        execution_provider: execution_provider.clone(),
    });

    // 4. Atomic no-clobber write with collision retry so concurrent writes never waste a full render
    let (mut destination, _created) = allocate_destination_path(source_path, options)?;
    let parent = destination
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();
    let mut temp = tempfile::NamedTempFile::new_in(&parent)?;
    let (out_w, out_h) = dst_rgb.dimensions();

    match options.format {
        SuperResFormat::Jpeg => {
            let mut encoder = JpegEncoder::new_with_quality(temp.as_file_mut(), options.quality);
            if let Some(icc_bytes) = out_icc {
                let _ = encoder.set_icc_profile(icc_bytes);
            }
            encoder.encode_image(&dst_rgb)?;
        }
        SuperResFormat::Png => {
            let mut encoder = PngEncoder::new_with_quality(
                temp.as_file_mut(),
                CompressionType::Fast,
                PngFilterType::Adaptive,
            );
            if let Some(icc_bytes) = out_icc {
                let _ = encoder.set_icc_profile(icc_bytes);
            }
            encoder.write_image(
                dst_rgb.as_raw(),
                out_w,
                out_h,
                image::ExtendedColorType::Rgb8,
            )?;
        }
        SuperResFormat::Tiff => {
            let encoder = TiffEncoder::new(temp.as_file_mut());
            encoder.write_image(
                dst_rgb.as_raw(),
                out_w,
                out_h,
                image::ExtendedColorType::Rgb8,
            )?;
        }
    }
    temp.as_file().sync_all()?;

    let stem = source_path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("photo");
    let ext = options.format.extension();
    let mut persisted_path = destination.clone();
    let mut pending_temp = Some(temp);
    for attempt in 1..=999u32 {
        let candidate = if attempt == 1 {
            destination.clone()
        } else {
            parent.join(format!("{stem}_SR{}x_{attempt}.{ext}", options.scale))
        };
        let t = pending_temp.take().unwrap();
        match t.persist_noclobber(&candidate) {
            Ok(_) => {
                persisted_path = candidate;
                break;
            }
            Err(err) if err.error.kind() == std::io::ErrorKind::AlreadyExists && attempt < 999 => {
                pending_temp = Some(err.file);
                destination = candidate;
                continue;
            }
            Err(err) => {
                return Err(anyhow!(
                    "E_EXISTS_OR_IO: 无法在不覆盖既有文件的前提下保存超分图：{}",
                    err.error
                ));
            }
        }
    }

    let display_path =
        dunce::canonicalize(&persisted_path).unwrap_or_else(|_| persisted_path.clone());
    on_progress(SuperResProgress {
        phase: "done".to_owned(),
        completed_tiles: total_tiles_done,
        total_tiles: total_tiles_done.max(1),
        percent: 100,
        engine: engine.clone(),
        execution_provider: execution_provider.clone(),
    });

    Ok(SuperResRenderResult {
        path: display_path.to_string_lossy().into_owned(),
        source_width: src_w,
        source_height: src_h,
        width: out_w,
        height: out_h,
        scale: options.scale,
        format: options.format.as_str().to_owned(),
        engine,
        execution_provider,
        fallback_reason,
        tiles: total_tiles_done,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgb;
    use tempfile::tempdir;

    #[test]
    fn tiled_upscaler_preserves_smooth_gradient_across_tile_seams() {
        // 160x120 smooth linear gradient upscaled with 64px tiles & 16px overlap -> 3x2 = 6 tiles
        let w = 160u32;
        let h = 120u32;
        let src = RgbImage::from_fn(w, h, |x, y| {
            let r = ((x as f32 / (w - 1) as f32) * 220.0 + 16.0) as u8;
            let g = ((y as f32 / (h - 1) as f32) * 200.0 + 24.0) as u8;
            let b = (((x + y) as f32 / (w + h) as f32) * 180.0 + 30.0) as u8;
            Rgb([r, g, b])
        });

        let mut reported = Vec::new();
        let out = upscale_rgb_tiled(
            &src,
            2,
            64,
            16,
            None,
            |tile, tw, th| Ok(builtin::upscale_tile(tile, tw, th, 2, KnownGamut::Srgb)),
            |done, total| reported.push((done, total)),
        )
        .unwrap();

        assert_eq!(out.dimensions(), (w * 2, h * 2));
        assert_eq!(reported.last(), Some(&(9, 9)));

        // Check max adjacent pixel jump along interior rows/columns (no tile seam discontinuity!)
        for y in 2..(out.height() - 2) {
            for x in 2..(out.width() - 2) {
                let a = out.get_pixel(x, y);
                let b = out.get_pixel(x + 1, y);
                let c = out.get_pixel(x, y + 1);
                for ch in 0..3 {
                    assert!(
                        (a[ch] as i32 - b[ch] as i32).abs() <= 4,
                        "Horizontal seam jump at ({x},{y}) ch {ch}: {} vs {}",
                        a[ch],
                        b[ch]
                    );
                    assert!(
                        (a[ch] as i32 - c[ch] as i32).abs() <= 4,
                        "Vertical seam jump at ({x},{y}) ch {ch}: {} vs {}",
                        a[ch],
                        c[ch]
                    );
                }
            }
        }
    }

    #[test]
    fn enforces_safety_bounds_and_cancellation() {
        // 8000x6000 (48 MP) x 4 -> 32000x24000 (768 MP) rejected immediately
        let err = validate_output_bounds(8000, 6000, 4).unwrap_err();
        assert!(err.to_string().contains("E_LIMIT"));

        // 6000x4000 (24 MP) x 2 -> 12000x8000 (96 MP) allowed
        assert_eq!(
            validate_output_bounds(6000, 4000, 2).unwrap(),
            (12000, 8000)
        );

        // Mid-tile cancellation aborts cleanly
        let src = RgbImage::from_pixel(128, 128, Rgb([120, 140, 160]));
        let cancel = AtomicBool::new(false);
        let err = upscale_rgb_tiled(
            &src,
            2,
            64,
            16,
            Some(&cancel),
            |tile, tw, th| {
                cancel.store(true, Ordering::Release);
                Ok(builtin::upscale_tile(tile, tw, th, 2, KnownGamut::Srgb))
            },
            |_, _| {},
        )
        .unwrap_err();
        assert!(err.to_string().contains("E_CANCELLED"));
    }

    #[test]
    fn super_res_file_writes_unique_non_overwriting_files_in_all_formats() {
        let dir = tempdir().unwrap();
        let src_path = dir.path().join("DSC_0001.jpg");
        let img = RgbImage::from_fn(48, 32, |x, y| Rgb([(x * 4) as u8, (y * 6) as u8, 128]));
        img.save(&src_path).unwrap();

        let opts = SuperResOptions::default();
        let r1 = super_res_file(&src_path, None, &opts, None, None, |_| {}).unwrap();
        assert_eq!((r1.width, r1.height), (96, 64));
        assert_eq!(r1.engine, builtin::BUILTIN_ENGINE_ID);
        assert!(r1.path.ends_with("DSC_0001_SR2x.jpg"));

        // Second run must NOT overwrite first file
        let r2 = super_res_file(&src_path, None, &opts, None, None, |_| {}).unwrap();
        assert!(r2.path.ends_with("DSC_0001_SR2x_2.jpg"));
        assert!(Path::new(&r1.path).is_file());
        assert!(Path::new(&r2.path).is_file());

        // 4x PNG in subfolder
        let png_opts = SuperResOptions {
            scale: 4,
            format: SuperResFormat::Png,
            output_mode: SuperResOutputMode::Subfolder,
            ..Default::default()
        };
        let r3 = super_res_file(&src_path, None, &png_opts, None, None, |_| {}).unwrap();
        assert_eq!((r3.width, r3.height), (192, 128));
        assert!(Path::new(&r3.path).is_file());
        assert!(r3.path.contains("SuperRes"));
    }

    #[test]
    fn non_destructive_super_res_cache_preview_and_export_work_end_to_end() {
        let dir = tempdir().unwrap();
        let src_path = dir.path().join("DSC_CACHE.png");
        let cache_root = dir.path().join("data");
        let packs = crate::ai_packs::AiPackManager::open(&cache_root);
        let img = image::RgbImage::from_fn(160, 120, |x, y| {
            image::Rgb([
                ((x * 3) % 256) as u8,
                ((y * 2) % 256) as u8,
                ((x + y) % 256) as u8,
            ])
        });
        image::DynamicImage::ImageRgb8(img).save(&src_path).unwrap();

        // Cold preview must fail fast with E_CACHE_MISS
        let miss = crate::imaging::preview_super_res_base_cached(
            &src_path,
            2,
            crate::PreviewTier::P2560,
            None,
            &packs,
        );
        assert!(miss.is_err());
        assert!(miss.unwrap_err().to_string().contains("E_CACHE_MISS"));

        // Prepare populates L1 + L2 cache
        let mut phases = Vec::new();
        let prep1 = crate::imaging::prepare_super_res_base_for_path(
            &src_path,
            2,
            false,
            &packs,
            None,
            |p| phases.push(p.phase.clone()),
        )
        .unwrap();
        assert!(!prep1.cached);
        assert_eq!((prep1.source_width, prep1.source_height), (160, 120));
        assert_eq!((prep1.width, prep1.height), (320, 240));
        assert!(phases.iter().any(|p| p == "done"));

        // Second prepare is an instant cache hit
        let prep2 = crate::imaging::prepare_super_res_base_for_path(
            &src_path,
            2,
            true,
            &packs,
            None,
            |_| {},
        )
        .unwrap();
        assert!(prep2.cached);
        assert_eq!((prep2.width, prep2.height), (320, 240));

        // Warm cached preview respects max_edge cap (>=256) and returns full super-res logical dimensions
        let prev = crate::imaging::preview_super_res_base_cached(
            &src_path,
            2,
            crate::PreviewTier::Full,
            Some(256),
            &packs,
        )
        .unwrap();
        assert_eq!((prev.width, prev.height), (256, 192));
        let mapping = prev.coordinate_mapping.unwrap();
        assert_eq!(mapping["full_width"].as_u64(), Some(320));
        assert_eq!(mapping["full_height"].as_u64(), Some(240));

        // Export with non-destructive super_res=2 + AI denoise outputs 2x dimensions cleanly
        let mut recipe = EditRecipe::default();
        recipe.super_res.scale = 2;
        recipe.tone.exposure = 0.25;
        recipe.detail.denoise_mode = "ai".to_string();
        recipe.detail.luma = 40.0;
        let out_jpg = dir.path().join("exported_sr2.jpg");
        crate::imaging::export_with_edit_ai(
            &src_path,
            Some(&recipe),
            &out_jpg,
            crate::imaging::ExportOptions::default(),
            Some(&packs),
        )
        .unwrap();
        let exported = image::open(&out_jpg).unwrap();
        assert_eq!((exported.width(), exported.height()), (320, 240));
    }
}
