//! Deterministic physical quality gate (Critic), decoupled anti-mediocrity aesthetic
//! diagnostics, spatial light-flow analysis, and multi-region 1:1 inspection (`inspect_regions`).

use std::collections::BTreeMap;

use anyhow::{ensure, Result};
use image::{imageops, Rgb, RgbImage};
use serde::{Deserialize, Serialize};

use crate::{
    auto_edit::auto_denoise::{compute_effective_iso, parse_exif_iso},
    edit::EditRecipe,
    icc::{gamut_to_linear, KnownGamut},
    pipeline::{linear_rgb_to_oklab, luma_709},
};

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

fn round4(v: f64) -> f64 {
    (v * 10_000.0).round() / 10_000.0
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ColorPole {
    pub hue_deg: f64,
    pub band: String,
    pub weight: f64,
    pub mean_chroma: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SpatialLightFlow {
    /// Positive = center brighter than border (in EV).
    pub center_vs_border_ev: f64,
    /// Positive = bottom brighter than center (in EV).
    pub bottom_vs_center_ev: f64,
    /// Positive = top brighter than bottom (in EV).
    pub top_vs_bottom_ev: f64,
    /// Dynamic span across the 3x3 spatial luminance grid (in EV).
    pub quad_ev_span: f64,
    pub highlight_p95: f64,
    pub highlight_p98: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AestheticSignature {
    pub color_poles: Vec<ColorPole>,
    pub pole_separation_deg: f64,
    pub is_bimodal: bool,
    pub cancellation_ratio: f64,
    pub hue_entropy: f64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub suppress_candidate_hues: Vec<String>,
    pub spatial_light_flow: SpatialLightFlow,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TonePercentiles {
    pub before_p05: f64,
    pub before_p50: f64,
    pub before_p95: f64,
    pub after_p05: f64,
    pub after_p50: f64,
    pub after_p95: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CriticCheck {
    pub id: String,
    /// `"PASS" | "WARN" | "FAIL"`
    pub status: String,
    pub value: f64,
    pub before_value: f64,
    pub delta: f64,
    pub threshold: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggestion: Option<String>,
}

/// Non-blocking aesthetic diagnostics decoupled from the Physical Safety Gate.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AestheticDiagnostics {
    pub craft_score: i32,
    pub highlight_p95: f64,
    pub highlight_p98: f64,
    pub delta_highlight_p95: f64,
    pub center_vs_border_ev: f64,
    pub delta_center_border_ev: f64,
    pub bottom_vs_center_ev: f64,
    pub quad_ev_span: f64,
    pub pole_separation_deg: f64,
    pub bimodal_active: bool,
    pub cancellation_ratio: f64,
    pub hue_entropy_delta: f64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flags: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub suggestions: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CriticReport {
    /// `"PASS" | "WARN" | "FAIL"`
    pub verdict: String,
    /// `0..=100`
    pub score: i32,
    pub tone_percentiles: TonePercentiles,
    pub checks: Vec<CriticCheck>,
    pub aesthetic: AestheticDiagnostics,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct InspectRegionSpec {
    pub id: String,
    #[serde(default, rename = "box")]
    pub bbox: Option<[f64; 4]>,
    #[serde(default)]
    pub point: Option<[f64; 2]>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RegionColorMetric {
    pub oklab_l: f64,
    pub oklab_a: f64,
    pub oklab_b: f64,
    pub chroma: f64,
    pub hue_deg: f64,
    pub luma_p05: f64,
    pub luma_p50: f64,
    pub luma_p95: f64,
    pub noise_std: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct InspectedRegionItem {
    pub id: String,
    #[serde(rename = "box")]
    pub bbox: [f64; 4],
    pub before: RegionColorMetric,
    pub after: RegionColorMetric,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RegionContrastRatio {
    pub a: String,
    pub b: String,
    pub before_ev_gap: f64,
    pub after_ev_gap: f64,
}

#[derive(Debug, Clone)]
pub struct InspectRegionsRender {
    pub sheet_jpeg: Option<Vec<u8>>,
    pub sheet_width: Option<u32>,
    pub sheet_height: Option<u32>,
    pub regions: Vec<InspectedRegionItem>,
    pub contrast_ratios: Vec<RegionContrastRatio>,
    pub source_kind: String,
}

fn srgb_eotf_table() -> [f32; 256] {
    let mut lut = [0.0_f32; 256];
    for (i, slot) in lut.iter_mut().enumerate() {
        *slot = gamut_to_linear((i as f32) / 255.0, KnownGamut::Srgb);
    }
    lut
}

fn hue_band_name(hue_deg: f64) -> &'static str {
    let h = hue_deg.rem_euclid(360.0);
    if !(15.0..340.0).contains(&h) {
        "red"
    } else if h < 45.0 {
        "orange"
    } else if h < 80.0 {
        "yellow"
    } else if h < 155.0 {
        "green"
    } else if h < 205.0 {
        "aqua"
    } else if h < 260.0 {
        "blue"
    } else if h < 305.0 {
        "purple"
    } else {
        "magenta"
    }
}

fn angular_diff_deg(a: f64, b: f64) -> f64 {
    let d = (a - b).abs().rem_euclid(360.0);
    d.min(360.0 - d)
}

fn percentile_from_hist(hist: &[u64], total: u64, frac: f64) -> f64 {
    if total == 0 || hist.is_empty() {
        return 0.0;
    }
    let target = ((total as f64) * frac.clamp(0.0, 1.0)).ceil().max(1.0) as u64;
    let mut acc = 0_u64;
    let last = (hist.len() - 1) as f64;
    for (idx, &c) in hist.iter().enumerate() {
        acc += c;
        if acc >= target {
            return (idx as f64) / last;
        }
    }
    1.0
}

fn haar_hh1_mad_sigma_plane(plane: &[f32], w: usize, h: usize) -> f64 {
    if w < 4 || h < 4 {
        return 0.0;
    }
    let hw = w / 2;
    let hh = h / 2;
    let mut coeffs = Vec::with_capacity(hw * hh);
    for by in 0..hh {
        let r0 = (by * 2) * w;
        let r1 = r0 + w;
        for bx in 0..hw {
            let x0 = bx * 2;
            let hh1 = ((plane[r0 + x0] - plane[r0 + x0 + 1] - plane[r1 + x0] + plane[r1 + x0 + 1])
                * 0.5)
                .abs();
            coeffs.push(hh1);
        }
    }
    if coeffs.is_empty() {
        return 0.0;
    }
    let mid = coeffs.len() / 2;
    coeffs.select_nth_unstable_by(mid, |x, y| x.total_cmp(y));
    (coeffs[mid] as f64) / 0.6745
}

/// Computes dominant color poles, hue entropy, clutter candidates, and 3x3 spatial light flow
/// on an sRGB `RgbImage`.
pub fn compute_aesthetic_signature_rgb(img: &RgbImage) -> AestheticSignature {
    let w = img.width() as usize;
    let h = img.height() as usize;
    if w == 0 || h == 0 {
        return AestheticSignature {
            color_poles: Vec::new(),
            pole_separation_deg: 0.0,
            is_bimodal: false,
            cancellation_ratio: 0.0,
            hue_entropy: 0.0,
            suppress_candidate_hues: Vec::new(),
            spatial_light_flow: SpatialLightFlow {
                center_vs_border_ev: 0.0,
                bottom_vs_center_ev: 0.0,
                top_vs_bottom_ev: 0.0,
                quad_ev_span: 0.0,
                highlight_p95: 0.0,
                highlight_p98: 0.0,
            },
        };
    }

    let eotf = srgb_eotf_table();
    let raw = img.as_raw();
    let step = (w.max(h) / 320).max(1);

    const HUE_BINS: usize = 36;
    let mut hue_weight = [0.0_f64; HUE_BINS];
    let mut hue_chroma_sum = [0.0_f64; HUE_BINS];
    let mut hue_count = [0_u64; HUE_BINS];
    let mut sum_a = 0.0_f64;
    let mut sum_b = 0.0_f64;
    let mut sum_chroma = 0.0_f64;

    let mut grid_y_sum = [0.0_f64; 9];
    let mut grid_cnt = [0_u64; 9];
    let mut luma_hist = [0_u64; 256];
    let mut total_samples = 0_u64;

    for y in (0..h).step_by(step) {
        let gy = ((y * 3) / h).min(2);
        for x in (0..w).step_by(step) {
            let gx = ((x * 3) / w).min(2);
            let o = (y * w + x) * 3;
            let (r8, g8, b8) = (raw[o], raw[o + 1], raw[o + 2]);
            let sr = f32::from(r8) / 255.0;
            let sg = f32::from(g8) / 255.0;
            let sb = f32::from(b8) / 255.0;
            let y_srgb = luma_709(sr, sg, sb).clamp(0.0, 1.0);
            luma_hist[((y_srgb * 255.0 + 0.5) as usize).min(255)] += 1;
            total_samples += 1;

            let lr = eotf[r8 as usize];
            let lg = eotf[g8 as usize];
            let lb = eotf[b8 as usize];
            let y_lin = f64::from(luma_709(lr, lg, lb).max(0.0));
            grid_y_sum[gy * 3 + gx] += y_lin;
            grid_cnt[gy * 3 + gx] += 1;

            let [ol, oa, ob] = linear_rgb_to_oklab(lr, lg, lb);
            let chroma = f64::from(oa.hypot(ob));
            if chroma > 0.035 && ol > 0.12 && ol < 0.96 {
                let hue_deg = f64::from(ob.atan2(oa).to_degrees()).rem_euclid(360.0);
                let bin = ((hue_deg / 10.0).floor() as usize).min(HUE_BINS - 1);
                let w_px = chroma * chroma;
                hue_weight[bin] += w_px;
                hue_chroma_sum[bin] += chroma;
                hue_count[bin] += 1;
                sum_a += f64::from(oa);
                sum_b += f64::from(ob);
                sum_chroma += chroma;
            }
        }
    }

    // Smooth circular 3-tap histogram for peak extraction
    let mut smooth = [0.0_f64; HUE_BINS];
    let mut total_w = 0.0_f64;
    for i in 0..HUE_BINS {
        let prev = (i + HUE_BINS - 1) % HUE_BINS;
        let next = (i + 1) % HUE_BINS;
        smooth[i] = 0.25 * hue_weight[prev] + 0.50 * hue_weight[i] + 0.25 * hue_weight[next];
        total_w += smooth[i];
    }

    let mut hue_entropy = 0.0_f64;
    if total_w > 1e-9 {
        for &w_bin in &smooth {
            if w_bin > 1e-12 {
                let p = w_bin / total_w;
                hue_entropy -= p * p.log2();
            }
        }
    }

    // Find up to 3 well-separated dominant color poles (>= 35° apart)
    let mut bin_order: Vec<usize> = (0..HUE_BINS).collect();
    bin_order.sort_by(|&a, &b| smooth[b].total_cmp(&smooth[a]));
    let mut poles: Vec<ColorPole> = Vec::new();
    for bin in bin_order {
        if total_w <= 1e-9 || smooth[bin] / total_w < 0.06 {
            break;
        }
        let deg = (bin as f64) * 10.0 + 5.0;
        if poles
            .iter()
            .any(|p| angular_diff_deg(p.hue_deg, deg) < 35.0)
        {
            continue;
        }
        let mc = if hue_count[bin] > 0 {
            hue_chroma_sum[bin] / (hue_count[bin] as f64)
        } else {
            0.0
        };
        poles.push(ColorPole {
            hue_deg: round2(deg),
            band: hue_band_name(deg).to_owned(),
            weight: round3(smooth[bin] / total_w),
            mean_chroma: round4(mc),
        });
        if poles.len() >= 3 {
            break;
        }
    }

    let pole_separation_deg = if poles.len() >= 2 {
        round2(angular_diff_deg(poles[0].hue_deg, poles[1].hue_deg))
    } else {
        0.0
    };
    let is_bimodal = poles.len() >= 2
        && poles[1].weight >= 0.10
        && (65.0..=180.0).contains(&pole_separation_deg);

    // Vector cancellation ratio: 1.0 - |sum(a,b)| / sum(chroma) -> high when complementary/cluttered hues cancel out
    let cancellation_ratio = if sum_chroma > 1e-6 {
        round3((1.0 - (sum_a.hypot(sum_b) / sum_chroma)).clamp(0.0, 1.0))
    } else {
        0.0
    };

    // Minor distracting hue bands outside top 2 poles
    let mut suppress_candidate_hues = Vec::new();
    if total_w > 1e-9 && poles.len() >= 2 {
        let mut band_weights: BTreeMap<&'static str, f64> = BTreeMap::new();
        for (bin, &wb) in hue_weight.iter().enumerate() {
            let deg = (bin as f64) * 10.0 + 5.0;
            if angular_diff_deg(deg, poles[0].hue_deg) < 35.0
                || angular_diff_deg(deg, poles[1].hue_deg) < 35.0
            {
                continue;
            }
            *band_weights.entry(hue_band_name(deg)).or_insert(0.0) += wb / total_w;
        }
        let mut ranked: Vec<(&'static str, f64)> = band_weights
            .into_iter()
            .filter(|&(_, w_b)| w_b >= 0.04)
            .collect();
        ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
        for (band, _) in ranked.into_iter().take(2) {
            if !poles.iter().take(2).any(|p| p.band == band) {
                suppress_candidate_hues.push(band.to_owned());
            }
        }
    }

    let mut grid_mean = [0.001_f64; 9];
    for i in 0..9 {
        if grid_cnt[i] > 0 {
            grid_mean[i] = (grid_y_sum[i] / (grid_cnt[i] as f64)).max(0.001);
        }
    }
    let center_y = grid_mean[4];
    let border_y = (grid_mean[0]
        + grid_mean[1]
        + grid_mean[2]
        + grid_mean[3]
        + grid_mean[5]
        + grid_mean[6]
        + grid_mean[7]
        + grid_mean[8])
        / 8.0;
    let top_y = (grid_mean[0] + grid_mean[1] + grid_mean[2]) / 3.0;
    let bottom_y = (grid_mean[6] + grid_mean[7] + grid_mean[8]) / 3.0;
    let min_cell = grid_mean
        .iter()
        .copied()
        .fold(f64::INFINITY, f64::min)
        .max(0.001);
    let max_cell = grid_mean.iter().copied().fold(0.001_f64, f64::max);

    let center_vs_border_ev = round2((center_y / border_y).log2());
    let bottom_vs_center_ev = round2((bottom_y / center_y).log2());
    let top_vs_bottom_ev = round2((top_y / bottom_y).log2());
    let quad_ev_span = round2((max_cell / min_cell).log2());
    let highlight_p95 = round3(percentile_from_hist(&luma_hist, total_samples, 0.95));
    let highlight_p98 = round3(percentile_from_hist(&luma_hist, total_samples, 0.98));

    AestheticSignature {
        color_poles: poles,
        pole_separation_deg,
        is_bimodal,
        cancellation_ratio,
        hue_entropy: round3(hue_entropy),
        suppress_candidate_hues,
        spatial_light_flow: SpatialLightFlow {
            center_vs_border_ev,
            bottom_vs_center_ev,
            top_vs_bottom_ev,
            quad_ev_span,
            highlight_p95,
            highlight_p98,
        },
    }
}

fn rgb_luma_percentiles(img: &RgbImage) -> (f64, f64, f64) {
    let raw = img.as_raw();
    let px = raw.len() / 3;
    if px == 0 {
        return (0.0, 0.0, 0.0);
    }
    let step = (px / 65_536).max(1);
    let mut hist = [0_u64; 256];
    let mut total = 0_u64;
    for i in (0..px).step_by(step) {
        let o = i * 3;
        let y = luma_709(
            f32::from(raw[o]) / 255.0,
            f32::from(raw[o + 1]) / 255.0,
            f32::from(raw[o + 2]) / 255.0,
        )
        .clamp(0.0, 1.0);
        hist[((y * 255.0 + 0.5) as usize).min(255)] += 1;
        total += 1;
    }
    (
        round4(percentile_from_hist(&hist, total, 0.05)),
        round4(percentile_from_hist(&hist, total, 0.50)),
        round4(percentile_from_hist(&hist, total, 0.95)),
    )
}

/// Evaluates the deterministic relative-delta Physical Critic + decoupled Aesthetic Diagnostics
/// on geometry-aligned Before and After sRGB images.
pub fn evaluate_critic(
    before_rgb: &RgbImage,
    after_rgb: &RgbImage,
    recipe: &EditRecipe,
    metadata: &BTreeMap<String, String>,
) -> CriticReport {
    evaluate_critic_with_person_mask(before_rgb, after_rgb, recipe, metadata, None)
}

/// Evaluates the Physical Critic with an optional ONNX `person` semantic mask so `skin_locus`
/// accurately checks real portrait skin (even distant small subjects) while ignoring warm walls.
pub fn evaluate_critic_with_person_mask(
    before_rgb: &RgbImage,
    after_rgb: &RgbImage,
    recipe: &EditRecipe,
    metadata: &BTreeMap<String, String>,
    person_mask: Option<&crate::semantic_mask::SemanticMaskMap>,
) -> CriticReport {
    let w = after_rgb.width().min(before_rgb.width()) as usize;
    let h = after_rgb.height().min(before_rgb.height()) as usize;
    let (before_p05, before_p50, before_p95) = rgb_luma_percentiles(before_rgb);
    let (after_p05, after_p50, after_p95) = rgb_luma_percentiles(after_rgb);
    let tone_percentiles = TonePercentiles {
        before_p05,
        before_p50,
        before_p95,
        after_p05,
        after_p50,
        after_p95,
    };

    let eotf = srgb_eotf_table();
    let bw = before_rgb.width() as usize;
    let aw = after_rgb.width() as usize;
    let braw = before_rgb.as_raw();
    let araw = after_rgb.as_raw();
    let step = (w.max(h) / 384).max(1);

    let mut samples = 0_u64;
    let mut b_hi_clip = 0_u64;
    let mut a_hi_clip = 0_u64;
    let mut new_hi_clip = 0_u64;
    let mut b_sh_crush = 0_u64;
    let mut a_sh_crush = 0_u64;
    let mut new_sh_crush = 0_u64;
    let mut b_oversat = 0_u64;
    let mut a_oversat = 0_u64;
    let mut neon_glare_px = 0_u64;

    let mut skin_w_sum = 0.0_f64;
    let mut skin_ba = 0.0_f64;
    let mut skin_bb = 0.0_f64;
    let mut skin_aa = 0.0_f64;
    let mut skin_ab = 0.0_f64;
    let mut skin_bc = 0.0_f64;
    let mut skin_ac = 0.0_f64;

    let sw = w.div_ceil(step).max(1);
    let sh = h.div_ceil(step).max(1);
    let mut after_luma_plane = Vec::with_capacity(sw * sh);
    let mut before_luma_plane = Vec::with_capacity(sw * sh);

    for y in (0..h).step_by(step) {
        for x in (0..w).step_by(step) {
            let bo = (y * bw + x) * 3;
            let ao = (y * aw + x) * 3;
            let (br8, bg8, bb8) = (braw[bo], braw[bo + 1], braw[bo + 2]);
            let (ar8, ag8, ab8) = (araw[ao], araw[ao + 1], araw[ao + 2]);

            samples += 1;
            let b_hi = br8 >= 253 || bg8 >= 253 || bb8 >= 253;
            let a_hi = ar8 >= 253 || ag8 >= 253 || ab8 >= 253;
            if b_hi {
                b_hi_clip += 1;
            }
            if a_hi {
                a_hi_clip += 1;
                if !b_hi {
                    new_hi_clip += 1;
                }
            }

            let b_sh = br8 <= 3 && bg8 <= 3 && bb8 <= 3;
            let a_sh = ar8 <= 3 && ag8 <= 3 && ab8 <= 3;
            if b_sh {
                b_sh_crush += 1;
            }
            if a_sh {
                a_sh_crush += 1;
                if !b_sh {
                    new_sh_crush += 1;
                }
            }

            let by = luma_709(
                f32::from(br8) / 255.0,
                f32::from(bg8) / 255.0,
                f32::from(bb8) / 255.0,
            );
            let ay = luma_709(
                f32::from(ar8) / 255.0,
                f32::from(ag8) / 255.0,
                f32::from(ab8) / 255.0,
            );
            before_luma_plane.push(by);
            after_luma_plane.push(ay);

            let [bl, ba, bb] =
                linear_rgb_to_oklab(eotf[br8 as usize], eotf[bg8 as usize], eotf[bb8 as usize]);
            let [al, aa, ab] =
                linear_rgb_to_oklab(eotf[ar8 as usize], eotf[ag8 as usize], eotf[ab8 as usize]);
            let b_ch = f64::from(ba.hypot(bb));
            let a_ch = f64::from(aa.hypot(ab));
            if b_ch > 0.27 {
                b_oversat += 1;
            }
            if a_ch > 0.27 {
                a_oversat += 1;
            }
            // Neon plastic glare: overly bright & electric green/cyan/blue
            let a_hue = f64::from(ab.atan2(aa).to_degrees()).rem_euclid(360.0);
            if a_ch > 0.21 && al > 0.58 && (95.0..=265.0).contains(&a_hue) {
                neon_glare_px += 1;
            }

            // Multicultural skin locus measured on Before pixels; gated by ONNX person mask when available
            let in_person = person_mask.is_none_or(|pm| {
                let u = (x as f32 + 0.5) / (w.max(1) as f32);
                let v = (y as f32 + 0.5) / (h.max(1) as f32);
                pm.sample_bilinear(u, v) >= 0.35
            });
            if in_person
                && (0.34..=0.84).contains(&bl)
                && (0.025..=0.145).contains(&ba)
                && (0.020..=0.135).contains(&bb)
                && (0.035..=0.185).contains(&b_ch)
            {
                skin_w_sum += 1.0;
                skin_ba += f64::from(ba);
                skin_bb += f64::from(bb);
                skin_aa += f64::from(aa);
                skin_ab += f64::from(ab);
                skin_bc += b_ch;
                skin_ac += a_ch;
            }
        }
    }

    let total_f = (samples.max(1)) as f64;
    let b_hi_pct = 100.0 * (b_hi_clip as f64) / total_f;
    let a_hi_pct = 100.0 * (a_hi_clip as f64) / total_f;
    let new_hi_pct = 100.0 * (new_hi_clip as f64) / total_f;

    let b_sh_pct = 100.0 * (b_sh_crush as f64) / total_f;
    let a_sh_pct = 100.0 * (a_sh_crush as f64) / total_f;
    let new_sh_pct = 100.0 * (new_sh_crush as f64) / total_f;

    let b_over_pct = 100.0 * (b_oversat as f64) / total_f;
    let a_over_pct = 100.0 * (a_oversat as f64) / total_f;
    let over_delta = a_over_pct - b_over_pct;

    let mut checks = Vec::with_capacity(5);
    let mut score = 100_i32;

    // 1. highlight_clip
    let (hi_status, hi_sugg) = if new_hi_pct > 5.5 {
        score -= 28;
        (
            "FAIL",
            Some("Pull tone.highlights / tone.whites down or lower tone.exposure to recover clipped highlights."),
        )
    } else if new_hi_pct > 2.5 {
        score -= 10;
        (
            "WARN",
            Some("Slightly reduce tone.highlights or tone.whites to protect bright detail."),
        )
    } else {
        ("PASS", None)
    };
    checks.push(CriticCheck {
        id: "highlight_clip".into(),
        status: hi_status.into(),
        value: round2(a_hi_pct),
        before_value: round2(b_hi_pct),
        delta: round2(new_hi_pct),
        threshold: "WARN newly clipped > 2.5%, FAIL > 5.5%".into(),
        message: format!(
            "Highlights clipped: {:.2}% (before {:.2}%, newly clipped +{:.2}%)",
            a_hi_pct, b_hi_pct, new_hi_pct
        ),
        suggestion: hi_sugg.map(str::to_owned),
    });

    // 2. shadow_crush
    let (sh_status, sh_sugg) = if new_sh_crush > 0 && new_sh_pct > 8.0 {
        score -= 22;
        (
            "FAIL",
            Some("Lift tone.blacks or tone.shadows (or lower shadow-end curve dip) to prevent shadow crushing."),
        )
    } else if new_sh_pct > 3.5 {
        score -= 8;
        (
            "WARN",
            Some("Ease tone.blacks / presence.dehaze to keep subtle shadow texture."),
        )
    } else {
        ("PASS", None)
    };
    checks.push(CriticCheck {
        id: "shadow_crush".into(),
        status: sh_status.into(),
        value: round2(a_sh_pct),
        before_value: round2(b_sh_pct),
        delta: round2(new_sh_pct),
        threshold: "WARN newly crushed > 3.5%, FAIL > 8.0%".into(),
        message: format!(
            "Shadows crushed: {:.2}% (before {:.2}%, newly crushed +{:.2}%)",
            a_sh_pct, b_sh_pct, new_sh_pct
        ),
        suggestion: sh_sugg.map(str::to_owned),
    });

    // 3. skin_locus (with ONNX person mask: active for >= 0.2% frame with no upper cap;
    //    without person mask: heuristic skin area must be in [1.5%, 35%] to exclude warm wood/tungsten walls)
    let is_mono = recipe.color.saturation <= -90.0;
    let skin_ratio = skin_w_sum / total_f;
    let has_person_mask = person_mask.is_some();
    let skin_active = if has_person_mask {
        skin_ratio >= 0.002 && !is_mono
    } else {
        (0.015..=0.35).contains(&skin_ratio) && !is_mono
    };
    if skin_active {
        let b_hue = (skin_bb / skin_w_sum)
            .atan2(skin_ba / skin_w_sum)
            .to_degrees()
            .rem_euclid(360.0);
        let a_hue = (skin_ab / skin_w_sum)
            .atan2(skin_aa / skin_w_sum)
            .to_degrees()
            .rem_euclid(360.0);
        let hue_shift = angular_diff_deg(a_hue, b_hue);
        let b_c = skin_bc / skin_w_sum;
        let a_c = skin_ac / skin_w_sum;
        let chroma_ratio = if b_c > 1e-4 { a_c / b_c } else { 1.0 };
        let green_cast = (skin_aa / skin_w_sum) < 0.012;
        let (sk_status, sk_sugg) = if green_cast || hue_shift > 18.0 || chroma_ratio > 1.55 {
            score -= 22;
            (
                "FAIL",
                Some("Skin tone drifted out of natural locus; dial back wb.tint / color_grading / hsl.orange or protect skin with a mask."),
            )
        } else if hue_shift > 10.0 || chroma_ratio > 1.32 || chroma_ratio < 0.65 {
            score -= 8;
            (
                "WARN",
                Some("Noticeable skin hue/chroma shift; check hsl.orange and wb.tint."),
            )
        } else {
            ("PASS", None)
        };
        let mode_note = if has_person_mask {
            "ONNX person mask"
        } else {
            "heuristic"
        };
        checks.push(CriticCheck {
            id: "skin_locus".into(),
            status: sk_status.into(),
            value: round2(hue_shift),
            before_value: round2(b_hue),
            delta: round2(chroma_ratio - 1.0),
            threshold: "WARN hue shift > 10° or chroma > 1.32x, FAIL > 18° or green cast".into(),
            message: format!(
                "Skin region ({:.2}% frame, {mode_note}): hue shift {:.1}°, chroma {:.2}x",
                skin_ratio * 100.0,
                hue_shift,
                chroma_ratio
            ),
            suggestion: sk_sugg.map(str::to_owned),
        });
    } else {
        let msg = if !has_person_mask && skin_ratio > 0.35 && !is_mono {
            format!(
                "Heuristic skin-hue area is {:.1}% (>35%, likely warm tungsten/wood/brick ambient rather than portrait skin); verify real subject skin via `inspect` or install `mask-scene` ONNX pack",
                skin_ratio * 100.0
            )
        } else {
            "No significant skin region detected or monochrome grade".into()
        };
        checks.push(CriticCheck {
            id: "skin_locus".into(),
            status: "PASS".into(),
            value: 0.0,
            before_value: 0.0,
            delta: 0.0,
            threshold: "Skipped (<1.5% or >35% heuristic warm cast, or monochrome)".into(),
            message: msg,
            suggestion: None,
        });
    }

    // 4. gamut_oversat
    let (ov_status, ov_sugg) = if over_delta > 6.0 && a_over_pct > 8.0 {
        score -= 18;
        (
            "FAIL",
            Some("Excessive gamut clipping in saturated hues; reduce color.saturation/vibrance or use color.density / targeted hsl.s cut."),
        )
    } else if over_delta > 2.5 && a_over_pct > 3.5 {
        score -= 8;
        (
            "WARN",
            Some("Moderate oversaturation increase; consider easing color.saturation or vibrant HSL bands."),
        )
    } else {
        ("PASS", None)
    };
    checks.push(CriticCheck {
        id: "gamut_oversat".into(),
        status: ov_status.into(),
        value: round2(a_over_pct),
        before_value: round2(b_over_pct),
        delta: round2(over_delta),
        threshold: "WARN delta > +2.5%, FAIL > +6.0%".into(),
        message: format!(
            "High-chroma gamut stress: {:.2}% (before {:.2}%, delta {:+.2}%)",
            a_over_pct, b_over_pct, over_delta
        ),
        suggestion: ov_sugg.map(str::to_owned),
    });

    // 5. shadow_noise
    let exif_iso = parse_exif_iso(metadata);
    let before_sigma = haar_hh1_mad_sigma_plane(&before_luma_plane, sw, sh);
    let after_sigma = haar_hh1_mad_sigma_plane(&after_luma_plane, sw, sh);
    let eff_iso = compute_effective_iso(exif_iso, recipe.tone.exposure, recipe.tone.shadows);
    let no_denoise = recipe.detail.luma < 8.0 && recipe.detail.chroma < 8.0;
    let sigma_jump = after_sigma - before_sigma;
    let (nr_status, nr_sugg) = if (eff_iso > 3200.0 && no_denoise && sigma_jump > 0.008)
        || (sigma_jump > 0.028 && recipe.grain.amount < 15.0)
    {
        score -= 10;
        (
            "WARN",
            Some("Shadow lift/high ISO amplified noise; consider adding modest detail.luma / detail.chroma denoise."),
        )
    } else if eff_iso > 2400.0 && no_denoise && recipe.tone.shadows > 35.0 {
        score -= 6;
        (
            "WARN",
            Some("High effective ISO with shadow lift and zero denoise; verify 1:1 shadow noise via `inspect`."),
        )
    } else {
        ("PASS", None)
    };
    checks.push(CriticCheck {
        id: "shadow_noise".into(),
        status: nr_status.into(),
        value: round4(after_sigma),
        before_value: round4(before_sigma),
        delta: round4(sigma_jump),
        threshold: "WARN eff_iso > 2400 with shadow lift & no denoise, or sigma jump > +0.028"
            .into(),
        message: format!(
            "Noise HH1 sigma {:.4} (before {:.4}, eff ISO {:.0})",
            after_sigma, before_sigma, eff_iso
        ),
        suggestion: nr_sugg.map(str::to_owned),
    });

    // Decoupled non-blocking Aesthetic Diagnostics
    let b_sig = compute_aesthetic_signature_rgb(before_rgb);
    let a_sig = compute_aesthetic_signature_rgb(after_rgb);
    let delta_hi_p95 =
        round3(a_sig.spatial_light_flow.highlight_p95 - b_sig.spatial_light_flow.highlight_p95);
    let delta_cb_ev = round2(
        a_sig.spatial_light_flow.center_vs_border_ev - b_sig.spatial_light_flow.center_vs_border_ev,
    );
    let entropy_delta = round3(a_sig.hue_entropy - b_sig.hue_entropy);

    let mut flags = Vec::new();
    let mut suggestions = Vec::new();
    let mut craft = 88_i32;

    if a_sig.spatial_light_flow.highlight_p95 < 0.70 && delta_hi_p95 < -0.04 {
        flags.push("muddy_highlights".into());
        suggestions.push(
            "Highlights lost airiness (P95 dropped below 0.70); recover whites or use curve.luma highlight lift.".into(),
        );
        craft -= 10;
    }
    if a_sig.spatial_light_flow.quad_ev_span < 0.85
        && a_sig.spatial_light_flow.center_vs_border_ev.abs() < 0.15
    {
        flags.push("flat_lighting".into());
        suggestions.push(
            "Spatial light flow is flat; shape depth with subtle vignette, radial/linear mask, or local exposure separation.".into(),
        );
        craft -= 8;
    }
    if !is_mono && a_sig.cancellation_ratio > 0.78 && a_sig.hue_entropy > 3.6 {
        flags.push("muddy_neutral_soup".into());
        suggestions.push(
            "Opposing hues are canceling into muddy neutrals; unify palette via color_grading or subtract minor hues in hsl.".into(),
        );
        craft -= 8;
    }
    if !is_mono
        && !a_sig.suppress_candidate_hues.is_empty()
        && a_sig.hue_entropy > 3.3
        && entropy_delta > 0.12
    {
        flags.push("cluttered_palette".into());
        suggestions.push(format!(
            "Palette entropy increased; consider desaturating distracting bands ({}).",
            a_sig.suppress_candidate_hues.join(", ")
        ));
        craft -= 6;
    }
    let neon_pct = 100.0 * (neon_glare_px as f64) / total_f;
    if !is_mono && neon_pct > 2.8 {
        flags.push("neon_plastic_glare".into());
        suggestions.push(
            "Bright electric green/cyan/blue glare detected; tame with hsl green/aqua/blue saturation/luminance or color.density.".into(),
        );
        craft -= 10;
    }
    if before_p05 < 0.12 && after_p05 - before_p05 > 0.08 && recipe.tone.shadows > 30.0 {
        flags.push("overlifted_mist_shadows".into());
        suggestions.push(
            "Deep dark anchors lifted too far (P05 jumped > +0.08); anchor blacks via tone.blacks or curve.luma toe to keep depth.".into(),
        );
        craft -= 8;
    }

    let aesthetic = AestheticDiagnostics {
        craft_score: craft.clamp(0, 100),
        highlight_p95: a_sig.spatial_light_flow.highlight_p95,
        highlight_p98: a_sig.spatial_light_flow.highlight_p98,
        delta_highlight_p95: delta_hi_p95,
        center_vs_border_ev: a_sig.spatial_light_flow.center_vs_border_ev,
        delta_center_border_ev: delta_cb_ev,
        bottom_vs_center_ev: a_sig.spatial_light_flow.bottom_vs_center_ev,
        quad_ev_span: a_sig.spatial_light_flow.quad_ev_span,
        pole_separation_deg: a_sig.pole_separation_deg,
        bimodal_active: a_sig.is_bimodal,
        cancellation_ratio: a_sig.cancellation_ratio,
        hue_entropy_delta: entropy_delta,
        flags,
        suggestions,
    };

    let verdict = if checks.iter().any(|c| c.status == "FAIL") {
        "FAIL"
    } else if checks.iter().any(|c| c.status == "WARN") {
        "WARN"
    } else {
        "PASS"
    };

    CriticReport {
        verdict: verdict.into(),
        score: score.clamp(0, 100),
        tone_percentiles,
        checks,
        aesthetic,
    }
}

fn resolve_region_box(spec: &InspectRegionSpec, w: usize, h: usize) -> Result<[f64; 4]> {
    if let Some([x, y, bw, bh]) = spec.bbox {
        ensure!(
            x.is_finite() && y.is_finite() && bw.is_finite() && bh.is_finite(),
            "E_INVALID: inspect region '{}' box values must be finite",
            spec.id
        );
        ensure!(
            bw > 0.005 && bh > 0.005 && bw <= 1.0 && bh <= 1.0,
            "E_INVALID: inspect region '{}' box size must be within (0.005, 1.0]",
            spec.id
        );
        let cx = x.clamp(0.0, 1.0 - bw);
        let cy = y.clamp(0.0, 1.0 - bh);
        return Ok([round4(cx), round4(cy), round4(bw), round4(bh)]);
    }
    if let Some([px, py]) = spec.point {
        ensure!(
            px.is_finite() && py.is_finite(),
            "E_INVALID: inspect region '{}' point must be finite",
            spec.id
        );
        let bw = (256.0 / (w.max(1) as f64)).clamp(0.08, 0.35);
        let bh = (256.0 / (h.max(1) as f64)).clamp(0.08, 0.35);
        let cx = (px.clamp(0.0, 1.0) - bw * 0.5).clamp(0.0, 1.0 - bw);
        let cy = (py.clamp(0.0, 1.0) - bh * 0.5).clamp(0.0, 1.0 - bh);
        return Ok([round4(cx), round4(cy), round4(bw), round4(bh)]);
    }
    anyhow::bail!(
        "E_INVALID: inspect region '{}' requires either box [x,y,w,h] or point [x,y]",
        spec.id
    );
}

fn measure_region(img: &RgbImage, bbox: [f64; 4]) -> (RegionColorMetric, RgbImage) {
    let iw = img.width();
    let ih = img.height();
    let x0 = ((bbox[0] * f64::from(iw)).floor() as u32).min(iw.saturating_sub(1));
    let y0 = ((bbox[1] * f64::from(ih)).floor() as u32).min(ih.saturating_sub(1));
    let rw = ((bbox[2] * f64::from(iw)).round() as u32)
        .max(4)
        .min(iw.saturating_sub(x0).max(1));
    let rh = ((bbox[3] * f64::from(ih)).round() as u32)
        .max(4)
        .min(ih.saturating_sub(y0).max(1));
    let crop = imageops::crop_imm(img, x0, y0, rw, rh).to_image();

    let eotf = srgb_eotf_table();
    let raw = crop.as_raw();
    let w = crop.width() as usize;
    let h = crop.height() as usize;
    let n = (w * h).max(1);
    let mut l_sum = 0.0_f64;
    let mut a_sum = 0.0_f64;
    let mut b_sum = 0.0_f64;
    let mut luma_hist = [0_u64; 256];
    let mut luma_plane = Vec::with_capacity(n);

    for i in 0..n {
        let o = i * 3;
        let (r8, g8, b8) = (raw[o], raw[o + 1], raw[o + 2]);
        let y_srgb = luma_709(
            f32::from(r8) / 255.0,
            f32::from(g8) / 255.0,
            f32::from(b8) / 255.0,
        )
        .clamp(0.0, 1.0);
        luma_plane.push(y_srgb);
        luma_hist[((y_srgb * 255.0 + 0.5) as usize).min(255)] += 1;
        let [ol, oa, ob] =
            linear_rgb_to_oklab(eotf[r8 as usize], eotf[g8 as usize], eotf[b8 as usize]);
        l_sum += f64::from(ol);
        a_sum += f64::from(oa);
        b_sum += f64::from(ob);
    }

    let nf = n as f64;
    let ml = l_sum / nf;
    let ma = a_sum / nf;
    let mb = b_sum / nf;
    let chroma = ma.hypot(mb);
    let hue_deg = if chroma > 1e-5 {
        mb.atan2(ma).to_degrees().rem_euclid(360.0)
    } else {
        0.0
    };
    let noise_std = haar_hh1_mad_sigma_plane(&luma_plane, w, h);

    let metric = RegionColorMetric {
        oklab_l: round4(ml),
        oklab_a: round4(ma),
        oklab_b: round4(mb),
        chroma: round4(chroma),
        hue_deg: round2(hue_deg),
        luma_p05: round4(percentile_from_hist(&luma_hist, n as u64, 0.05)),
        luma_p50: round4(percentile_from_hist(&luma_hist, n as u64, 0.50)),
        luma_p95: round4(percentile_from_hist(&luma_hist, n as u64, 0.95)),
        noise_std: round4(noise_std),
    };
    (metric, crop)
}

/// Inspects 1..=4 regions at native 1:1 resolution on geometry-aligned Before & After frames.
pub fn inspect_regions_rgb(
    before_rgb: &RgbImage,
    after_rgb: &RgbImage,
    specs: &[InspectRegionSpec],
    build_sheet: bool,
) -> Result<(
    Vec<InspectedRegionItem>,
    Vec<RegionContrastRatio>,
    Option<RgbImage>,
)> {
    ensure!(
        (1..=4).contains(&specs.len()),
        "E_INVALID: inspect expects 1 to 4 regions"
    );
    let w = after_rgb.width() as usize;
    let h = after_rgb.height() as usize;
    ensure!(w > 0 && h > 0, "E_INVALID: empty image for inspect");

    let mut items = Vec::with_capacity(specs.len());
    let mut crops: Vec<(RgbImage, RgbImage)> = Vec::with_capacity(specs.len());
    for spec in specs {
        let id = spec.id.trim();
        ensure!(
            !id.is_empty() && id.len() <= 32,
            "E_INVALID: invalid inspect region id"
        );
        let bbox = resolve_region_box(spec, w, h)?;
        let (before_m, before_crop) = measure_region(before_rgb, bbox);
        let (after_m, after_crop) = measure_region(after_rgb, bbox);
        items.push(InspectedRegionItem {
            id: id.to_owned(),
            bbox,
            before: before_m,
            after: after_m,
        });
        if build_sheet {
            crops.push((before_crop, after_crop));
        }
    }

    let mut contrast_ratios = Vec::new();
    for i in 0..items.len() {
        for j in (i + 1)..items.len() {
            let b_gap = ((items[i].before.luma_p50.max(0.005).powf(2.2))
                / (items[j].before.luma_p50.max(0.005).powf(2.2)))
            .log2();
            let a_gap = ((items[i].after.luma_p50.max(0.005).powf(2.2))
                / (items[j].after.luma_p50.max(0.005).powf(2.2)))
            .log2();
            contrast_ratios.push(RegionContrastRatio {
                a: items[i].id.clone(),
                b: items[j].id.clone(),
                before_ev_gap: round2(b_gap),
                after_ev_gap: round2(a_gap),
            });
        }
    }

    let sheet = if build_sheet {
        // Stack rows: each row is [Before 1:1 (fit 320px)] | divider | [After 1:1 (fit 320px)]
        let tile = 320_u32;
        let gap = 8_u32;
        let sheet_w = tile * 2 + gap * 3;
        let sheet_h = (crops.len() as u32) * (tile + gap) + gap;
        let mut canvas = RgbImage::from_pixel(sheet_w, sheet_h, Rgb([26, 26, 26]));
        for (idx, (bc, ac)) in crops.iter().enumerate() {
            let y_base = gap + (idx as u32) * (tile + gap);
            let fit = |src: &RgbImage| -> RgbImage {
                if src.width() > tile || src.height() > tile {
                    image::DynamicImage::ImageRgb8(src.clone())
                        .thumbnail(tile, tile)
                        .to_rgb8()
                } else {
                    src.clone()
                }
            };
            let b_fit = fit(bc);
            let a_fit = fit(ac);
            let bx = gap + (tile - b_fit.width()) / 2;
            let by = y_base + (tile - b_fit.height()) / 2;
            let ax = gap * 2 + tile + (tile - a_fit.width()) / 2;
            let ay = y_base + (tile - a_fit.height()) / 2;
            imageops::overlay(&mut canvas, &b_fit, i64::from(bx), i64::from(by));
            imageops::overlay(&mut canvas, &a_fit, i64::from(ax), i64::from(ay));
            let row_num = idx + 1;
            crate::pipeline::draw_badge(&mut canvas, gap + 6, y_base + 6, &format!("{row_num}B"));
            crate::pipeline::draw_badge(
                &mut canvas,
                gap * 2 + tile + 6,
                y_base + 6,
                &format!("{row_num}A"),
            );
        }
        Some(canvas)
    } else {
        None
    };

    Ok((items, contrast_ratios, sheet))
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PointSampleResult {
    pub point: [f64; 2],
    pub radius: f64,
    pub srgb: [u8; 3],
    pub oklab_l: f64,
    pub oklab_a: f64,
    pub oklab_b: f64,
    pub chroma: f64,
    pub oklab_hue_deg: f64,
    /// Perceptual gamma-2.2 HSV hue (`0..360°`) & saturation (`0..1`) matching `color_range` masks.
    pub mask_hue_deg: f64,
    pub mask_sat: f64,
    pub luma_p05: f64,
    pub luma_p50: f64,
    pub luma_p95: f64,
    pub suggested_color_range: crate::edit::MaskShape,
    pub suggested_luma_range: crate::edit::MaskShape,
}

/// Samples a circular/square neighborhood around normalized `(px, py)` and returns exact color metrics
/// plus ready-to-paste `color_range` and `luma_range` mask shapes aligned with Lumen's mask engine.
pub fn sample_point_rgb(
    img: &RgbImage,
    px: f64,
    py: f64,
    radius: f64,
) -> Result<PointSampleResult> {
    ensure!(
        px.is_finite() && py.is_finite() && (0.0..=1.0).contains(&px) && (0.0..=1.0).contains(&py),
        "E_INVALID: sample point coordinates must be within 0..=1"
    );
    let r_norm = if radius.is_finite() {
        radius.clamp(0.002, 0.25)
    } else {
        0.02
    };
    let iw = img.width().max(1);
    let ih = img.height().max(1);
    let cx = (px * f64::from(iw)).round() as i64;
    let cy = (py * f64::from(ih)).round() as i64;
    let rx = ((r_norm * f64::from(iw)).round() as i64).max(2);
    let ry = ((r_norm * f64::from(ih)).round() as i64).max(2);
    let x0 = (cx - rx).clamp(0, i64::from(iw - 1)) as u32;
    let y0 = (cy - ry).clamp(0, i64::from(ih - 1)) as u32;
    let x1 = (cx + rx).clamp(i64::from(x0 + 1), i64::from(iw)) as u32;
    let y1 = (cy + ry).clamp(i64::from(y0 + 1), i64::from(ih)) as u32;

    let eotf = srgb_eotf_table();
    let mut sr_sum = 0.0_f64;
    let mut sg_sum = 0.0_f64;
    let mut sb_sum = 0.0_f64;
    let mut l_sum = 0.0_f64;
    let mut a_sum = 0.0_f64;
    let mut b_sum = 0.0_f64;
    let mut luma_hist = [0_u64; 256];
    let mut p_hist = [0_u64; 256];
    let mut count = 0_u64;

    for y in y0..y1 {
        for x in x0..x1 {
            let p = img.get_pixel(x, y);
            sr_sum += f64::from(p[0]);
            sg_sum += f64::from(p[1]);
            sb_sum += f64::from(p[2]);
            let y_srgb = luma_709(
                f32::from(p[0]) / 255.0,
                f32::from(p[1]) / 255.0,
                f32::from(p[2]) / 255.0,
            )
            .clamp(0.0, 1.0);
            luma_hist[((y_srgb * 255.0 + 0.5) as usize).min(255)] += 1;
            let lr = eotf[p[0] as usize];
            let lg = eotf[p[1] as usize];
            let lb = eotf[p[2] as usize];
            let p_luma = luma_709(lr, lg, lb).clamp(0.0, 1.0).powf(0.45);
            p_hist[((p_luma * 255.0 + 0.5) as usize).min(255)] += 1;
            let [ol, oa, ob] = linear_rgb_to_oklab(lr, lg, lb);
            l_sum += f64::from(ol);
            a_sum += f64::from(oa);
            b_sum += f64::from(ob);
            count += 1;
        }
    }
    let nf = (count.max(1)) as f64;
    let r8 = (sr_sum / nf).round().clamp(0.0, 255.0) as u8;
    let g8 = (sg_sum / nf).round().clamp(0.0, 255.0) as u8;
    let b8 = (sb_sum / nf).round().clamp(0.0, 255.0) as u8;
    let ml = l_sum / nf;
    let ma = a_sum / nf;
    let mb = b_sum / nf;
    let chroma = ma.hypot(mb);
    let oklab_hue_deg = if chroma > 1e-5 {
        mb.atan2(ma).to_degrees().rem_euclid(360.0)
    } else {
        0.0
    };

    // Match `pipeline::linear_rgb_to_perceptual_hs` used by `MaskShape::ColorRange`
    let inv_g = 1.0_f64 / 2.2_f64;
    let pr = f64::from(eotf[r8 as usize]).max(0.0).powf(inv_g).min(1.0);
    let pg = f64::from(eotf[g8 as usize]).max(0.0).powf(inv_g).min(1.0);
    let pb = f64::from(eotf[b8 as usize]).max(0.0).powf(inv_g).min(1.0);
    let cmax = pr.max(pg).max(pb);
    let cmin = pr.min(pg).min(pb);
    let delta = cmax - cmin;
    let (mask_hue_deg, mask_sat) = if delta < 1e-5 || cmax < 1e-5 {
        (0.0, 0.0)
    } else {
        let sat = delta / cmax;
        let h_raw = if (cmax - pr).abs() < 1e-6 {
            ((pg - pb) / delta).rem_euclid(6.0)
        } else if (cmax - pg).abs() < 1e-6 {
            (pb - pr) / delta + 2.0
        } else {
            (pr - pg) / delta + 4.0
        };
        ((h_raw * 60.0).rem_euclid(360.0), sat)
    };

    let p10 = percentile_from_hist(&p_hist, count, 0.10);
    let p90 = percentile_from_hist(&p_hist, count, 0.90);
    let l_min = round4((p10 - 0.06).clamp(0.0, 0.95));
    let l_max = round4((p90 + 0.06).clamp(l_min + 0.04, 1.0));
    let suggested_color_range = crate::edit::MaskShape::ColorRange {
        op: "add".into(),
        invert: false,
        hue: round2(mask_hue_deg),
        hue_width: 24.0,
        min_sat: round4((mask_sat * 0.45).clamp(0.06, 0.50)),
        feather: 0.35,
    };
    let suggested_luma_range = crate::edit::MaskShape::LumaRange {
        op: "add".into(),
        invert: false,
        min: l_min,
        max: l_max,
        feather: 0.15,
    };

    Ok(PointSampleResult {
        point: [round4(px), round4(py)],
        radius: round4(r_norm),
        srgb: [r8, g8, b8],
        oklab_l: round4(ml),
        oklab_a: round4(ma),
        oklab_b: round4(mb),
        chroma: round4(chroma),
        oklab_hue_deg: round2(oklab_hue_deg),
        mask_hue_deg: round2(mask_hue_deg),
        mask_sat: round4(mask_sat),
        luma_p05: round4(percentile_from_hist(&luma_hist, count, 0.05)),
        luma_p50: round4(percentile_from_hist(&luma_hist, count, 0.50)),
        luma_p95: round4(percentile_from_hist(&luma_hist, count, 0.95)),
        suggested_color_range,
        suggested_luma_range,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn critic_detects_new_highlight_clipping_and_inspect_computes_ev_gap() {
        let mut before = RgbImage::from_pixel(64, 64, Rgb([120, 120, 120]));
        // Top half brighter than bottom half
        for y in 0..32 {
            for x in 0..64 {
                before.put_pixel(x, y, Rgb([210, 210, 210]));
            }
        }
        // Overexposed after frame clips top half (>253)
        let mut after = before.clone();
        for y in 0..32 {
            for x in 0..64 {
                after.put_pixel(x, y, Rgb([255, 255, 255]));
            }
        }
        let mut recipe = EditRecipe::default();
        recipe.tone.exposure = 1.5;
        let report = evaluate_critic(&before, &after, &recipe, &BTreeMap::new());
        assert_eq!(report.verdict, "FAIL");
        let hi = report
            .checks
            .iter()
            .find(|c| c.id == "highlight_clip")
            .unwrap();
        assert_eq!(hi.status, "FAIL");
        assert!(hi.delta > 40.0);

        let specs = vec![
            InspectRegionSpec {
                id: "top".into(),
                bbox: Some([0.1, 0.05, 0.8, 0.35]),
                point: None,
            },
            InspectRegionSpec {
                id: "bot".into(),
                bbox: Some([0.1, 0.60, 0.8, 0.35]),
                point: None,
            },
        ];
        let (items, ratios, sheet) = inspect_regions_rgb(&before, &after, &specs, true).unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(ratios.len(), 1);
        assert!(ratios[0].after_ev_gap > ratios[0].before_ev_gap);
        assert!(sheet.is_some());

        // Point sample returns consistent mask hue/luma suggestions
        let orange = RgbImage::from_pixel(64, 64, Rgb([220, 140, 50]));
        let sampled = sample_point_rgb(&orange, 0.5, 0.5, 0.05).unwrap();
        assert_eq!(sampled.srgb, [220, 140, 50]);
        assert!((sampled.mask_hue_deg - 32.0).abs() < 12.0);
        assert!(matches!(
            sampled.suggested_color_range,
            crate::edit::MaskShape::ColorRange { .. }
        ));
    }
}
