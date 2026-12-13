//! Non-destructive photo editing recipes (`EditRecipe` v1), validation, selective
//! sync/copy/paste, deterministic cache hashing, and rotated inscribed-crop math.

use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::Crop;

pub const EDIT_RECIPE_VERSION: u32 = 1;
pub(crate) const EDIT_SECTIONS: &[&str] = &[
    "geometry",
    "optics",
    "wb",
    "tone",
    "curve",
    "color",
    "hsl",
    "masks",
    "detail",
    "super_res",
];

fn recipe_v1() -> u32 {
    EDIT_RECIPE_VERSION
}

fn default_wb_mode() -> String {
    "as_shot".to_owned()
}

fn default_wb_temp() -> f64 {
    5500.0
}

fn default_optics_profile_mode() -> String {
    "auto".to_owned()
}

fn default_denoise_mode() -> String {
    "fast".to_owned()
}

fn default_detail_level() -> f64 {
    50.0
}

fn is_zero_f64(v: &f64) -> bool {
    v.abs() < 1e-6
}

fn is_zero_u16(v: &u16) -> bool {
    *v == 0
}

fn is_false(v: &bool) -> bool {
    !*v
}

fn is_true(v: &bool) -> bool {
    *v
}

fn default_true() -> bool {
    true
}

fn default_opacity() -> f64 {
    100.0
}

fn is_full_opacity(v: &f64) -> bool {
    (*v - 100.0).abs() < 1e-4
}

fn default_radial_feather() -> f64 {
    50.0
}

fn default_luma_feather() -> f64 {
    0.15
}

fn default_color_hue_width() -> f64 {
    30.0
}

fn default_color_min_sat() -> f64 {
    0.12
}

fn default_color_feather() -> f64 {
    0.35
}

fn default_mask_op() -> String {
    "add".to_owned()
}

fn is_mask_op_add(v: &str) -> bool {
    v == "add"
}

fn default_super_res_scale() -> u8 {
    1
}

fn is_one_u8(v: &u8) -> bool {
    *v == 1
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SuperResEdit {
    #[serde(default = "default_super_res_scale", skip_serializing_if = "is_one_u8")]
    pub scale: u8,
}

impl Default for SuperResEdit {
    fn default() -> Self {
        Self { scale: 1 }
    }
}

impl SuperResEdit {
    pub fn is_identity(&self) -> bool {
        self.scale == 1
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(
            matches!(self.scale, 1 | 2 | 4),
            "E_INVALID: super_res.scale must be 1, 2 or 4"
        );
        Ok(())
    }

    pub fn canonicalize(&mut self) {
        if !matches!(self.scale, 1 | 2 | 4) {
            self.scale = 1;
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct GeometryEdit {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crop: Option<Crop>,
    /// Free straighten angle in degrees (`-45.0..=45.0`).
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub angle: f64,
    /// Right-angle rotation in degrees (`0`, `90`, `180`, or `270`).
    #[serde(default, skip_serializing_if = "is_zero_u16")]
    pub rotate_90: u16,
    #[serde(default, skip_serializing_if = "is_false")]
    pub flip_h: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub flip_v: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aspect_preset: Option<String>,
}

impl GeometryEdit {
    pub fn is_identity(&self) -> bool {
        self.crop.is_none()
            && is_zero_f64(&self.angle)
            && self.rotate_90 == 0
            && !self.flip_h
            && !self.flip_v
    }

    pub fn has_non_crop_transform(&self) -> bool {
        !is_zero_f64(&self.angle) || self.rotate_90 != 0 || self.flip_h || self.flip_v
    }

    pub fn validate(&self) -> Result<()> {
        if let Some(crop) = self.crop {
            crop.validate()?;
        }
        ensure!(
            self.angle.is_finite() && (-45.0..=45.0).contains(&self.angle),
            "E_INVALID: Straighten angle must be within -45..=45 degrees"
        );
        ensure!(
            matches!(self.rotate_90, 0 | 90 | 180 | 270),
            "E_INVALID: rotate_90 must be 0, 90, 180 or 270"
        );
        if let Some(preset) = &self.aspect_preset {
            ensure!(
                matches!(
                    preset.as_str(),
                    "free" | "original" | "3:2" | "4:3" | "16:9" | "4:5" | "1:1"
                ),
                "E_INVALID: Unknown aspect preset"
            );
        }
        Ok(())
    }

    pub fn canonicalize(&mut self) {
        if self.angle.abs() < 1e-4 {
            self.angle = 0.0;
        }
        if let Some(c) = self.crop {
            if c.x <= 1e-6 && c.y <= 1e-6 && c.width >= 1.0 - 1e-6 && c.height >= 1.0 - 1e-6 {
                self.crop = None;
            }
        }
        if self.is_identity() {
            self.aspect_preset = None;
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct OpticsEdit {
    #[serde(default, skip_serializing_if = "is_false")]
    pub enabled: bool,
    /// `auto`, `off`, or `manual`.
    #[serde(default = "default_optics_profile_mode")]
    pub profile_mode: String,
    /// Manual radial distortion adjustment (`-100.0..=100.0`).
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub distortion: f64,
    /// Manual radial vignetting adjustment (`-100.0..=100.0`).
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub vignetting: f64,
    /// Transverse chromatic aberration correction toggle.
    #[serde(default, skip_serializing_if = "is_false")]
    pub tca_enabled: bool,
}

impl Default for OpticsEdit {
    fn default() -> Self {
        Self {
            enabled: false,
            profile_mode: default_optics_profile_mode(),
            distortion: 0.0,
            vignetting: 0.0,
            tca_enabled: false,
        }
    }
}

impl OpticsEdit {
    pub fn is_identity(&self) -> bool {
        !self.enabled
            && is_zero_f64(&self.distortion)
            && is_zero_f64(&self.vignetting)
            && !self.tca_enabled
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(
            matches!(self.profile_mode.as_str(), "auto" | "off" | "manual"),
            "E_INVALID: optics.profile_mode must be auto, off or manual"
        );
        ensure!(
            self.distortion.is_finite() && (-100.0..=100.0).contains(&self.distortion),
            "E_INVALID: optics.distortion must be within -100..=100"
        );
        ensure!(
            self.vignetting.is_finite() && (-100.0..=100.0).contains(&self.vignetting),
            "E_INVALID: optics.vignetting must be within -100..=100"
        );
        Ok(())
    }

    pub fn canonicalize(&mut self) {
        if self.distortion.abs() < 1e-4 {
            self.distortion = 0.0;
        }
        if self.vignetting.abs() < 1e-4 {
            self.vignetting = 0.0;
        }
        if self.is_identity() {
            self.profile_mode = default_optics_profile_mode();
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WhiteBalanceEdit {
    /// `as_shot`, `auto`, `custom`, `daylight`, `cloudy`, `shade`, `tungsten`, `fluorescent`, `flash`.
    #[serde(default = "default_wb_mode")]
    pub mode: String,
    /// Color temperature in Kelvin (`2000.0..=50000.0`), neutral reference `5500.0`.
    #[serde(default = "default_wb_temp")]
    pub temp: f64,
    /// Green-magenta tint (`-150.0..=150.0`).
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub tint: f64,
}

impl Default for WhiteBalanceEdit {
    fn default() -> Self {
        Self {
            mode: default_wb_mode(),
            temp: default_wb_temp(),
            tint: 0.0,
        }
    }
}

impl WhiteBalanceEdit {
    pub fn is_identity(&self) -> bool {
        self.mode == "as_shot" && (self.temp - 5500.0).abs() < 1e-3 && is_zero_f64(&self.tint)
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(
            matches!(
                self.mode.as_str(),
                "as_shot"
                    | "auto"
                    | "custom"
                    | "daylight"
                    | "cloudy"
                    | "shade"
                    | "tungsten"
                    | "fluorescent"
                    | "flash"
            ),
            "E_INVALID: Unknown white balance mode"
        );
        ensure!(
            self.temp.is_finite() && (2000.0..=50_000.0).contains(&self.temp),
            "E_INVALID: wb.temp must be within 2000..=50000 K"
        );
        ensure!(
            self.tint.is_finite() && (-150.0..=150.0).contains(&self.tint),
            "E_INVALID: wb.tint must be within -150..=150"
        );
        Ok(())
    }

    pub fn canonicalize(&mut self) {
        if self.tint.abs() < 1e-4 {
            self.tint = 0.0;
        }
        if self.mode == "as_shot" {
            self.temp = 5500.0;
            self.tint = 0.0;
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ToneEdit {
    /// Exposure offset in EV (`-5.0..=5.0`).
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub exposure: f64,
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub contrast: f64,
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub highlights: f64,
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub shadows: f64,
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub whites: f64,
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub blacks: f64,
}

impl ToneEdit {
    pub fn is_identity(&self) -> bool {
        is_zero_f64(&self.exposure)
            && is_zero_f64(&self.contrast)
            && is_zero_f64(&self.highlights)
            && is_zero_f64(&self.shadows)
            && is_zero_f64(&self.whites)
            && is_zero_f64(&self.blacks)
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.exposure.is_finite() && (-5.0..=5.0).contains(&self.exposure),
            "E_INVALID: tone.exposure must be within -5.0..=5.0 EV"
        );
        for (name, val) in [
            ("contrast", self.contrast),
            ("highlights", self.highlights),
            ("shadows", self.shadows),
            ("whites", self.whites),
            ("blacks", self.blacks),
        ] {
            ensure!(
                val.is_finite() && (-100.0..=100.0).contains(&val),
                "E_INVALID: tone.{name} must be within -100..=100"
            );
        }
        Ok(())
    }

    pub fn canonicalize(&mut self) {
        for v in [
            &mut self.exposure,
            &mut self.contrast,
            &mut self.highlights,
            &mut self.shadows,
            &mut self.whites,
            &mut self.blacks,
        ] {
            if v.abs() < 1e-4 {
                *v = 0.0;
            }
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ColorEdit {
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub vibrance: f64,
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub saturation: f64,
}

impl ColorEdit {
    pub fn is_identity(&self) -> bool {
        is_zero_f64(&self.vibrance) && is_zero_f64(&self.saturation)
    }

    pub fn validate(&self) -> Result<()> {
        for (name, val) in [("vibrance", self.vibrance), ("saturation", self.saturation)] {
            ensure!(
                val.is_finite() && (-100.0..=100.0).contains(&val),
                "E_INVALID: color.{name} must be within -100..=100"
            );
        }
        Ok(())
    }

    pub fn canonicalize(&mut self) {
        if self.vibrance.abs() < 1e-4 {
            self.vibrance = 0.0;
        }
        if self.saturation.abs() < 1e-4 {
            self.saturation = 0.0;
        }
    }
}

/// Per-hue adjustment channel in 8-band Color Mixer / HSL (`-100..=100` each).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct HslChannel {
    /// Hue shift (`-100..=100`, maps to ±30° perceptual hue rotation in OKLab).
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub h: f64,
    /// Saturation shift (`-100..=100`).
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub s: f64,
    /// Luminance shift (`-100..=100`).
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub l: f64,
}

impl HslChannel {
    pub fn is_identity(&self) -> bool {
        is_zero_f64(&self.h) && is_zero_f64(&self.s) && is_zero_f64(&self.l)
    }

    pub fn validate(&self, channel: &str) -> Result<()> {
        for (axis, val) in [("h", self.h), ("s", self.s), ("l", self.l)] {
            ensure!(
                val.is_finite() && (-100.0..=100.0).contains(&val),
                "E_INVALID: hsl.{channel}.{axis} must be within -100..=100"
            );
        }
        Ok(())
    }

    pub fn canonicalize(&mut self) {
        for v in [&mut self.h, &mut self.s, &mut self.l] {
            if v.abs() < 1e-4 {
                *v = 0.0;
            }
        }
    }
}

/// 8-band photographic HSL Color Mixer (matches Lightroom / ACR `crs:*Adjustment*` bands).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct HslEdit {
    #[serde(default, skip_serializing_if = "HslChannel::is_identity")]
    pub red: HslChannel,
    #[serde(default, skip_serializing_if = "HslChannel::is_identity")]
    pub orange: HslChannel,
    #[serde(default, skip_serializing_if = "HslChannel::is_identity")]
    pub yellow: HslChannel,
    #[serde(default, skip_serializing_if = "HslChannel::is_identity")]
    pub green: HslChannel,
    #[serde(default, skip_serializing_if = "HslChannel::is_identity")]
    pub aqua: HslChannel,
    #[serde(default, skip_serializing_if = "HslChannel::is_identity")]
    pub blue: HslChannel,
    #[serde(default, skip_serializing_if = "HslChannel::is_identity")]
    pub purple: HslChannel,
    #[serde(default, skip_serializing_if = "HslChannel::is_identity")]
    pub magenta: HslChannel,
}

impl HslEdit {
    pub fn channels(&self) -> [&HslChannel; 8] {
        [
            &self.red,
            &self.orange,
            &self.yellow,
            &self.green,
            &self.aqua,
            &self.blue,
            &self.purple,
            &self.magenta,
        ]
    }

    pub fn channels_mut(&mut self) -> [&mut HslChannel; 8] {
        [
            &mut self.red,
            &mut self.orange,
            &mut self.yellow,
            &mut self.green,
            &mut self.aqua,
            &mut self.blue,
            &mut self.purple,
            &mut self.magenta,
        ]
    }

    pub fn is_identity(&self) -> bool {
        self.channels().into_iter().all(HslChannel::is_identity)
    }

    pub fn validate(&self) -> Result<()> {
        let names = [
            "red", "orange", "yellow", "green", "aqua", "blue", "purple", "magenta",
        ];
        for (name, ch) in names.into_iter().zip(self.channels()) {
            ch.validate(name)?;
        }
        Ok(())
    }

    pub fn canonicalize(&mut self) {
        for ch in self.channels_mut() {
            ch.canonicalize();
        }
    }
}

pub const MAX_MASKS: usize = 8;
pub const MAX_SHAPES_PER_MASK: usize = 4;

/// Parametric mask shape evaluated in oriented full-frame normalized `[0..1]` space (spatial)
/// or against the globally-graded pixel's perceptual luminance / hue-saturation (range).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MaskShape {
    /// Linear gradient: weight = 1.0 at `(x0, y0)` fading smoothly to 0.0 at `(x1, y1)`.
    Linear {
        #[serde(default = "default_mask_op", skip_serializing_if = "is_mask_op_add")]
        op: String,
        #[serde(default, skip_serializing_if = "is_false")]
        invert: bool,
        x0: f64,
        y0: f64,
        x1: f64,
        y1: f64,
    },
    /// Elliptical radial gradient centered at `(cx, cy)` with radii `(rx, ry)`, rotation (deg), and feather (`0..=100`).
    Radial {
        #[serde(default = "default_mask_op", skip_serializing_if = "is_mask_op_add")]
        op: String,
        #[serde(default, skip_serializing_if = "is_false")]
        invert: bool,
        cx: f64,
        cy: f64,
        rx: f64,
        ry: f64,
        #[serde(default, skip_serializing_if = "is_zero_f64")]
        rotation: f64,
        #[serde(default = "default_radial_feather")]
        feather: f64,
    },
    /// Perceptual luminance range selector (`min..=max` in `[0..1]`, smooth `feather` in `[0..0.5]`).
    LumaRange {
        #[serde(default = "default_mask_op", skip_serializing_if = "is_mask_op_add")]
        op: String,
        #[serde(default, skip_serializing_if = "is_false")]
        invert: bool,
        min: f64,
        max: f64,
        #[serde(default = "default_luma_feather")]
        feather: f64,
    },
    /// Perceptual hue & saturation range selector (`hue` 0..360 deg, `hue_width` 5..180 deg).
    ColorRange {
        #[serde(default = "default_mask_op", skip_serializing_if = "is_mask_op_add")]
        op: String,
        #[serde(default, skip_serializing_if = "is_false")]
        invert: bool,
        hue: f64,
        #[serde(default = "default_color_hue_width")]
        hue_width: f64,
        #[serde(default = "default_color_min_sat")]
        min_sat: f64,
        #[serde(default = "default_color_feather")]
        feather: f64,
    },
}

impl MaskShape {
    pub fn op(&self) -> &str {
        match self {
            Self::Linear { op, .. }
            | Self::Radial { op, .. }
            | Self::LumaRange { op, .. }
            | Self::ColorRange { op, .. } => op.as_str(),
        }
    }

    pub fn validate(&self) -> Result<()> {
        let op = self.op();
        ensure!(
            matches!(op, "add" | "subtract" | "intersect"),
            "E_INVALID: mask shape op must be add, subtract or intersect"
        );
        match self {
            Self::Linear { x0, y0, x1, y1, .. } => {
                for (name, v) in [("x0", *x0), ("y0", *y0), ("x1", *x1), ("y1", *y1)] {
                    ensure!(
                        v.is_finite() && (-1.0..=2.0).contains(&v),
                        "E_INVALID: linear mask {name} must be within -1.0..=2.0"
                    );
                }
            }
            Self::Radial {
                cx,
                cy,
                rx,
                ry,
                rotation,
                feather,
                ..
            } => {
                for (name, v) in [("cx", *cx), ("cy", *cy)] {
                    ensure!(
                        v.is_finite() && (-0.5..=1.5).contains(&v),
                        "E_INVALID: radial mask {name} must be within -0.5..=1.5"
                    );
                }
                for (name, v) in [("rx", *rx), ("ry", *ry)] {
                    ensure!(
                        v.is_finite() && (0.005..=2.0).contains(&v),
                        "E_INVALID: radial mask {name} must be within 0.005..=2.0"
                    );
                }
                ensure!(
                    rotation.is_finite() && (-180.0..=180.0).contains(rotation),
                    "E_INVALID: radial mask rotation must be within -180..=180"
                );
                ensure!(
                    feather.is_finite() && (0.0..=100.0).contains(feather),
                    "E_INVALID: radial mask feather must be within 0..=100"
                );
            }
            Self::LumaRange {
                min, max, feather, ..
            } => {
                ensure!(
                    min.is_finite() && (0.0..=1.0).contains(min),
                    "E_INVALID: luma_range.min must be within 0..=1"
                );
                ensure!(
                    max.is_finite() && (0.0..=1.0).contains(max),
                    "E_INVALID: luma_range.max must be within 0..=1"
                );
                ensure!(
                    min <= max,
                    "E_INVALID: luma_range.min must be <= luma_range.max"
                );
                ensure!(
                    feather.is_finite() && (0.0..=0.5).contains(feather),
                    "E_INVALID: luma_range.feather must be within 0..=0.5"
                );
            }
            Self::ColorRange {
                hue,
                hue_width,
                min_sat,
                feather,
                ..
            } => {
                ensure!(
                    hue.is_finite() && (0.0..=360.0).contains(hue),
                    "E_INVALID: color_range.hue must be within 0..=360"
                );
                ensure!(
                    hue_width.is_finite() && (5.0..=180.0).contains(hue_width),
                    "E_INVALID: color_range.hue_width must be within 5..=180"
                );
                ensure!(
                    min_sat.is_finite() && (0.0..=1.0).contains(min_sat),
                    "E_INVALID: color_range.min_sat must be within 0..=1"
                );
                ensure!(
                    feather.is_finite() && (0.0..=1.0).contains(feather),
                    "E_INVALID: color_range.feather must be within 0..=1"
                );
            }
        }
        Ok(())
    }

    pub fn canonicalize(&mut self) {
        match self {
            Self::Linear { x0, y0, x1, y1, .. } => {
                for v in [x0, y0, x1, y1] {
                    if v.is_finite() {
                        *v = (*v * 10_000.0).round() / 10_000.0;
                    }
                }
            }
            Self::Radial {
                cx,
                cy,
                rx,
                ry,
                rotation,
                feather,
                ..
            } => {
                for v in [cx, cy, rx, ry] {
                    if v.is_finite() {
                        *v = (*v * 10_000.0).round() / 10_000.0;
                    }
                }
                if rotation.abs() < 1e-4 {
                    *rotation = 0.0;
                }
                if feather.is_finite() {
                    *feather = (*feather * 100.0).round() / 100.0;
                }
            }
            Self::LumaRange {
                min, max, feather, ..
            } => {
                for v in [min, max, feather] {
                    if v.is_finite() {
                        *v = (*v * 10_000.0).round() / 10_000.0;
                    }
                }
            }
            Self::ColorRange {
                hue,
                hue_width,
                min_sat,
                feather,
                ..
            } => {
                if hue.is_finite() {
                    let wrapped = hue.rem_euclid(360.0);
                    *hue = (wrapped * 100.0).round() / 100.0;
                }
                if hue_width.is_finite() {
                    *hue_width = (*hue_width * 100.0).round() / 100.0;
                }
                for v in [min_sat, feather] {
                    if v.is_finite() {
                        *v = (*v * 10_000.0).round() / 10_000.0;
                    }
                }
            }
        }
    }
}

/// Per-mask local adjustments applied smoothly in linear light weighted by mask alpha.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct MaskAdjustments {
    /// Local exposure offset in EV (`-4.0..=4.0`).
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub exposure: f64,
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub contrast: f64,
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub highlights: f64,
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub shadows: f64,
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub whites: f64,
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub blacks: f64,
    /// Relative local temperature shift (`-100..=100`, 0 = neutral).
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub temp: f64,
    /// Relative local green-magenta tint shift (`-100..=100`, 0 = neutral).
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub tint: f64,
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub saturation: f64,
    /// Local midtone micro-contrast / clarity (`-100..=100`).
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub clarity: f64,
}

impl MaskAdjustments {
    pub fn is_identity(&self) -> bool {
        is_zero_f64(&self.exposure)
            && is_zero_f64(&self.contrast)
            && is_zero_f64(&self.highlights)
            && is_zero_f64(&self.shadows)
            && is_zero_f64(&self.whites)
            && is_zero_f64(&self.blacks)
            && is_zero_f64(&self.temp)
            && is_zero_f64(&self.tint)
            && is_zero_f64(&self.saturation)
            && is_zero_f64(&self.clarity)
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.exposure.is_finite() && (-4.0..=4.0).contains(&self.exposure),
            "E_INVALID: mask adjustment exposure must be within -4.0..=4.0 EV"
        );
        for (name, val) in [
            ("contrast", self.contrast),
            ("highlights", self.highlights),
            ("shadows", self.shadows),
            ("whites", self.whites),
            ("blacks", self.blacks),
            ("temp", self.temp),
            ("tint", self.tint),
            ("saturation", self.saturation),
            ("clarity", self.clarity),
        ] {
            ensure!(
                val.is_finite() && (-100.0..=100.0).contains(&val),
                "E_INVALID: mask adjustment {name} must be within -100..=100"
            );
        }
        Ok(())
    }

    pub fn canonicalize(&mut self) {
        for v in [
            &mut self.exposure,
            &mut self.contrast,
            &mut self.highlights,
            &mut self.shadows,
            &mut self.whites,
            &mut self.blacks,
            &mut self.temp,
            &mut self.tint,
            &mut self.saturation,
            &mut self.clarity,
        ] {
            if v.abs() < 1e-4 {
                *v = 0.0;
            }
        }
    }
}

/// One ordered local adjustment mask layer combining `1..=4` parametric shapes.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MaskLayer {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub invert: bool,
    #[serde(default = "default_opacity", skip_serializing_if = "is_full_opacity")]
    pub opacity: f64,
    #[serde(default)]
    pub shapes: Vec<MaskShape>,
    #[serde(default, skip_serializing_if = "MaskAdjustments::is_identity")]
    pub adjustments: MaskAdjustments,
}

impl MaskLayer {
    pub fn is_render_active(&self) -> bool {
        self.enabled
            && !self.shapes.is_empty()
            && !self.adjustments.is_identity()
            && self.opacity > 1e-4
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.id.chars().count() <= 64,
            "E_INVALID: mask id must be at most 64 characters"
        );
        ensure!(
            self.name.chars().count() <= 64,
            "E_INVALID: mask name must be at most 64 characters"
        );
        ensure!(
            self.opacity.is_finite() && (0.0..=100.0).contains(&self.opacity),
            "E_INVALID: mask opacity must be within 0..=100"
        );
        ensure!(
            !self.shapes.is_empty() && self.shapes.len() <= MAX_SHAPES_PER_MASK,
            "E_INVALID: each mask must contain 1 to {MAX_SHAPES_PER_MASK} shapes"
        );
        for shape in &self.shapes {
            shape.validate()?;
        }
        self.adjustments.validate()?;
        Ok(())
    }

    pub fn canonicalize(&mut self, index: usize) {
        self.id = self.id.trim().to_owned();
        if self.id.is_empty() {
            self.id = format!("m{}", index + 1);
        }
        self.name = self.name.trim().to_owned();
        if self.opacity.is_finite() {
            self.opacity = (self.opacity * 100.0).round() / 100.0;
        }
        for shape in &mut self.shapes {
            shape.canonicalize();
        }
        self.adjustments.canonicalize();
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DetailEdit {
    /// `fast` (real-time guided/wavelet) or `ai` (optional Phase 3 ONNX plugin).
    #[serde(default = "default_denoise_mode")]
    pub denoise_mode: String,
    /// Color / chroma noise reduction (`0.0..=100.0`).
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub chroma: f64,
    /// Luminance noise reduction (`0.0..=100.0`).
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub luma: f64,
    /// Detail preservation balance (`0.0..=100.0`, default `50.0`).
    #[serde(default = "default_detail_level")]
    pub detail: f64,
    /// Output / micro-contrast sharpening (`0.0..=100.0`).
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub sharpness: f64,
    /// Edge mask threshold for sharpening (`0.0..=100.0`).
    #[serde(default, skip_serializing_if = "is_zero_f64")]
    pub sharpness_mask: f64,
}

impl Default for DetailEdit {
    fn default() -> Self {
        Self {
            denoise_mode: default_denoise_mode(),
            chroma: 0.0,
            luma: 0.0,
            detail: default_detail_level(),
            sharpness: 0.0,
            sharpness_mask: 0.0,
        }
    }
}

impl DetailEdit {
    pub fn is_identity(&self) -> bool {
        self.denoise_mode == "fast"
            && is_zero_f64(&self.chroma)
            && is_zero_f64(&self.luma)
            && is_zero_f64(&self.sharpness)
            && is_zero_f64(&self.sharpness_mask)
            && (self.detail - 50.0).abs() < 1e-4
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(
            matches!(self.denoise_mode.as_str(), "fast" | "ai"),
            "E_INVALID: detail.denoise_mode must be fast or ai"
        );
        for (name, val) in [
            ("chroma", self.chroma),
            ("luma", self.luma),
            ("detail", self.detail),
            ("sharpness", self.sharpness),
            ("sharpness_mask", self.sharpness_mask),
        ] {
            ensure!(
                val.is_finite() && (0.0..=100.0).contains(&val),
                "E_INVALID: detail.{name} must be within 0..=100"
            );
        }
        Ok(())
    }

    pub fn canonicalize(&mut self) {
        for v in [
            &mut self.chroma,
            &mut self.luma,
            &mut self.sharpness,
            &mut self.sharpness_mask,
        ] {
            if v.abs() < 1e-4 {
                *v = 0.0;
            }
        }
        if (self.detail - 50.0).abs() < 1e-4 {
            self.detail = 50.0;
        }
        if self.chroma == 0.0 && self.luma == 0.0 {
            self.denoise_mode = default_denoise_mode();
            self.detail = 50.0;
        }
    }
}

pub const MAX_CURVE_POINTS: usize = 16;

fn is_identity_curve_points(pts: &[[f64; 2]]) -> bool {
    if pts.is_empty() {
        return true;
    }
    if pts.len() == 2 {
        return pts[0][0].abs() < 1e-4
            && pts[0][1].abs() < 1e-4
            && (pts[1][0] - 1.0).abs() < 1e-4
            && (pts[1][1] - 1.0).abs() < 1e-4;
    }
    false
}

fn canonicalize_curve_channel(pts: &mut Vec<[f64; 2]>) {
    if pts.is_empty() {
        return;
    }
    for p in pts.iter_mut() {
        p[0] = if p[0].is_finite() {
            (p[0].clamp(0.0, 1.0) * 10_000.0).round() / 10_000.0
        } else {
            0.0
        };
        p[1] = if p[1].is_finite() {
            (p[1].clamp(0.0, 1.0) * 10_000.0).round() / 10_000.0
        } else {
            0.0
        };
    }
    pts.sort_by(|a, b| a[0].total_cmp(&b[0]));
    // Deduplicate points with nearly identical X coordinates (keep latest Y).
    let mut dedup: Vec<[f64; 2]> = Vec::with_capacity(pts.len().min(MAX_CURVE_POINTS));
    for p in pts.iter().copied() {
        if let Some(last) = dedup.last_mut() {
            if (p[0] - last[0]).abs() < 1e-3 {
                last[1] = p[1];
                continue;
            }
        }
        if dedup.len() < MAX_CURVE_POINTS {
            dedup.push(p);
        }
    }
    if dedup.len() < 2 || is_identity_curve_points(&dedup) {
        pts.clear();
    } else {
        *pts = dedup;
    }
}

fn validate_curve_channel(name: &str, pts: &[[f64; 2]]) -> Result<()> {
    if pts.is_empty() {
        return Ok(());
    }
    ensure!(
        pts.len() >= 2 && pts.len() <= MAX_CURVE_POINTS,
        "E_INVALID: curve.{name} must have between 2 and {MAX_CURVE_POINTS} points"
    );
    let mut prev_x = -1.0_f64;
    for p in pts {
        ensure!(
            p[0].is_finite() && p[1].is_finite(),
            "E_INVALID: curve.{name} point must be finite"
        );
        ensure!(
            (0.0..=1.0).contains(&p[0]) && (0.0..=1.0).contains(&p[1]),
            "E_INVALID: curve.{name} coordinates must be within 0..=1"
        );
        ensure!(
            p[0] > prev_x,
            "E_INVALID: curve.{name} x coordinates must be strictly increasing"
        );
        prev_x = p[0];
    }
    Ok(())
}

/// Evaluates a Fritsch-Carlson monotone cubic Hermite spline into a 256-entry `[0.0, 1.0]` LUT.
/// Guarantees zero overshoot / ringing while matching darkroom curve intuition.
pub fn build_curve_lut(pts: &[[f64; 2]]) -> [f32; 256] {
    let mut lut = [0.0_f32; 256];
    if pts.len() < 2 || is_identity_curve_points(pts) {
        for (i, slot) in lut.iter_mut().enumerate() {
            *slot = (i as f32) / 255.0;
        }
        return lut;
    }
    let n = pts.len();
    let mut h = vec![0.0_f64; n - 1];
    let mut delta = vec![0.0_f64; n - 1];
    for k in 0..n - 1 {
        h[k] = (pts[k + 1][0] - pts[k][0]).max(1e-6);
        delta[k] = (pts[k + 1][1] - pts[k][1]) / h[k];
    }
    let mut m = vec![0.0_f64; n];
    m[0] = delta[0];
    m[n - 1] = delta[n - 2];
    for k in 1..n - 1 {
        if delta[k - 1] * delta[k] <= 0.0 {
            m[k] = 0.0;
        } else {
            m[k] = 0.5 * (delta[k - 1] + delta[k]);
        }
    }
    for k in 0..n - 1 {
        if delta[k].abs() < 1e-6 {
            m[k] = 0.0;
            m[k + 1] = 0.0;
        } else {
            let a = m[k] / delta[k];
            let b = m[k + 1] / delta[k];
            let r2 = a * a + b * b;
            if r2 > 9.0 {
                let tau = 3.0 / r2.sqrt();
                m[k] = tau * a * delta[k];
                m[k + 1] = tau * b * delta[k];
            }
        }
    }

    for (i, slot) in lut.iter_mut().enumerate() {
        let x = (i as f64) / 255.0;
        let y = if x <= pts[0][0] {
            pts[0][1]
        } else if x >= pts[n - 1][0] {
            pts[n - 1][1]
        } else {
            let mut seg = 0usize;
            while seg + 1 < n - 1 && x > pts[seg + 1][0] {
                seg += 1;
            }
            let t = ((x - pts[seg][0]) / h[seg]).clamp(0.0, 1.0);
            let t2 = t * t;
            let t3 = t2 * t;
            let h00 = 2.0 * t3 - 3.0 * t2 + 1.0;
            let h10 = t3 - 2.0 * t2 + t;
            let h01 = -2.0 * t3 + 3.0 * t2;
            let h11 = t3 - t2;
            h00 * pts[seg][1]
                + h10 * h[seg] * m[seg]
                + h01 * pts[seg + 1][1]
                + h11 * h[seg] * m[seg + 1]
        };
        *slot = y.clamp(0.0, 1.0) as f32;
    }
    lut
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct CurveEdit {
    /// Master RGB tone curve points (`[[x, y], ...]` in `0..=1`); empty means linear identity.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rgb: Vec<[f64; 2]>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub red: Vec<[f64; 2]>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub green: Vec<[f64; 2]>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blue: Vec<[f64; 2]>,
}

impl CurveEdit {
    pub fn is_identity(&self) -> bool {
        is_identity_curve_points(&self.rgb)
            && is_identity_curve_points(&self.red)
            && is_identity_curve_points(&self.green)
            && is_identity_curve_points(&self.blue)
    }

    pub fn canonicalize(&mut self) {
        canonicalize_curve_channel(&mut self.rgb);
        canonicalize_curve_channel(&mut self.red);
        canonicalize_curve_channel(&mut self.green);
        canonicalize_curve_channel(&mut self.blue);
    }

    pub fn validate(&self) -> Result<()> {
        validate_curve_channel("rgb", &self.rgb)?;
        validate_curve_channel("red", &self.red)?;
        validate_curve_channel("green", &self.green)?;
        validate_curve_channel("blue", &self.blue)?;
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EditRecipe {
    #[serde(default = "recipe_v1")]
    pub version: u32,
    #[serde(default, skip_serializing_if = "GeometryEdit::is_identity")]
    pub geometry: GeometryEdit,
    #[serde(default, skip_serializing_if = "OpticsEdit::is_identity")]
    pub optics: OpticsEdit,
    #[serde(default, skip_serializing_if = "WhiteBalanceEdit::is_identity")]
    pub wb: WhiteBalanceEdit,
    #[serde(default, skip_serializing_if = "ToneEdit::is_identity")]
    pub tone: ToneEdit,
    #[serde(default, skip_serializing_if = "CurveEdit::is_identity")]
    pub curve: CurveEdit,
    #[serde(default, skip_serializing_if = "ColorEdit::is_identity")]
    pub color: ColorEdit,
    #[serde(default, skip_serializing_if = "HslEdit::is_identity")]
    pub hsl: HslEdit,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub masks: Vec<MaskLayer>,
    #[serde(default, skip_serializing_if = "DetailEdit::is_identity")]
    pub detail: DetailEdit,
    #[serde(default, skip_serializing_if = "SuperResEdit::is_identity")]
    pub super_res: SuperResEdit,
}

impl Default for EditRecipe {
    fn default() -> Self {
        Self {
            version: EDIT_RECIPE_VERSION,
            geometry: GeometryEdit::default(),
            optics: OpticsEdit::default(),
            wb: WhiteBalanceEdit::default(),
            tone: ToneEdit::default(),
            curve: CurveEdit::default(),
            color: ColorEdit::default(),
            hsl: HslEdit::default(),
            masks: Vec::new(),
            detail: DetailEdit::default(),
            super_res: SuperResEdit::default(),
        }
    }
}

impl EditRecipe {
    /// Decode an explicit command input, not a persisted catalog or XMP row.
    /// An accidentally wrapped response such as {"recipe":{...}} must not
    /// deserialize to an identity recipe and reset the user's existing edits.
    pub fn from_input(value: Value) -> Result<Self> {
        Self::check_input_keys(&value)?;
        let mut recipe: Self =
            serde_json::from_value(value).context("E_INVALID: Invalid EditRecipe payload")?;
        recipe.canonicalize();
        recipe.validate()?;
        Ok(recipe)
    }

    fn check_input_keys(value: &Value) -> Result<()> {
        let fields = value
            .as_object()
            .context("E_INVALID: Expected an EditRecipe object")?;
        if let Some(version) = fields.get("version") {
            ensure!(
                version.as_u64() == Some(u64::from(EDIT_RECIPE_VERSION)),
                "E_INVALID: Unsupported EditRecipe version"
            );
        }
        for key in fields.keys() {
            ensure!(
                key == "version" || EDIT_SECTIONS.contains(&key.as_str()),
                "E_INVALID: Unknown EditRecipe field {key}"
            );
        }
        Ok(())
    }

    pub fn from_crop(crop: Crop) -> Self {
        Self {
            geometry: GeometryEdit {
                crop: Some(crop),
                ..GeometryEdit::default()
            },
            ..Self::default()
        }
    }

    pub fn is_identity(&self) -> bool {
        self.geometry.is_identity()
            && self.optics.is_identity()
            && self.wb.is_identity()
            && self.tone.is_identity()
            && self.curve.is_identity()
            && self.color.is_identity()
            && self.hsl.is_identity()
            && self.masks.is_empty()
            && self.detail.is_identity()
            && self.super_res.is_identity()
    }

    /// True when any non-crop adjustment (rotation, flip, optics, WB, tone, curve, color, hsl, masks, detail, super_res) is active.
    pub fn has_non_crop_edits(&self) -> bool {
        self.geometry.has_non_crop_transform()
            || !self.optics.is_identity()
            || !self.wb.is_identity()
            || !self.tone.is_identity()
            || !self.curve.is_identity()
            || !self.color.is_identity()
            || !self.hsl.is_identity()
            || self.has_active_masks()
            || !self.detail.is_identity()
            || !self.super_res.is_identity()
    }

    pub fn has_pixel_edits(&self) -> bool {
        !self.optics.is_identity()
            || !self.wb.is_identity()
            || !self.tone.is_identity()
            || !self.curve.is_identity()
            || !self.color.is_identity()
            || !self.hsl.is_identity()
            || self.has_active_masks()
            || !self.detail.is_identity()
            || !self.super_res.is_identity()
    }

    pub fn has_active_masks(&self) -> bool {
        self.masks.iter().any(MaskLayer::is_render_active)
    }

    pub fn canonicalize(&mut self) {
        // Serde supplies v1 only when omitted. Preserve explicit versions so
        // validation can reject newer recipes before dropping unknown fields.
        self.geometry.canonicalize();
        self.optics.canonicalize();
        self.wb.canonicalize();
        self.tone.canonicalize();
        self.curve.canonicalize();
        self.color.canonicalize();
        self.hsl.canonicalize();
        let mut used_mask_ids = std::collections::HashSet::with_capacity(self.masks.len());
        for mask in &mut self.masks {
            mask.id = mask.id.trim().to_owned();
            if !mask.id.is_empty() {
                used_mask_ids.insert(mask.id.clone());
            }
        }
        let mut next_auto = 1_usize;
        for (idx, mask) in self.masks.iter_mut().enumerate() {
            if mask.id.is_empty() {
                while used_mask_ids.contains(&format!("m{next_auto}")) {
                    next_auto += 1;
                }
                mask.id = format!("m{next_auto}");
                used_mask_ids.insert(mask.id.clone());
                next_auto += 1;
            }
            mask.canonicalize(idx);
        }
        self.detail.canonicalize();
        self.super_res.canonicalize();
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.version == EDIT_RECIPE_VERSION,
            "E_INVALID: Unsupported EditRecipe version {}",
            self.version
        );
        self.geometry.validate()?;
        self.optics.validate()?;
        self.wb.validate()?;
        self.tone.validate()?;
        self.curve.validate()?;
        self.color.validate()?;
        self.hsl.validate()?;
        ensure!(
            self.masks.len() <= MAX_MASKS,
            "E_INVALID: At most {MAX_MASKS} mask layers are supported"
        );
        for mask in &self.masks {
            mask.validate()?;
        }
        self.detail.validate()?;
        self.super_res.validate()?;
        Ok(())
    }

    /// Returns `None` when canonicalized recipe equals identity (sparse catalog storage).
    pub fn into_non_identity(mut self) -> Result<Option<Self>> {
        self.canonicalize();
        self.validate()?;
        Ok((!self.is_identity()).then_some(self))
    }

    /// Idempotent RFC 7396-style JSON merge patch onto this recipe.
    pub fn merge_patch(&mut self, patch: &Value) -> Result<()> {
        ensure!(
            patch.is_object(),
            "E_INVALID: Edit recipe patch must be a JSON object"
        );
        Self::check_input_keys(patch)?;
        let mut current = serde_json::to_value(&*self)?;
        json_merge_patch(&mut current, patch);
        let mut updated: EditRecipe =
            serde_json::from_value(current).context("E_INVALID: Invalid edit recipe patch")?;
        updated.canonicalize();
        updated.validate()?;
        *self = updated;
        Ok(())
    }

    /// Applies selected top-level sections (`geometry`, `optics`, `wb`, `tone`, `curve`, `color`, `detail`, or `all`).
    pub fn apply_sections(&mut self, source: &EditRecipe, sections: &[String]) -> Result<()> {
        for section in sections {
            match section.as_str() {
                "all" => *self = source.clone(),
                "geometry" => self.geometry = source.geometry.clone(),
                "optics" => self.optics = source.optics.clone(),
                "wb" => self.wb = source.wb.clone(),
                "tone" => self.tone = source.tone.clone(),
                "curve" => self.curve = source.curve.clone(),
                "color" => self.color = source.color.clone(),
                "hsl" => self.hsl = source.hsl.clone(),
                "masks" => self.masks = source.masks.clone(),
                "detail" => self.detail = source.detail.clone(),
                "super_res" => self.super_res = source.super_res.clone(),
                other => bail!("E_INVALID: Unknown edit section {other}"),
            }
        }
        self.canonicalize();
        self.validate()
    }

    /// Resets selected sections back to identity.
    pub fn reset_sections(&mut self, sections: &[String]) -> Result<()> {
        let identity = EditRecipe::default();
        self.apply_sections(&identity, sections)
    }

    /// Extracts only the named sections for presets or selective copy/paste.
    pub fn extract_sections(&self, sections: &[String]) -> Result<EditRecipe> {
        let mut out = EditRecipe::default();
        out.apply_sections(self, sections)?;
        Ok(out)
    }

    /// Deterministic 16-hex-char fingerprint for preview cache keys.
    pub fn stable_hash(&self) -> String {
        let mut clone = self.clone();
        clone.canonicalize();
        let bytes = serde_json::to_vec(&clone).unwrap_or_default();
        let digest = Sha256::digest(bytes);
        hex::encode(&digest[..8])
    }
}

fn json_merge_patch(target: &mut Value, patch: &Value) {
    match patch {
        Value::Object(patch_map) => {
            if !target.is_object() {
                *target = Value::Object(serde_json::Map::new());
            }
            let target_map = target.as_object_mut().expect("object guaranteed above");
            for (key, value) in patch_map {
                if value.is_null() {
                    target_map.remove(key);
                } else {
                    json_merge_patch(target_map.entry(key.clone()).or_insert(Value::Null), value);
                }
            }
        }
        other => {
            *target = other.clone();
        }
    }
}

/// Computes the largest axis-aligned normalized crop rectangle (centered at `crop`'s
/// center, or preserving aspect ratio when possible) whose four rotated corners all
/// stay strictly inside `[0, 1] x [0, 1]` of an image with pixel aspect ratio
/// `image_aspect = width / height` rotated by `angle_deg` (`-45..=45`).
pub fn constrain_rotated_crop(crop: Crop, angle_deg: f64, image_aspect: f64) -> Crop {
    let aspect = image_aspect.clamp(0.05, 20.0);
    let rad_signed = (-angle_deg).to_radians();
    let rad = rad_signed.abs();
    if rad < 1e-6 {
        return crop;
    }
    let cos_s = rad_signed.cos();
    let sin_s = rad_signed.sin();
    let cos_a = rad.cos();
    let sin_a = rad.sin();

    // Work in centered metric coordinates where the full image spans [-aspect/2, aspect/2] x [-0.5, 0.5].
    let max_cx = aspect * 0.5;
    let max_cy = 0.5;
    let cx_crop = (crop.x + crop.width * 0.5 - 0.5) * aspect;
    let cy_crop = crop.y + crop.height * 0.5 - 0.5;
    let half_w = (crop.width * 0.5) * aspect;
    let half_h = crop.height * 0.5;

    let dx = half_w * cos_a + half_h * sin_a;
    let dy = half_w * sin_a + half_h * cos_a;

    // First shrink uniformly if the rotated box exceeds the source frame at center (0, 0).
    let scale = if max_cx >= dx && max_cy >= dy {
        1.0
    } else {
        (max_cx / dx.max(1e-9)).min(max_cy / dy.max(1e-9)).min(1.0)
    };

    let hw = half_w * scale;
    let hh = half_h * scale;
    let lim_src_x = (max_cx - dx * scale).max(0.0);
    let lim_src_y = (max_cy - dy * scale).max(0.0);
    let lim_crop_x = (max_cx - hw).max(0.0);
    let lim_crop_y = (max_cy - hh).max(0.0);

    // Jointly project the crop center into the intersection of TWO origin-containing convex boxes:
    //   1) Source rotated frame box: |R(-angle) * c| <= (lim_src_x, lim_src_y)
    //   2) Normalized crop frame box: |c| <= (lim_crop_x, lim_crop_y)
    // Alternating projection converges rapidly while staying close to the user's dragged center,
    // and a final exact ray-scale toward (0, 0) guarantees zero violation of either constraint.
    let mut cx = cx_crop;
    let mut cy = cy_crop;
    for _ in 0..8 {
        let rcx = (cx * cos_s - cy * sin_s).clamp(-lim_src_x, lim_src_x);
        let rcy = (cx * sin_s + cy * cos_s).clamp(-lim_src_y, lim_src_y);
        cx = (rcx * cos_s + rcy * sin_s).clamp(-lim_crop_x, lim_crop_x);
        cy = (-rcx * sin_s + rcy * cos_s).clamp(-lim_crop_y, lim_crop_y);
    }
    let rcx_f = cx * cos_s - cy * sin_s;
    let rcy_f = cx * sin_s + cy * cos_s;
    let mut t = 1.0_f64;
    if rcx_f.abs() > lim_src_x {
        t = t.min(lim_src_x / rcx_f.abs());
    }
    if rcy_f.abs() > lim_src_y {
        t = t.min(lim_src_y / rcy_f.abs());
    }
    if cx.abs() > lim_crop_x {
        t = t.min(lim_crop_x / cx.abs());
    }
    if cy.abs() > lim_crop_y {
        t = t.min(lim_crop_y / cy.abs());
    }
    cx *= t;
    cy *= t;

    let out_w = ((hw * 2.0) / aspect).clamp(0.005, 1.0);
    let out_h = (hh * 2.0).clamp(0.005, 1.0);
    let out_x = ((cx / aspect) + 0.5 - out_w * 0.5).clamp(0.0, 1.0 - out_w);
    let out_y = (cy + 0.5 - out_h * 0.5).clamp(0.0, 1.0 - out_h);
    Crop {
        x: out_x,
        y: out_y,
        width: out_w,
        height: out_h,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn identity_recipe_validates_and_collapses_to_none() {
        let recipe = EditRecipe::default();
        assert!(recipe.is_identity());
        assert!(!recipe.has_non_crop_edits());
        assert!(recipe.into_non_identity().unwrap().is_none());
    }

    #[test]
    fn merge_patch_updates_and_validates_bounds() {
        let mut recipe = EditRecipe::default();
        recipe
            .merge_patch(&json!({
                "tone": { "exposure": 0.75, "highlights": -40 },
                "wb": { "mode": "custom", "temp": 6200, "tint": 8 },
                "geometry": { "angle": -2.5 }
            }))
            .unwrap();
        assert!(!recipe.is_identity());
        assert!(recipe.has_non_crop_edits());
        assert_eq!(recipe.tone.exposure, 0.75);
        assert_eq!(recipe.tone.highlights, -40.0);
        assert_eq!(recipe.wb.temp, 6200.0);
        assert_eq!(recipe.geometry.angle, -2.5);

        // Out-of-range values must be rejected cleanly.
        assert!(recipe
            .merge_patch(&json!({ "tone": { "exposure": 9.0 } }))
            .is_err());
        assert!(recipe
            .merge_patch(&json!({ "geometry": { "angle": 60.0 } }))
            .is_err());
    }

    #[test]
    fn selective_copy_and_reset_preserve_other_sections() {
        let mut source = EditRecipe::default();
        source.tone.exposure = 1.0;
        source.color.vibrance = 25.0;
        source.geometry.angle = 3.0;
        let mut target = EditRecipe::default();
        target.geometry.crop = Some(Crop {
            x: 0.1,
            y: 0.1,
            width: 0.8,
            height: 0.8,
        });
        target
            .apply_sections(&source, &["tone".into(), "color".into()])
            .unwrap();
        assert_eq!(target.tone.exposure, 1.0);
        assert_eq!(target.color.vibrance, 25.0);
        assert_eq!(target.geometry.angle, 0.0);
        assert!(target.geometry.crop.is_some());

        target.reset_sections(&["tone".into()]).unwrap();
        assert_eq!(target.tone.exposure, 0.0);
        assert_eq!(target.color.vibrance, 25.0);
    }

    #[test]
    fn constrain_rotated_crop_keeps_all_four_corners_inside_image_bounds() {
        let full = Crop {
            x: 0.0,
            y: 0.0,
            width: 1.0,
            height: 1.0,
        };
        for aspect in [1.5_f64, 3.0, 0.5] {
            for angle in [-30.0_f64, -15.0, -5.0, 2.5, 10.0, 20.0, 30.0] {
                for base in [
                    full,
                    Crop {
                        x: 0.80,
                        y: 0.05,
                        width: 0.15,
                        height: 0.85,
                    },
                    Crop {
                        x: 0.45,
                        y: 0.4,
                        width: 0.5,
                        height: 0.5,
                    },
                    Crop {
                        x: 0.02,
                        y: 0.02,
                        width: 0.6,
                        height: 0.6,
                    },
                ] {
                    let constrained = constrain_rotated_crop(base, angle, aspect);
                    constrained.validate().unwrap();
                    let rad = (-angle).to_radians();
                    let cx = (constrained.x + constrained.width * 0.5 - 0.5) * aspect;
                    let cy = constrained.y + constrained.height * 0.5 - 0.5;
                    let hw = constrained.width * 0.5 * aspect;
                    let hh = constrained.height * 0.5;
                    for (sx, sy) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                        let px = cx + sx * hw;
                        let py = cy + sy * hh;
                        let rx = px * rad.cos() - py * rad.sin();
                        let ry = px * rad.sin() + py * rad.cos();
                        assert!(
                            rx.abs() <= aspect * 0.5 + 1e-6 && ry.abs() <= 0.5 + 1e-6,
                            "corner ({rx}, {ry}) escaped bounds at aspect {aspect} angle {angle} for base {base:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn super_res_edit_is_sparse_backward_compatible_and_section_isolated() {
        // Legacy JSON without `super_res` must deserialize cleanly with scale = 1
        let legacy: EditRecipe =
            serde_json::from_str(r#"{"version":1,"tone":{"exposure":0.5}}"#).unwrap();
        assert_eq!(legacy.super_res.scale, 1);
        assert!(legacy.super_res.is_identity());
        assert!(!serde_json::to_string(&legacy)
            .unwrap()
            .contains("super_res"));

        // scale = 2 marks recipe non-identity and pixel-edited
        let mut sr = EditRecipe::default();
        sr.super_res.scale = 2;
        assert!(!sr.is_identity());
        assert!(sr.has_non_crop_edits());
        assert!(sr.has_pixel_edits());
        sr.validate().unwrap();
        assert!(serde_json::to_string(&sr)
            .unwrap()
            .contains(r#""super_res":{"scale":2}"#));

        // Invalid scale fails validation
        let mut bad = EditRecipe::default();
        bad.super_res.scale = 3;
        assert!(bad.validate().is_err());

        // Applying tone/color does NOT overwrite target's super_res; applying super_res works explicitly
        let mut target = EditRecipe::default();
        target
            .apply_sections(&sr, &["tone".into(), "color".into()])
            .unwrap();
        assert_eq!(target.super_res.scale, 1);
        target.apply_sections(&sr, &["super_res".into()]).unwrap();
        assert_eq!(target.super_res.scale, 2);
        target.reset_sections(&["super_res".into()]).unwrap();
        assert_eq!(target.super_res.scale, 1);
    }
}
