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
pub mod ort_ffi;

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
        match raw
            .unwrap_or("jpg")
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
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
    ensure!(scale == 2 || scale == 4, "E_INVALID: 超分辨率倍率仅支持 2× 或 4×");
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
            ensure!(dir.is_dir(), "E_NOT_FOUND: 输出目录不存在：{}", dir.display());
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

/// Partition 1D span `[0, len)` into tiles of at most `tile_max` with exact `overlap` between
/// adjacent tiles. Edge tiles are NOT back-shifted so every interior overlap is strictly `overlap`.
fn tile_spans(len: u32, tile_max: u32, overlap: u32) -> Vec<(u32, u32)> {
    let tile_max = tile_max.max(overlap + 1);
    if len <= tile_max {
        return vec![(0, len)];
    }
    let stride = tile_max - overlap;
    let mut spans = Vec::new();
    let mut start = 0u32;
    loop {
        let end = (start + tile_max).min(len);
        spans.push((start, end));
        if end >= len {
            break;
        }
        start += stride;
    }
    spans
}

#[inline]
fn raised_cosine(dist: usize, blend_len: usize) -> f32 {
    if blend_len == 0 || dist >= blend_len {
        return 1.0;
    }
    0.5 * (1.0 - (std::f32::consts::PI * (dist as f32 + 0.5) / blend_len as f32).cos())
}

/// Bounded-memory row-strip tiled upscaler shared by ONNX & built-in engines.
/// Keeps only a cross-row overlap strip of height `overlap * scale` in `f32`, committing
/// finalized rows directly to the output `RgbImage`.
pub fn upscale_rgb_tiled<F, P>(
    src: &RgbImage,
    scale: u32,
    tile_max: u32,
    overlap: u32,
    cancel: Option<&AtomicBool>,
    mut process_tile: F,
    mut on_tile_done: P,
) -> Result<RgbImage>
where
    F: FnMut(&[u8], u32, u32) -> Result<Vec<u8>>,
    P: FnMut(usize, usize),
{
    let (src_w, src_h) = src.dimensions();
    let (dst_w, dst_h) = validate_output_bounds(src_w, src_h, scale)?;
    let xs = tile_spans(src_w, tile_max, overlap);
    let ys = tile_spans(src_h, tile_max, overlap);
    let total_tiles = xs.len() * ys.len();
    let mut completed = 0usize;

    let blend_px = (overlap * scale) as usize;
    let dst_w_us = dst_w as usize;
    let mut dst_buf = vec![0u8; dst_w_us * dst_h as usize * 3];

    // Cross-row overlap strip carried from the previous tile row into the next tile row
    let mut prev_strip_rgb: Vec<f32> = Vec::new();
    let mut prev_strip_w: Vec<f32> = Vec::new();
    let mut prev_strip_y0: usize = 0;
    let mut prev_strip_h: usize = 0;

    let src_raw = src.as_raw();
    let src_w_us = src_w as usize;

    for (ry, &(sy0, sy1)) in ys.iter().enumerate() {
        let th = sy1 - sy0;
        let has_top = ry > 0;
        let has_bottom = ry + 1 < ys.len();
        let out_y0 = (sy0 * scale) as usize;
        let out_th = (th * scale) as usize;

        // Accumulator for this single tile row: width = dst_w, height = out_th
        let mut row_rgb = vec![0.0f32; dst_w_us * out_th * 3];
        let mut row_w = vec![0.0f32; dst_w_us * out_th];

        // Seed top overlap region from previous tile row's bottom strip
        if has_top && prev_strip_h > 0 {
            let copy_rows = prev_strip_h.min(out_th);
            debug_assert_eq!(prev_strip_y0, out_y0);
            let rgb_len = copy_rows * dst_w_us * 3;
            let w_len = copy_rows * dst_w_us;
            row_rgb[..rgb_len].copy_from_slice(&prev_strip_rgb[..rgb_len]);
            row_w[..w_len].copy_from_slice(&prev_strip_w[..w_len]);
        }

        // Process all tiles in this row
        for (rx, &(sx0, sx1)) in xs.iter().enumerate() {
            check_cancelled(cancel)?;
            let tw = sx1 - sx0;
            let has_left = rx > 0;
            let has_right = rx + 1 < xs.len();

            // Extract tile RGB
            let mut tile_in = vec![0u8; (tw as usize) * (th as usize) * 3];
            for ty in 0..th as usize {
                let s_off = ((sy0 as usize + ty) * src_w_us + sx0 as usize) * 3;
                let d_off = ty * (tw as usize) * 3;
                let row_bytes = (tw as usize) * 3;
                tile_in[d_off..d_off + row_bytes]
                    .copy_from_slice(&src_raw[s_off..s_off + row_bytes]);
            }

            let tile_out = process_tile(&tile_in, tw, th)?;
            let out_tw = (tw * scale) as usize;
            let out_x0 = (sx0 * scale) as usize;
            ensure!(
                tile_out.len() == out_tw * out_th * 3,
                "E_INVALID: 分块输出缓冲尺寸不匹配"
            );

            // Precompute 1D feathering ramps for this tile
            let mut wx = vec![1.0f32; out_tw];
            if has_left {
                let lim = blend_px.min(out_tw);
                for x in 0..lim {
                    wx[x] *= raised_cosine(x, lim);
                }
            }
            if has_right {
                let lim = blend_px.min(out_tw);
                for x in 0..lim {
                    wx[out_tw - 1 - x] *= raised_cosine(x, lim);
                }
            }

            let mut wy = vec![1.0f32; out_th];
            if has_top {
                let lim = blend_px.min(out_th);
                for y in 0..lim {
                    wy[y] *= raised_cosine(y, lim);
                }
            }
            if has_bottom {
                let lim = blend_px.min(out_th);
                for y in 0..lim {
                    wy[out_th - 1 - y] *= raised_cosine(y, lim);
                }
            }

            // Accumulate weighted tile into row strip
            for ty in 0..out_th {
                let wy_val = wy[ty];
                let t_row = ty * out_tw * 3;
                let r_row = ty * dst_w_us;
                for tx in 0..out_tw {
                    let w = wy_val * wx[tx];
                    let tp = t_row + tx * 3;
                    let rp = r_row + out_x0 + tx;
                    let rp3 = rp * 3;
                    row_rgb[rp3] += tile_out[tp] as f32 * w;
                    row_rgb[rp3 + 1] += tile_out[tp + 1] as f32 * w;
                    row_rgb[rp3 + 2] += tile_out[tp + 2] as f32 * w;
                    row_w[rp] += w;
                }
            }

            completed += 1;
            on_tile_done(completed, total_tiles);
        }

        // Commit finalized rows of this tile row directly into dst_buf
        let keep_bottom = if has_bottom { blend_px.min(out_th) } else { 0 };
        let commit_rows = out_th - keep_bottom;
        for ly in 0..commit_rows {
            let gy = out_y0 + ly;
            let d_row = gy * dst_w_us * 3;
            let r_row = ly * dst_w_us;
            for x in 0..dst_w_us {
                let w = row_w[r_row + x];
                let inv = if w > 1e-6 { 1.0 / w } else { 0.0 };
                let rp3 = (r_row + x) * 3;
                let dp3 = d_row + x * 3;
                dst_buf[dp3] = (row_rgb[rp3] * inv + 0.5).clamp(0.0, 255.0) as u8;
                dst_buf[dp3 + 1] = (row_rgb[rp3 + 1] * inv + 0.5).clamp(0.0, 255.0) as u8;
                dst_buf[dp3 + 2] = (row_rgb[rp3 + 2] * inv + 0.5).clamp(0.0, 255.0) as u8;
            }
        }

        // Carry bottom overlap strip to the next tile row
        if keep_bottom > 0 {
            let start_row = commit_rows;
            prev_strip_y0 = out_y0 + start_row;
            prev_strip_h = keep_bottom;
            prev_strip_rgb = row_rgb[start_row * dst_w_us * 3..].to_vec();
            prev_strip_w = row_w[start_row * dst_w_us..].to_vec();
        } else {
            prev_strip_h = 0;
            prev_strip_rgb.clear();
            prev_strip_w.clear();
        }
    }

    RgbImage::from_raw(dst_w, dst_h, dst_buf)
        .ok_or_else(|| anyhow!("E_INTERNAL: 无法构造超分目标图像缓冲"))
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
                fallback_reason = Some(format!(
                    "未安装 ONNX Runtime 与 {}× 模型包",
                    options.scale
                ));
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
    let active_edit = options.apply_edits.then_some(edit).flatten();
    let (mut src_rgb, out_icc, target_gamut) = imaging::render_edited_rgb_for_export_ai(
        source_path,
        active_edit,
        options.color_space,
        ai_packs,
    )?;
    let (src_w, src_h) = src_rgb.dimensions();
    let (_dst_w, _dst_h) = validate_output_bounds(src_w, src_h, options.scale)?;
    check_cancelled(cancel)?;

    // 2. For ONNX models trained in sRGB, run inference in sRGB then convert back to target gamut
    let onnx_needs_gamut_roundtrip =
        onnx_session.is_some() && target_gamut != KnownGamut::Srgb;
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
            |tile, tw, th| Ok(builtin::upscale_tile(tile, tw, th, options.scale, target_gamut)),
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
        assert_eq!(validate_output_bounds(6000, 4000, 2).unwrap(), (12000, 8000));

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
        let img = RgbImage::from_fn(48, 32, |x, y| {
            Rgb([(x * 4) as u8, (y * 6) as u8, 128])
        });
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
}
