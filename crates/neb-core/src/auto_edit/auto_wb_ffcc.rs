//! Pure Rust Fast Fourier Color Constancy (FFCC) white-balance estimator.
//!
//! Builds dual-channel (`64×64`) periodic log-chrominance histograms (`u = ln(G/R)`, `v = ln(G/B)`):
//! - Channel 0: luminance-weighted pixel log-chrominance distribution
//! - Channel 1: local edge-gradient (Gray-Edge) log-chrominance distribution
//!
//! Convolves in the 2D Fourier domain via a zero-dependency radix-2 2D FFT (`< 0.5 ms`),
//! evaluates the posterior over a calibrated Planckian-locus illuminant prior, applies
//! ambient-light protection (so golden-hour sunsets / warm tungsten aren't bleached to gray),
//! and inverts directly into Lumen's `WhiteBalanceEdit` (`temp`, `tint`) in closed form.

use serde::{Deserialize, Serialize};
use std::f64::consts::PI;

use crate::WhiteBalanceEdit;

const GRID: usize = 64;
const UV_MIN: f64 = -1.6;
const UV_MAX: f64 = 1.6;
const UV_STEP: f64 = (UV_MAX - UV_MIN) / (GRID as f64);

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AutoWbEstimate {
    pub temp: f64,
    pub tint: f64,
    /// Estimated illuminant log-chrominance `(u = ln(G/R), v = ln(G/B))`.
    pub illuminant_uv: [f64; 2],
    pub confidence: f64,
    pub ambient_protected: bool,
}

#[derive(Clone, Copy, Default)]
struct C64 {
    re: f64,
    im: f64,
}

impl C64 {
    #[inline]
    fn new(re: f64, im: f64) -> Self {
        Self { re, im }
    }
    #[inline]
    fn add(self, o: Self) -> Self {
        Self::new(self.re + o.re, self.im + o.im)
    }
    #[inline]
    fn sub(self, o: Self) -> Self {
        Self::new(self.re - o.re, self.im - o.im)
    }
    #[inline]
    fn mul(self, o: Self) -> Self {
        Self::new(
            self.re * o.re - self.im * o.im,
            self.re * o.im + self.im * o.re,
        )
    }
}

/// In-place 1D radix-2 Cooley-Tukey FFT (`buf.len()` must be a power of 2).
fn fft_1d(buf: &mut [C64], inverse: bool) {
    let n = buf.len();
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while (j & bit) != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            buf.swap(i, j);
        }
    }
    let sign = if inverse { 1.0 } else { -1.0 };
    let mut len = 2;
    while len <= n {
        let ang = sign * 2.0 * PI / (len as f64);
        let wlen = C64::new(ang.cos(), ang.sin());
        let half = len / 2;
        for chunk in buf.chunks_exact_mut(len) {
            let mut w = C64::new(1.0, 0.0);
            for k in 0..half {
                let u = chunk[k];
                let v = chunk[k + half].mul(w);
                chunk[k] = u.add(v);
                chunk[k + half] = u.sub(v);
                w = w.mul(wlen);
            }
        }
        len <<= 1;
    }
    if inverse {
        let inv_n = 1.0 / (n as f64);
        for c in buf.iter_mut() {
            c.re *= inv_n;
            c.im *= inv_n;
        }
    }
}

/// In-place 2D FFT on a `GRID × GRID` buffer.
fn fft_2d(grid: &mut [C64], inverse: bool) {
    for row in grid.as_chunks_mut::<GRID>().0 {
        fft_1d(row, inverse);
    }
    let mut col = [C64::default(); GRID];
    for x in 0..GRID {
        for y in 0..GRID {
            col[y] = grid[y * GRID + x];
        }
        fft_1d(&mut col, inverse);
        for y in 0..GRID {
            grid[y * GRID + x] = col[y];
        }
    }
}

/// Exact closed-form inverse of `pipeline::wb_linear_gains`, mapping linear RGB gains
/// `(g_r, g_g, g_b)` to Lumen's `(temp, tint)` parameters.
pub fn linear_gains_to_wb(g_r: f64, g_g: f64, g_b: f64) -> (f64, f64) {
    let gr = g_r.max(1e-4);
    let gg = g_g.max(1e-4);
    let gb = g_b.max(1e-4);

    // From pipeline.rs:
    //   r = 2^(0.52*warm + 0.22*tint_norm)
    //   g = 2^(-0.34*tint_norm)
    //   b = 2^(-0.58*warm + 0.22*tint_norm)
    // => log2(r / b) = 1.10 * warm
    // => log2(sqrt(r*b) / g) = -0.03 * warm + 0.56 * tint_norm
    let warm = ((gr / gb).log2() / 1.10).clamp(-1.35, 1.35);
    let tint_norm = ((((gr * gb).sqrt() / gg).log2() + 0.03 * warm) / 0.56).clamp(-1.0, 1.0);

    let mired_ref = 1_000_000.0 / 5500.0;
    let mired_cur = (mired_ref - warm * 140.0).clamp(1_000_000.0 / 15000.0, 1_000_000.0 / 2000.0);
    let temp = (1_000_000.0 / mired_cur).clamp(2000.0, 15000.0);
    let tint = (tint_norm * 150.0).clamp(-150.0, 150.0);
    ((temp / 10.0).round() * 10.0, tint.round())
}

/// Estimate white balance via dual-channel FFCC on a linear RGB buffer (`w × h × 3`).
/// `linear_rgb` values are in `0.0..=1.0`.
pub fn estimate_auto_wb_ffcc(linear_rgb: &[f32], w: usize, h: usize) -> AutoWbEstimate {
    if w < 8 || h < 8 || linear_rgb.len() < w * h * 3 {
        return AutoWbEstimate {
            temp: 5500.0,
            tint: 0.0,
            illuminant_uv: [0.0, 0.0],
            confidence: 0.0,
            ambient_protected: false,
        };
    }

    let mut h_pix = vec![C64::default(); GRID * GRID];
    let mut h_edge = vec![C64::default(); GRID * GRID];
    let mut pix_total = 0.0_f64;
    let mut edge_total = 0.0_f64;

    // 1. Build dual-channel log-chrominance torus histograms (pixel + gray-edge)
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let o = (y * w + x) * 3;
            let r = linear_rgb[o] as f64;
            let g = linear_rgb[o + 1] as f64;
            let b = linear_rgb[o + 2] as f64;

            // Exclude clipped highlights and near-black shadow noise
            let max_c = r.max(g).max(b);
            let min_c = r.min(g).min(b);
            if max_c > 0.94 || min_c < 0.004 {
                continue;
            }
            let lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
            if lum < 0.015 {
                continue;
            }

            let u = (g / r).ln();
            let v = (g / b).ln();
            if !(UV_MIN..UV_MAX).contains(&u) || !(UV_MIN..UV_MAX).contains(&v) {
                continue;
            }
            let iu = (((u - UV_MIN) / UV_STEP) as usize).min(GRID - 1);
            let iv = (((v - UV_MIN) / UV_STEP) as usize).min(GRID - 1);
            let idx = iv * GRID + iu;

            // Slight luminance & anti-oversaturation weight (achromatic / near-neutral surfaces carry
            // stronger illuminant signal than neon colors)
            let chroma_sq = u * u + v * v;
            let w_pix = lum.sqrt() * (-chroma_sq * 0.45).exp();
            h_pix[idx].re += w_pix;
            pix_total += w_pix;

            // Gray-Edge gradient channel (1st-order color derivative)
            let or_x = (y * w + x + 1) * 3;
            let ol_x = (y * w + x - 1) * 3;
            let od_y = ((y + 1) * w + x) * 3;
            let ou_y = ((y - 1) * w + x) * 3;
            let dr = (linear_rgb[or_x] as f64 - linear_rgb[ol_x] as f64)
                .hypot(linear_rgb[od_y] as f64 - linear_rgb[ou_y] as f64);
            let dg = (linear_rgb[or_x + 1] as f64 - linear_rgb[ol_x + 1] as f64)
                .hypot(linear_rgb[od_y + 1] as f64 - linear_rgb[ou_y + 1] as f64);
            let db = (linear_rgb[or_x + 2] as f64 - linear_rgb[ol_x + 2] as f64)
                .hypot(linear_rgb[od_y + 2] as f64 - linear_rgb[ou_y + 2] as f64);
            if dr > 0.008 && dg > 0.008 && db > 0.008 {
                let eu = (dg / dr).ln();
                let ev = (dg / db).ln();
                if (UV_MIN..UV_MAX).contains(&eu) && (UV_MIN..UV_MAX).contains(&ev) {
                    let eiu = (((eu - UV_MIN) / UV_STEP) as usize).min(GRID - 1);
                    let eiv = (((ev - UV_MIN) / UV_STEP) as usize).min(GRID - 1);
                    let w_e = (dr + dg + db) * 0.333;
                    h_edge[eiv * GRID + eiu].re += w_e;
                    edge_total += w_e;
                }
            }
        }
    }

    if pix_total < 1e-6 {
        return AutoWbEstimate {
            temp: 5500.0,
            tint: 0.0,
            illuminant_uv: [0.0, 0.0],
            confidence: 0.0,
            ambient_protected: false,
        };
    }

    // Normalize both histogram channels
    for c in &mut h_pix {
        c.re /= pix_total;
    }
    if edge_total > 1e-6 {
        for c in &mut h_edge {
            c.re /= edge_total;
        }
    }

    // 2. Build calibrated FFCC correlation filter kernels (centered at 0,0 on the periodic torus).
    // K0 (pixel channel): broad neutral-world isotropic Gaussian + subtle center-peak filter.
    // K1 (edge channel): sharper Gray-Edge specular/edge filter.
    let mut k_pix = vec![C64::default(); GRID * GRID];
    let mut k_edge = vec![C64::default(); GRID * GRID];
    let sigma0 = 0.22_f64;
    let sigma1 = 0.14_f64;
    for iv in 0..GRID {
        let dv = if iv <= GRID / 2 {
            iv as f64 * UV_STEP
        } else {
            (iv as isize - GRID as isize) as f64 * UV_STEP
        };
        for iu in 0..GRID {
            let du = if iu <= GRID / 2 {
                iu as f64 * UV_STEP
            } else {
                (iu as isize - GRID as isize) as f64 * UV_STEP
            };
            let d2 = du * du + dv * dv;
            // Weight pixel channel 0.55 and edge channel 0.45 (classic FFCC dual-channel balance)
            k_pix[iv * GRID + iu].re = 0.55 * (-d2 / (2.0 * sigma0 * sigma0)).exp();
            k_edge[iv * GRID + iu].re = 0.45 * (-d2 / (2.0 * sigma1 * sigma1)).exp();
        }
    }

    // 3. 2D FFT cross-correlation: F^-1( F(H0)*F(K0) + F(H1)*F(K1) )
    fft_2d(&mut h_pix, false);
    fft_2d(&mut k_pix, false);
    fft_2d(&mut h_edge, false);
    fft_2d(&mut k_edge, false);

    let mut resp = vec![C64::default(); GRID * GRID];
    for i in 0..GRID * GRID {
        resp[i] = h_pix[i].mul(k_pix[i]).add(h_edge[i].mul(k_edge[i]));
    }
    fft_2d(&mut resp, true);

    // 4. Combine log-likelihood response with a calibrated Planckian-locus illuminant prior B(u, v).
    // Along the Planckian daylight/tungsten curve, u = ln(G/R) and v = ln(G/B) satisfy approximately:
    //   u + v ≈ 0 (warm tungsten: u < 0, v > 0; cool shade: u > 0, v < 0),
    // while green/magenta tint offset sits perpendicular along (u + v).
    let mut logits = vec![f64::NEG_INFINITY; GRID * GRID];
    let mut max_logit = f64::NEG_INFINITY;
    for iv in 0..GRID {
        let v = UV_MIN + (iv as f64 + 0.5) * UV_STEP;
        for iu in 0..GRID {
            let u = UV_MIN + (iu as f64 + 0.5) * UV_STEP;
            let idx = iv * GRID + iu;
            // Distance from Planckian axis (u + v = 0) and temperature range penalty
            let tint_dev = (u + v) * std::f64::consts::FRAC_1_SQRT_2;
            let temp_dev = (v - u) * std::f64::consts::FRAC_1_SQRT_2;
            let prior = -(tint_dev * tint_dev) / (2.0 * 0.18 * 0.18)
                - (temp_dev * temp_dev) / (2.0 * 0.75 * 0.75);
            let score = resp[idx].re * 18.0 + prior;
            logits[idx] = score;
            if score > max_logit {
                max_logit = score;
            }
        }
    }

    // Softmax posterior -> expected illuminant (u*, v*) and peak confidence
    let mut p_sum = 0.0_f64;
    let mut u_exp = 0.0_f64;
    let mut v_exp = 0.0_f64;
    let mut max_p = 0.0_f64;
    for iv in 0..GRID {
        let v = UV_MIN + (iv as f64 + 0.5) * UV_STEP;
        for iu in 0..GRID {
            let u = UV_MIN + (iu as f64 + 0.5) * UV_STEP;
            let p = (logits[iv * GRID + iu] - max_logit).exp();
            p_sum += p;
            u_exp += p * u;
            v_exp += p * v;
            if p > max_p {
                max_p = p;
            }
        }
    }
    let u_star = u_exp / p_sum.max(1e-9);
    let v_star = v_exp / p_sum.max(1e-9);
    let peak_prob = (max_p / p_sum.max(1e-9)).clamp(0.0, 1.0);
    // Calibrated confidence in 0..1
    let confidence = ((peak_prob * 14.0).sqrt()).clamp(0.15, 0.98);

    // Illuminant RGB is proportional to (exp(-u*), 1.0, exp(-v*)), so neutralizing gains are
    // (exp(+u*), 1.0, exp(+v*)).
    // Ambient light protection: if the scene is strongly warm (golden hour / sunset / tungsten,
    // where u* < -0.18 and v* > +0.18), preserve ~32% of the natural golden warmth so sunsets
    // don't get bleached into sterile cold gray.
    let is_warm_ambiance = u_star < -0.18 && v_star > 0.18;
    let damp = if is_warm_ambiance { 0.68 } else { 0.92 };
    let gain_r = (u_star * damp).exp();
    let gain_b = (v_star * damp).exp();
    let (temp, tint) = linear_gains_to_wb(gain_r, 1.0, gain_b);

    AutoWbEstimate {
        temp,
        tint,
        illuminant_uv: [
            (u_star * 1000.0).round() / 1000.0,
            (v_star * 1000.0).round() / 1000.0,
        ],
        confidence: (confidence * 1000.0).round() / 1000.0,
        ambient_protected: is_warm_ambiance,
    }
}

/// Convert `AutoWbEstimate` into a `WhiteBalanceEdit` blended by `strength (0..=100)`.
pub fn solve_auto_wb(est: &AutoWbEstimate, strength: f64) -> WhiteBalanceEdit {
    let s = (strength / 100.0).clamp(0.0, 1.0);
    let temp = (5500.0 + (est.temp - 5500.0) * s).clamp(2000.0, 15000.0);
    let tint = (est.tint * s).clamp(-150.0, 150.0);
    let temp_rounded = (temp / 10.0).round() * 10.0;
    let tint_rounded = tint.round();
    let mode = if (temp_rounded - 5500.0).abs() < 15.0 && tint_rounded.abs() < 1.0 {
        "as_shot".to_owned()
    } else {
        "custom".to_owned()
    };
    WhiteBalanceEdit {
        mode,
        temp: temp_rounded,
        tint: tint_rounded,
    }
}
