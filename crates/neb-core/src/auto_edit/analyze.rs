//! Unified 640px optical diagnostic engine (`OpticalAnalysis`) shared by UI auto-editing,
//! single-slider `Shift+double-click`, batch auto-optimization, and AI Vision CLI (`neb ai-context`).

use image::{imageops::FilterType, DynamicImage, RgbImage};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use crate::icc::{gamut_to_linear, KnownGamut};
use crate::pipeline::linear_rgb_to_oklab;

use super::auto_denoise::{compute_effective_iso, parse_exif_iso};
use super::auto_level::{estimate_auto_level, AutoLevelEstimate};
use super::auto_wb_ffcc::{estimate_auto_wb_ffcc, AutoWbEstimate};
use super::optics::{match_lens_profile, LensProfileMatch};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct OklabPercentiles {
    pub p05: f64,
    pub p5: f64,
    pub p25: f64,
    pub p50: f64,
    pub p75: f64,
    pub p95: f64,
    pub p995: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct OpticalAnalysis {
    pub analyzed_width: u32,
    pub analyzed_height: u32,
    pub oklab_percentiles: OklabPercentiles,
    pub mean_luma: f64,
    pub center_luma: f64,
    pub mean_chroma: f64,
    pub shadow_clip_ratio: f64,
    pub highlight_clip_ratio: f64,
    /// 95th percentile of per-pixel `max(R, G, B)` in sRGB `0..=1` (detects single-channel highlight saturation).
    #[serde(default)]
    pub max_rgb_p95: f64,
    /// 99th percentile of per-pixel `max(R, G, B)` in sRGB `0..=1`.
    #[serde(default)]
    pub max_rgb_p99: f64,
    /// 5th percentile of per-pixel `min(R, G, B)` in sRGB `0..=1` (detects dark blue/red channels near 0).
    #[serde(default)]
    pub min_rgb_p05: f64,
    pub dark_fraction: f64,
    pub shadow_entropy: f64,
    pub skin_ratio: f64,
    pub is_night_scene: bool,
    pub sigma_luma: f64,
    pub sigma_chroma: f64,
    pub exif_iso: Option<f64>,
    pub effective_iso: f64,
    pub auto_level: AutoLevelEstimate,
    pub auto_wb: AutoWbEstimate,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lens_profile: Option<LensProfileMatch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aesthetic_signature: Option<crate::critic::AestheticSignature>,
}

fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

fn round4(v: f64) -> f64 {
    (v * 10_000.0).round() / 10_000.0
}

/// Robust noise standard deviation via 2D Haar wavelet HH1 diagonal detail subband MAD:
/// `sigma = median(|HH1|) / 0.6745` (Donoho-Johnstone robust estimator).
fn haar_hh1_mad_sigma(plane: &[f32], w: usize, h: usize) -> f64 {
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
            let a = plane[r0 + x0];
            let b = plane[r0 + x0 + 1];
            let c = plane[r1 + x0];
            let d = plane[r1 + x0 + 1];
            // Normalized 2D Haar HH1 coefficient: (a - b - c + d) / 2
            let hh1 = ((a - b - c + d) * 0.5).abs();
            coeffs.push(hh1);
        }
    }
    if coeffs.is_empty() {
        return 0.0;
    }
    let mid = coeffs.len() / 2;
    coeffs.select_nth_unstable_by(mid, |x, y| x.total_cmp(y));
    let median = coeffs[mid] as f64;
    median / 0.6745
}

fn percentile_from_hist(hist: &[u64], total: u64, frac: f64) -> f64 {
    if total == 0 || hist.is_empty() {
        return 0.0;
    }
    let target = ((total as f64) * frac.clamp(0.0, 1.0)).ceil() as u64;
    let mut acc = 0u64;
    let last = (hist.len() - 1) as f64;
    for (idx, &count) in hist.iter().enumerate() {
        acc += count;
        if acc >= target {
            return (idx as f64) / last;
        }
    }
    1.0
}

/// Downsample `src` to at most `640px` long edge and perform the full unified optical diagnostic.
pub fn analyze_optical_image(
    src: &RgbImage,
    metadata: &BTreeMap<String, String>,
    asset_kind: &str,
    extension: &str,
) -> OpticalAnalysis {
    let long = src.width().max(src.height());
    let work: RgbImage = if long > 640 {
        let scale = 640.0 / (long as f64);
        let nw = ((src.width() as f64) * scale).round().max(1.0) as u32;
        let nh = ((src.height() as f64) * scale).round().max(1.0) as u32;
        DynamicImage::ImageRgb8(src.clone())
            .resize_exact(nw, nh, FilterType::Triangle)
            .to_rgb8()
    } else {
        src.clone()
    };

    let w = work.width() as usize;
    let h = work.height() as usize;
    let n = (w * h).max(1);
    let raw = work.as_raw();

    // Build 256-entry sRGB -> linear LUT
    let mut eotf = [0.0_f32; 256];
    for (i, slot) in eotf.iter_mut().enumerate() {
        *slot = gamut_to_linear((i as f32) / 255.0, KnownGamut::Srgb);
    }

    let mut linear_rgb = vec![0.0_f32; n * 3];
    let mut luma_plane = vec![0.0_f32; n];
    let mut cr_plane = vec![0.0_f32; n];
    let mut cb_plane = vec![0.0_f32; n];

    let mut oklab_l_hist = [0u64; 1024];
    let mut max_rgb_hist = [0u64; 256];
    let mut min_rgb_hist = [0u64; 256];
    let mut shadow_bins = [0u64; 32];
    let mut shadow_count = 0u64;
    let mut luma_sum = 0.0_f64;
    let mut center_luma_sum = 0.0_f64;
    let mut center_count = 0u64;
    let mut chroma_sum = 0.0_f64;
    let mut shadow_clip = 0u64;
    let mut highlight_clip = 0u64;
    let mut dark_pixels = 0u64;
    let mut skin_pixels = 0u64;

    let cx0 = w / 4;
    let cx1 = (w * 3) / 4;
    let cy0 = h / 4;
    let cy1 = (h * 3) / 4;

    for y in 0..h {
        for x in 0..w {
            let idx = y * w + x;
            let o = idx * 3;
            let r8 = raw[o];
            let g8 = raw[o + 1];
            let b8 = raw[o + 2];
            max_rgb_hist[r8.max(g8).max(b8) as usize] += 1;
            min_rgb_hist[r8.min(g8).min(b8) as usize] += 1;

            if r8 <= 3 && g8 <= 3 && b8 <= 3 {
                shadow_clip += 1;
            }
            if r8 >= 252 || g8 >= 252 || b8 >= 252 {
                highlight_clip += 1;
            }

            let rs = (r8 as f32) / 255.0;
            let gs = (g8 as f32) / 255.0;
            let bs = (b8 as f32) / 255.0;
            let y_srgb = 0.2126 * rs + 0.7152 * gs + 0.0722 * bs;
            luma_plane[idx] = y_srgb;
            cr_plane[idx] = rs - y_srgb;
            cb_plane[idx] = bs - y_srgb;

            let lr = eotf[r8 as usize];
            let lg = eotf[g8 as usize];
            let lb = eotf[b8 as usize];
            linear_rgb[o] = lr;
            linear_rgb[o + 1] = lg;
            linear_rgb[o + 2] = lb;

            let [ol, oa, ob] = linear_rgb_to_oklab(lr, lg, lb);
            let ol_clamped = ol.clamp(0.0, 1.0);
            let bin = ((ol_clamped * 1023.0 + 0.5) as usize).min(1023);
            oklab_l_hist[bin] += 1;

            let ol_f = ol_clamped as f64;
            luma_sum += ol_f;
            if x >= cx0 && x < cx1 && y >= cy0 && y < cy1 {
                center_luma_sum += ol_f;
                center_count += 1;
            }
            if ol_f < 0.26 {
                dark_pixels += 1;
                let sbin = ((ol_f / 0.26) * 31.0).round().clamp(0.0, 31.0) as usize;
                shadow_bins[sbin] += 1;
                shadow_count += 1;
            }

            let chroma = ((oa * oa + ob * ob).sqrt()) as f64;
            chroma_sum += chroma;

            // Human skin locus in OKLab (broad multicultural warm peach-brown range)
            if (0.34..=0.84).contains(&ol)
                && (0.025..=0.145).contains(&oa)
                && (0.020..=0.135).contains(&ob)
                && (0.035..=0.185).contains(&chroma)
            {
                skin_pixels += 1;
            }
        }
    }

    let total_u64 = n as u64;
    let total_f = n as f64;
    let percentiles = OklabPercentiles {
        p05: round3(percentile_from_hist(&oklab_l_hist, total_u64, 0.005)),
        p5: round3(percentile_from_hist(&oklab_l_hist, total_u64, 0.05)),
        p25: round3(percentile_from_hist(&oklab_l_hist, total_u64, 0.25)),
        p50: round3(percentile_from_hist(&oklab_l_hist, total_u64, 0.50)),
        p75: round3(percentile_from_hist(&oklab_l_hist, total_u64, 0.75)),
        p95: round3(percentile_from_hist(&oklab_l_hist, total_u64, 0.95)),
        p995: round3(percentile_from_hist(&oklab_l_hist, total_u64, 0.995)),
    };

    // Shadow texture Shannon entropy (0..5 bits)
    let mut shadow_entropy = 0.0_f64;
    if shadow_count > 0 {
        let sc = shadow_count as f64;
        for &c in &shadow_bins {
            if c > 0 {
                let p = (c as f64) / sc;
                shadow_entropy -= p * p.log2();
            }
        }
    }

    let dark_fraction = (dark_pixels as f64) / total_f;
    // Night / low-key scene heuristic (OKLab L percentiles):
    // 1. Classic dark/astro night frame
    // 2. High-contrast low-key night scene with bright neon/headlight spikes
    // 3. Urban night street scene with warm tungsten/storefront midtones (deep p05 shadow floor, no bright daylight sky p95)
    let is_night_scene = (percentiles.p50 < 0.26 && dark_fraction > 0.52 && percentiles.p95 < 0.78)
        || (dark_fraction > 0.44
            && percentiles.p25 < 0.16
            && percentiles.p50 < 0.30
            && percentiles.p95 < 0.90)
        || (dark_fraction > 0.28
            && percentiles.p05 < 0.085
            && percentiles.p25 < 0.22
            && percentiles.p50 < 0.44
            && percentiles.p75 < 0.62
            && percentiles.p95 < 0.86);

    // HH1 wavelet MAD noise estimation on original (un-downsampled if possible) or 640px planes.
    // Using the 640px plane is fast (< 1ms) and well-calibrated; compute both luma and opponent chroma.
    let sigma_luma = haar_hh1_mad_sigma(&luma_plane, w, h);
    let sigma_cr = haar_hh1_mad_sigma(&cr_plane, w, h);
    let sigma_cb = haar_hh1_mad_sigma(&cb_plane, w, h);
    let sigma_chroma = sigma_cr.hypot(sigma_cb) * std::f64::consts::FRAC_1_SQRT_2;

    // Auto-level LSD + Modulo 90° KDE + RANSAC
    let auto_level = estimate_auto_level(&luma_plane, w, h);

    // FFCC Auto-WB (downsample linear RGB to <= 192px for ultra-fast < 0.5ms 2D FFT)
    let (wb_rgb, wb_w, wb_h) = if w.max(h) > 192 {
        let scale = 192.0 / (w.max(h) as f64);
        let nw = ((w as f64) * scale).round().max(8.0) as usize;
        let nh = ((h as f64) * scale).round().max(8.0) as usize;
        let mut small = vec![0.0_f32; nw * nh * 3];
        for y in 0..nh {
            let sy = ((y * h) / nh).min(h - 1);
            for x in 0..nw {
                let sx = ((x * w) / nw).min(w - 1);
                let so = (sy * w + sx) * 3;
                let do_ = (y * nw + x) * 3;
                small[do_] = linear_rgb[so];
                small[do_ + 1] = linear_rgb[so + 1];
                small[do_ + 2] = linear_rgb[so + 2];
            }
        }
        (small, nw, nh)
    } else {
        (linear_rgb, w, h)
    };
    let auto_wb = estimate_auto_wb_ffcc(&wb_rgb, wb_w, wb_h);

    let exif_iso = parse_exif_iso(metadata);
    let effective_iso = compute_effective_iso(exif_iso, 0.0, 0.0);
    let lens_profile = match_lens_profile(metadata, asset_kind, extension);

    let max_rgb_p95 = round3(percentile_from_hist(&max_rgb_hist, total_u64, 0.95));
    let max_rgb_p99 = round3(percentile_from_hist(&max_rgb_hist, total_u64, 0.99));
    let min_rgb_p05 = round3(percentile_from_hist(&min_rgb_hist, total_u64, 0.05));
    let aesthetic_signature = Some(crate::critic::compute_aesthetic_signature_rgb(&work));

    OpticalAnalysis {
        analyzed_width: w as u32,
        analyzed_height: h as u32,
        oklab_percentiles: percentiles,
        mean_luma: round3(luma_sum / total_f),
        center_luma: round3(if center_count > 0 {
            center_luma_sum / (center_count as f64)
        } else {
            luma_sum / total_f
        }),
        mean_chroma: round4(chroma_sum / total_f),
        shadow_clip_ratio: round4((shadow_clip as f64) / total_f),
        highlight_clip_ratio: round4((highlight_clip as f64) / total_f),
        max_rgb_p95,
        max_rgb_p99,
        min_rgb_p05,
        dark_fraction: round3(dark_fraction),
        shadow_entropy: round3(shadow_entropy),
        skin_ratio: round4((skin_pixels as f64) / total_f),
        is_night_scene,
        sigma_luma: round4(sigma_luma),
        sigma_chroma: round4(sigma_chroma),
        exif_iso,
        effective_iso: effective_iso.round(),
        auto_level,
        auto_wb,
        lens_profile,
        aesthetic_signature,
    }
}
