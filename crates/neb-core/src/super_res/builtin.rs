//! Honest pure-Rust built-in high-detail tiled upscaler (`builtin:lanczos_detail`).
//!
//! Pipeline per tile:
//! 1. Linearize `u8` RGB (`gamut_to_linear`) to avoid dark-edge ringing.
//! 2. Separable 1D Lanczos3 (`a = 3`) resampling in linear `f32` (2x direct; 4x as two 2x stages).
//! 3. Luminance-only multi-scale edge-masked detail enhancement:
//!    - Perceptual luma `L = luma_709.powf(0.45)`
//!    - Dual separable Gaussian (`sigma1 = 0.85`, `sigma2 = 1.8`)
//!    - Sobel gradient edge mask `smoothstep(0.015, 0.09, |grad L|)` keeps flat sky/skin grain-free
//!    - Halo-clamped gain `clamp(0.42*(L - B1) + 0.18*(L - B2), -0.06, 0.06) * mask` applied
//!      proportionally to RGB (zero hue shift or chromatic fringing)
//! 4. Soft highlight roll-off + `linear_to_gamut` encode back to `u8`.

use crate::icc::{gamut_to_linear, linear_to_gamut, KnownGamut};

pub const BUILTIN_ENGINE_ID: &str = "builtin:lanczos_detail";

#[inline]
fn lanczos3_weight(x: f32) -> f32 {
    let ax = x.abs();
    if ax < 1e-6 {
        return 1.0;
    }
    if ax >= 3.0 {
        return 0.0;
    }
    let px = std::f32::consts::PI * ax;
    let px3 = px / 3.0;
    (px.sin() / px) * (px3.sin() / px3)
}

#[inline]
fn soft_highlight_rolloff(v: f32) -> f32 {
    if v <= 0.985 {
        v.max(0.0)
    } else if v >= 1.015 {
        1.0
    } else {
        let u = (v - 0.985) / 0.03;
        0.985 + 0.015 * (2.0 * u - u * u)
    }
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Separable 1D Lanczos3 upscale of linear RGB `f32` slice (`[R, G, B, ...]`) by integer `scale`.
fn lanczos3_linear_upscale(src: &[f32], src_w: usize, src_h: usize, scale: usize) -> Vec<f32> {
    let dst_w = src_w * scale;
    let dst_h = src_h * scale;

    // Precompute horizontal weights for each dst_x
    let mut h_taps: Vec<([usize; 6], [f32; 6])> = Vec::with_capacity(dst_w);
    let inv_scale = 1.0 / scale as f32;
    for dx in 0..dst_w {
        let center = (dx as f32 + 0.5) * inv_scale - 0.5;
        let base = center.floor() as isize - 2;
        let mut idx = [0usize; 6];
        let mut w = [0.0f32; 6];
        let mut sum = 0.0f32;
        for k in 0..6 {
            let sx = (base + k as isize).clamp(0, src_w as isize - 1) as usize;
            let wk = lanczos3_weight(center - (base + k as isize) as f32);
            idx[k] = sx;
            w[k] = wk;
            sum += wk;
        }
        let inv = if sum.abs() > 1e-6 { 1.0 / sum } else { 1.0 };
        for wk in &mut w {
            *wk *= inv;
        }
        h_taps.push((idx, w));
    }

    // Horizontal pass: src_h x dst_w
    let mut mid = vec![0.0f32; src_h * dst_w * 3];
    for y in 0..src_h {
        let srow = y * src_w * 3;
        let drow = y * dst_w * 3;
        for (dx, (idx, w)) in h_taps.iter().enumerate() {
            let mut r = 0.0f32;
            let mut g = 0.0f32;
            let mut b = 0.0f32;
            for k in 0..6 {
                let sp = srow + idx[k] * 3;
                let wk = w[k];
                r += src[sp] * wk;
                g += src[sp + 1] * wk;
                b += src[sp + 2] * wk;
            }
            let dp = drow + dx * 3;
            mid[dp] = r.max(0.0);
            mid[dp + 1] = g.max(0.0);
            mid[dp + 2] = b.max(0.0);
        }
    }

    // Vertical pass: dst_h x dst_w
    let mut dst = vec![0.0f32; dst_h * dst_w * 3];
    for dy in 0..dst_h {
        let center = (dy as f32 + 0.5) * inv_scale - 0.5;
        let base = center.floor() as isize - 2;
        let mut idx = [0usize; 6];
        let mut w = [0.0f32; 6];
        let mut sum = 0.0f32;
        for k in 0..6 {
            let sy = (base + k as isize).clamp(0, src_h as isize - 1) as usize;
            let wk = lanczos3_weight(center - (base + k as isize) as f32);
            idx[k] = sy;
            w[k] = wk;
            sum += wk;
        }
        let inv = if sum.abs() > 1e-6 { 1.0 / sum } else { 1.0 };
        for wk in &mut w {
            *wk *= inv;
        }
        let drow = dy * dst_w * 3;
        for dx in 0..dst_w {
            let mut r = 0.0f32;
            let mut g = 0.0f32;
            let mut b = 0.0f32;
            for k in 0..6 {
                let mp = (idx[k] * dst_w + dx) * 3;
                let wk = w[k];
                r += mid[mp] * wk;
                g += mid[mp + 1] * wk;
                b += mid[mp + 2] * wk;
            }
            let dp = drow + dx * 3;
            dst[dp] = r.max(0.0);
            dst[dp + 1] = g.max(0.0);
            dst[dp + 2] = b.max(0.0);
        }
    }
    dst
}

fn gaussian_blur_1ch(src: &[f32], w: usize, h: usize, sigma: f32) -> Vec<f32> {
    let radius = (sigma * 2.5).ceil().max(1.0) as usize;
    let mut kernel = Vec::with_capacity(radius * 2 + 1);
    let mut sum = 0.0f32;
    let denom = 2.0 * sigma * sigma;
    for i in -(radius as isize)..=(radius as isize) {
        let v = (-((i * i) as f32) / denom).exp();
        kernel.push(v);
        sum += v;
    }
    for k in &mut kernel {
        *k /= sum;
    }

    let mut tmp = vec![0.0f32; w * h];
    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            let mut acc = 0.0f32;
            for (ki, &kv) in kernel.iter().enumerate() {
                let ox = x as isize + ki as isize - radius as isize;
                let sx = ox.clamp(0, w as isize - 1) as usize;
                acc += src[row + sx] * kv;
            }
            tmp[row + x] = acc;
        }
    }

    let mut dst = vec![0.0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut acc = 0.0f32;
            for (ki, &kv) in kernel.iter().enumerate() {
                let oy = y as isize + ki as isize - radius as isize;
                let sy = oy.clamp(0, h as isize - 1) as usize;
                acc += tmp[sy * w + x] * kv;
            }
            dst[y * w + x] = acc;
        }
    }
    dst
}

fn apply_edge_aware_detail(linear_rgb: &mut [f32], w: usize, h: usize, strength: f32) {
    if w < 3 || h < 3 {
        return;
    }
    let n = w * h;
    let mut luma = vec![0.0f32; n];
    for (i, slot) in luma.iter_mut().enumerate().take(n) {
        let p = i * 3;
        let y = (0.2126 * linear_rgb[p] + 0.7152 * linear_rgb[p + 1] + 0.0722 * linear_rgb[p + 2])
            .max(0.0);
        *slot = y.powf(0.45);
    }

    let blur1 = gaussian_blur_1ch(&luma, w, h, 0.85);
    let blur2 = gaussian_blur_1ch(&luma, w, h, 1.8);

    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let i = y * w + x;
            // Sobel gradient magnitude on perceptual luma
            let tl = luma[(y - 1) * w + (x - 1)];
            let tc = luma[(y - 1) * w + x];
            let tr = luma[(y - 1) * w + (x + 1)];
            let ml = luma[y * w + (x - 1)];
            let mr = luma[y * w + (x + 1)];
            let bl = luma[(y + 1) * w + (x - 1)];
            let bc = luma[(y + 1) * w + x];
            let br = luma[(y + 1) * w + (x + 1)];
            let gx = -tl - 2.0 * ml - bl + tr + 2.0 * mr + br;
            let gy = -tl - 2.0 * tc - tr + bl + 2.0 * bc + br;
            let grad = (gx * gx + gy * gy).sqrt() * 0.25;
            let mask = smoothstep(0.015, 0.09, grad);
            if mask <= 1e-4 {
                continue;
            }
            let l = luma[i];
            let delta = (0.42 * (l - blur1[i]) + 0.18 * (l - blur2[i])).clamp(-0.06, 0.06)
                * mask
                * strength;
            let target_l = (l + delta).clamp(0.0, 1.05);
            if l > 1e-4 {
                let ratio = (target_l / l).powf(1.0 / 0.45).clamp(0.75, 1.35);
                let p = i * 3;
                linear_rgb[p] = (linear_rgb[p] * ratio).max(0.0);
                linear_rgb[p + 1] = (linear_rgb[p + 1] * ratio).max(0.0);
                linear_rgb[p + 2] = (linear_rgb[p + 2] * ratio).max(0.0);
            }
        }
    }
}

/// Upscales one RGB8 tile by `scale` (`2` or `4`) in linear light of `gamut`.
pub(crate) fn upscale_tile(
    tile_rgb: &[u8],
    tile_w: u32,
    tile_h: u32,
    scale: u32,
    gamut: KnownGamut,
) -> Vec<u8> {
    let w = tile_w as usize;
    let h = tile_h as usize;
    let mut linear = vec![0.0f32; w * h * 3];
    for i in 0..(w * h) {
        let p = i * 3;
        linear[p] = gamut_to_linear(tile_rgb[p] as f32 / 255.0, gamut);
        linear[p + 1] = gamut_to_linear(tile_rgb[p + 1] as f32 / 255.0, gamut);
        linear[p + 2] = gamut_to_linear(tile_rgb[p + 2] as f32 / 255.0, gamut);
    }

    let (mut upscaled, out_w, out_h) = if scale == 4 {
        let mut stage1 = lanczos3_linear_upscale(&linear, w, h, 2);
        apply_edge_aware_detail(&mut stage1, w * 2, h * 2, 0.55);
        let stage2 = lanczos3_linear_upscale(&stage1, w * 2, h * 2, 2);
        (stage2, w * 4, h * 4)
    } else {
        let stage1 = lanczos3_linear_upscale(&linear, w, h, scale as usize);
        (stage1, w * scale as usize, h * scale as usize)
    };

    apply_edge_aware_detail(&mut upscaled, out_w, out_h, 1.0);

    let mut out = vec![0u8; out_w * out_h * 3];
    for i in 0..(out_w * out_h) {
        let p = i * 3;
        out[p] = (linear_to_gamut(soft_highlight_rolloff(upscaled[p]), gamut).clamp(0.0, 1.0)
            * 255.0
            + 0.5) as u8;
        out[p + 1] = (linear_to_gamut(soft_highlight_rolloff(upscaled[p + 1]), gamut)
            .clamp(0.0, 1.0)
            * 255.0
            + 0.5) as u8;
        out[p + 2] = (linear_to_gamut(soft_highlight_rolloff(upscaled[p + 2]), gamut)
            .clamp(0.0, 1.0)
            * 255.0
            + 0.5) as u8;
    }
    out
}
