//! OKLab perceptual closed-form Auto-Tone & Auto-Color optimizer.
//!
//! Features:
//! - Three calibrated photographic styles: `natural`, `vivid`, `portrait`.
//! - Global `strength (0..=100)` blending.
//! - Night-scene & silhouette protection (preserves rich black skies without washing out).
//! - OKLab skin-tone protection (prevents orange/blown faces).
//! - Single-parameter `Shift+double-click` solver (`exposure`, `contrast`, `highlights`,
//!   `shadows`, `whites`, `blacks`, `vibrance`, `saturation`).

use serde::{Deserialize, Serialize};

use crate::{ColorEdit, ToneEdit};

use super::analyze::OpticalAnalysis;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum AutoStyle {
    #[default]
    Natural,
    Vivid,
    Portrait,
}

impl AutoStyle {
    pub fn parse(raw: Option<&str>) -> Self {
        match raw.map(str::trim).unwrap_or("natural") {
            "vivid" => Self::Vivid,
            "portrait" => Self::Portrait,
            _ => Self::Natural,
        }
    }
}

/// Solve full `ToneEdit` and `ColorEdit` from `OpticalAnalysis`, `style`, and `strength (0..=100)`.
pub fn solve_auto_tone_and_color(
    analysis: &OpticalAnalysis,
    style: AutoStyle,
    strength: f64,
) -> (ToneEdit, ColorEdit) {
    let s = (strength / 100.0).clamp(0.0, 1.0);
    let p05 = analysis.oklab_percentiles.p05;
    let p5 = analysis.oklab_percentiles.p5;
    let p25 = analysis.oklab_percentiles.p25;
    let p50 = analysis.oklab_percentiles.p50;
    let p75 = analysis.oklab_percentiles.p75;
    let p95 = analysis.oklab_percentiles.p95;
    let p995 = analysis.oklab_percentiles.p995;

    let is_night = analysis.is_night_scene;
    let has_skin = analysis.skin_ratio > 0.04 || style == AutoStyle::Portrait;

    // 1. Target midtone lightness in OKLab L (perceptual mid-gray ~ 0.52)
    let subject_l = p50 * 0.65 + analysis.center_luma * 0.35;
    let target_l = if is_night {
        // Night scenes stay moody: only gently lift severely underexposed dark frames
        (subject_l + 0.06).min(0.34)
    } else {
        match style {
            AutoStyle::Portrait => 0.56,
            AutoStyle::Vivid => 0.52,
            AutoStyle::Natural => 0.53,
        }
    };

    // Convert OKLab L delta (~cube-root of linear light) to EV: dEV ≈ 3 * log2(target / cur)
    let mut exposure = if subject_l > 0.03 {
        let ratio = (target_l / subject_l).clamp(0.45, 2.2);
        let mut raw_ev = (ratio.log2() * 2.4).clamp(-1.8, 1.8);
        // Protect BOTH perceptual OKLab highlights AND saturated single RGB channels (e.g. bright red/orange leaves)
        if raw_ev > 0.0 {
            let oklab_headroom = if p995 > 0.88 {
                ((0.96 - p995) / 0.08).clamp(0.20, 1.0)
            } else {
                1.0
            };
            let channel_headroom =
                if analysis.highlight_clip_ratio > 0.015 || analysis.max_rgb_p99 > 0.96 {
                    ((0.99 - analysis.max_rgb_p99) / 0.06).clamp(0.0, 0.20)
                } else if analysis.max_rgb_p95 > 0.88 {
                    ((0.97 - analysis.max_rgb_p95) / 0.12).clamp(0.25, 1.0)
                } else {
                    1.0
                };
            raw_ev *= oklab_headroom.min(channel_headroom);
        }
        raw_ev
    } else {
        0.5
    };

    if is_night {
        exposure = exposure.clamp(-0.35, 0.55);
    } else if has_skin {
        exposure = exposure.clamp(-1.1, 1.25);
    } else {
        exposure = exposure.clamp(-1.5, 1.65);
    }

    // 2. Highlights recovery (pulls back bright skies & clipped saturated channels without negative cancellation)
    let mut highlights = 0.0_f64;
    if analysis.highlight_clip_ratio > 0.008 || p95 > 0.86 || analysis.max_rgb_p99 > 0.96 {
        let luma_excess = (p95 - 0.82).max(0.0) * 260.0;
        let channel_excess =
            (analysis.max_rgb_p95 - 0.85).max(0.0) * 160.0 + analysis.highlight_clip_ratio * 420.0;
        highlights = -(luma_excess + channel_excess).clamp(0.0, 75.0);
    } else if p95 < 0.70 && analysis.max_rgb_p95 < 0.78 && !is_night {
        highlights = ((0.72 - p95) * 65.0).clamp(0.0, 18.0);
    }
    if style == AutoStyle::Portrait && highlights < -45.0 {
        highlights = -45.0;
    }

    // 3. Shadows recovery (lifts crushed shadows when shadow texture exists, restrained on night scenes)
    let mut shadows = 0.0_f64;
    let effective_p25 = (p25 + exposure * 0.09).clamp(0.0, 1.0);
    if effective_p25 < 0.34 {
        let lift = ((0.36 - effective_p25) * 195.0).clamp(0.0, 62.0);
        // If shadows are very noisy or it's a night sky, cap lift to avoid muddy gray noise
        let noise_cap = if analysis.sigma_luma > 0.025 {
            0.65
        } else {
            1.0
        };
        let night_cap = if is_night { 0.45 } else { 1.0 };
        let style_mult = match style {
            AutoStyle::Portrait => 1.12,
            AutoStyle::Vivid => 0.85,
            AutoStyle::Natural => 1.0,
        };
        shadows = (lift * noise_cap * night_cap * style_mult)
            .clamp(0.0, if is_night { 28.0 } else { 62.0 });
    }

    // 4. Whites & Blacks dynamic-range anchoring (respecting single-channel headroom!)
    let est_p995 = (p995 + exposure * 0.08 + highlights * 0.0012).clamp(0.0, 1.0);
    let mut whites = if est_p995 < 0.89 && analysis.max_rgb_p99 < 0.92 && !is_night {
        ((0.91 - est_p995) * 185.0).clamp(0.0, 42.0)
    } else if est_p995 > 0.965 {
        -((est_p995 - 0.955) * 350.0).clamp(0.0, 35.0)
    } else {
        0.0
    };
    if style == AutoStyle::Vivid && analysis.max_rgb_p99 < 0.94 {
        whites = (whites + 8.0).clamp(-35.0, 48.0);
    }

    // Only pull blacks downward on genuinely hazy/faded frames where even the darkest RGB channel sits well above 0.
    let dark_channel_near_zero = analysis.min_rgb_p05 < 0.055;
    let est_p05 = (p05 + exposure * 0.06 + shadows * 0.001).clamp(0.0, 1.0);
    let mut blacks = if !is_night && !dark_channel_near_zero && est_p05 > 0.14 {
        -((est_p05 - 0.10) * 180.0).clamp(0.0, 36.0)
    } else if est_p05 < 0.03 && !is_night && analysis.shadow_clip_ratio > 0.03 {
        ((0.04 - est_p05) * 240.0).clamp(0.0, 18.0)
    } else {
        0.0
    };
    if style == AutoStyle::Vivid && !is_night && !dark_channel_near_zero {
        blacks = (blacks - 8.0).clamp(-45.0, 15.0);
    } else if style == AutoStyle::Portrait {
        blacks = blacks.max(-16.0);
    }
    if is_night || dark_channel_near_zero {
        // Never crush deep-blue night skies or near-zero channels into blue shadow clipping
        blacks = blacks.max(0.0);
    }

    // 5. Contrast based on interquartile range (p75 - p25), restrained on high-DR / night scenes
    let iqr = (p75 - p25).max(0.01);
    let dynamic_span = (p95 - p05).max(0.0);
    let target_iqr = match style {
        AutoStyle::Vivid => 0.38,
        AutoStyle::Natural => 0.33,
        AutoStyle::Portrait => 0.28,
    };
    let mut contrast = ((target_iqr - iqr) * 120.0).clamp(-18.0, 34.0);
    if is_night {
        let night_contrast_cap = if dynamic_span > 0.50 || dark_channel_near_zero {
            4.0
        } else {
            10.0
        };
        contrast = contrast.clamp(0.0, night_contrast_cap);
    } else if dark_channel_near_zero && dynamic_span > 0.60 {
        contrast = contrast.clamp(-12.0, 12.0);
    }
    if style == AutoStyle::Vivid && !is_night {
        contrast = (contrast + 10.0).clamp(-10.0, 42.0);
    } else if style == AutoStyle::Portrait {
        contrast = (contrast - 4.0).clamp(-18.0, 18.0);
    }

    // 6. OKLab Vibrance & Saturation (skin-safe)
    let mean_c = analysis.mean_chroma;
    let target_c = match style {
        AutoStyle::Vivid => 0.105,
        AutoStyle::Natural => 0.082,
        AutoStyle::Portrait => 0.072,
    };
    let mut vibrance = ((target_c - mean_c) * 320.0).clamp(-10.0, 34.0);
    let mut saturation: f64 = match style {
        AutoStyle::Vivid => 8.0,
        AutoStyle::Natural => 2.0,
        AutoStyle::Portrait => 0.0,
    };
    if has_skin {
        vibrance = vibrance.clamp(-8.0, 16.0);
        saturation = saturation.clamp(-6.0, 4.0);
    }
    if mean_c > 0.12 {
        // Already richly colorful scene: stay restrained
        vibrance = vibrance.min(6.0);
        saturation = saturation.min(0.0);
    }

    // Apply strength scaling and clean rounding
    let tone = ToneEdit {
        exposure: ((exposure * s) * 100.0).round() / 100.0,
        contrast: (contrast * s).round(),
        highlights: (highlights * s).round(),
        shadows: (shadows * s).round(),
        whites: (whites * s).round(),
        blacks: (blacks * s).round(),
    };
    let color = ColorEdit {
        vibrance: (vibrance * s).round(),
        saturation: (saturation * s).round(),
        density: 0.0,
    };
    let _ = p5; // retained for percentile consistency
    (tone, color)
}

/// Solve a single tone/color slider for `Shift+double-click` auto adjustment.
/// Returns `Some((field_name, solved_value))` when `param` is recognized.
pub fn solve_single_tone_param(
    analysis: &OpticalAnalysis,
    param: &str,
    style: AutoStyle,
    strength: f64,
) -> Option<(&'static str, f64)> {
    let (tone, color) = solve_auto_tone_and_color(analysis, style, strength);
    match param {
        "exposure" => Some(("exposure", tone.exposure)),
        "contrast" => Some(("contrast", tone.contrast)),
        "highlights" => Some(("highlights", tone.highlights)),
        "shadows" => Some(("shadows", tone.shadows)),
        "whites" => Some(("whites", tone.whites)),
        "blacks" => Some(("blacks", tone.blacks)),
        "vibrance" => Some(("vibrance", color.vibrance)),
        "saturation" => Some(("saturation", color.saturation)),
        _ => None,
    }
}
