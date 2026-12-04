//! Zero-bloat built-in intelligent photo editing engine (Milestone 2).
//!
//! Combines:
//! - Unified 640px optical diagnostics (`analyze.rs`)
//! - LSD + Modulo 90° KDE + RANSAC Auto-Level (`auto_level.rs`)
//! - Dual-channel 2D FFT Fast Fourier Color Constancy Auto-WB (`auto_wb_ffcc.rs`)
//! - OKLab perceptual closed-form Auto-Tone & Color (`auto_tone.rs`)
//! - Effective-ISO + HH1 Haar MAD Auto-Denoise (`auto_denoise.rs`)
//! - Embedded Lensfun-compatible Auto-Optics (`optics.rs`)

pub mod analyze;
pub mod auto_denoise;
pub mod auto_level;
pub mod auto_tone;
pub mod auto_wb_ffcc;
pub mod optics;

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use crate::{constrain_rotated_crop, Crop, EditRecipe};

pub use analyze::{analyze_optical_image, OklabPercentiles, OpticalAnalysis};
pub use auto_denoise::{compute_effective_iso, parse_exif_iso, solve_auto_denoise};
pub use auto_level::{estimate_auto_level, AutoLevelEstimate};
pub use auto_tone::{solve_auto_tone_and_color, solve_single_tone_param, AutoStyle};
pub use auto_wb_ffcc::{estimate_auto_wb_ffcc, linear_gains_to_wb, solve_auto_wb, AutoWbEstimate};
pub use optics::{match_lens_profile, solve_auto_optics, LensProfileMatch};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AutoEditOptions {
    /// Any combination of `"all"`, `"level"`, `"wb"`, `"tone"`, `"color"`, `"denoise"`, `"optics"`.
    pub actions: Vec<String>,
    /// `"natural"` | `"vivid"` | `"portrait"`.
    pub style: AutoStyle,
    /// Global strength (`0.0..=100.0`).
    pub strength: f64,
    /// Optional single tone/color slider for `Shift+double-click` (e.g. `"exposure"`, `"whites"`).
    pub target_param: Option<String>,
    /// Allow explicit optics application even on camera OOC JPEGs when user clicked Lens Auto directly.
    pub force_optics_on_jpeg: bool,
}

impl Default for AutoEditOptions {
    fn default() -> Self {
        Self {
            actions: vec!["all".to_owned()],
            style: AutoStyle::Natural,
            strength: 80.0,
            target_param: None,
            force_optics_on_jpeg: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AutoEditReport {
    pub recipe: EditRecipe,
    pub applied_actions: Vec<String>,
    pub skipped: BTreeMap<String, String>,
    pub analysis: OpticalAnalysis,
}

/// Runs the requested intelligent auto-editing solvers on top of `base_recipe` using `analysis`.
pub fn run_auto_edit(
    base_recipe: &EditRecipe,
    analysis: &OpticalAnalysis,
    metadata: &BTreeMap<String, String>,
    image_aspect: f64,
    options: &AutoEditOptions,
) -> AutoEditReport {
    let mut recipe = base_recipe.clone();
    let strength = options.strength.clamp(0.0, 100.0);
    let mut applied_actions = Vec::new();
    let mut skipped = BTreeMap::new();

    // Fast path: single-parameter `Shift+double-click` solve
    if let Some(param) = options.target_param.as_deref() {
        if let Some((field, val)) =
            solve_single_tone_param(analysis, param, options.style, strength)
        {
            match field {
                "exposure" => recipe.tone.exposure = val,
                "contrast" => recipe.tone.contrast = val,
                "highlights" => recipe.tone.highlights = val,
                "shadows" => recipe.tone.shadows = val,
                "whites" => recipe.tone.whites = val,
                "blacks" => recipe.tone.blacks = val,
                "vibrance" => recipe.color.vibrance = val,
                "saturation" => recipe.color.saturation = val,
                _ => {}
            }
            applied_actions.push(format!("param:{field}"));
        } else {
            skipped.insert(param.to_owned(), "不支持该参数的单项自动计算".to_owned());
        }
        recipe.canonicalize();
        return AutoEditReport {
            recipe,
            applied_actions,
            skipped,
            analysis: analysis.clone(),
        };
    }

    let has_all = options.actions.is_empty() || options.actions.iter().any(|a| a == "all");
    let want = |name: &str| has_all || options.actions.iter().any(|a| a == name);

    // 1. Auto Level (LSD + Modulo 90° KDE + RANSAC)
    if want("level") {
        let lvl = &analysis.auto_level;
        if lvl.applied {
            let scaled = ((lvl.angle_deg * (strength / 100.0)) * 10.0).round() / 10.0;
            if scaled.abs() >= 0.1 {
                recipe.geometry.angle = scaled;
                let cur_crop = recipe.geometry.crop.unwrap_or(Crop {
                    x: 0.0,
                    y: 0.0,
                    width: 1.0,
                    height: 1.0,
                });
                let safe_aspect = if matches!(recipe.geometry.rotate_90, 90 | 270) {
                    1.0 / image_aspect.max(1e-4)
                } else {
                    image_aspect.max(1e-4)
                };
                let constrained = constrain_rotated_crop(cur_crop, scaled, safe_aspect);
                recipe.geometry.crop = if constrained.x <= 1e-5
                    && constrained.y <= 1e-5
                    && constrained.width >= 1.0 - 1e-5
                    && constrained.height >= 1.0 - 1e-5
                {
                    None
                } else {
                    Some(constrained)
                };
                applied_actions.push("level".to_owned());
            } else {
                skipped.insert("level".to_owned(), "角度微调小于 0.1°，保持水平".to_owned());
            }
        } else {
            skipped.insert(
                "level".to_owned(),
                lvl.reason
                    .clone()
                    .unwrap_or_else(|| "未检测到清晰参考线".to_owned()),
            );
        }
    }

    // 2. Auto White Balance (FFCC) with dual-color-temp night-scene tint restraint
    if want("wb") {
        let mut wb = solve_auto_wb(&analysis.auto_wb, strength);
        if analysis.is_night_scene || analysis.auto_wb.confidence < 0.65 {
            // Prevent streetlamp + blue night sky scenes from swinging magenta/green and clipping a single channel
            wb.tint = (wb.tint * 0.45).clamp(-8.0, 8.0).round();
            if (wb.temp - 5500.0).abs() < 15.0 && wb.tint.abs() < 1.0 {
                wb.mode = "as_shot".to_owned();
            }
        }
        recipe.wb = wb;
        applied_actions.push("wb".to_owned());
    }

    // 3. Auto Tone & Color (OKLab closed-form optimizer + joint WB/Tone anti-clipping guardrail)
    if want("tone") || want("color") {
        let (mut tone, color) = solve_auto_tone_and_color(analysis, options.style, strength);
        if want("tone") {
            // Joint WB + Exposure per-channel ceiling guardrail: never let combined WB gain + exposure push saturated highlights over 1.0
            let wb_gains = crate::pipeline::wb_linear_gains(&recipe.wb);
            let peak_wb_gain = wb_gains[0].max(wb_gains[1]).max(wb_gains[2]) as f64;
            if analysis.max_rgb_p99 > 0.92 && tone.exposure > 0.0 {
                let linear_headroom =
                    (1.0 / (analysis.max_rgb_p99.powf(2.2).max(0.5) * peak_wb_gain)).max(1.0);
                let max_safe_ev = linear_headroom.log2().clamp(0.0, 1.5);
                if tone.exposure > max_safe_ev {
                    tone.exposure = (max_safe_ev * 100.0).round() / 100.0;
                }
            }
            if peak_wb_gain > 1.06
                && (analysis.highlight_clip_ratio > 0.015 || analysis.max_rgb_p99 > 0.95)
            {
                let extra_hl = -((peak_wb_gain - 1.0) * 140.0).clamp(0.0, 28.0);
                tone.highlights = (tone.highlights + extra_hl).clamp(-75.0, 0.0).round();
            }
            if analysis.min_rgb_p05 < 0.05 {
                tone.blacks = tone.blacks.max(0.0);
                tone.contrast = tone.contrast.min(6.0);
            }
            recipe.tone = tone;
            applied_actions.push("tone".to_owned());
        }
        if want("color") {
            recipe.color = color;
            applied_actions.push("color".to_owned());
        }
    }

    // 4. Auto Denoise (fused effective ISO + HH1 wavelet MAD)
    if want("denoise") {
        let (detail, _eff_iso, applied) = solve_auto_denoise(
            metadata,
            analysis.sigma_luma,
            analysis.sigma_chroma,
            recipe.tone.exposure,
            recipe.tone.shadows,
            strength,
        );
        recipe.detail = detail;
        if applied {
            applied_actions.push("denoise".to_owned());
        } else {
            skipped.insert(
                "denoise".to_owned(),
                "画面洁净低噪，已保持零降噪以保留细节".to_owned(),
            );
        }
    }

    // 5. Auto Optics (embedded Lensfun profile + OOC JPEG guard)
    if want("optics") {
        let explicit_only_optics = !has_all && options.force_optics_on_jpeg;
        let (optics, applied, reason) = solve_auto_optics(
            analysis.lens_profile.as_ref(),
            strength,
            explicit_only_optics,
        );
        if applied {
            recipe.optics = optics;
            applied_actions.push("optics".to_owned());
        } else if let Some(msg) = reason {
            skipped.insert("optics".to_owned(), msg);
        }
    }

    recipe.canonicalize();
    AutoEditReport {
        recipe,
        applied_actions,
        skipped,
        analysis: analysis.clone(),
    }
}
