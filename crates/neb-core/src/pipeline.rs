//! Physically-grounded `f32` linear-light non-destructive photo editing pipeline,
//! diagnostic image analysis, and AI Vision Proxy rendering utilities.
//!
//! Processing order matches the WebGL2 interactive shader (`webgl-engine.ts`) so
//! live 60fps previews and final CPU exports stay perceptually aligned:
//! 1. Linearize (`u8` source gamut -> linear `f32` RGB)
//! 2. Optional Tier 0 Chroma & Luma Denoise (skipped when both are 0)
//! 3. Combined Optics + Geometric inverse resample (distortion, vignetting, rotate_90,
//!    free straighten angle, flip_h/flip_v, crop in a single Catmull-Rom pass)
//! 4. Bradford White Balance + Exposure (`* 2^EV`)
//! 5. Multi-scale Highlights/Shadows + Whites/Blacks + Mid-gray Contrast S-curve
//! 6. Tone Curve (Master RGB -> per-channel R/G/B Fritsch-Carlson LUT)
//! 7. 8-Band HSL Color Mixer (partition-of-unity hue bands in OKLab + linear luminance)
//! 8. OKLab Vibrance (with skin-hue protection) + Saturation
//! 9. Parametric Local Masks (Linear / Radial / Luma Range / Color Range + local grade)
//! 10. Edge-masked Unsharp Mask sharpness
//! 11. Soft highlight roll-off + target gamut encode

use std::collections::BTreeMap;

use image::{Rgb, RgbImage};
use serde::{Deserialize, Serialize};

use crate::{
    edit::{
        CalibrationEdit, ColorGradingEdit, ColorWheel, EditRecipe, GeometryEdit, GrainEdit,
        HslEdit, MaskLayer, MaskShape, VignetteEdit, WhiteBalanceEdit,
    },
    icc::{gamut_to_linear, linear_to_gamut, KnownGamut},
    Crop,
};

/// Parallel row-band executor using `std::thread::scope` (zero external crate dependency).
fn par_rows_mut<T: Send>(slice: &mut [T], row_stride: usize, f: impl Fn(usize, &mut [T]) + Sync) {
    if row_stride == 0 || slice.is_empty() {
        return;
    }
    let total_rows = slice.len() / row_stride;
    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .min(8);
    if threads <= 1 || total_rows < 64 {
        for (y, row) in slice.chunks_exact_mut(row_stride).enumerate() {
            f(y, row);
        }
        return;
    }
    let band_rows = total_rows.div_ceil(threads);
    let band_elems = band_rows * row_stride;
    let f_ref = &f;
    std::thread::scope(|s| {
        for (band_idx, band) in slice.chunks_mut(band_elems).enumerate() {
            let y_start = band_idx * band_rows;
            s.spawn(move || {
                for (dy, row) in band.chunks_exact_mut(row_stride).enumerate() {
                    f_ref(y_start + dy, row);
                }
            });
        }
    });
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AiProxyProfile {
    /// 512px long edge, sRGB, q72 (~25-40 KB) — fast batch culling / triage.
    AiTriage,
    /// 1024px long edge, sRGB, q80 (~65-110 KB) — color/tone/crop editing.
    AiEdit,
    /// 1024px overview + 1:1 512px center/focus crop, sRGB, q82 — denoise/sharpness check.
    AiDetail,
}

impl AiProxyProfile {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "ai-triage" | "triage" => Some(Self::AiTriage),
            "ai-edit" | "edit" => Some(Self::AiEdit),
            "ai-detail" | "detail" => Some(Self::AiDetail),
            _ => None,
        }
    }

    pub fn max_edge(self) -> u32 {
        match self {
            Self::AiTriage => 512,
            Self::AiEdit => 1024,
            Self::AiDetail => 1024,
        }
    }

    pub fn jpeg_quality(self) -> u8 {
        match self {
            Self::AiTriage => 72,
            Self::AiEdit => 80,
            Self::AiDetail => 82,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::AiTriage => "ai-triage",
            Self::AiEdit => "ai-edit",
            Self::AiDetail => "ai-detail",
        }
    }
}

/// Source pixel decoding strategy for AI Vision Proxies (`--source auto|raw|embedded`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiProxySource {
    /// `ai-triage` uses fast camera embedded JPEG; `ai-edit` and `ai-detail` use true sensor RAW
    /// demosaic so preview matches Darkroom and final export (falling back to embedded if unsupported).
    #[default]
    Auto,
    /// Prefer true sensor RAW demosaic for every profile.
    Raw,
    /// Prefer fast camera embedded JPEG preview for every profile.
    Embedded,
}

impl AiProxySource {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "raw" | "sensor" => Some(Self::Raw),
            "embedded" | "camera" => Some(Self::Embedded),
            _ => None,
        }
    }

    pub fn prefers_embedded(self, profile: AiProxyProfile) -> bool {
        match self {
            Self::Auto => matches!(profile, AiProxyProfile::AiTriage),
            Self::Raw => false,
            Self::Embedded => true,
        }
    }
}

/// Compact quantitative diagnostics designed for both auto algorithms and AI Agents.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImageAnalysis {
    pub width: u32,
    pub height: u32,
    pub mean_luma: f64,
    pub median_luma: f64,
    pub shadow_clip_pct: f64,
    pub highlight_clip_pct: f64,
    pub dynamic_range_p02_p98: f64,
    pub mean_oklab_a: f64,
    pub mean_oklab_b: f64,
    pub mean_chroma: f64,
    /// Estimated high-frequency sensor noise (0..100 scale, higher = noisier).
    pub noise_score: f64,
    pub iso: Option<f64>,
    /// Compact 16-bin sRGB Rec.709 luminance histogram (percentage 0..100 per bin, shadows -> highlights).
    pub luma_hist_16: [f64; 16],
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
pub(crate) fn luma_709(r: f32, g: f32, b: f32) -> f32 {
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

#[inline]
fn srgb_to_linear_1(u: f32) -> f32 {
    if u <= 0.04045 {
        (u / 12.92).max(0.0)
    } else {
        ((u + 0.055) / 1.055).powf(2.4)
    }
}

#[inline]
fn linear_to_srgb_1(l: f32) -> f32 {
    let c = l.clamp(0.0, 1.0);
    if c <= 0.0031308 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

#[inline]
fn linear_to_srgb_ext(l: f32) -> f32 {
    if l <= 0.0 {
        0.0
    } else if l <= 0.0031308 {
        l * 12.92
    } else {
        1.055 * l.powf(1.0 / 2.4) - 0.055
    }
}

#[inline]
fn srgb_to_linear_ext(u: f32) -> f32 {
    if u <= 0.0 {
        0.0
    } else if u <= 0.04045 {
        u / 12.92
    } else {
        ((u + 0.055) / 1.055).powf(2.4)
    }
}

/// Gamut-preserving OKLab -> linear sRGB (constant-L ray projection when any channel goes negative).
#[inline]
#[allow(clippy::excessive_precision)]
pub(crate) fn oklab_to_linear_rgb_safe(l_ok: f32, a_ok: f32, b_ok: f32) -> [f32; 3] {
    let l_ = l_ok + 0.39633778 * a_ok + 0.21580376 * b_ok;
    let m_ = l_ok - 0.10556135 * a_ok - 0.06385417 * b_ok;
    let s_ = l_ok - 0.08948418 * a_ok - 1.29148555 * b_ok;
    let l3 = l_ * l_ * l_;
    let m3 = m_ * m_ * m_;
    let s3 = s_ * s_ * s_;
    let mut nr = 4.07674166 * l3 - 3.30771159 * m3 + 0.23096993 * s3;
    let mut ng = -1.26843800 * l3 + 2.60975740 * m3 - 0.34131940 * s3;
    let mut nb = -0.00419609 * l3 - 0.70341861 * m3 + 1.70761470 * s3;
    let mn = nr.min(ng).min(nb);
    if mn < 0.0 {
        let y = (l_ok * l_ok * l_ok).max(0.0);
        let t = (y / (y - mn).max(1e-6)).clamp(0.0, 1.0);
        nr = y + (nr - y) * t;
        ng = y + (ng - y) * t;
        nb = y + (nb - y) * t;
    }
    [nr.max(0.0), ng.max(0.0), nb.max(0.0)]
}

#[inline]
#[allow(clippy::excessive_precision)]
fn ok_hue_unit_rgb(hue_deg: f32) -> [f32; 3] {
    let rad = hue_deg.to_radians();
    let (b, a) = rad.sin_cos();
    let dl = 0.396_337_78 * a + 0.215_803_76 * b;
    let dm = -0.105_561_35 * a - 0.063_854_17 * b;
    let ds = -0.089_484_18 * a - 1.291_485_55 * b;
    let tr = 4.076_741_66 * dl - 3.307_711_59 * dm + 0.230_969_93 * ds;
    let tg = -1.268_438_00 * dl + 2.609_757_40 * dm - 0.341_319_40 * ds;
    let tb = -0.004_196_09 * dl - 0.703_418_61 * dm + 1.707_614_70 * ds;
    let y = luma_709(tr, tg, tb);
    let zr = tr - y;
    let zg = tg - y;
    let zb = tb - y;
    let len = (zr * zr + zg * zg + zb * zb).sqrt().max(1e-5);
    [zr / len, zg / len, zb / len]
}

/// Computes linear RGB multipliers for a `WhiteBalanceEdit` relative to 5500K neutral.
/// Identical math is used in the WebGL2 shader (`webgl-engine.ts`).
pub fn wb_linear_gains(wb: &WhiteBalanceEdit) -> [f32; 3] {
    if wb.is_identity() {
        return [1.0, 1.0, 1.0];
    }
    let temp = wb.temp.clamp(2000.0, 20000.0) as f32;
    let tint = wb.tint.clamp(-150.0, 150.0) as f32;

    // Mired shift relative to 5500K neutral daylight reference (perceptually uniform in K).
    let mired_ref = 1_000_000.0_f32 / 5500.0_f32;
    let mired_cur = 1_000_000.0_f32 / temp;
    // Positive warm shift (higher K -> warmer image in Lightroom convention!):
    // Raising Temperature slider in LR warms the photo (boosts R, reduces B).
    let warm = ((mired_ref - mired_cur) / 140.0).clamp(-1.35, 1.35);
    let tint_norm = (tint / 150.0).clamp(-1.0, 1.0);

    // Bradford-inspired smooth opponent gains in linear light
    let r = (2.0_f32).powf(warm * 0.52 + tint_norm * 0.22);
    let g = (2.0_f32).powf(-tint_norm * 0.34);
    let b = (2.0_f32).powf(-warm * 0.58 + tint_norm * 0.22);

    // Normalize to preserve Rec.709 luminance so WB changes don't shift exposure.
    let norm = luma_709(r, g, b).max(1e-4);
    [r / norm, g / norm, b / norm]
}

/// Linear sRGB -> OKLab (`L`, `a`, `b`) per Björn Ottosson's specification.
#[inline]
#[allow(clippy::excessive_precision)]
pub fn linear_rgb_to_oklab(r: f32, g: f32, b: f32) -> [f32; 3] {
    let l = 0.41222147 * r + 0.53633254 * g + 0.05144599 * b;
    let m = 0.21190350 * r + 0.68069955 * g + 0.10739696 * b;
    let s = 0.08830246 * r + 0.28171884 * g + 0.62997870 * b;

    let l_ = l.max(0.0).cbrt();
    let m_ = m.max(0.0).cbrt();
    let s_ = s.max(0.0).cbrt();

    [
        0.21045426 * l_ + 0.79361779 * m_ - 0.00407205 * s_,
        1.97799850 * l_ - 2.42859221 * m_ + 0.45059371 * s_,
        0.02590404 * l_ + 0.78277177 * m_ - 0.80867577 * s_,
    ]
}

/// OKLab (`L`, `a`, `b`) -> linear sRGB.
#[inline]
#[allow(clippy::excessive_precision)]
pub fn oklab_to_linear_rgb(l: f32, a: f32, b: f32) -> [f32; 3] {
    let l_ = l + 0.39633778 * a + 0.21580376 * b;
    let m_ = l - 0.10556135 * a - 0.06385417 * b;
    let s_ = l - 0.08948418 * a - 1.29148555 * b;

    let l3 = l_ * l_ * l_;
    let m3 = m_ * m_ * m_;
    let s3 = s_ * s_ * s_;

    [
        (4.07674166 * l3 - 3.30771159 * m3 + 0.23096993 * s3).max(0.0),
        (-1.26843800 * l3 + 2.60975740 * m3 - 0.34131940 * s3).max(0.0),
        (-0.00419609 * l3 - 0.70341861 * m3 + 1.70761470 * s3).max(0.0),
    ]
}

#[inline]
fn soft_highlight_rolloff(v: f32) -> f32 {
    // C1-continuous highlight shoulder over [0.985, 1.015] -> [0.985, 1.0]:
    // preserves untouched pure white (1.0 -> 0.99625 lin -> 255 sRGB) and keeps
    // highlight clipping warnings accurate while smoothly saturating super-white peaks.
    if v <= 0.985 {
        v.max(0.0)
    } else if v >= 1.015 {
        1.0
    } else {
        let u = (v - 0.985) / 0.03;
        0.985 + 0.015 * (2.0 * u - u * u)
    }
}

/// Applies the complete `EditRecipe` in `f32` linear light (built-in pure-Rust denoise).
pub(crate) fn apply_edit_recipe(
    src: &RgbImage,
    recipe: &EditRecipe,
    source_gamut: KnownGamut,
    target_gamut: KnownGamut,
) -> RgbImage {
    apply_edit_recipe_with_ai(src, recipe, source_gamut, target_gamut, None)
}

/// Optional precomputed 1× AI denoise pair `(orig_1x, clean_1x)` used when the
/// pipeline input `src` is a 2×/4× super-resolved base image.
pub struct PrecomputedAiDenoise<'a> {
    pub orig_1x: &'a RgbImage,
    pub clean_1x: &'a RgbImage,
}

/// Applies the complete `EditRecipe` in `f32` linear light with optional local ONNX AI Deep Denoise
/// (`nafnet-denoise`) when `recipe.detail.denoise_mode == "ai"` and the pack/runtime are ready.
pub fn apply_edit_recipe_with_ai(
    src: &RgbImage,
    recipe: &EditRecipe,
    source_gamut: KnownGamut,
    target_gamut: KnownGamut,
    ai_denoise: Option<&crate::denoise_ai::AiDenoiseContext<'_>>,
) -> RgbImage {
    apply_edit_recipe_full(src, recipe, source_gamut, target_gamut, ai_denoise, None)
}

/// Full entry point supporting both direct 1× AI denoise and upscaled 1× residual AI denoise.
pub fn apply_edit_recipe_full(
    src: &RgbImage,
    recipe: &EditRecipe,
    source_gamut: KnownGamut,
    target_gamut: KnownGamut,
    ai_denoise: Option<&crate::denoise_ai::AiDenoiseContext<'_>>,
    pre_ai_denoise: Option<&PrecomputedAiDenoise<'_>>,
) -> RgbImage {
    apply_edit_recipe_with_semantic_masks(
        src,
        recipe,
        source_gamut,
        target_gamut,
        ai_denoise,
        pre_ai_denoise,
        None,
    )
}

/// Full entry point with optional precomputed ONNX semantic mask planes (`target -> SemanticMaskMap`).
pub fn apply_edit_recipe_with_semantic_masks(
    src: &RgbImage,
    recipe: &EditRecipe,
    source_gamut: KnownGamut,
    target_gamut: KnownGamut,
    ai_denoise: Option<&crate::denoise_ai::AiDenoiseContext<'_>>,
    pre_ai_denoise: Option<&PrecomputedAiDenoise<'_>>,
    semantic_masks: Option<
        &BTreeMap<String, std::sync::Arc<crate::semantic_mask::SemanticMaskMap>>,
    >,
) -> RgbImage {
    if recipe.is_identity() && source_gamut == target_gamut {
        return src.clone();
    }

    let src_w = src.width() as usize;
    let src_h = src.height() as usize;
    if src_w == 0 || src_h == 0 {
        return src.clone();
    }

    // Build 256-entry EOTF LUT
    let mut eotf = [0.0_f32; 256];
    for (i, slot) in eotf.iter_mut().enumerate() {
        *slot = gamut_to_linear((i as f32) / 255.0, source_gamut);
    }

    // 1. Linearize into flat f32 buffer `[R, G, B, ...]`
    let raw = src.as_raw();
    let mut buf = vec![0.0_f32; src_w * src_h * 3];
    par_rows_mut(&mut buf, src_w * 3, |y, out_row| {
        let in_row = &raw[y * src_w * 3..(y + 1) * src_w * 3];
        for i in 0..src_w * 3 {
            out_row[i] = eotf[in_row[i] as usize];
        }
    });

    // 2. Optional Tier 0 Denoise (before resample & tone amplification)
    let chroma_nr = (recipe.detail.chroma / 100.0) as f32;
    let luma_nr = (recipe.detail.luma / 100.0) as f32;
    let detail_preserve = (recipe.detail.detail / 100.0) as f32;
    let mut applied_ai_denoise = false;
    if (chroma_nr > 1e-4 || luma_nr > 1e-4) && recipe.detail.denoise_mode == "ai" {
        if let Some(pre) = pre_ai_denoise {
            crate::denoise_ai::blend_ai_denoise_upscaled_with_eotf(
                &mut buf,
                src_w,
                src_h,
                pre.orig_1x.as_raw(),
                pre.clean_1x.as_raw(),
                pre.orig_1x.width() as usize,
                pre.orig_1x.height() as usize,
                &eotf,
                chroma_nr,
                luma_nr,
                detail_preserve,
            );
            applied_ai_denoise = true;
        } else if let Some(ctx) = ai_denoise {
            if let Some(outcome) =
                crate::denoise_ai::resolve_ai_denoised_base(src, source_gamut, ctx)
            {
                crate::denoise_ai::blend_ai_denoise_with_eotf(
                    &mut buf,
                    outcome.clean_rgb.as_raw(),
                    &eotf,
                    chroma_nr,
                    luma_nr,
                    detail_preserve,
                );
                applied_ai_denoise = true;
            }
        }
    }
    if !applied_ai_denoise {
        if chroma_nr > 1e-4 {
            apply_chroma_denoise(&mut buf, src_w, src_h, chroma_nr);
        }
        if luma_nr > 1e-4 {
            apply_luma_denoise(&mut buf, src_w, src_h, luma_nr, detail_preserve);
        }
    }

    // 3. Combined Optics + Geometry inverse resample
    let needs_resample = !recipe.geometry.is_identity() || !recipe.optics.is_identity();
    let (mut work, width, height) = if needs_resample {
        resample_optics_and_geometry(&buf, src_w, src_h, recipe)
    } else {
        (buf, src_w, src_h)
    };

    // 4. White Balance + Exposure
    let wb_gains = wb_linear_gains(&recipe.wb);
    let exp_mult = 2.0_f32.powf(recipe.tone.exposure as f32);
    let total_gain = [
        wb_gains[0] * exp_mult,
        wb_gains[1] * exp_mult,
        wb_gains[2] * exp_mult,
    ];
    let has_gain = (total_gain[0] - 1.0).abs() > 1e-5
        || (total_gain[1] - 1.0).abs() > 1e-5
        || (total_gain[2] - 1.0).abs() > 1e-5;
    if has_gain {
        par_rows_mut(&mut work, width * 3, |_, row| {
            for px in row.as_chunks_mut::<3>().0 {
                px[0] *= total_gain[0];
                px[1] *= total_gain[1];
                px[2] *= total_gain[2];
            }
        });
    }

    // 5. Tone (Highlights/Shadows with smooth local luma mask, Whites/Blacks, Contrast)
    let highlights = (recipe.tone.highlights / 100.0) as f32;
    let shadows = (recipe.tone.shadows / 100.0) as f32;
    let whites = (recipe.tone.whites / 100.0) as f32;
    let blacks = (recipe.tone.blacks / 100.0) as f32;
    let contrast = (recipe.tone.contrast / 100.0) as f32;
    let has_hl_sh = highlights.abs() > 1e-4 || shadows.abs() > 1e-4;
    let has_tone = has_hl_sh || whites.abs() > 1e-4 || blacks.abs() > 1e-4 || contrast.abs() > 1e-4;

    if has_tone {
        let blurred_luma = if has_hl_sh {
            let mut y_plane = vec![0.0_f32; width * height];
            par_rows_mut(&mut y_plane, width, |y, out_row| {
                let row = &work[y * width * 3..(y + 1) * width * 3];
                for (x, slot) in out_row.iter_mut().enumerate().take(width) {
                    let o = x * 3;
                    let l = luma_709(row[o], row[o + 1], row[o + 2]).max(0.0);
                    // Perceptual tone mask (`l^0.45`) reduces dark-edge halos
                    *slot = l.min(2.0).powf(0.45);
                }
            });
            let radius = (width.min(height) / 48).clamp(2, 24);
            let mut tmp = vec![0.0_f32; width * height];
            box_blur_plane(&y_plane, &mut tmp, width, height, radius);
            box_blur_plane(&tmp, &mut y_plane, width, height, radius);
            Some(y_plane)
        } else {
            None
        };

        par_rows_mut(&mut work, width * 3, |y, row| {
            let mask_row = blurred_luma
                .as_ref()
                .map(|m| &m[y * width..(y + 1) * width]);
            for x in 0..width {
                let o = x * 3;
                let mut r = row[o];
                let mut g = row[o + 1];
                let mut b = row[o + 2];

                if let Some(m_row) = mask_row {
                    let m = m_row[x];
                    let sh_w = (1.0 - smoothstep(0.04, 0.58, m)).powf(1.5);
                    let hl_w = smoothstep(0.38, 0.96, m).powf(1.4);
                    // 8-bit clip-safe anti-gray highlight shoulder: taper negative highlight pull-down
                    // as source pixels approach already-clipped white (peak 0.92..1.02) so blown sky
                    // or point lamps roll off toward clean paper-white instead of flat muddy gray.
                    let hl_eff = if highlights < 0.0 {
                        let peak = r.max(g).max(b);
                        let clip_guard = 1.0 - 0.58 * smoothstep(0.92, 1.02, peak);
                        highlights * clip_guard
                    } else {
                        highlights
                    };
                    let ev = shadows * 1.45 * sh_w + hl_eff * 1.35 * hl_w;
                    if ev.abs() > 1e-5 {
                        let mult = 2.0_f32.powf(ev);
                        r *= mult;
                        g *= mult;
                        b *= mult;
                    }
                }

                if whites.abs() > 1e-4 || blacks.abs() > 1e-4 || contrast.abs() > 1e-4 {
                    let y_lin = luma_709(r, g, b).max(1e-6);
                    // Operate on perceptual tone value to match photographer intuition
                    let mut p = y_lin.powf(0.45);
                    if blacks.abs() > 1e-4 {
                        let black_shift = blacks * 0.14;
                        let w_b = (1.0 - smoothstep(0.0, 0.45, p)).powf(1.4);
                        p = (p + black_shift * w_b).max(0.0);
                    }
                    if whites.abs() > 1e-4 {
                        let white_shift = whites * 0.18;
                        let w_w = smoothstep(0.42, 1.0, p).powf(1.2);
                        p = (p + white_shift * w_w).max(0.0);
                    }
                    if contrast.abs() > 1e-4 {
                        // Mid-gray anchored S-curve around 0.46 perceptual (~0.18 linear)
                        let pivot = 0.46_f32;
                        let slope = 1.0 + contrast * 0.65;
                        let delta = p - pivot;
                        let s_weight = 1.0 - (delta.abs() * 1.35).min(0.85).powi(2);
                        p = (pivot + delta * (1.0 + (slope - 1.0) * s_weight)).max(0.0);
                    }
                    let y_new = p.powf(1.0 / 0.45);
                    let scale = (y_new / y_lin).clamp(0.0, 12.0);
                    r *= scale;
                    g *= scale;
                    b *= scale;
                }

                row[o] = r;
                row[o + 1] = g;
                row[o + 2] = b;
            }
        });
    }

    // 5a. Scale-invariant Presence (Fixed 256px Pyramid Dehaze + Clarity -> Fixed 1024px 7-tap DoG Texture)
    let dehaze = (recipe.presence.dehaze / 100.0) as f32;
    let clarity = (recipe.presence.clarity / 100.0) as f32;
    let texture = (recipe.presence.texture / 100.0) as f32;
    if dehaze.abs() > 1e-4 || clarity.abs() > 1e-4 || texture.abs() > 1e-4 {
        let has_dehaze = dehaze.abs() > 1e-4;
        let has_clarity = clarity.abs() > 1e-4;
        let has_texture = texture.abs() > 1e-4;
        let pyramid =
            (has_dehaze || has_clarity).then(|| LowFreqPyramid::build(&work, width, height));
        let mid_dog = has_texture.then(|| MidFreqDoG::build(&work, width, height));
        let inv_w = 1.0 / width.max(1) as f32;
        let inv_h = 1.0 / height.max(1) as f32;

        par_rows_mut(&mut work, width * 3, |y, row| {
            let v = (y as f32 + 0.5) * inv_h;
            for x in 0..width {
                let u = (x as f32 + 0.5) * inv_w;
                let o = x * 3;
                let mut r = row[o].max(0.0);
                let mut g = row[o + 1].max(0.0);
                let mut b = row[o + 2].max(0.0);
                let mut low = pyramid.as_ref().map_or([0.0; 3], |p| p.sample(u, v));

                if has_dehaze {
                    let [nr, ng, nb] = apply_perceptual_dehaze(r, g, b, low, dehaze, 1.0);
                    r = nr;
                    g = ng;
                    b = nb;
                    if has_clarity {
                        low = apply_perceptual_dehaze(low[0], low[1], low[2], low, dehaze, 1.0);
                    }
                }
                if has_clarity {
                    let yc = luma_709(r, g, b).max(0.0);
                    let ylow = luma_709(low[0], low[1], low[2]).max(0.0);
                    let scale = clarity_scale(yc, ylow, clarity);
                    r *= scale;
                    g *= scale;
                    b *= scale;
                }
                if let Some(dog_field) = &mid_dog {
                    let dog = dog_field.sample_dog(u, v);
                    let [tr, tg, tb] = apply_texture_mod(r, g, b, dog, texture);
                    r = tr;
                    g = tg;
                    b = tb;
                }
                row[o] = r;
                row[o + 1] = g;
                row[o + 2] = b;
            }
        });
    }

    // 5b. Tone Curve (Master RGB -> per-channel R/G/B Fritsch-Carlson LUT, then optional luma-only curve)
    if !recipe.curve.channels_are_identity() {
        let rgb_lut = crate::edit::build_curve_lut(&recipe.curve.rgb);
        let red_lut = crate::edit::build_curve_lut(&recipe.curve.red);
        let green_lut = crate::edit::build_curve_lut(&recipe.curve.green);
        let blue_lut = crate::edit::build_curve_lut(&recipe.curve.blue);
        #[inline]
        fn sample_lut(lut: &[f32; 256], v: f32) -> f32 {
            let scaled = v.clamp(0.0, 1.0) * 255.0;
            let idx = (scaled.floor() as usize).min(255);
            let next = (idx + 1).min(255);
            let frac = scaled - idx as f32;
            lut[idx] + (lut[next] - lut[idx]) * frac
        }
        let inv_gamma = 1.0_f32 / 2.2_f32;
        par_rows_mut(&mut work, width * 3, |_, row| {
            for px in row.as_chunks_mut::<3>().0 {
                let pr = sample_lut(
                    &red_lut,
                    sample_lut(&rgb_lut, px[0].max(0.0).powf(inv_gamma)),
                );
                let pg = sample_lut(
                    &green_lut,
                    sample_lut(&rgb_lut, px[1].max(0.0).powf(inv_gamma)),
                );
                let pb = sample_lut(
                    &blue_lut,
                    sample_lut(&rgb_lut, px[2].max(0.0).powf(inv_gamma)),
                );
                px[0] = pr.powf(2.2);
                px[1] = pg.powf(2.2);
                px[2] = pb.powf(2.2);
            }
        });
    }
    if recipe.curve.has_luma_curve() {
        let lut = crate::edit::build_curve_lut(&recipe.curve.luma);
        let black = srgb_to_linear_ext(lut[0]);
        par_rows_mut(&mut work, width * 3, |_, row| {
            for px in row.as_chunks_mut::<3>().0 {
                *px = apply_luma_curve(*px, &lut, black);
            }
        });
    }

    // 5b-2. Camera Calibration (white-point-preserving 3x3 Rodrigues primaries + shadow tint)
    if !recipe.calibration.is_identity() {
        apply_calibration(&mut work, width, &recipe.calibration);
    }

    // 5c. 3-Way Color Grading (shadows / midtones / highlights OKLab hue wheels)
    if recipe.color_grading.is_render_active() {
        apply_color_grading(&mut work, width, &recipe.color_grading);
    }

    // 6a. 8-Band HSL Color Mixer (partition-of-unity hue bands in OKLab + linear luminance)
    if !recipe.hsl.is_identity() {
        apply_hsl_mixer(&mut work, width, &recipe.hsl);
    }

    // 6b. OKLab Vibrance (skin-protected) + Saturation + Subtractive Film Dye Density
    let vibrance = (recipe.color.vibrance / 100.0) as f32;
    let saturation = (recipe.color.saturation / 100.0) as f32;
    let density = (recipe.color.density / 100.0) as f32;
    if vibrance.abs() > 1e-4 || saturation.abs() > 1e-4 || density.abs() > 1e-4 {
        par_rows_mut(&mut work, width * 3, |_, row| {
            for px in row.as_chunks_mut::<3>().0 {
                let [mut l, mut a, mut b] = linear_rgb_to_oklab(px[0], px[1], px[2]);
                let chroma = a.hypot(b);
                let hue = if chroma > 1e-5 { b.atan2(a) } else { 0.0 };
                // Smooth Gaussian-like skin-tone protection around warm peach hue (~0.88 rad)
                let hue_diff = (hue - 0.88).abs();
                let skin_w = (1.0 - smoothstep(0.0, 0.48, hue_diff))
                    * smoothstep(0.02, 0.06, chroma)
                    * (1.0 - smoothstep(0.14, 0.24, chroma));
                let vib_term = if vibrance >= 0.0 {
                    vibrance * (1.0 - smoothstep(0.04, 0.22, chroma)) * (1.0 - 0.55 * skin_w)
                } else {
                    vibrance * (1.0 - 0.35 * skin_w)
                };
                let sat_scale = ((1.0 + saturation) * (1.0 + vib_term * 0.72)).clamp(0.0, 2.8);
                a *= sat_scale;
                b *= sat_scale;
                if density.abs() > 1e-4 {
                    let c2 = a.hypot(b);
                    let wc = smoothstep(0.025, 0.16, c2);
                    let wl = smoothstep(0.12, 0.38, l) * (1.0 - 0.35 * smoothstep(0.85, 0.98, l));
                    if density > 0.0 {
                        let skin_atten = 1.0 - 0.65 * skin_w;
                        l = (l * (1.0 - density * 0.32 * wc * wl * skin_atten)).max(0.0);
                        let c_enrich =
                            1.0 + density * 0.14 * (1.0 - smoothstep(0.14, 0.24, c2)) * skin_atten;
                        a *= c_enrich;
                        b *= c_enrich;
                    } else {
                        l = (l + (-density) * 0.18 * wc * (1.0 - l)).min(1.0);
                    }
                }
                let [nr, ng, nb] = oklab_to_linear_rgb_safe(l, a, b);
                px[0] = nr;
                px[1] = ng;
                px[2] = nb;
            }
        });
    }

    // 6c. Parametric Local Masks (Linear / Radial / Luma Range / Color Range + local grade)
    if recipe.has_active_masks() {
        let swapped = matches!(recipe.geometry.rotate_90, 90 | 270);
        let orient_w = if swapped { src_h } else { src_w };
        let orient_h = if swapped { src_w } else { src_h };
        let orient_aspect = (orient_w as f32) / (orient_h as f32).max(1.0);
        let crop = recipe.geometry.crop.unwrap_or(Crop {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
        });
        apply_local_masks(
            &mut work,
            width,
            height,
            crop,
            orient_aspect,
            &recipe.geometry,
            &recipe.masks,
            semantic_masks,
        );
    }

    // 7. Edge-masked Unsharp Mask Sharpness + Highlight Orton Glow + Film Grain + Vignette
    let orton_amt = (recipe.presence.orton / 100.0).clamp(0.0, 1.0) as f32;
    let orton_pyr = if orton_amt > 1e-4 {
        Some(LowFreqPyramid::build(&work, width, height))
    } else {
        None
    };
    let sharpness = (recipe.detail.sharpness / 100.0) as f32;
    if sharpness > 1e-4 && width >= 3 && height >= 3 {
        let mask_thresh = (recipe.detail.sharpness_mask / 100.0) as f32 * 0.08;
        apply_unsharp_mask(&mut work, width, height, sharpness, mask_thresh);
    }
    if let Some(ref pyr) = orton_pyr {
        apply_orton_glow(&mut work, width, height, pyr, orton_amt);
    }
    if recipe.grain.is_render_active() {
        apply_film_grain(&mut work, width, height, &recipe.grain);
    }
    if recipe.vignette.is_render_active() {
        apply_vignette(&mut work, width, height, &recipe.vignette);
    }

    // 8. Gamut matrix conversion (if target differs), soft roll-off, and u8 encode
    let gamut_mat = if source_gamut != target_gamut {
        Some(crate::icc::mul3x3(
            crate::icc::xyz_d65_to_rgb(target_gamut),
            crate::icc::rgb_to_xyz_d65(source_gamut),
        ))
    } else {
        None
    };

    let mut out_raw = vec![0_u8; width * height * 3];
    par_rows_mut(&mut out_raw, width * 3, |y, dst_row| {
        let src_row = &work[y * width * 3..(y + 1) * width * 3];
        for x in 0..width {
            let o = x * 3;
            let (mut r, mut g, mut b) = (src_row[o], src_row[o + 1], src_row[o + 2]);
            if let Some(m) = gamut_mat {
                let nr = m[0][0] * r + m[0][1] * g + m[0][2] * b;
                let ng = m[1][0] * r + m[1][1] * g + m[1][2] * b;
                let nb = m[2][0] * r + m[2][1] * g + m[2][2] * b;
                r = nr;
                g = ng;
                b = nb;
            }
            let er = linear_to_gamut(soft_highlight_rolloff(r), target_gamut);
            let eg = linear_to_gamut(soft_highlight_rolloff(g), target_gamut);
            let eb = linear_to_gamut(soft_highlight_rolloff(b), target_gamut);
            dst_row[o] = (er * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
            dst_row[o + 1] = (eg * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
            dst_row[o + 2] = (eb * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
        }
    });

    RgbImage::from_raw(width as u32, height as u32, out_raw).expect("buffer dimensions match")
}

/// Computes perceptual gamma-2.2 hue `[0..360)` and HSV saturation `[0..1]` + max component `[0..1]`.
/// Identical math is used in WebGL2 (`webgl-engine.ts`) for HSL Color Mixer & Color Range masks.
#[inline]
fn linear_rgb_to_perceptual_hs(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let inv_g = 1.0_f32 / 2.2_f32;
    let pr = r.max(0.0).powf(inv_g).min(1.0);
    let pg = g.max(0.0).powf(inv_g).min(1.0);
    let pb = b.max(0.0).powf(inv_g).min(1.0);
    let cmax = pr.max(pg).max(pb);
    let cmin = pr.min(pg).min(pb);
    let delta = cmax - cmin;
    if delta < 1e-5 || cmax < 1e-5 {
        return (0.0, 0.0, cmax);
    }
    let sat = delta / cmax;
    let h_raw = if (cmax - pr).abs() < 1e-6 {
        ((pg - pb) / delta).rem_euclid(6.0)
    } else if (cmax - pg).abs() < 1e-6 {
        (pb - pr) / delta + 2.0
    } else {
        (pr - pg) / delta + 4.0
    };
    ((h_raw * 60.0).rem_euclid(360.0), sat, cmax)
}

/// 8-band partition-of-unity HSL Color Mixer in OKLab (hue/saturation) + linear luminance.
fn apply_hsl_mixer(buf: &mut [f32], width: usize, hsl: &HslEdit) {
    const CENTERS: [f32; 8] = [0.0, 30.0, 60.0, 120.0, 180.0, 240.0, 280.0, 320.0];
    let chs = hsl.channels();
    let mut h_vals = [0.0_f32; 8];
    let mut s_vals = [0.0_f32; 8];
    let mut l_vals = [0.0_f32; 8];
    for i in 0..8 {
        h_vals[i] = (chs[i].h / 100.0) as f32;
        s_vals[i] = (chs[i].s / 100.0) as f32;
        l_vals[i] = (chs[i].l / 100.0) as f32;
    }

    par_rows_mut(buf, width * 3, |_, row| {
        for px in row.as_chunks_mut::<3>().0 {
            let (hue_deg, sat, cmax) = linear_rgb_to_perceptual_hs(px[0], px[1], px[2]);
            let chroma_gate = smoothstep(0.02, 0.10, sat) * smoothstep(0.005, 0.03, cmax);
            if chroma_gate < 1e-4 {
                continue;
            }
            // Locate adjacent hue band pair (partition of unity -> exact 1.0 total weight, C1 smooth).
            let (i0, i1, t) = if hue_deg >= 320.0 {
                (7_usize, 0_usize, (hue_deg - 320.0) / 40.0)
            } else {
                let mut seg = 0_usize;
                while seg < 7 && hue_deg >= CENTERS[seg + 1] {
                    seg += 1;
                }
                let span = (CENTERS[seg + 1] - CENTERS[seg]).max(1.0);
                (seg, seg + 1, (hue_deg - CENTERS[seg]) / span)
            };
            let s = smoothstep(0.0, 1.0, t);
            let dh = h_vals[i0] * (1.0 - s) + h_vals[i1] * s;
            let ds = s_vals[i0] * (1.0 - s) + s_vals[i1] * s;
            let dl = l_vals[i0] * (1.0 - s) + l_vals[i1] * s;
            if dh.abs() < 1e-4 && ds.abs() < 1e-4 && dl.abs() < 1e-4 {
                continue;
            }

            let [mut l_ok, mut a_ok, mut b_ok] = linear_rgb_to_oklab(px[0], px[1], px[2]);
            if dl.abs() >= 1e-4 {
                // Perceptual OKLab L boost/cut (~±0.9 EV) keeps saturated primaries monotonically
                // brightening with zero gamut-clip luminance drop.
                l_ok = (l_ok * 2.0_f32.powf(dl * 0.28 * chroma_gate)).clamp(0.0, 1.0);
            }
            if dh.abs() >= 1e-4 {
                let theta = dh * std::f32::consts::FRAC_PI_6 * chroma_gate; // ±30 deg in OKLab
                let (st, ct) = theta.sin_cos();
                let na = a_ok * ct - b_ok * st;
                let nb = a_ok * st + b_ok * ct;
                a_ok = na;
                b_ok = nb;
            }
            if ds.abs() >= 1e-4 {
                let sat_scale = (1.0 + ds * chroma_gate).clamp(0.0, 2.0);
                a_ok *= sat_scale;
                b_ok *= sat_scale;
            }
            // Gamut-preserving OKLab -> linear RGB: if chroma boost pushes any channel negative,
            // project along the constant-L ray toward gray y = L^3 so perceptual luminance never drops.
            let l_ = l_ok + 0.396_337_78 * a_ok + 0.215_803_76 * b_ok;
            let m_ = l_ok - 0.105_561_35 * a_ok - 0.063_854_17 * b_ok;
            let s_ = l_ok - 0.089_484_18 * a_ok - 1.291_485_5 * b_ok;
            let l3 = l_ * l_ * l_;
            let m3 = m_ * m_ * m_;
            let s3 = s_ * s_ * s_;
            let mut nr = 4.076_741_7 * l3 - 3.307_711_6 * m3 + 0.230_969_93 * s3;
            let mut ng = -1.268_438 * l3 + 2.609_757_4 * m3 - 0.341_319_4 * s3;
            let mut nb = -0.004_196_09 * l3 - 0.703_418_6 * m3 + 1.707_614_7 * s3;
            let mn = nr.min(ng).min(nb);
            if mn < 0.0 {
                let y = (l_ok * l_ok * l_ok).max(0.0);
                let t = (y / (y - mn).max(1e-6)).clamp(0.0, 1.0);
                nr = y + (nr - y) * t;
                ng = y + (ng - y) * t;
                nb = y + (nb - y) * t;
            }
            px[0] = nr.max(0.0);
            px[1] = ng.max(0.0);
            px[2] = nb.max(0.0);
        }
    });
}

/// Maps a post-geometry oriented normalized coordinate `(nx, ny)` back to pre-geometry
/// source normalized coordinates `(sx, sy)` so ONNX semantic masks computed on the source frame
/// stay pixel-aligned under `rotate_90`, `flip_h`, `flip_v`, and free straighten `angle`.
#[inline]
fn oriented_to_source_uv(
    nx: f32,
    ny: f32,
    orient_aspect: f32,
    geom: &GeometryEdit,
) -> Option<(f32, f32)> {
    let (mut rx, mut ry) = if geom.angle.abs() > 1e-4 {
        let rad = (-geom.angle as f32).to_radians();
        let (sin_a, cos_a) = rad.sin_cos();
        let dx = (nx - 0.5) * orient_aspect;
        let dy = ny - 0.5;
        let ux = dx * cos_a - dy * sin_a;
        let uy = dx * sin_a + dy * cos_a;
        (ux / orient_aspect.max(1e-4) + 0.5, uy + 0.5)
    } else {
        (nx, ny)
    };
    if geom.flip_h {
        rx = 1.0 - rx;
    }
    if geom.flip_v {
        ry = 1.0 - ry;
    }
    let (sx, sy) = match geom.rotate_90 {
        90 => (ry, 1.0 - rx),
        180 => (1.0 - rx, 1.0 - ry),
        270 => (1.0 - ry, rx),
        _ => (rx, ry),
    };
    if (0.0..=1.0).contains(&sx) && (0.0..=1.0).contains(&sy) {
        Some((sx, sy))
    } else {
        None
    }
}

#[allow(clippy::too_many_arguments)]
#[inline]
fn eval_mask_shape(
    shape: &MaskShape,
    nx: f32,
    ny: f32,
    orient_aspect: f32,
    geometry: &GeometryEdit,
    px_r: f32,
    px_g: f32,
    px_b: f32,
    semantic_masks: Option<
        &BTreeMap<String, std::sync::Arc<crate::semantic_mask::SemanticMaskMap>>,
    >,
) -> f32 {
    let raw = match shape {
        MaskShape::Linear { x0, y0, x1, y1, .. } => {
            let p0x = (*x0 as f32) * orient_aspect;
            let p0y = *y0 as f32;
            let p1x = (*x1 as f32) * orient_aspect;
            let p1y = *y1 as f32;
            let vx = p1x - p0x;
            let vy = p1y - p0y;
            let len2 = (vx * vx + vy * vy).max(1e-6);
            let px = nx * orient_aspect - p0x;
            let py = ny - p0y;
            let t = (px * vx + py * vy) / len2;
            1.0 - smoothstep(0.0, 1.0, t)
        }
        MaskShape::Radial {
            cx,
            cy,
            rx,
            ry,
            rotation,
            feather,
            ..
        } => {
            let dx = (nx - *cx as f32) * orient_aspect;
            let dy = ny - *cy as f32;
            let rad = (-(*rotation as f32)).to_radians();
            let (sr, cr) = rad.sin_cos();
            let ux = dx * cr - dy * sr;
            let uy = dx * sr + dy * cr;
            let rx_m = ((*rx as f32) * orient_aspect).max(1e-4);
            let ry_m = (*ry as f32).max(1e-4);
            let d = (ux / rx_m).hypot(uy / ry_m);
            let inner = (1.0 - (*feather as f32) / 100.0).clamp(0.0, 1.0);
            if inner >= 0.999 {
                if d <= 1.0 {
                    1.0
                } else {
                    0.0
                }
            } else {
                1.0 - smoothstep(inner, 1.0, d)
            }
        }
        MaskShape::LumaRange {
            min, max, feather, ..
        } => {
            let p = luma_709(px_r, px_g, px_b).clamp(0.0, 1.0).powf(0.45);
            let mn = *min as f32;
            let mx = *max as f32;
            let ft = *feather as f32;
            let lo = if mn <= 0.001 {
                1.0
            } else {
                smoothstep((mn - ft).max(0.0), mn + 1e-4, p)
            };
            let hi = if mx >= 0.999 {
                1.0
            } else {
                1.0 - smoothstep(mx - 1e-4, (mx + ft).min(1.0), p)
            };
            lo * hi
        }
        MaskShape::ColorRange {
            hue,
            hue_width,
            min_sat,
            feather,
            ..
        } => {
            let (h, s, _) = linear_rgb_to_perceptual_hs(px_r, px_g, px_b);
            let target = *hue as f32;
            let diff = (h - target).abs();
            let d_hue = diff.min(360.0 - diff);
            let hw = *hue_width as f32;
            let ft = *feather as f32;
            let inner_w = hw * (1.0 - ft);
            let outer_w = hw * (1.0 + ft * 0.5) + 1.0;
            let w_hue = 1.0 - smoothstep(inner_w, outer_w, d_hue);
            let ms = *min_sat as f32;
            let w_sat = smoothstep((ms - 0.06).max(0.0), ms + 0.04, s);
            w_hue * w_sat
        }
        MaskShape::Semantic {
            target, feather, ..
        } => {
            let Some(map) = semantic_masks.and_then(|m| m.get(target.as_str())) else {
                return 0.0;
            };
            let Some((sx, sy)) = oriented_to_source_uv(nx, ny, orient_aspect, geometry) else {
                return 0.0;
            };
            let p = map.sample_bilinear(sx, sy);
            let ft = (*feather as f32).clamp(0.0, 1.0);
            if ft >= 0.99 {
                p
            } else {
                let half = (ft * 0.5).max(0.015);
                smoothstep((0.5 - half).max(0.0), (0.5 + half).min(1.0), p)
            }
        }
    };
    let inverted = match shape {
        MaskShape::Linear { invert, .. }
        | MaskShape::Radial { invert, .. }
        | MaskShape::LumaRange { invert, .. }
        | MaskShape::ColorRange { invert, .. }
        | MaskShape::Semantic { invert, .. } => *invert,
    };
    if inverted {
        1.0 - raw
    } else {
        raw
    }
}

#[allow(clippy::too_many_arguments)]
#[inline]
fn eval_mask_layer(
    layer: &MaskLayer,
    nx: f32,
    ny: f32,
    orient_aspect: f32,
    geometry: &GeometryEdit,
    px_r: f32,
    px_g: f32,
    px_b: f32,
    semantic_masks: Option<
        &BTreeMap<String, std::sync::Arc<crate::semantic_mask::SemanticMaskMap>>,
    >,
) -> f32 {
    let mut acc = 0.0_f32;
    for (idx, shape) in layer.shapes.iter().enumerate() {
        let w = eval_mask_shape(
            shape,
            nx,
            ny,
            orient_aspect,
            geometry,
            px_r,
            px_g,
            px_b,
            semantic_masks,
        );
        if idx == 0 {
            acc = match shape.op() {
                "subtract" => 1.0 - w,
                _ => w,
            };
        } else {
            acc = match shape.op() {
                "subtract" => acc * (1.0 - w),
                "intersect" => acc * w,
                _ => acc.max(w),
            };
        }
    }
    if layer.invert {
        acc = 1.0 - acc;
    }
    (acc * (layer.opacity as f32 / 100.0)).clamp(0.0, 1.0)
}

#[inline]
fn local_wb_gains(temp: f32, tint: f32) -> [f32; 3] {
    if temp.abs() < 1e-4 && tint.abs() < 1e-4 {
        return [1.0, 1.0, 1.0];
    }
    let warm = temp * 0.65;
    let tn = tint * 0.65;
    let r = 2.0_f32.powf(warm * 0.52 + tn * 0.22);
    let g = 2.0_f32.powf(-tn * 0.34);
    let b = 2.0_f32.powf(-warm * 0.58 + tn * 0.22);
    let norm = luma_709(r, g, b).max(1e-4);
    [r / norm, g / norm, b / norm]
}

/// Evaluates all enabled local adjustment mask layers in linear light.
#[allow(clippy::too_many_arguments)]
fn apply_local_masks(
    buf: &mut [f32],
    width: usize,
    height: usize,
    crop: Crop,
    orient_aspect: f32,
    geometry: &GeometryEdit,
    masks: &[MaskLayer],
    semantic_masks: Option<
        &BTreeMap<String, std::sync::Arc<crate::semantic_mask::SemanticMaskMap>>,
    >,
) {
    let active: Vec<&MaskLayer> = masks.iter().filter(|m| m.is_render_active()).collect();
    if active.is_empty() || width == 0 || height == 0 {
        return;
    }

    let needs_local_blur = active.iter().any(|m| {
        m.adjustments.clarity.abs() > 1e-4
            || m.adjustments.highlights.abs() > 1e-4
            || m.adjustments.shadows.abs() > 1e-4
    });
    let needs_local_dehaze = active.iter().any(|m| m.adjustments.dehaze.abs() > 1e-4);
    let needs_local_texture = active.iter().any(|m| m.adjustments.texture.abs() > 1e-4);
    let local_pyr = needs_local_dehaze.then(|| LowFreqPyramid::build(buf, width, height));
    let local_dog = needs_local_texture.then(|| MidFreqDoG::build(buf, width, height));

    // Resolution-independent 5-tap wide perceptual luminance map (mirrors WebGL2 shader).
    let p_blur_map = if needs_local_blur {
        let mut p_src = vec![0.0_f32; width * height];
        for (i, slot) in p_src.iter_mut().enumerate() {
            let o = i * 3;
            *slot = luma_709(buf[o], buf[o + 1], buf[o + 2])
                .clamp(0.0, 2.0)
                .powf(0.45);
        }
        let step = ((width.max(height) as f32) * 0.0047).round().max(1.0) as isize;
        let mut p_blur = vec![0.0_f32; width * height];
        par_rows_mut(&mut p_blur, width, |y, out_row| {
            let yi = y as isize;
            let y_up = (yi - step).clamp(0, height as isize - 1) as usize;
            let y_dn = (yi + step).clamp(0, height as isize - 1) as usize;
            for x in 0..width {
                let xi = x as isize;
                let x_lt = (xi - step).clamp(0, width as isize - 1) as usize;
                let x_rt = (xi + step).clamp(0, width as isize - 1) as usize;
                let m0 = p_src[y * width + x];
                let m1 = p_src[y * width + x_rt];
                let m2 = p_src[y * width + x_lt];
                let m3 = p_src[y_dn * width + x];
                let m4 = p_src[y_up * width + x];
                out_row[x] = (m0 * 2.0 + m1 + m2 + m3 + m4) / 6.0;
            }
        });
        Some(p_blur)
    } else {
        None
    };

    let crop_x = crop.x as f32;
    let crop_y = crop.y as f32;
    let crop_w = crop.width as f32;
    let crop_h = crop.height as f32;
    let inv_w = 1.0_f32 / (width as f32);
    let inv_h = 1.0_f32 / (height as f32);

    let wb_gains: Vec<[f32; 3]> = active
        .iter()
        .map(|m| {
            local_wb_gains(
                (m.adjustments.temp / 100.0) as f32,
                (m.adjustments.tint / 100.0) as f32,
            )
        })
        .collect();

    par_rows_mut(buf, width * 3, |y, row| {
        let ny = crop_y + ((y as f32 + 0.5) * inv_h) * crop_h;
        for x in 0..width {
            let nx = crop_x + ((x as f32 + 0.5) * inv_w) * crop_w;
            let o = x * 3;
            let mut r = row[o];
            let mut g = row[o + 1];
            let mut b = row[o + 2];
            let p_blur_base = p_blur_map
                .as_ref()
                .map(|m| m[y * width + x])
                .unwrap_or_else(|| luma_709(r, g, b).clamp(0.0, 2.0).powf(0.45));

            for (idx, layer) in active.iter().enumerate() {
                let alpha = eval_mask_layer(
                    layer,
                    nx,
                    ny,
                    orient_aspect,
                    geometry,
                    r,
                    g,
                    b,
                    semantic_masks,
                );
                if alpha < 1e-4 {
                    continue;
                }
                let adj = &layer.adjustments;
                let wb = wb_gains[idx];
                let exp_gain = 2.0_f32.powf(adj.exposure as f32);
                let mut ar = r * wb[0] * exp_gain;
                let mut ag = g * wb[1] * exp_gain;
                let mut ab = b * wb[2] * exp_gain;

                let hl = (adj.highlights / 100.0) as f32;
                let sh = (adj.shadows / 100.0) as f32;
                if hl.abs() > 1e-4 || sh.abs() > 1e-4 {
                    let m = (p_blur_base * exp_gain.powf(0.45)).clamp(0.0, 2.0);
                    let sh_w = (1.0 - smoothstep(0.04, 0.58, m)).powf(1.5);
                    let hl_w = smoothstep(0.38, 0.96, m).powf(1.4);
                    let hl_eff = if hl < 0.0 {
                        let peak = ar.max(ag).max(ab);
                        hl * (1.0 - 0.58 * smoothstep(0.92, 1.02, peak))
                    } else {
                        hl
                    };
                    let ev = sh * 1.45 * sh_w + hl_eff * 1.35 * hl_w;
                    let gain = 2.0_f32.powf(ev);
                    ar *= gain;
                    ag *= gain;
                    ab *= gain;
                }

                let wh = (adj.whites / 100.0) as f32;
                let bl = (adj.blacks / 100.0) as f32;
                let con = (adj.contrast / 100.0) as f32;
                let cla = (adj.clarity / 100.0) as f32;
                if wh.abs() > 1e-4 || bl.abs() > 1e-4 || con.abs() > 1e-4 || cla.abs() > 1e-4 {
                    let y_lin = luma_709(ar, ag, ab).max(1e-6);
                    let mut p = y_lin.powf(0.45);
                    if bl.abs() > 1e-4 {
                        let wb_w = (1.0 - smoothstep(0.0, 0.45, p)).powf(1.4);
                        p = (p + bl * 0.14 * wb_w).max(0.0);
                    }
                    if wh.abs() > 1e-4 {
                        let ww = smoothstep(0.42, 1.0, p).powf(1.2);
                        p = (p + wh * 0.18 * ww).max(0.0);
                    }
                    if con.abs() > 1e-4 {
                        let pivot = 0.46_f32;
                        let slope = 1.0 + con * 0.65;
                        let delta = p - pivot;
                        let s_w = 1.0 - (delta.abs() * 1.35).min(0.85).powi(2);
                        p = (pivot + delta * (1.0 + (slope - 1.0) * s_w)).max(0.0);
                    }
                    if cla.abs() > 1e-4 {
                        let p_ref = (p_blur_base * exp_gain.powf(0.45)).clamp(0.0, 1.0);
                        let mid_w = (4.0 * p * (1.0 - p).max(0.0)).clamp(0.0, 1.0);
                        p = (p + (p - p_ref) * cla * 0.65 * mid_w).max(0.0);
                    }
                    let y_new = p.powf(1.0 / 0.45);
                    let scale = (y_new / y_lin).clamp(0.0, 12.0);
                    ar *= scale;
                    ag *= scale;
                    ab *= scale;
                }

                let sat = (adj.saturation / 100.0) as f32;
                let hue_deg = adj.hue as f32;
                if sat.abs() > 1e-4 || hue_deg.abs() > 1e-4 {
                    let [l_ok, mut a_ok, mut b_ok] = linear_rgb_to_oklab(ar, ag, ab);
                    if hue_deg.abs() > 1e-4 {
                        let rad = hue_deg.to_radians();
                        let (sr, cr) = rad.sin_cos();
                        let na = a_ok * cr - b_ok * sr;
                        let nb = a_ok * sr + b_ok * cr;
                        a_ok = na;
                        b_ok = nb;
                    }
                    if sat.abs() > 1e-4 {
                        let scale = (1.0 + sat).clamp(0.0, 2.5);
                        a_ok *= scale;
                        b_ok *= scale;
                    }
                    let [nr, ng, nb] = oklab_to_linear_rgb_safe(l_ok, a_ok, b_ok);
                    ar = nr;
                    ag = ng;
                    ab = nb;
                }

                let loc_dehaze = (adj.dehaze / 100.0) as f32;
                if loc_dehaze.abs() > 1e-4 {
                    if let Some(ref pyr) = local_pyr {
                        let u = (x as f32 + 0.5) * inv_w;
                        let v = (y as f32 + 0.5) * inv_h;
                        let low = pyr.sample(u, v);
                        let [nr, ng, nb] =
                            apply_perceptual_dehaze(ar, ag, ab, low, loc_dehaze, 1.0);
                        ar = nr;
                        ag = ng;
                        ab = nb;
                    }
                }
                let loc_tex = (adj.texture / 100.0) as f32;
                if loc_tex.abs() > 1e-4 {
                    if let Some(ref dog_field) = local_dog {
                        let u = (x as f32 + 0.5) * inv_w;
                        let v = (y as f32 + 0.5) * inv_h;
                        let dog = dog_field.sample_dog(u, v);
                        let [nr, ng, nb] = apply_texture_mod(ar, ag, ab, dog, loc_tex);
                        ar = nr;
                        ag = ng;
                        ab = nb;
                    }
                }

                r = r * (1.0 - alpha) + ar * alpha;
                g = g * (1.0 - alpha) + ag * alpha;
                b = b * (1.0 - alpha) + ab * alpha;
            }

            row[o] = r;
            row[o + 1] = g;
            row[o + 2] = b;
        }
    });
}

// ============================================================================
// Scale-invariant Presence (LowFreqPyramid / MidFreqDoG), Luma Curve,
// 3-Way Color Grading, Highlight Orton Glow, PCG32 Grain & Vignette
// ============================================================================

#[inline]
fn sample_rgb_bilinear(buf: &[f32], w: usize, h: usize, u: f32, v: f32) -> [f32; 3] {
    let gx = (u * w as f32 - 0.5).clamp(0.0, (w.saturating_sub(1)) as f32);
    let gy = (v * h as f32 - 0.5).clamp(0.0, (h.saturating_sub(1)) as f32);
    let x0 = gx.floor() as usize;
    let y0 = gy.floor() as usize;
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let fx = gx - x0 as f32;
    let fy = gy - y0 as f32;
    let o00 = (y0 * w + x0) * 3;
    let o10 = (y0 * w + x1) * 3;
    let o01 = (y1 * w + x0) * 3;
    let o11 = (y1 * w + x1) * 3;
    let mut out = [0.0_f32; 3];
    for c in 0..3 {
        let top = buf[o00 + c] + (buf[o10 + c] - buf[o00 + c]) * fx;
        let bot = buf[o01 + c] + (buf[o11 + c] - buf[o01 + c]) * fx;
        out[c] = top + (bot - top) * fy;
    }
    out
}

#[inline]
fn sample_scalar_bilinear(buf: &[f32], w: usize, h: usize, u: f32, v: f32) -> f32 {
    let gx = (u * w as f32 - 0.5).clamp(0.0, (w.saturating_sub(1)) as f32);
    let gy = (v * h as f32 - 0.5).clamp(0.0, (h.saturating_sub(1)) as f32);
    let x0 = gx.floor() as usize;
    let y0 = gy.floor() as usize;
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let fx = gx - x0 as f32;
    let fy = gy - y0 as f32;
    let top = buf[y0 * w + x0] + (buf[y0 * w + x1] - buf[y0 * w + x0]) * fx;
    let bot = buf[y1 * w + x0] + (buf[y1 * w + x1] - buf[y1 * w + x0]) * fx;
    top + (bot - top) * fy
}

struct LowFreqPyramid {
    width: usize,
    height: usize,
    data: Vec<f32>,
}

const GAUSS_13_WEIGHTS: [f32; 7] = [
    0.121_641_34,
    0.116_773_08,
    0.103_294_67,
    0.084_201_08,
    0.063_236_53,
    0.043_765_56,
    0.027_908_41,
];

impl LowFreqPyramid {
    fn build(src: &[f32], width: usize, height: usize) -> Self {
        const PYR_LONG: usize = 256;
        let (pw, ph) = if width >= height {
            let h_scaled = ((PYR_LONG as f64) * (height as f64) / (width.max(1) as f64))
                .round()
                .max(1.0) as usize;
            (PYR_LONG, h_scaled)
        } else {
            let w_scaled = ((PYR_LONG as f64) * (width as f64) / (height.max(1) as f64))
                .round()
                .max(1.0) as usize;
            (w_scaled, PYR_LONG)
        };
        let mut base = vec![0.0_f32; pw * ph * 3];
        if width >= pw && height >= ph {
            for py in 0..ph {
                let y0 = (py * height) / ph;
                let y1 = (((py + 1) * height) / ph).max(y0 + 1).min(height);
                for px in 0..pw {
                    let x0 = (px * width) / pw;
                    let x1 = (((px + 1) * width) / pw).max(x0 + 1).min(width);
                    let (mut sr, mut sg, mut sb, mut cnt) = (0.0_f64, 0.0_f64, 0.0_f64, 0.0_f64);
                    for sy in y0..y1 {
                        let row_off = sy * width * 3;
                        for sx in x0..x1 {
                            let o = row_off + sx * 3;
                            sr += f64::from(src[o]);
                            sg += f64::from(src[o + 1]);
                            sb += f64::from(src[o + 2]);
                            cnt += 1.0;
                        }
                    }
                    let inv = 1.0 / cnt.max(1.0);
                    let do_ = (py * pw + px) * 3;
                    base[do_] = (sr * inv) as f32;
                    base[do_ + 1] = (sg * inv) as f32;
                    base[do_ + 2] = (sb * inv) as f32;
                }
            }
        } else {
            for py in 0..ph {
                let v = (py as f32 + 0.5) / ph as f32;
                for px in 0..pw {
                    let u = (px as f32 + 0.5) / pw as f32;
                    let rgb = sample_rgb_bilinear(src, width, height, u, v);
                    let do_ = (py * pw + px) * 3;
                    base[do_] = rgb[0];
                    base[do_ + 1] = rgb[1];
                    base[do_ + 2] = rgb[2];
                }
            }
        }
        let mut tmp = vec![0.0_f32; pw * ph * 3];
        let max_x = (pw - 1) as isize;
        for y in 0..ph {
            let row = y * pw * 3;
            for x in 0..pw {
                let o0 = row + x * 3;
                let mut acc = [
                    base[o0] * GAUSS_13_WEIGHTS[0],
                    base[o0 + 1] * GAUSS_13_WEIGHTS[0],
                    base[o0 + 2] * GAUSS_13_WEIGHTS[0],
                ];
                for (k, &wk) in GAUSS_13_WEIGHTS.iter().enumerate().skip(1) {
                    let ki = k as isize;
                    let xl = (x as isize - ki).clamp(0, max_x) as usize;
                    let xr = (x as isize + ki).clamp(0, max_x) as usize;
                    let ol = row + xl * 3;
                    let or = row + xr * 3;
                    for c in 0..3 {
                        acc[c] += (base[ol + c] + base[or + c]) * wk;
                    }
                }
                tmp[o0..o0 + 3].copy_from_slice(&acc);
            }
        }
        let mut blurred = vec![0.0_f32; pw * ph * 3];
        let max_y = (ph - 1) as isize;
        for y in 0..ph {
            for x in 0..pw {
                let o0 = (y * pw + x) * 3;
                let mut acc = [
                    tmp[o0] * GAUSS_13_WEIGHTS[0],
                    tmp[o0 + 1] * GAUSS_13_WEIGHTS[0],
                    tmp[o0 + 2] * GAUSS_13_WEIGHTS[0],
                ];
                for (k, &wk) in GAUSS_13_WEIGHTS.iter().enumerate().skip(1) {
                    let ki = k as isize;
                    let yu = (y as isize - ki).clamp(0, max_y) as usize;
                    let yd = (y as isize + ki).clamp(0, max_y) as usize;
                    let ou = (yu * pw + x) * 3;
                    let od = (yd * pw + x) * 3;
                    for c in 0..3 {
                        acc[c] += (tmp[ou + c] + tmp[od + c]) * wk;
                    }
                }
                blurred[o0..o0 + 3].copy_from_slice(&acc);
            }
        }
        Self {
            width: pw,
            height: ph,
            data: blurred,
        }
    }

    #[inline]
    fn sample(&self, u: f32, v: f32) -> [f32; 3] {
        sample_rgb_bilinear(&self.data, self.width, self.height, u, v)
    }
}

struct MidFreqDoG {
    width: usize,
    height: usize,
    data: Vec<f32>,
}

const GAUSS_7_WEIGHTS: [f32; 4] = [0.256_038_34, 0.210_611_39, 0.117_222_89, 0.044_146_55];

impl MidFreqDoG {
    fn build(src: &[f32], width: usize, height: usize) -> Self {
        const MID_LONG: usize = 1024;
        let (mw, mh) = if width >= height {
            let h_scaled = ((MID_LONG as f64) * (height as f64) / (width.max(1) as f64))
                .round()
                .max(1.0) as usize;
            (MID_LONG, h_scaled)
        } else {
            let w_scaled = ((MID_LONG as f64) * (width as f64) / (height.max(1) as f64))
                .round()
                .max(1.0) as usize;
            (w_scaled, MID_LONG)
        };
        let mut base = vec![0.0_f32; mw * mh];
        if width >= mw && height >= mh {
            par_rows_mut(&mut base, mw, |py, row| {
                let y0 = (py * height) / mh;
                let y1 = (((py + 1) * height) / mh).max(y0 + 1).min(height);
                for (px, slot) in row.iter_mut().enumerate().take(mw) {
                    let x0 = (px * width) / mw;
                    let x1 = (((px + 1) * width) / mw).max(x0 + 1).min(width);
                    let (mut acc, mut cnt) = (0.0_f64, 0.0_f64);
                    for sy in y0..y1 {
                        let row_off = sy * width * 3;
                        for sx in x0..x1 {
                            let o = row_off + sx * 3;
                            acc += f64::from(luma_709(
                                src[o].max(0.0),
                                src[o + 1].max(0.0),
                                src[o + 2].max(0.0),
                            ));
                            cnt += 1.0;
                        }
                    }
                    *slot = (acc / cnt.max(1.0)) as f32;
                }
            });
        } else {
            par_rows_mut(&mut base, mw, |py, row| {
                let v = (py as f32 + 0.5) / mh as f32;
                for (px, slot) in row.iter_mut().enumerate().take(mw) {
                    let u = (px as f32 + 0.5) / mw as f32;
                    let rgb = sample_rgb_bilinear(src, width, height, u, v);
                    *slot = luma_709(rgb[0], rgb[1], rgb[2]).max(0.0);
                }
            });
        }
        let max_x = (mw - 1) as isize;
        let max_y = (mh - 1) as isize;
        let mut fine_h = vec![0.0_f32; mw * mh];
        par_rows_mut(&mut fine_h, mw, |y, row| {
            let srow = &base[y * mw..(y + 1) * mw];
            for (x, slot) in row.iter_mut().enumerate().take(mw) {
                let xl = x.saturating_sub(1);
                let xr = (x + 1).min(mw - 1);
                *slot = 0.25 * srow[xl] + 0.50 * srow[x] + 0.25 * srow[xr];
            }
        });
        let mut fine_y = vec![0.0_f32; mw * mh];
        par_rows_mut(&mut fine_y, mw, |y, row| {
            let yu = y.saturating_sub(1) * mw;
            let yc = y * mw;
            let yd = (y + 1).min(mh - 1) * mw;
            for (x, slot) in row.iter_mut().enumerate().take(mw) {
                *slot = 0.25 * fine_h[yu + x] + 0.50 * fine_h[yc + x] + 0.25 * fine_h[yd + x];
            }
        });
        let mut coarse_h = vec![0.0_f32; mw * mh];
        par_rows_mut(&mut coarse_h, mw, |y, row| {
            let srow = &base[y * mw..(y + 1) * mw];
            for (x, slot) in row.iter_mut().enumerate().take(mw) {
                let mut acc = srow[x] * GAUSS_7_WEIGHTS[0];
                for (k, &wk) in GAUSS_7_WEIGHTS.iter().enumerate().skip(1) {
                    let ki = k as isize;
                    let xl = (x as isize - ki).clamp(0, max_x) as usize;
                    let xr = (x as isize + ki).clamp(0, max_x) as usize;
                    acc += (srow[xl] + srow[xr]) * wk;
                }
                *slot = acc;
            }
        });
        let mut dog = vec![0.0_f32; mw * mh];
        par_rows_mut(&mut dog, mw, |y, row| {
            for (x, slot) in row.iter_mut().enumerate().take(mw) {
                let mut acc = coarse_h[y * mw + x] * GAUSS_7_WEIGHTS[0];
                for (k, &wk) in GAUSS_7_WEIGHTS.iter().enumerate().skip(1) {
                    let ki = k as isize;
                    let yu = (y as isize - ki).clamp(0, max_y) as usize;
                    let yd = (y as isize + ki).clamp(0, max_y) as usize;
                    acc += (coarse_h[yu * mw + x] + coarse_h[yd * mw + x]) * wk;
                }
                *slot = fine_y[y * mw + x] - acc;
            }
        });
        Self {
            width: mw,
            height: mh,
            data: dog,
        }
    }

    #[inline]
    fn sample_dog(&self, u: f32, v: f32) -> f32 {
        sample_scalar_bilinear(&self.data, self.width, self.height, u, v)
    }
}

#[inline]
fn apply_perceptual_dehaze(
    r: f32,
    g: f32,
    b: f32,
    low: [f32; 3],
    d: f32,
    color_weight: f32,
) -> [f32; 3] {
    let (cr, cg, cb) = (r.max(0.0), g.max(0.0), b.max(0.0));
    if d.abs() <= 1e-4 {
        return [cr, cg, cb];
    }
    let (hdr_r, hdr_g, hdr_b) = (
        (cr - 1.0).max(0.0),
        (cg - 1.0).max(0.0),
        (cb - 1.0).max(0.0),
    );
    let (sc_r, sc_g, sc_b) = (
        linear_to_srgb_1(cr.min(1.0)),
        linear_to_srgb_1(cg.min(1.0)),
        linear_to_srgb_1(cb.min(1.0)),
    );
    let (sl_r, sl_g, sl_b) = (
        linear_to_srgb_1(low[0].clamp(0.0, 1.0)),
        linear_to_srgb_1(low[1].clamp(0.0, 1.0)),
        linear_to_srgb_1(low[2].clamp(0.0, 1.0)),
    );
    let dc_px = sc_r.min(sc_g).min(sc_b);
    let dc_low = sl_r.min(sl_g).min(sl_b);
    let dy = luma_709(sc_r, sc_g, sc_b) - luma_709(sl_r, sl_g, sl_b);
    let w_low = (-dy * dy * (1.0 / (2.0 * 0.08 * 0.08))).exp();
    let dc_eff = dc_px + (dc_low.min(dc_px) - dc_px) * w_low;
    let s_max = sc_r.max(sc_g).max(sc_b);

    if d > 0.0 {
        let hi_guard = 1.0 - 0.78 * smoothstep(0.68, 0.96, s_max);
        let veil = smoothstep(0.04, 0.50, dc_eff) * hi_guard;
        let t = (1.0 - d * 0.44 * veil).max(0.40);
        let airlight = 0.88 + 0.12 * smoothstep(0.65, 0.95, s_max);
        let or = (airlight - (airlight - sc_r) / t).clamp(0.0, 1.0);
        let og = (airlight - (airlight - sc_g) / t).clamp(0.0, 1.0);
        let ob = (airlight - (airlight - sc_b) / t).clamp(0.0, 1.0);
        let mut nr = (srgb_to_linear_1(or) + hdr_r).max(0.0);
        let mut ng = (srgb_to_linear_1(og) + hdr_g).max(0.0);
        let mut nb = (srgb_to_linear_1(ob) + hdr_b).max(0.0);
        let chroma_delta = d * 0.16 * color_weight * (0.25 + 0.75 * veil) * hi_guard;
        if chroma_delta.abs() > 1e-4 {
            let chroma_scale = (1.0 + chroma_delta).max(0.0);
            let [ol, oa, ob_ok] = linear_rgb_to_oklab(nr, ng, nb);
            let [kr, kg, kb] =
                oklab_to_linear_rgb_safe(ol, oa * chroma_scale, ob_ok * chroma_scale);
            nr = kr;
            ng = kg;
            nb = kb;
        }
        [nr, ng, nb]
    } else {
        let m = -d;
        let hi_guard = 1.0 - 0.60 * smoothstep(0.72, 0.98, s_max);
        let alpha = (m * 0.52 * hi_guard).clamp(0.0, 0.62);
        let or = (sc_r + (0.90 - sc_r) * alpha).clamp(0.0, 1.0);
        let og = (sc_g + (0.90 - sc_g) * alpha).clamp(0.0, 1.0);
        let ob = (sc_b + (0.90 - sc_b) * alpha).clamp(0.0, 1.0);
        [
            (srgb_to_linear_1(or) + hdr_r).max(0.0),
            (srgb_to_linear_1(og) + hdr_g).max(0.0),
            (srgb_to_linear_1(ob) + hdr_b).max(0.0),
        ]
    }
}

#[inline]
fn clarity_scale(yc: f32, ylow: f32, cl: f32) -> f32 {
    let y_pos = yc.max(0.0);
    let lp = y_pos.powf(0.45).clamp(0.0, 1.0);
    let mid_w = 4.0 * lp * (1.0 - lp);
    let raw_rel = (y_pos - ylow.max(0.0)) / y_pos.max(0.04);
    let rel = 0.90 * (raw_rel / 0.90).tanh();
    (1.0 + cl * 1.15 * mid_w * rel).max(0.0)
}

#[inline]
fn apply_texture_mod(r: f32, g: f32, b: f32, dog: f32, tex: f32) -> [f32; 3] {
    let (cr, cg, cb) = (r.max(0.0), g.max(0.0), b.max(0.0));
    let yc = luma_709(cr, cg, cb).max(0.0);
    let lp = yc.powf(0.45).clamp(0.0, 1.0);
    let mid_w = smoothstep(0.06, 0.24, lp) * (1.0 - smoothstep(0.76, 0.96, lp));
    let detail_gate = smoothstep(0.002, 0.012, dog.abs());
    let [_, oa, ob] = linear_rgb_to_oklab(cr, cg, cb);
    let chroma = oa.hypot(ob);
    let hue = if chroma > 1e-5 { ob.atan2(oa) } else { 0.0 };
    let skin_w = (1.0 - smoothstep(0.0, 0.48, (hue - 0.88).abs()))
        * smoothstep(0.02, 0.06, chroma)
        * (1.0 - smoothstep(0.14, 0.24, chroma));
    let skin_atten = if tex > 0.0 { 1.0 - 0.65 * skin_w } else { 1.0 };
    let rel = (dog / yc.max(0.04)).clamp(-0.45, 0.45);
    let scale = (1.0 + tex * 0.85 * mid_w * detail_gate * skin_atten * rel).max(0.0);
    [cr * scale, cg * scale, cb * scale]
}

#[inline]
fn sample_curve_ext(lut: &[f32; 256], u: f32) -> f32 {
    if u <= 0.0 {
        return lut[0];
    }
    if u <= 1.0 {
        let scaled = u * 255.0;
        let idx = (scaled.floor() as usize).min(255);
        let next = (idx + 1).min(255);
        let frac = scaled - idx as f32;
        return lut[idx] + (lut[next] - lut[idx]) * frac;
    }
    let slope = (lut[255] - lut[251]) / (4.0 / 255.0);
    (lut[255] + (u - 1.0) * slope).max(0.0)
}

#[inline]
fn apply_luma_curve(rgb: [f32; 3], lut: &[f32; 256], black: f32) -> [f32; 3] {
    let c = rgb.map(|x| {
        if x.is_nan() {
            0.0
        } else {
            x.clamp(0.0, 65504.0)
        }
    });
    let y = luma_709(c[0], c[1], c[2]);
    let target =
        srgb_to_linear_ext(sample_curve_ext(lut, linear_to_srgb_ext(y))).clamp(0.0, 65504.0);
    let cap = if black > 0.0 {
        1.0 + 3.0 * smoothstep(0.0031308, 0.03, y)
    } else {
        4.0
    };
    let chroma = ((target - black) / y.max(1e-7)).clamp(0.0, cap);
    c.map(|v| (target + chroma * (v - y)).clamp(0.0, 65504.0))
}

/// White-point-preserving 3x3 Rodrigues camera calibration matrix `M = [p_R | p_G | p_B]`.
pub(crate) fn calibration_matrix(cal: &CalibrationEdit) -> [[f32; 3]; 3] {
    let n_val = 1.0_f32 / 3.0_f32.sqrt();
    let n = [n_val, n_val, n_val];
    let primaries = [
        ([1.0_f32, 0.0, 0.0], cal.red.hue, cal.red.sat),
        ([0.0_f32, 1.0, 0.0], cal.green.hue, cal.green.sat),
        ([0.0_f32, 0.0, 1.0], cal.blue.hue, cal.blue.sat),
    ];
    let mut cols = [[0.0_f32; 3]; 3];
    for (ci, (e, hue, sat)) in primaries.into_iter().enumerate() {
        let h_i = (hue / 100.0) as f32;
        let s_i = (sat / 100.0) as f32;
        let theta = h_i * 0.436_332_31; // ±25° around neutral gray axis
        let (st, ct) = theta.sin_cos();
        let cross = [
            n[1] * e[2] - n[2] * e[1],
            n[2] * e[0] - n[0] * e[2],
            n[0] * e[1] - n[1] * e[0],
        ];
        let dot_ne = n[0] * e[0] + n[1] * e[1] + n[2] * e[2];
        let v_rot = [
            e[0] * ct + cross[0] * st + n[0] * dot_ne * (1.0 - ct),
            e[1] * ct + cross[1] * st + n[1] * dot_ne * (1.0 - ct),
            e[2] * ct + cross[2] * st + n[2] * dot_ne * (1.0 - ct),
        ];
        let y_i = luma_709(v_rot[0], v_rot[1], v_rot[2]);
        let k_s = (1.0 + s_i * 0.65).clamp(0.25, 1.75);
        cols[ci] = [
            y_i + (v_rot[0] - y_i) * k_s,
            y_i + (v_rot[1] - y_i) * k_s,
            y_i + (v_rot[2] - y_i) * k_s,
        ];
    }
    let mut m = [[0.0_f32; 3]; 3];
    for r in 0..3 {
        let w_out = (cols[0][r] + cols[1][r] + cols[2][r]).max(1e-4);
        m[r][0] = cols[0][r] / w_out;
        m[r][1] = cols[1][r] / w_out;
        m[r][2] = cols[2][r] / w_out;
    }
    m
}

fn apply_calibration(buf: &mut [f32], width: usize, cal: &CalibrationEdit) {
    let m = calibration_matrix(cal);
    let st = (cal.shadow_tint / 100.0) as f32;
    let has_shadow_tint = st.abs() > 1e-4;
    let tint_g = if has_shadow_tint {
        let gr = 2.0_f32.powf(st * 0.16);
        let gg = 2.0_f32.powf(-st * 0.24);
        let gb = 2.0_f32.powf(st * 0.16);
        let norm = luma_709(gr, gg, gb).max(1e-4);
        [gr / norm, gg / norm, gb / norm]
    } else {
        [1.0, 1.0, 1.0]
    };

    par_rows_mut(buf, width * 3, |_, row| {
        for px in row.as_chunks_mut::<3>().0 {
            let (cr, cg, cb) = (px[0].max(0.0), px[1].max(0.0), px[2].max(0.0));
            let mut r = (m[0][0] * cr + m[0][1] * cg + m[0][2] * cb).max(0.0);
            let mut g = (m[1][0] * cr + m[1][1] * cg + m[1][2] * cb).max(0.0);
            let mut b = (m[2][0] * cr + m[2][1] * cg + m[2][2] * cb).max(0.0);
            if has_shadow_tint {
                let y = luma_709(r, g, b).max(0.0);
                let p = y.powf(0.45).clamp(0.0, 1.0);
                let w_sh = 1.0 - smoothstep(0.04, 0.42, p);
                r = (r * (1.0 + (tint_g[0] - 1.0) * w_sh)).max(0.0);
                g = (g * (1.0 + (tint_g[1] - 1.0) * w_sh)).max(0.0);
                b = (b * (1.0 + (tint_g[2] - 1.0) * w_sh)).max(0.0);
            }
            px[0] = r;
            px[1] = g;
            px[2] = b;
        }
    });
}

fn apply_color_grading(buf: &mut [f32], width: usize, cg: &ColorGradingEdit) {
    let wheel_vec = |w: &ColorWheel| -> ([f32; 3], f32) {
        let sat = (w.sat / 100.0) as f32;
        let tint = if sat > 1e-4 {
            let u = ok_hue_unit_rgb(w.hue as f32);
            let scale = sat * 0.22;
            [u[0] * scale, u[1] * scale, u[2] * scale]
        } else {
            [0.0, 0.0, 0.0]
        };
        let luma_ev = (w.luma / 100.0) as f32 * 0.35;
        (tint, luma_ev)
    };
    let (sh_t, sh_l) = wheel_vec(&cg.shadows);
    let (mid_t, mid_l) = wheel_vec(&cg.midtones);
    let (hi_t, hi_l) = wheel_vec(&cg.highlights);
    let bal = (cg.balance / 100.0) as f32 * 0.25;
    let bw = 0.18 + (cg.blending / 100.0) as f32 * 0.32;
    let sh_e0 = 0.15 + bal - bw * 0.5;
    let sh_e1 = 0.50 + bal + bw * 0.5;
    let hi_e0 = 0.50 + bal - bw * 0.5;
    let hi_e1 = 0.85 + bal + bw * 0.5;

    par_rows_mut(buf, width * 3, |_, row| {
        for px in row.as_chunks_mut::<3>().0 {
            let (r, g, b) = (px[0].max(0.0), px[1].max(0.0), px[2].max(0.0));
            let y = luma_709(r, g, b).max(0.0);
            let p = y.powf(0.45).clamp(0.0, 1.0);
            let w_sh = 1.0 - smoothstep(sh_e0, sh_e1, p);
            let w_hi = smoothstep(hi_e0, hi_e1, p);
            let w_mid = (1.0 - w_sh - w_hi).clamp(0.0, 1.0);

            let amp = (y * 0.70 + 0.06).min(1.5);
            let tr = (w_sh * sh_t[0] + w_mid * mid_t[0] + w_hi * hi_t[0]) * amp;
            let tg = (w_sh * sh_t[1] + w_mid * mid_t[1] + w_hi * hi_t[1]) * amp;
            let tb = (w_sh * sh_t[2] + w_mid * mid_t[2] + w_hi * hi_t[2]) * amp;
            let l_gain = 2.0_f32.powf(w_sh * sh_l + w_mid * mid_l + w_hi * hi_l);

            px[0] = ((r + tr) * l_gain).max(0.0);
            px[1] = ((g + tg) * l_gain).max(0.0);
            px[2] = ((b + tb) * l_gain).max(0.0);
        }
    });
}

fn apply_orton_glow(buf: &mut [f32], width: usize, height: usize, pyr: &LowFreqPyramid, amt: f32) {
    let fw = width.max(1) as f32;
    let fh = height.max(1) as f32;
    par_rows_mut(buf, width * 3, |y, row| {
        let v = (y as f32 + 0.5) / fh;
        for (x, px) in row.as_chunks_mut::<3>().0.iter_mut().enumerate() {
            let u = (x as f32 + 0.5) / fw;
            let b_raw = pyr.sample(u, v);
            let (br, bg, bb) = (b_raw[0].max(0.0), b_raw[1].max(0.0), b_raw[2].max(0.0));
            let by = luma_709(br, bg, bb).max(0.0);
            let bp = if by > 0.0 { by.powf(0.45) } else { 0.0 }.clamp(0.0, 1.0);
            let glow_w = smoothstep(0.28, 0.76, bp);
            if glow_w <= 1e-5 {
                continue;
            }
            let soft_k = 0.92 + 0.26 * glow_w;
            let (sr, sg, sb) = (br * soft_k, bg * soft_k, bb * soft_k);
            let k_mix = 0.52 * amt * glow_w;
            let k_veil = 0.22 * amt * glow_w;
            let (cr, cg, cb) = (
                px[0].clamp(0.0, 1.0),
                px[1].clamp(0.0, 1.0),
                px[2].clamp(0.0, 1.0),
            );
            px[0] = (px[0] + (sr - px[0]) * k_mix + sr * k_veil * (1.0 - cr)).max(0.0);
            px[1] = (px[1] + (sg - px[1]) * k_mix + sg * k_veil * (1.0 - cg)).max(0.0);
            px[2] = (px[2] + (sb - px[2]) * k_mix + sb * k_veil * (1.0 - cb)).max(0.0);
        }
    });
}

#[inline]
fn pcg_hash_2d(ix: u32, iy: u32, seed: u32) -> f32 {
    let state = ix
        .wrapping_mul(747_796_405)
        .wrapping_add(iy.wrapping_mul(2_891_336_453))
        .wrapping_add(seed.wrapping_mul(1_664_525))
        .wrapping_add(2_891_336_453);
    let shift = (state >> 28).wrapping_add(4);
    let word = ((state >> shift) ^ state).wrapping_mul(277_803_737);
    let out = (word >> 22) ^ word;
    ((out >> 8) as f32) * (1.0 / 16_777_216.0)
}

#[inline]
fn value_noise_2d(gx: f32, gy: f32, seed: u32) -> f32 {
    let fx_fl = gx.floor();
    let fy_fl = gy.floor();
    let ix = fx_fl as i32 as u32;
    let iy = fy_fl as i32 as u32;
    let tx = gx - fx_fl;
    let ty = gy - fy_fl;
    let sx = tx * tx * (3.0 - 2.0 * tx);
    let sy = ty * ty * (3.0 - 2.0 * ty);
    let h00 = pcg_hash_2d(ix, iy, seed);
    let h10 = pcg_hash_2d(ix.wrapping_add(1), iy, seed);
    let h01 = pcg_hash_2d(ix, iy.wrapping_add(1), seed);
    let h11 = pcg_hash_2d(ix.wrapping_add(1), iy.wrapping_add(1), seed);
    let top = h00 + (h10 - h00) * sx;
    let bot = h01 + (h11 - h01) * sx;
    (top + (bot - top) * sy) - 0.5
}

#[inline]
fn eval_film_grain_noise(u_out: f32, v_out: f32, aspect: f32, size: f32, roughness: f32) -> f32 {
    let grid = 2048.0_f32 / (size * 0.08).max(1.0);
    let (sx, sy) = if aspect >= 1.0 {
        (grid, grid / aspect.max(1e-4))
    } else {
        (grid * aspect, grid)
    };
    let gx = u_out * sx;
    let gy = v_out * sy;
    let r = (roughness / 100.0).clamp(0.0, 1.0);
    let n1 = (value_noise_2d(gx, gy, 1) + value_noise_2d(gx + 37.1, gy + 59.3, 3))
        * std::f32::consts::SQRT_2;
    let n2 = (value_noise_2d(gx * 2.13 + 17.3, gy * 2.13 + 31.7, 2)
        + value_noise_2d(gx * 2.13 + 83.7, gy * 2.13 + 19.1, 4))
        * std::f32::consts::SQRT_2;
    n1 * (1.0 - 0.45 * r) + n2 * (0.45 * r)
}

fn apply_film_grain(buf: &mut [f32], w: usize, h: usize, grain: &GrainEdit) {
    let amt = (grain.amount / 100.0) as f32 * 0.068;
    let size = grain.size as f32;
    let rough = grain.roughness as f32;
    let aspect = (w as f32) / (h as f32).max(1.0);
    let inv_w = 1.0 / w.max(1) as f32;
    let inv_h = 1.0 / h.max(1) as f32;

    par_rows_mut(buf, w * 3, |y, row| {
        let v_out = (y as f32 + 0.5) * inv_h;
        for x in 0..w {
            let u_out = (x as f32 + 0.5) * inv_w;
            let o = x * 3;
            let (r, g, b) = (row[o].max(0.0), row[o + 1].max(0.0), row[o + 2].max(0.0));
            let orig_y = luma_709(r, g, b).max(0.0);
            let y_srgb = linear_to_srgb_1(orig_y.clamp(0.0, 1.0));
            let bell = smoothstep(0.06, 0.32, y_srgb) * (1.0 - smoothstep(0.68, 0.96, y_srgb));
            if bell <= 1e-6 {
                continue;
            }
            let n = eval_film_grain_noise(u_out, v_out, aspect, size, rough);
            let new_y_srgb = (y_srgb + n * amt * bell).clamp(0.0, 1.0);
            let new_y_lin = srgb_to_linear_1(new_y_srgb);
            if orig_y > 1e-5 {
                let ratio = (new_y_lin / orig_y).clamp(0.25, 4.0);
                row[o] = (r * ratio).max(0.0);
                row[o + 1] = (g * ratio).max(0.0);
                row[o + 2] = (b * ratio).max(0.0);
            } else {
                let d = new_y_lin - orig_y;
                row[o] = (r + d).max(0.0);
                row[o + 1] = (g + d).max(0.0);
                row[o + 2] = (b + d).max(0.0);
            }
        }
    });
}

fn apply_vignette(buf: &mut [f32], w: usize, h: usize, vig: &VignetteEdit) {
    let amt = (vig.amount / 100.0) as f32;
    let rnd = (vig.roundness / 100.0) as f32;
    let mid = 0.25 + (vig.midpoint / 100.0) as f32 * 0.75;
    let fw = 0.08 + (vig.feather / 100.0) as f32 * 0.62;
    let hp_str = (vig.highlight_protect / 100.0) as f32;
    let aspect = (w as f32) / (h as f32).max(1.0);
    let (sx, sy) = if rnd > 0.0 {
        let sx = if aspect >= 1.0 {
            1.0 + (aspect - 1.0) * rnd
        } else {
            1.0
        };
        let sy = if aspect < 1.0 {
            1.0 + (1.0 / aspect - 1.0) * rnd
        } else {
            1.0
        };
        (sx, sy)
    } else {
        (1.0, 1.0)
    };
    let s_max = sx.max(sy);
    let p_exp = if rnd <= 0.0 { 2.0 + 3.0 * (-rnd) } else { 2.0 };
    let inv_p = 1.0 / p_exp;
    let inv_w = 1.0 / w.max(1) as f32;
    let inv_h = 1.0 / h.max(1) as f32;
    let e0 = mid - fw * 0.5;
    let e1 = mid + fw * 0.5;
    let is_darken = vig.amount < 0.0;

    par_rows_mut(buf, w * 3, |y, row| {
        let v_out = (y as f32 + 0.5) * inv_h;
        let dy = (v_out - 0.5) * 2.0;
        for x in 0..w {
            let u_out = (x as f32 + 0.5) * inv_w;
            let dx = (u_out - 0.5) * 2.0;
            let r = if rnd > 0.0 {
                (dx * sx).hypot(dy * sy) / s_max
            } else {
                (dx.abs().powf(p_exp) + dy.abs().powf(p_exp)).powf(inv_p)
            };
            let mask = smoothstep(e0, e1, r);
            if mask <= 1e-6 {
                continue;
            }
            let o = x * 3;
            let (cr, cg, cb) = (row[o].max(0.0), row[o + 1].max(0.0), row[o + 2].max(0.0));
            let eff_mask = if is_darken {
                let lum = luma_709(cr, cg, cb).max(0.0);
                let hp = hp_str * smoothstep(0.45, 1.0, lum.clamp(0.0, 1.2));
                mask * (1.0 - 0.75 * hp)
            } else {
                mask
            };
            let gain = 2.0_f32.powf(amt * 1.80 * eff_mask);
            row[o] = (cr * gain).max(0.0);
            row[o + 1] = (cg * gain).max(0.0);
            row[o + 2] = (cb * gain).max(0.0);
        }
    });
}

/// Tier 0 edge-guided chroma denoise in `(Y, Cr, Cb)` opponent space.
fn apply_chroma_denoise(buf: &mut [f32], w: usize, h: usize, strength: f32) {
    if w < 3 || h < 3 {
        return;
    }
    let n = w * h;
    let mut y_ch = vec![0.0_f32; n];
    let mut cr_ch = vec![0.0_f32; n];
    let mut cb_ch = vec![0.0_f32; n];
    for i in 0..n {
        let o = i * 3;
        let r = buf[o];
        let g = buf[o + 1];
        let b = buf[o + 2];
        let y = luma_709(r, g, b);
        y_ch[i] = y;
        cr_ch[i] = r - y;
        cb_ch[i] = b - y;
    }

    let radius: isize = if strength > 0.5 { 3 } else { 2 };
    let sigma_y = 0.04 + 0.14 * strength;
    let inv_2sigma2 = 1.0 / (2.0 * sigma_y * sigma_y);

    let mut cr_tmp = vec![0.0_f32; n];
    let mut cb_tmp = vec![0.0_f32; n];

    // Horizontal pass
    par_rows_mut(&mut cr_tmp, w, |y, cr_out| {
        let row = y * w;
        for x in 0..w {
            let yc = y_ch[row + x];
            let mut wsum = 0.0_f32;
            let mut cr_acc = 0.0_f32;
            for dx in -radius..=radius {
                let sx = (x as isize + dx).clamp(0, w as isize - 1) as usize;
                let dy = y_ch[row + sx] - yc;
                let weight = (-dy * dy * inv_2sigma2).exp();
                wsum += weight;
                cr_acc += cr_ch[row + sx] * weight;
            }
            cr_out[x] = cr_acc / wsum;
        }
    });
    par_rows_mut(&mut cb_tmp, w, |y, cb_out| {
        let row = y * w;
        for x in 0..w {
            let yc = y_ch[row + x];
            let mut wsum = 0.0_f32;
            let mut cb_acc = 0.0_f32;
            for dx in -radius..=radius {
                let sx = (x as isize + dx).clamp(0, w as isize - 1) as usize;
                let dy = y_ch[row + sx] - yc;
                let weight = (-dy * dy * inv_2sigma2).exp();
                wsum += weight;
                cb_acc += cb_ch[row + sx] * weight;
            }
            cb_out[x] = cb_acc / wsum;
        }
    });

    // Vertical pass + reconstruct RGB
    par_rows_mut(buf, w * 3, |y, out_row| {
        for x in 0..w {
            let yc = y_ch[y * w + x];
            let mut wsum = 0.0_f32;
            let mut cr_acc = 0.0_f32;
            let mut cb_acc = 0.0_f32;
            for dy_i in -radius..=radius {
                let sy = (y as isize + dy_i).clamp(0, h as isize - 1) as usize;
                let dy = y_ch[sy * w + x] - yc;
                let weight = (-dy * dy * inv_2sigma2).exp();
                wsum += weight;
                cr_acc += cr_tmp[sy * w + x] * weight;
                cb_acc += cb_tmp[sy * w + x] * weight;
            }
            let cr_f = cr_ch[y * w + x] * (1.0 - strength) + (cr_acc / wsum) * strength;
            let cb_f = cb_ch[y * w + x] * (1.0 - strength) + (cb_acc / wsum) * strength;
            let r = (yc + cr_f).max(0.0);
            let b = (yc + cb_f).max(0.0);
            let g = ((yc - 0.2126 * r - 0.0722 * b) / 0.7152).max(0.0);
            let o = x * 3;
            out_row[o] = r;
            out_row[o + 1] = g;
            out_row[o + 2] = b;
        }
    });
}

/// Tier 0 2-scale À-Trous edge-preserving bilateral luminance denoise.
fn apply_luma_denoise(buf: &mut [f32], w: usize, h: usize, strength: f32, detail: f32) {
    if w < 3 || h < 3 {
        return;
    }
    let n = w * h;
    let mut y0 = vec![0.0_f32; n];
    for (i, slot) in y0.iter_mut().enumerate().take(n) {
        let o = i * 3;
        *slot = luma_709(buf[o], buf[o + 1], buf[o + 2]).max(0.0);
    }

    let sigma = (0.012 + 0.085 * strength) * (1.35 - 0.85 * detail);
    let inv_2sigma2 = 1.0 / (2.0 * sigma * sigma).max(1e-7);

    let mut y_cur = y0.clone();
    let mut y_next = vec![0.0_f32; n];
    for step in [1_isize, 2_isize] {
        par_rows_mut(&mut y_next, w, |y, out_row| {
            for x in 0..w {
                let yc = y_cur[y * w + x];
                let mut wsum = 0.0_f32;
                let mut acc = 0.0_f32;
                for oy in [-step, 0, step] {
                    let sy = (y as isize + oy).clamp(0, h as isize - 1) as usize;
                    let wy = if oy == 0 { 0.5_f32 } else { 0.25_f32 };
                    for ox in [-step, 0, step] {
                        let sx = (x as isize + ox).clamp(0, w as isize - 1) as usize;
                        let wx = if ox == 0 { 0.5_f32 } else { 0.25_f32 };
                        let v = y_cur[sy * w + sx];
                        let diff = v - yc;
                        let weight = wx * wy * (-diff * diff * inv_2sigma2).exp();
                        wsum += weight;
                        acc += v * weight;
                    }
                }
                out_row[x] = acc / wsum.max(1e-6);
            }
        });
        std::mem::swap(&mut y_cur, &mut y_next);
    }

    // Blend smoothed luminance back while preserving exact RGB chromaticity ratios
    par_rows_mut(buf, w * 3, |y, row| {
        for x in 0..w {
            let idx = y * w + x;
            let orig_y = y0[idx];
            if orig_y < 1e-6 {
                continue;
            }
            let target_y = orig_y * (1.0 - strength) + y_cur[idx] * strength;
            let ratio = (target_y / orig_y).clamp(0.25, 4.0);
            let o = x * 3;
            row[o] *= ratio;
            row[o + 1] *= ratio;
            row[o + 2] *= ratio;
        }
    });
}

/// Combined optics + geometry single-pass Catmull-Rom inverse resample.
fn resample_optics_and_geometry(
    src: &[f32],
    src_w: usize,
    src_h: usize,
    recipe: &EditRecipe,
) -> (Vec<f32>, usize, usize) {
    let g = &recipe.geometry;
    let opt = &recipe.optics;
    let swapped = matches!(g.rotate_90, 90 | 270);
    let orient_w = if swapped { src_h } else { src_w };
    let orient_h = if swapped { src_w } else { src_h };

    let crop = g.crop.unwrap_or(Crop {
        x: 0.0,
        y: 0.0,
        width: 1.0,
        height: 1.0,
    });
    let out_w = ((orient_w as f64) * crop.width).round().max(1.0) as usize;
    let out_h = ((orient_h as f64) * crop.height).round().max(1.0) as usize;

    let orient_aspect = (orient_w as f64) / (orient_h as f64);
    let rad = (-g.angle).to_radians();
    let cos_a = rad.cos();
    let sin_a = rad.sin();
    let has_angle = g.angle.abs() >= 1e-4;

    let k1 = if opt.enabled {
        (opt.distortion / 100.0) * 0.22
    } else {
        0.0
    };
    let vig_gain = if opt.enabled {
        (opt.vignetting / 100.0) as f32 * 0.85
    } else {
        0.0
    };
    let tca_shift = if opt.enabled && opt.tca_enabled {
        0.0008_f64
    } else {
        0.0
    };

    let mut out = vec![0.0_f32; out_w * out_h * 3];
    par_rows_mut(&mut out, out_w * 3, |oy, row| {
        let v_crop = (oy as f64 + 0.5) / (out_h as f64);
        let ny_crop = crop.y + v_crop * crop.height;
        for ox in 0..out_w {
            let u_crop = (ox as f64 + 0.5) / (out_w as f64);
            let nx_crop = crop.x + u_crop * crop.width;

            // Undo free straighten angle around oriented center (0.5, 0.5) in metric coords
            let (mut rx, mut ry) = if has_angle {
                let dx = (nx_crop - 0.5) * orient_aspect;
                let dy = ny_crop - 0.5;
                let ux = dx * cos_a - dy * sin_a;
                let uy = dx * sin_a + dy * cos_a;
                (ux / orient_aspect + 0.5, uy + 0.5)
            } else {
                (nx_crop, ny_crop)
            };

            // Undo flips
            if g.flip_h {
                rx = 1.0 - rx;
            }
            if g.flip_v {
                ry = 1.0 - ry;
            }

            // Undo right-angle rotation (CW in UI: 90 CW means src(x,y) -> dst(1-y, x),
            // so inverse maps dst(rx, ry) -> src(ry, 1-rx))
            let (mut sx, mut sy) = match g.rotate_90 {
                90 => (ry, 1.0 - rx),
                180 => (1.0 - rx, 1.0 - ry),
                270 => (1.0 - ry, rx),
                _ => (rx, ry),
            };

            // Radial distortion & vignetting in source normalized coordinates.
            // When k1 > 0 (barrel correction pulls corners outward), pre-scale inward by
            // `1 / (1 + 2 * k1)` so all 4 frame corners remain strictly inside `[0, 1] x [0, 1]`
            // with zero black cut corners (Lightroom Constrain Crop parity).
            let mut dcx = sx - 0.5;
            let mut dcy = sy - 0.5;
            if k1 > 1e-6 {
                let safe_in = 1.0 / (1.0 + 2.0 * k1);
                dcx *= safe_in;
                dcy *= safe_in;
            }
            let r2 = dcx * dcx + dcy * dcy;
            if k1.abs() > 1e-6 {
                let scale = 1.0 + k1 * r2 * 4.0;
                sx = 0.5 + dcx * scale;
                sy = 0.5 + dcy * scale;
            }

            let mut px = if tca_shift > 0.0 {
                let s_r = 1.0 + tca_shift * r2 * 4.0;
                let s_b = 1.0 - tca_shift * r2 * 4.0;
                let pr = sample_catmull_rom(
                    src,
                    src_w,
                    src_h,
                    (0.5 + (sx - 0.5) * s_r) * src_w as f64 - 0.5,
                    (0.5 + (sy - 0.5) * s_r) * src_h as f64 - 0.5,
                );
                let pg = sample_catmull_rom(
                    src,
                    src_w,
                    src_h,
                    sx * src_w as f64 - 0.5,
                    sy * src_h as f64 - 0.5,
                );
                let pb = sample_catmull_rom(
                    src,
                    src_w,
                    src_h,
                    (0.5 + (sx - 0.5) * s_b) * src_w as f64 - 0.5,
                    (0.5 + (sy - 0.5) * s_b) * src_h as f64 - 0.5,
                );
                [pr[0], pg[1], pb[2]]
            } else {
                sample_catmull_rom(
                    src,
                    src_w,
                    src_h,
                    sx * src_w as f64 - 0.5,
                    sy * src_h as f64 - 0.5,
                )
            };

            if vig_gain.abs() > 1e-5 {
                // Positive vignetting lifts dark corners; negative adds creative vignette
                let gain = (1.0 + vig_gain * (r2 as f32) * 2.0).max(0.05);
                px[0] *= gain;
                px[1] *= gain;
                px[2] *= gain;
            }

            let o = ox * 3;
            row[o] = px[0];
            row[o + 1] = px[1];
            row[o + 2] = px[2];
        }
    });

    (out, out_w, out_h)
}

#[inline]
fn catmull_rom_weights(t: f32) -> [f32; 4] {
    let t2 = t * t;
    let t3 = t2 * t;
    [
        -0.5 * t + t2 - 0.5 * t3,
        1.0 - 2.5 * t2 + 1.5 * t3,
        0.5 * t + 2.0 * t2 - 1.5 * t3,
        -0.5 * t2 + 0.5 * t3,
    ]
}

#[inline]
fn sample_catmull_rom(src: &[f32], w: usize, h: usize, fx: f64, fy: f64) -> [f32; 3] {
    let x0 = fx.floor() as isize;
    let y0 = fy.floor() as isize;
    let tx = (fx - x0 as f64) as f32;
    let ty = (fy - y0 as f64) as f32;
    let wx = catmull_rom_weights(tx);
    let wy = catmull_rom_weights(ty);

    let max_x = w as isize - 1;
    let max_y = h as isize - 1;
    let mut acc = [0.0_f32; 3];
    for (j, &wj) in wy.iter().enumerate() {
        let sy = (y0 + j as isize - 1).clamp(0, max_y) as usize;
        let row_off = sy * w * 3;
        for (i, &wi) in wx.iter().enumerate() {
            let sx = (x0 + i as isize - 1).clamp(0, max_x) as usize;
            let o = row_off + sx * 3;
            let weight = wj * wi;
            acc[0] += src[o] * weight;
            acc[1] += src[o + 1] * weight;
            acc[2] += src[o + 2] * weight;
        }
    }
    [acc[0].max(0.0), acc[1].max(0.0), acc[2].max(0.0)]
}

fn box_blur_plane(src: &[f32], dst: &mut [f32], w: usize, h: usize, radius: usize) {
    let r = radius.max(1);
    let mut horiz = vec![0.0_f32; w * h];
    let inv = 1.0 / (2 * r + 1) as f32;

    // Horizontal running sum
    par_rows_mut(&mut horiz, w, |y, out_row| {
        let in_row = &src[y * w..(y + 1) * w];
        let mut sum = 0.0_f32;
        for k in -(r as isize)..=(r as isize) {
            sum += in_row[k.clamp(0, w as isize - 1) as usize];
        }
        for (x, slot) in out_row.iter_mut().enumerate().take(w) {
            *slot = sum * inv;
            let remove_idx = (x as isize - r as isize).clamp(0, w as isize - 1) as usize;
            let add_idx = (x as isize + r as isize + 1).clamp(0, w as isize - 1) as usize;
            sum += in_row[add_idx] - in_row[remove_idx];
        }
    });

    // Vertical running sum
    par_rows_mut(dst, w, |y, out_row| {
        let y_start = (y as isize - r as isize).max(0) as usize;
        let y_end = (y + r).min(h - 1);
        let count = (y_end - y_start + 1) as f32;
        for (x, slot) in out_row.iter_mut().enumerate().take(w) {
            let mut sum = 0.0_f32;
            for sy in y_start..=y_end {
                sum += horiz[sy * w + x];
            }
            *slot = sum / count;
        }
    });
}

fn apply_unsharp_mask(buf: &mut [f32], w: usize, h: usize, strength: f32, mask_thresh: f32) {
    let n = w * h;
    let mut y_plane = vec![0.0_f32; n];
    for (i, slot) in y_plane.iter_mut().enumerate().take(n) {
        let o = i * 3;
        *slot = luma_709(buf[o], buf[o + 1], buf[o + 2]);
    }

    let amount = strength * 0.9;
    par_rows_mut(buf, w * 3, |y, row| {
        let ym1 = y.saturating_sub(1);
        let yp1 = (y + 1).min(h - 1);
        for x in 0..w {
            let xm1 = x.saturating_sub(1);
            let xp1 = (x + 1).min(w - 1);
            let yc = y_plane[y * w + x];
            let blur = (y_plane[ym1 * w + xm1]
                + 2.0 * y_plane[ym1 * w + x]
                + y_plane[ym1 * w + xp1]
                + 2.0 * y_plane[y * w + xm1]
                + 4.0 * yc
                + 2.0 * y_plane[y * w + xp1]
                + y_plane[yp1 * w + xm1]
                + 2.0 * y_plane[yp1 * w + x]
                + y_plane[yp1 * w + xp1])
                / 16.0;
            let hp = yc - blur;
            let edge_w = if mask_thresh > 1e-6 {
                smoothstep(mask_thresh * 0.5, mask_thresh * 2.0, hp.abs())
            } else {
                1.0
            };
            let delta = hp * amount * edge_w;
            let o = x * 3;
            row[o] = (row[o] + delta).max(0.0);
            row[o + 1] = (row[o + 1] + delta).max(0.0);
            row[o + 2] = (row[o + 2] + delta).max(0.0);
        }
    });
}

/// Computes fast quantitative diagnostics for `edit.analyze` & `neb ai-context`.
pub fn analyze_rgb_image(rgb: &RgbImage, metadata: &BTreeMap<String, String>) -> ImageAnalysis {
    let w = rgb.width() as usize;
    let h = rgb.height() as usize;
    let raw = rgb.as_raw();
    let max_dim = w.max(h);
    let step = if max_dim > 512 {
        max_dim.div_ceil(512)
    } else {
        1
    };

    let mut luma_hist = [0_u64; 256];
    let mut sum_luma = 0.0_f64;
    let mut sum_a = 0.0_f64;
    let mut sum_b = 0.0_f64;
    let mut sum_c = 0.0_f64;
    let mut shadow_clip = 0_u64;
    let mut highlight_clip = 0_u64;
    let mut count = 0_u64;
    let mut lap_samples: Vec<f32> = Vec::new();

    for y in (0..h).step_by(step) {
        for x in (0..w).step_by(step) {
            let o = (y * w + x) * 3;
            let r8 = raw[o];
            let g8 = raw[o + 1];
            let b8 = raw[o + 2];
            let luma = (0.2126 * f64::from(r8) + 0.7152 * f64::from(g8) + 0.0722 * f64::from(b8))
                .clamp(0.0, 255.0);
            luma_hist[luma.round() as usize] += 1;
            sum_luma += luma / 255.0;
            if r8 <= 2 && g8 <= 2 && b8 <= 2 {
                shadow_clip += 1;
            }
            if r8 >= 253 || g8 >= 253 || b8 >= 253 {
                highlight_clip += 1;
            }
            let lr = gamut_to_linear(f32::from(r8) / 255.0, KnownGamut::Srgb);
            let lg = gamut_to_linear(f32::from(g8) / 255.0, KnownGamut::Srgb);
            let lb = gamut_to_linear(f32::from(b8) / 255.0, KnownGamut::Srgb);
            let [_, a, b] = linear_rgb_to_oklab(lr, lg, lb);
            sum_a += f64::from(a);
            sum_b += f64::from(b);
            sum_c += f64::from(a.hypot(b));
            count += 1;

            if y > 0 && y + 1 < h && x > 0 && x + 1 < w && lap_samples.len() < 8192 {
                let l_at = |px: usize, py: usize| -> f32 {
                    let i = (py * w + px) * 3;
                    0.2126 * f32::from(raw[i])
                        + 0.7152 * f32::from(raw[i + 1])
                        + 0.0722 * f32::from(raw[i + 2])
                };
                let lap = (4.0 * l_at(x, y)
                    - l_at(x - 1, y)
                    - l_at(x + 1, y)
                    - l_at(x, y - 1)
                    - l_at(x, y + 1))
                .abs();
                lap_samples.push(lap);
            }
        }
    }

    let n = count.max(1) as f64;
    let percentile = |p: f64| -> f64 {
        let target = (n * p) as u64;
        let mut acc = 0_u64;
        for (bin, &c) in luma_hist.iter().enumerate() {
            acc += c;
            if acc >= target {
                return (bin as f64) / 255.0;
            }
        }
        1.0
    };

    // Robust MAD estimator of sensor noise (lower quartile of Laplacian magnitudes filters out real edges)
    let noise_score = if lap_samples.is_empty() {
        0.0
    } else {
        lap_samples.sort_by(|a, b| a.total_cmp(b));
        let q25 = lap_samples[lap_samples.len() / 4];
        (f64::from(q25) * 2.2).clamp(0.0, 100.0)
    };

    let iso = metadata
        .get("ISO")
        .and_then(|s| s.trim().parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v > 0.0);

    let mut luma_hist_16 = [0.0_f64; 16];
    for (b16, chunk) in luma_hist.as_chunks::<16>().0.iter().enumerate() {
        let sum: u64 = chunk.iter().sum();
        luma_hist_16[b16] = ((sum as f64) / n * 10_000.0).round() / 100.0;
    }

    ImageAnalysis {
        width: rgb.width(),
        height: rgb.height(),
        mean_luma: (sum_luma / n * 1000.0).round() / 1000.0,
        median_luma: (percentile(0.5) * 1000.0).round() / 1000.0,
        shadow_clip_pct: (shadow_clip as f64 / n * 10000.0).round() / 100.0,
        highlight_clip_pct: (highlight_clip as f64 / n * 10000.0).round() / 100.0,
        dynamic_range_p02_p98: ((percentile(0.98) - percentile(0.02)) * 1000.0).round() / 1000.0,
        mean_oklab_a: (sum_a / n * 10000.0).round() / 10000.0,
        mean_oklab_b: (sum_b / n * 10000.0).round() / 10000.0,
        mean_chroma: (sum_c / n * 10000.0).round() / 10000.0,
        noise_score: (noise_score * 10.0).round() / 10.0,
        iso,
        luma_hist_16,
    }
}

/// Paints desktop-matching highlight (red) and shadow (blue) clipping indicators onto sRGB pixels.
pub(crate) fn apply_clip_overlay_srgb(rgb: &mut RgbImage) {
    for px in rgb.as_mut().as_chunks_mut::<3>().0 {
        if px[0] >= 253 || px[1] >= 253 || px[2] >= 253 {
            px[0] = 237;
            px[1] = 76;
            px[2] = 66;
        } else if px[0] <= 2 && px[1] <= 2 && px[2] <= 2 {
            px[0] = 61;
            px[1] = 125;
            px[2] = 242;
        }
    }
}

/// Renders 2..=4 labeled variant tiles (`(label, RgbImage)`) in a clean 2x2 or 1x2 darkroom grid.
pub fn render_variants_grid(tiles: &[(String, RgbImage)], tile_max: u32) -> RgbImage {
    let cap = tile_max.clamp(256, 1024);
    let fitted: Vec<(String, RgbImage)> = tiles
        .iter()
        .take(4)
        .map(|(lbl, img)| {
            let resized = image::DynamicImage::ImageRgb8(img.clone())
                .thumbnail(cap, cap)
                .to_rgb8();
            (lbl.clone(), resized)
        })
        .collect();
    if fitted.is_empty() {
        return RgbImage::from_pixel(1, 1, Rgb([26, 26, 28]));
    }
    let cols: u32 = 2;
    let rows: u32 = if fitted.len() <= 2 { 1 } else { 2 };
    let cell_w = fitted.iter().map(|(_, i)| i.width()).max().unwrap_or(1);
    let cell_h = fitted.iter().map(|(_, i)| i.height()).max().unwrap_or(1);
    let gap = 6_u32;
    let out_w = cols * cell_w + (cols + 1) * gap;
    let out_h = rows * cell_h + (rows + 1) * gap;
    let mut canvas = RgbImage::from_pixel(out_w, out_h, Rgb([26, 26, 28]));
    for (idx, (lbl, img)) in fitted.iter().enumerate() {
        let c = (idx as u32) % cols;
        let r = (idx as u32) / cols;
        let x0 = gap + c * (cell_w + gap);
        let y0 = gap + r * (cell_h + gap);
        let ox = x0 + (cell_w - img.width()) / 2;
        let oy = y0 + (cell_h - img.height()) / 2;
        image::imageops::overlay(&mut canvas, img, i64::from(ox), i64::from(oy));
        draw_badge(&mut canvas, ox + 8, oy + 8, lbl);
    }
    canvas
}

/// Renders a clean side-by-side Before | After comparison sprite for AI verification.
/// Overlays a translucent ruby coverage map for either `"all"` masks or a specific mask `id`/`name`
/// onto the rendered sRGB image so CLI/AI agents can visually verify parametric mask boundaries.
pub(crate) fn apply_mask_overlay_srgb_with_semantic(
    after_rgb: &mut RgbImage,
    src_w: usize,
    src_h: usize,
    recipe: &EditRecipe,
    selector: &str,
    semantic_masks: Option<
        &BTreeMap<String, std::sync::Arc<crate::semantic_mask::SemanticMaskMap>>,
    >,
) -> Vec<String> {
    let sel = selector.trim();
    let targets: Vec<&MaskLayer> = if sel.eq_ignore_ascii_case("all") {
        recipe
            .masks
            .iter()
            .filter(|m| m.enabled && !m.shapes.is_empty() && m.opacity > 1e-4)
            .collect()
    } else {
        recipe
            .masks
            .iter()
            .filter(|m| !m.shapes.is_empty() && (m.id == sel || m.name == sel))
            .collect()
    };
    let matched: Vec<String> = targets.iter().map(|m| m.id.clone()).collect();
    if targets.is_empty() {
        return matched;
    }

    let width = after_rgb.width() as usize;
    let height = after_rgb.height() as usize;
    if width == 0 || height == 0 {
        return matched;
    }
    let swapped = matches!(recipe.geometry.rotate_90, 90 | 270);
    let orient_w = if swapped { src_h } else { src_w };
    let orient_h = if swapped { src_w } else { src_h };
    let orient_aspect = (orient_w as f32) / (orient_h as f32).max(1.0);
    let crop = recipe.geometry.crop.unwrap_or(Crop {
        x: 0.0,
        y: 0.0,
        width: 1.0,
        height: 1.0,
    });
    let crop_x = crop.x as f32;
    let crop_y = crop.y as f32;
    let crop_w = crop.width as f32;
    let crop_h = crop.height as f32;
    let inv_w = 1.0_f32 / (width as f32);
    let inv_h = 1.0_f32 / (height as f32);
    let mut eotf = [0.0_f32; 256];
    for (i, slot) in eotf.iter_mut().enumerate() {
        *slot = gamut_to_linear((i as f32) / 255.0, KnownGamut::Srgb);
    }

    let raw = after_rgb.as_mut();
    for y in 0..height {
        let ny = crop_y + ((y as f32 + 0.5) * inv_h) * crop_h;
        for x in 0..width {
            let nx = crop_x + ((x as f32 + 0.5) * inv_w) * crop_w;
            let o = (y * width + x) * 3;
            let lr = eotf[raw[o] as usize];
            let lg = eotf[raw[o + 1] as usize];
            let lb = eotf[raw[o + 2] as usize];
            let mut alpha = 0.0_f32;
            for layer in &targets {
                alpha = alpha.max(eval_mask_layer(
                    layer,
                    nx,
                    ny,
                    orient_aspect,
                    &recipe.geometry,
                    lr,
                    lg,
                    lb,
                    semantic_masks,
                ));
            }
            if alpha <= 0.005 {
                continue;
            }
            let k = (alpha * 0.50).clamp(0.0, 0.55);
            let r = f32::from(raw[o]) * (1.0 - k) + 230.0 * k;
            let g = f32::from(raw[o + 1]) * (1.0 - k) + 64.0 * k;
            let b = f32::from(raw[o + 2]) * (1.0 - k) + 74.0 * k;
            raw[o] = r.round().clamp(0.0, 255.0) as u8;
            raw[o + 1] = g.round().clamp(0.0, 255.0) as u8;
            raw[o + 2] = b.round().clamp(0.0, 255.0) as u8;
        }
    }
    matched
}

pub fn render_before_after_sprite(before: &RgbImage, after: &RgbImage, max_side: u32) -> RgbImage {
    let half_max = (max_side / 2).max(256);
    let b_img = image::DynamicImage::ImageRgb8(before.clone())
        .thumbnail(half_max, half_max)
        .to_rgb8();
    let a_img = image::DynamicImage::ImageRgb8(after.clone())
        .thumbnail(half_max, half_max)
        .to_rgb8();
    let gap = 4_u32;
    let out_w = b_img.width() + gap + a_img.width();
    let out_h = b_img.height().max(a_img.height());
    let mut canvas = RgbImage::from_pixel(out_w, out_h, Rgb([28, 28, 30]));
    let by = (out_h - b_img.height()) / 2;
    let ay = (out_h - a_img.height()) / 2;
    image::imageops::overlay(&mut canvas, &b_img, 0, i64::from(by));
    image::imageops::overlay(
        &mut canvas,
        &a_img,
        i64::from(b_img.width() + gap),
        i64::from(ay),
    );
    draw_badge(&mut canvas, 8, 8, "B");
    draw_badge(&mut canvas, b_img.width() + gap + 8, 8, "A");
    canvas
}

/// Renders a compact numbered contact sheet (up to 16 tiles) for multimodal AI batch triage.
pub fn render_contact_sheet(tiles: &[(usize, RgbImage)], tile_size: u32) -> RgbImage {
    let tile = tile_size.clamp(128, 512);
    let count = tiles.len().clamp(1, 16);
    let cols = if count <= 2 {
        count as u32
    } else if count <= 4 {
        2
    } else if count <= 9 {
        3
    } else {
        4
    };
    let rows = (count as u32).div_ceil(cols);
    let pad = 6_u32;
    let out_w = cols * tile + (cols + 1) * pad;
    let out_h = rows * tile + (rows + 1) * pad;
    let mut canvas = RgbImage::from_pixel(out_w, out_h, Rgb([22, 22, 24]));

    for (idx, (num, img)) in tiles.iter().take(16).enumerate() {
        let col = (idx as u32) % cols;
        let row = (idx as u32) / cols;
        let x0 = pad + col * (tile + pad);
        let y0 = pad + row * (tile + pad);
        let fitted = image::DynamicImage::ImageRgb8(img.clone())
            .thumbnail(tile, tile)
            .to_rgb8();
        let ox = x0 + (tile - fitted.width()) / 2;
        let oy = y0 + (tile - fitted.height()) / 2;
        image::imageops::overlay(&mut canvas, &fitted, i64::from(ox), i64::from(oy));
        draw_badge(&mut canvas, x0 + 6, y0 + 6, &num.to_string());
    }
    canvas
}

pub(crate) fn draw_badge(img: &mut RgbImage, x0: u32, y0: u32, text: &str) {
    let scale = 2_u32;
    let glyph_w = 5 * scale;
    let glyph_h = 7 * scale;
    let pad = 4_u32;
    let bw = text.len() as u32 * (glyph_w + scale) + pad * 2;
    let bh = glyph_h + pad * 2;
    for y in y0..(y0 + bh).min(img.height()) {
        for x in x0..(x0 + bw).min(img.width()) {
            let p = img.get_pixel_mut(x, y);
            p[0] = (u16::from(p[0]) / 4) as u8;
            p[1] = (u16::from(p[1]) / 4) as u8;
            p[2] = (u16::from(p[2]) / 4) as u8;
        }
    }
    let mut cx = x0 + pad;
    let cy = y0 + pad;
    for ch in text.chars() {
        let bits = glyph_5x7(ch);
        for (row_i, &row_bits) in bits.iter().enumerate() {
            for col_i in 0..5 {
                if (row_bits >> (4 - col_i)) & 1 == 1 {
                    for dy in 0..scale {
                        for dx in 0..scale {
                            let px = cx + col_i * scale + dx;
                            let py = cy + row_i as u32 * scale + dy;
                            if px < img.width() && py < img.height() {
                                img.put_pixel(px, py, Rgb([245, 245, 248]));
                            }
                        }
                    }
                }
            }
        }
        cx += glyph_w + scale;
    }
}

fn glyph_5x7(ch: char) -> [u8; 7] {
    match ch {
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1F],
        '3' => [0x1F, 0x02, 0x04, 0x02, 0x01, 0x11, 0x0E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        _ => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_recipe_preserves_pixels_exactly() {
        let img = RgbImage::from_fn(32, 24, |x, y| {
            Rgb([(x * 7) as u8, (y * 9) as u8, ((x + y) * 3) as u8])
        });
        let out = apply_edit_recipe(
            &img,
            &EditRecipe::default(),
            KnownGamut::Srgb,
            KnownGamut::Srgb,
        );
        assert_eq!(img, out);
    }

    #[test]
    fn positive_exposure_lifts_midgray_in_linear_light() {
        // sRGB 118 ≈ 0.18 linear mid-gray; +1 EV should lift linear to ~0.36 -> sRGB ~162
        let img = RgbImage::from_pixel(16, 16, Rgb([118, 118, 118]));
        let mut recipe = EditRecipe::default();
        recipe.tone.exposure = 1.0;
        let out = apply_edit_recipe(&img, &recipe, KnownGamut::Srgb, KnownGamut::Srgb);
        let p = out.get_pixel(8, 8);
        assert!(p[0] >= 156 && p[0] <= 168, "got {:?}", p);
    }

    #[test]
    fn rotate_90_and_crop_produce_exact_expected_dimensions() {
        let img = RgbImage::from_pixel(100, 60, Rgb([100, 120, 140]));
        let mut recipe = EditRecipe::default();
        recipe.geometry.rotate_90 = 90;
        recipe.geometry.crop = Some(Crop {
            x: 0.0,
            y: 0.0,
            width: 0.5,
            height: 0.5,
        });
        let out = apply_edit_recipe(&img, &recipe, KnownGamut::Srgb, KnownGamut::Srgb);
        // 100x60 rotated 90 -> 60x100 -> 0.5x0.5 crop -> 30x50
        assert_eq!((out.width(), out.height()), (30, 50));
    }

    #[test]
    fn warm_wb_increases_red_relative_to_blue() {
        let img = RgbImage::from_pixel(16, 16, Rgb([128, 128, 128]));
        let mut recipe = EditRecipe::default();
        recipe.wb.mode = "custom".into();
        recipe.wb.temp = 7500.0;
        let out = apply_edit_recipe(&img, &recipe, KnownGamut::Srgb, KnownGamut::Srgb);
        let p = out.get_pixel(8, 8);
        assert!(p[0] >= p[2] + 12, "expected warm shift, got {:?}", p);
    }

    #[test]
    fn analysis_and_contact_sheet_work() {
        let img = RgbImage::from_fn(64, 48, |x, _| Rgb([(x * 4) as u8, 120, 140]));
        let mut meta = BTreeMap::new();
        meta.insert("ISO".into(), "800".into());
        let stats = analyze_rgb_image(&img, &meta);
        assert_eq!(stats.iso, Some(800.0));
        assert!(stats.mean_luma > 0.3 && stats.mean_luma < 0.7);
        let hist_sum: f64 = stats.luma_hist_16.iter().sum();
        assert!((hist_sum - 100.0).abs() < 0.5, "hist sum = {hist_sum}");

        let sprite = render_before_after_sprite(&img, &img, 512);
        assert!(sprite.width() > img.width());

        let sheet = render_contact_sheet(&[(1, img.clone()), (2, img)], 128);
        assert!(sheet.width() >= 256);
    }

    #[test]
    fn calibration_preserves_neutral_white_and_shifts_primaries() {
        use crate::CalibrationPrimary;
        let cal = CalibrationEdit {
            shadow_tint: 0.0,
            red: CalibrationPrimary {
                hue: 35.0,
                sat: 25.0,
            },
            green: CalibrationPrimary {
                hue: -25.0,
                sat: 15.0,
            },
            blue: CalibrationPrimary {
                hue: -45.0,
                sat: 40.0,
            },
        };
        let m = calibration_matrix(&cal);
        // White point invariance: each row sums to 1.0
        for (row, vals) in m.iter().enumerate() {
            let sum = vals[0] + vals[1] + vals[2];
            assert!((sum - 1.0).abs() < 1e-5, "row {row} sum = {sum}");
        }
        // Neutral mid-gray stays neutral under primary calibration
        let gray = RgbImage::from_pixel(8, 8, Rgb([140, 140, 140]));
        let recipe = EditRecipe {
            calibration: cal.clone(),
            ..Default::default()
        };
        let out_gray = apply_edit_recipe(&gray, &recipe, KnownGamut::Srgb, KnownGamut::Srgb);
        let p = out_gray.get_pixel(4, 4);
        assert!(
            (p[0] as i32 - 140).abs() <= 1
                && (p[1] as i32 - 140).abs() <= 1
                && (p[2] as i32 - 140).abs() <= 1,
            "neutral shifted: {:?}",
            p
        );
        // Blue primary hue -45 shifts pure blue toward cyan (increases green channel)
        let blue = RgbImage::from_pixel(8, 8, Rgb([40, 80, 210]));
        let out_blue = apply_edit_recipe(&blue, &recipe, KnownGamut::Srgb, KnownGamut::Srgb);
        let pb = out_blue.get_pixel(4, 4);
        assert!(
            pb[1] > 80,
            "expected blue->cyan shift (G > 80), got {:?}",
            pb
        );
    }

    #[test]
    fn negative_highlights_avoids_muddy_gray_on_8bit_clipped_white() {
        let img = RgbImage::from_pixel(8, 8, Rgb([255, 255, 255]));
        let mut recipe = EditRecipe::default();
        recipe.tone.highlights = -60.0;
        let out = apply_edit_recipe(&img, &recipe, KnownGamut::Srgb, KnownGamut::Srgb);
        let p = out.get_pixel(4, 4);
        // Without clip-safe rolloff, highlights=-60 pulls sRGB 255 down to ~195 muddy gray.
        // With 8-bit clip-safe rolloff, saturated white stays clean (>= 225).
        assert!(p[0] >= 225, "clipped white turned muddy gray: {:?}", p);
    }

    #[test]
    fn semantic_mask_aligns_after_rotate_90_and_flip() {
        // Source 40x20: top half (y < 10) is masked (255), bottom half is unmasked (0)
        let src = RgbImage::from_pixel(40, 20, Rgb([140, 140, 140]));
        let mut mask_data = vec![0u8; 40 * 20];
        for y in 0..10 {
            for x in 0..40 {
                mask_data[y * 40 + x] = 255;
            }
        }
        let mut maps = BTreeMap::new();
        maps.insert(
            "sky".to_owned(),
            std::sync::Arc::new(crate::semantic_mask::SemanticMaskMap {
                width: 40,
                height: 20,
                data: mask_data,
            }),
        );
        // Rotate 90 CW: source top half (sy < 0.5) moves to destination RIGHT half (nx > 0.5)
        let mut recipe = EditRecipe::default();
        recipe.geometry.rotate_90 = 90;
        recipe.masks.push(MaskLayer {
            id: "m1".into(),
            name: "sky".into(),
            enabled: true,
            invert: false,
            opacity: 100.0,
            shapes: vec![MaskShape::Semantic {
                op: "add".into(),
                invert: false,
                target: "sky".into(),
                feather: 0.1,
            }],
            adjustments: crate::MaskAdjustments {
                exposure: -2.0,
                ..Default::default()
            },
        });
        let out = apply_edit_recipe_with_semantic_masks(
            &src,
            &recipe,
            KnownGamut::Srgb,
            KnownGamut::Srgb,
            None,
            None,
            Some(&maps),
        );
        assert_eq!((out.width(), out.height()), (20, 40));
        // Destination right half (x=16, y=20) corresponds to source top half -> darkened
        assert!(
            out.get_pixel(16, 20).0[0] < 90,
            "got {:?}",
            out.get_pixel(16, 20)
        );
        // Destination left half (x=3, y=20) corresponds to source bottom half -> untouched ~140
        assert!(
            out.get_pixel(3, 20).0[0] >= 135,
            "got {:?}",
            out.get_pixel(3, 20)
        );
    }
}
