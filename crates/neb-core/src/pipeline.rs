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
//! 6. OKLab Vibrance (with skin-hue protection) + Saturation
//! 7. Edge-masked Unsharp Mask sharpness
//! 8. Soft highlight roll-off + target gamut encode

use std::collections::BTreeMap;

use image::{Rgb, RgbImage};
use serde::{Deserialize, Serialize};

use crate::{
    edit::{EditRecipe, WhiteBalanceEdit},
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
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn luma_709(r: f32, g: f32, b: f32) -> f32 {
    0.2126 * r + 0.7152 * g + 0.0722 * b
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
                    let ev = shadows * 1.45 * sh_w + highlights * 1.35 * hl_w;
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

    // 5b. Tone Curve (Fritsch-Carlson 256-entry LUT in perceptual gamma 2.2 domain: master RGB -> per-channel R/G/B)
    if !recipe.curve.is_identity() {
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

    // 6. OKLab Vibrance (skin-protected) + Saturation
    let vibrance = (recipe.color.vibrance / 100.0) as f32;
    let saturation = (recipe.color.saturation / 100.0) as f32;
    if vibrance.abs() > 1e-4 || saturation.abs() > 1e-4 {
        par_rows_mut(&mut work, width * 3, |_, row| {
            for px in row.as_chunks_mut::<3>().0 {
                let [l, a, b] = linear_rgb_to_oklab(px[0], px[1], px[2]);
                let chroma = a.hypot(b);
                let hue = b.atan2(a);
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
                let [nr, ng, nb] = oklab_to_linear_rgb(l, a * sat_scale, b * sat_scale);
                px[0] = nr;
                px[1] = ng;
                px[2] = nb;
            }
        });
    }

    // 7. Edge-masked Unsharp Mask Sharpness
    let sharpness = (recipe.detail.sharpness / 100.0) as f32;
    if sharpness > 1e-4 && width >= 3 && height >= 3 {
        let mask_thresh = (recipe.detail.sharpness_mask / 100.0) as f32 * 0.08;
        apply_unsharp_mask(&mut work, width, height, sharpness, mask_thresh);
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
    }
}

/// Renders a clean side-by-side Before | After comparison sprite for AI verification.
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

fn draw_badge(img: &mut RgbImage, x0: u32, y0: u32, text: &str) {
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

        let sprite = render_before_after_sprite(&img, &img, 512);
        assert!(sprite.width() > img.width());

        let sheet = render_contact_sheet(&[(1, img.clone()), (2, img)], 128);
        assert!(sheet.width() >= 256);
    }
}
