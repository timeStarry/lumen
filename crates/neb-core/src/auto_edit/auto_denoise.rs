//! Auto-denoise & detail estimator fusing camera sensor noise characteristics,
//! effective ISO (`EXIF ISO * 2^(exposure + shadow_lift)`), and HH1 Haar wavelet
//! MAD measured luma/chroma noise (`sigma_luma`, `sigma_chroma`).
//!
//! Designed to be completely restrained on clean low-ISO frames (zero plastic smearing)
//! while cleanly suppressing color blotches and high-ISO grain on noisy night shots.

use std::collections::BTreeMap;

use crate::DetailEdit;

use super::optics::parse_leading_f64;

/// Sensor read-noise tier multiplier (`< 1.0` = cleaner large/BSI sensor, `> 1.0` = smaller/older sensor).
fn sensor_noise_factor(camera: &str) -> f64 {
    let c = camera.to_ascii_lowercase();
    if c.contains("z 6")
        || c.contains("z6")
        || c.contains("z 8")
        || c.contains("z8")
        || c.contains("z 9")
        || c.contains("z9")
        || c.contains("z f")
        || c.contains("zf")
        || c.contains("a7s")
        || c.contains("a7 iv")
        || c.contains("a7m4")
        || c.contains("a7 iii")
        || c.contains("r5")
        || c.contains("r6")
        || c.contains("q2")
        || c.contains("q3")
        || c.contains("gfx")
    {
        0.78
    } else if c.contains("z 30")
        || c.contains("z30")
        || c.contains("z 50")
        || c.contains("z50")
        || c.contains("z fc")
        || c.contains("a6700")
        || c.contains("a6400")
        || c.contains("x-t")
        || c.contains("x-s")
        || c.contains("x100")
        || c.contains("r7")
        || c.contains("r10")
        || c.contains("gr iii")
    {
        1.0
    } else if c.contains("iphone")
        || c.contains("pixel")
        || c.contains("galaxy")
        || c.contains("xiaomi")
        || c.contains("dji")
        || c.contains("gopro")
    {
        1.25
    } else {
        1.0
    }
}

pub fn parse_exif_iso(metadata: &BTreeMap<String, String>) -> Option<f64> {
    metadata
        .get("ISO")
        .or_else(|| metadata.get("ISOSpeedRatings"))
        .and_then(|raw| parse_leading_f64(raw))
        .filter(|&v| (25.0..=409_600.0).contains(&v))
}

/// Compute effective ISO after planned positive exposure and shadow lift boosts.
pub fn compute_effective_iso(exif_iso: Option<f64>, exposure_ev: f64, shadows: f64) -> f64 {
    let base = exif_iso.unwrap_or(200.0);
    let shadow_ev = (shadows.max(0.0) / 100.0) * 1.15;
    let total_boost_ev = (exposure_ev.max(0.0) + shadow_ev).min(4.0);
    base * 2.0_f64.powf(total_boost_ev)
}

/// Map measured HH1 wavelet MAD noise (`sigma_luma`, `sigma_chroma`, in 0..1 sRGB units)
/// plus effective ISO & camera sensor tier into white-box `DetailEdit` sliders.
pub fn solve_auto_denoise(
    metadata: &BTreeMap<String, String>,
    sigma_luma: f64,
    sigma_chroma: f64,
    exposure_ev: f64,
    shadows: f64,
    strength: f64,
) -> (DetailEdit, f64, bool) {
    let scale = (strength / 100.0).clamp(0.0, 1.0);
    let exif_iso = parse_exif_iso(metadata);
    let effective_iso = compute_effective_iso(exif_iso, exposure_ev, shadows);
    let camera = metadata.get("Camera").map(String::as_str).unwrap_or("");
    let sensor = sensor_noise_factor(camera);

    // ISO-based prior (log2 stops above ISO 200)
    let iso_stops = (effective_iso / 200.0).max(1.0).log2() * sensor;

    // Measured MAD noise scores (clean images typically have sigma_luma < 0.008, sigma_chroma < 0.005;
    // noisy ISO 3200-12800 shots reach sigma_luma 0.02-0.06, sigma_chroma 0.015-0.045).
    let measured_luma_score = ((sigma_luma - 0.009) / 0.036).clamp(0.0, 1.5);
    let measured_chroma_score = ((sigma_chroma - 0.0045) / 0.022).clamp(0.0, 1.6);

    // Prior contribution is gated by measured noise when EXIF ISO is missing, or fused 55/45 when present.
    let iso_prior_chroma = ((iso_stops - 0.8) * 11.5).clamp(0.0, 68.0);
    let iso_prior_luma = ((iso_stops - 1.5) * 9.5).clamp(0.0, 58.0);

    let (raw_chroma, raw_luma) = if exif_iso.is_some() {
        let m_chroma = measured_chroma_score * 58.0;
        let m_luma = measured_luma_score * 52.0;
        // If measured noise is near zero (e.g., already denoised OOC JPEG), restrain strongly.
        if sigma_luma < 0.006 && sigma_chroma < 0.0035 {
            (iso_prior_chroma * 0.25, 0.0)
        } else {
            (
                (iso_prior_chroma * 0.45 + m_chroma * 0.55).min(75.0),
                (iso_prior_luma * 0.45 + m_luma * 0.55).min(65.0),
            )
        }
    } else {
        (
            (measured_chroma_score * 64.0).min(75.0),
            (measured_luma_score * 56.0).min(65.0),
        )
    };

    let chroma = (raw_chroma * scale).round().clamp(0.0, 80.0);
    let luma = (raw_luma * scale).round().clamp(0.0, 70.0);

    // Clean low-noise image: keep denoise at 0 so zero detail is softened.
    let applied = chroma >= 4.0 || luma >= 4.0;
    if !applied {
        return (DetailEdit::default(), effective_iso, false);
    }

    // Preserve texture detail inversely to luma denoise, and add subtle edge-masked micro-sharpening.
    let detail_preserve = (62.0 - luma * 0.28).round().clamp(35.0, 70.0);
    let sharpness = ((12.0 + luma * 0.18) * scale).round().clamp(0.0, 28.0);
    let sharpness_mask = (28.0 + luma * 0.55).round().clamp(25.0, 75.0);

    (
        DetailEdit {
            denoise_mode: "fast".to_owned(),
            chroma,
            luma,
            detail: detail_preserve,
            sharpness,
            sharpness_mask,
        },
        effective_iso,
        true,
    )
}
