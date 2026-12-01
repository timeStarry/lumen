//! Pure Rust LSD-inspired sub-pixel line segment detector + Modulo 90° orthogonal
//! kernel density voting + RANSAC dominant tilt angle estimator.
//!
//! Strictly clamped to `[-15°, +15°]` with a confidence gate (`>= 0.35`) so scenes
//! without clear horizon or architectural verticals are never randomly tilted.

use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

const MAX_AUTO_ANGLE_DEG: f64 = 15.0;
const MIN_APPLY_ANGLE_DEG: f64 = 0.15;
const DEFAULT_MIN_CONFIDENCE: f64 = 0.35;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AutoLevelEstimate {
    /// Recommended `GeometryEdit.angle` correction in degrees (`-15.0..=15.0`).
    /// Negative rotates CCW (fixes clockwise-sloping horizons); positive rotates CW.
    pub angle_deg: f64,
    /// Confidence score in `0.0..=1.0`.
    pub confidence: f64,
    /// Number of aligned straight segments supporting the estimate.
    pub inlier_segments: usize,
    /// Total valid straight line segments detected.
    pub total_segments: usize,
    /// Whether the estimate passes the confidence & angle gates.
    pub applied: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

struct LineSegment {
    /// Dominant tangent orientation folded modulo 90° into `[-45°, +45°)`.
    /// Sign convention: `+theta` means horizontal lines slope down-right (CW in screen coords).
    folded_deg: f64,
    length: f64,
    weight: f64,
}

/// Fold an undirected line orientation (`-90°..=90°`) modulo 90° into `[-45°, +45°)`.
/// Both horizontal lines tilted by `+δ` and vertical lines tilted by `+δ` map to `+δ`.
fn fold_mod_90(deg: f64) -> f64 {
    let mut a = ((deg + 45.0).rem_euclid(90.0)) - 45.0;
    if a >= 45.0 {
        a -= 90.0;
    }
    a
}

/// Shortest angular difference modulo 180° in degrees (`0..=90`).
fn undirected_angle_diff_deg(a: f64, b: f64) -> f64 {
    let d = (a - b).rem_euclid(180.0);
    d.min(180.0 - d)
}

/// Shortest angular difference modulo 90° in degrees (`-45..=45`).
fn signed_diff_mod_90(a: f64, b: f64) -> f64 {
    fold_mod_90(a - b)
}

/// Detect straight line segments and estimate dominant horizon / architectural tilt.
/// `luma` is row-major `0.0..=1.0` grayscale of dimensions `w × h` (ideally max-edge <= 640).
pub fn estimate_auto_level(luma: &[f32], w: usize, h: usize) -> AutoLevelEstimate {
    if w < 32 || h < 32 || luma.len() < w * h {
        return AutoLevelEstimate {
            angle_deg: 0.0,
            confidence: 0.0,
            inlier_segments: 0,
            total_segments: 0,
            applied: false,
            reason: Some("图像尺寸过小，跳过自动调平".to_owned()),
        };
    }

    // 1. Separable 5x5 binomial Gaussian pre-blur ([1, 4, 6, 4, 1]/16, sigma ≈ 1.0)
    // Eliminates single-pixel staircase aliasing on crisp tilted edges (per von Gioi LSD).
    let mut tmp = vec![0.0_f32; w * h];
    for y in 0..h {
        let row = y * w;
        for x in 2..w - 2 {
            tmp[row + x] = (luma[row + x - 2]
                + 4.0 * luma[row + x - 1]
                + 6.0 * luma[row + x]
                + 4.0 * luma[row + x + 1]
                + luma[row + x + 2])
                * (1.0 / 16.0);
        }
    }
    let mut smooth = vec![0.0_f32; w * h];
    for y in 2..h - 2 {
        let r_m2 = (y - 2) * w;
        let r_m1 = (y - 1) * w;
        let r0 = y * w;
        let r_p1 = (y + 1) * w;
        let r_p2 = (y + 2) * w;
        for x in 2..w - 2 {
            smooth[r0 + x] = (tmp[r_m2 + x]
                + 4.0 * tmp[r_m1 + x]
                + 6.0 * tmp[r0 + x]
                + 4.0 * tmp[r_p1 + x]
                + tmp[r_p2 + x])
                * (1.0 / 16.0);
        }
    }

    // 2. Scharr 3x3 gradients strictly inside the valid blurred interior (excludes image borders)
    let mut mag = vec![0.0_f32; w * h];
    let mut tangent_deg = vec![0.0_f32; w * h];
    let mut mag_sum = 0.0_f64;
    let mut mag_sq_sum = 0.0_f64;
    let mut interior = 0usize;

    for y in 4..h - 4 {
        let r0 = (y - 1) * w;
        let r1 = y * w;
        let r2 = (y + 1) * w;
        for x in 4..w - 4 {
            let gx = (3.0 * smooth[r0 + x + 1]
                + 10.0 * smooth[r1 + x + 1]
                + 3.0 * smooth[r2 + x + 1])
                - (3.0 * smooth[r0 + x - 1] + 10.0 * smooth[r1 + x - 1] + 3.0 * smooth[r2 + x - 1]);
            let gy = (3.0 * smooth[r2 + x - 1] + 10.0 * smooth[r2 + x] + 3.0 * smooth[r2 + x + 1])
                - (3.0 * smooth[r0 + x - 1] + 10.0 * smooth[r0 + x] + 3.0 * smooth[r0 + x + 1]);
            let m = (gx * gx + gy * gy).sqrt() * (1.0 / 32.0);
            let idx = r1 + x;
            mag[idx] = m;
            // Edge tangent is perpendicular to gradient: (-gy, gx) -> angle atan2(gx, -gy)
            // Wait: if a horizontal line has bright sky above (y small) and dark ground below,
            // gy < 0 or gy > 0, gx = 0. Tangent vector is (gy, -gx) or (-gy, gx).
            // For a line y = x * tan(theta) (sloping down-right, +theta),
            // normal is (-sin(theta), cos(theta)), so gx / gy = -tan(theta),
            // hence tangent slope dy/dx = -gx / gy => angle = atan2(-gx, gy).
            if m > 1e-4 {
                let mut ang = (-gx).atan2(gy).to_degrees();
                if ang < -90.0 {
                    ang += 180.0;
                } else if ang >= 90.0 {
                    ang -= 180.0;
                }
                tangent_deg[idx] = ang;
            }
            mag_sum += m as f64;
            mag_sq_sum += (m as f64) * (m as f64);
            interior += 1;
        }
    }

    if interior == 0 {
        return AutoLevelEstimate {
            angle_deg: 0.0,
            confidence: 0.0,
            inlier_segments: 0,
            total_segments: 0,
            applied: false,
            reason: Some("未检测到清晰水平或垂直参考线".to_owned()),
        };
    }

    let mean = mag_sum / interior as f64;
    let std = (mag_sq_sum / interior as f64 - mean * mean).max(0.0).sqrt();
    let grad_thresh = (mean + 1.2 * std).max(0.032) as f32;

    // 3. Collect strong gradient pixels sorted descending (LSD greedy seed order)
    let mut seeds: Vec<(usize, f32)> = Vec::new();
    for y in 4..h - 4 {
        let row = y * w;
        for x in 4..w - 4 {
            let m = mag[row + x];
            if m >= grad_thresh {
                seeds.push((row + x, m));
            }
        }
    }
    seeds.sort_unstable_by(|a, b| b.1.total_cmp(&a.1));

    // 4. LSD-style orientation-coherent region growing + weighted PCA line fit
    let min_dim = w.min(h) as f64;
    let min_seg_len = (min_dim * 0.06).max(16.0);
    let mut visited = vec![false; w * h];
    let mut queue = VecDeque::new();
    let mut segments: Vec<LineSegment> = Vec::new();
    let mut region_pts: Vec<(f64, f64, f64)> = Vec::new();

    for (seed_idx, _) in seeds {
        if visited[seed_idx] {
            continue;
        }
        let seed_ang = tangent_deg[seed_idx] as f64;
        visited[seed_idx] = true;
        queue.clear();
        queue.push_back(seed_idx);
        region_pts.clear();

        let mut cos2_sum = (2.0 * seed_ang.to_radians()).cos() * mag[seed_idx] as f64;
        let mut sin2_sum = (2.0 * seed_ang.to_radians()).sin() * mag[seed_idx] as f64;

        while let Some(idx) = queue.pop_front() {
            let x = idx % w;
            let y = idx / w;
            let m = mag[idx] as f64;
            region_pts.push((x as f64, y as f64, m));

            let reg_ang = 0.5 * sin2_sum.atan2(cos2_sum).to_degrees();
            if x <= 1 || y <= 1 || x >= w - 2 || y >= h - 2 {
                continue;
            }
            for dy in -1_isize..=1 {
                for dx in -1_isize..=1 {
                    if dx == 0 && dy == 0 {
                        continue;
                    }
                    let nidx = ((y as isize + dy) as usize) * w + (x as isize + dx) as usize;
                    if visited[nidx] || mag[nidx] < grad_thresh * 0.65 {
                        continue;
                    }
                    let nang = tangent_deg[nidx] as f64;
                    // Canonical von Gioi LSD angle tolerance (22.5°) bridges sub-pixel edge staircases
                    // while still rejecting orthogonal/curved intersections; weighted PCA refines to < 0.1°.
                    if undirected_angle_diff_deg(nang, reg_ang) <= 22.5 {
                        visited[nidx] = true;
                        let nm = mag[nidx] as f64;
                        cos2_sum += (2.0 * nang.to_radians()).cos() * nm;
                        sin2_sum += (2.0 * nang.to_radians()).sin() * nm;
                        queue.push_back(nidx);
                    }
                }
            }
        }

        if region_pts.len() < 12 {
            continue;
        }

        // Gradient-weighted PCA on support region coordinates to obtain sub-pixel orientation & straightness
        let mut w_sum = 0.0_f64;
        let mut mx = 0.0_f64;
        let mut my = 0.0_f64;
        for &(px, py, pw) in &region_pts {
            w_sum += pw;
            mx += px * pw;
            my += py * pw;
        }
        if w_sum <= 1e-9 {
            continue;
        }
        mx /= w_sum;
        my /= w_sum;

        let mut cxx = 0.0_f64;
        let mut cyy = 0.0_f64;
        let mut cxy = 0.0_f64;
        for &(px, py, pw) in &region_pts {
            let dx = px - mx;
            let dy = py - my;
            cxx += pw * dx * dx;
            cyy += pw * dy * dy;
            cxy += pw * dx * dy;
        }
        cxx /= w_sum;
        cyy /= w_sum;
        cxy /= w_sum;

        let trace = cxx + cyy;
        let det_term = ((cxx - cyy) * (cxx - cyy) + 4.0 * cxy * cxy).sqrt();
        let lambda1 = 0.5 * (trace + det_term);
        let lambda2 = 0.5 * (trace - det_term).max(0.0);

        // Straightness check: elongated thin segment (std_major / std_minor >= 4.2)
        let std1 = lambda1.max(0.0).sqrt();
        let std2 = lambda2.max(1e-6).sqrt();
        let seg_len = std1 * 3.464; // uniform segment length ≈ sqrt(12) * std
        if seg_len < min_seg_len || (std1 / std2) < 4.2 {
            continue;
        }

        // Principal eigenvector orientation in degrees (-90..90)
        let pca_deg = 0.5 * (2.0 * cxy).atan2(cxx - cyy).to_degrees();
        let folded = fold_mod_90(pca_deg);
        let avg_mag = w_sum / region_pts.len() as f64;
        // Weight prefers longer, straighter, higher-contrast lines
        let weight = seg_len * seg_len.sqrt() * avg_mag;
        segments.push(LineSegment {
            folded_deg: folded,
            length: seg_len,
            weight,
        });
    }

    if segments.is_empty() {
        return AutoLevelEstimate {
            angle_deg: 0.0,
            confidence: 0.0,
            inlier_segments: 0,
            total_segments: 0,
            applied: false,
            reason: Some("未检测到清晰水平或垂直参考线".to_owned()),
        };
    }

    // 5. Modulo-90° Gaussian KDE peak search over [-15°, +15°] at 0.1° step
    let sigma = 0.75_f64;
    let inv_2s2 = 1.0 / (2.0 * sigma * sigma);
    let total_weight: f64 = segments.iter().map(|s| s.weight).sum();

    let mut best_peak = 0.0_f64;
    let mut best_score = 0.0_f64;
    let mut step_i = -150_i32;
    while step_i <= 150 {
        let cand = (step_i as f64) * 0.1;
        let mut score = 0.0_f64;
        for seg in &segments {
            let d = signed_diff_mod_90(seg.folded_deg, cand);
            if d.abs() <= 4.0 {
                score += seg.weight * (-d * d * inv_2s2).exp();
            }
        }
        if score > best_score {
            best_score = score;
            best_peak = cand;
        }
        step_i += 1;
    }

    // 6. RANSAC / Huber fine refinement around the KDE mode
    let mut refined = best_peak;
    for _ in 0..3 {
        let mut num = 0.0_f64;
        let mut den = 0.0_f64;
        for seg in &segments {
            let d = signed_diff_mod_90(seg.folded_deg, refined);
            if d.abs() <= 1.6 {
                let huber = 1.0 / (1.0 + (d / 0.5).powi(2));
                let w_eff = seg.weight * huber;
                num += w_eff * d;
                den += w_eff;
            }
        }
        if den > 1e-9 {
            refined += num / den;
        }
    }

    // 7. Compute inlier statistics & calibrated confidence
    let mut inlier_count = 0usize;
    let mut inlier_weight = 0.0_f64;
    let mut inlier_len = 0.0_f64;
    for seg in &segments {
        if signed_diff_mod_90(seg.folded_deg, refined).abs() <= 1.5 {
            inlier_count += 1;
            inlier_weight += seg.weight;
            inlier_len += seg.length;
        }
    }

    // Dominance: share of total straight-edge energy aligned with the candidate orientation
    let dominance = (inlier_weight / total_weight.max(1e-9)).clamp(0.0, 1.0);
    // Coverage: total aligned segment length relative to image long edge
    let max_dim = w.max(h) as f64;
    let coverage = (inlier_len / (max_dim * 0.65)).clamp(0.0, 1.0);
    // Penalize large tilts slightly unless strongly supported (prevents diagonal false positives)
    let angle_prior = 1.0 - 0.18 * (refined.abs() / MAX_AUTO_ANGLE_DEG).clamp(0.0, 1.0);
    let confidence = ((dominance * 0.65 + coverage * 0.35) * angle_prior).clamp(0.0, 1.0);

    // Note sign convention: a source line sloping down-right by `+refined` degrees requires
    // rotating the image by `-refined` degrees (`GeometryEdit.angle = -refined`) to make it level!
    let correction_deg =
        ((-refined).clamp(-MAX_AUTO_ANGLE_DEG, MAX_AUTO_ANGLE_DEG) * 100.0).round() / 100.0;

    if confidence < DEFAULT_MIN_CONFIDENCE || inlier_count == 0 {
        return AutoLevelEstimate {
            angle_deg: 0.0,
            confidence: (confidence * 1000.0).round() / 1000.0,
            inlier_segments: inlier_count,
            total_segments: segments.len(),
            applied: false,
            reason: Some("未检测到足够清晰的水平或垂直参考线，已保持原角度".to_owned()),
        };
    }

    if correction_deg.abs() < MIN_APPLY_ANGLE_DEG {
        return AutoLevelEstimate {
            angle_deg: 0.0,
            confidence: (confidence * 1000.0).round() / 1000.0,
            inlier_segments: inlier_count,
            total_segments: segments.len(),
            applied: false,
            reason: Some("画面已基本水平，无需旋转".to_owned()),
        };
    }

    AutoLevelEstimate {
        angle_deg: correction_deg,
        confidence: (confidence * 1000.0).round() / 1000.0,
        inlier_segments: inlier_count,
        total_segments: segments.len(),
        applied: true,
        reason: None,
    }
}
