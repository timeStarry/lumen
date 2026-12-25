//! Non-destructive Adobe/Lightroom/Capture One compatible `.xmp` sidecar sync.
//!
//! Original image files are strictly read-only. Sidecar updates rewrite only
//! `<stem>.xmp` (or an existing companion `.xmp`) atomically while preserving
//! all third-party Camera Raw (`crs:*`), Dublin Core (`dc:*`), and history tags.

mod local;
mod local_file;
mod local_packet;

use std::path::{Path, PathBuf};

use anyhow::{bail, ensure, Context, Result};
use chrono::{SecondsFormat, Utc};
use quick_xml::{
    events::{BytesEnd, BytesStart, BytesText, Event},
    Reader, Writer,
};

use crate::{Crop, EditRecipe};

/// Maximum `.xmp` packet size Nebulume will parse (2 MiB).
pub const MAX_XMP_BYTES: u64 = 2 * 1024 * 1024;

const NS_XMP: &str = "http://ns.adobe.com/xap/1.0/";
const NS_XMP_DM: &str = "http://ns.adobe.com/xmp/1.0/DynamicMedia/";
const NS_CRS: &str = "http://ns.adobe.com/camera-raw-settings/1.0/";
const NS_DC: &str = "http://purl.org/dc/elements/1.1/";
const NS_LR: &str = "http://ns.adobe.com/lightroom/1.0/";
const NS_NEB: &str = "https://nebulume.app/ns/1.0/";

#[derive(Debug, Clone, PartialEq)]
pub struct SidecarData {
    pub path: PathBuf,
    pub rating: Option<u8>,
    pub flag: Option<String>,
    /// `Some(Some(crop))` when `crs:HasCrop="True"` with axis-aligned bounds,
    /// `Some(None)` when `crs:HasCrop="False"`, `None` when absent or rotated.
    pub crop: Option<Option<Crop>>,
    /// Parsed Lumen or Adobe Camera Raw (`crs:*`) non-destructive edit recipe.
    pub edit: Option<EditRecipe>,
    /// True when the sidecar contains advanced third-party `crs:*` edits (tone curves,
    /// local masks, HSL, retouching) that Lumen preserves read-only.
    pub has_external_advanced: bool,
    pub label: Option<String>,
    /// Normalized catalog color label (`none`, `red`, `yellow`, `green`, `blue`).
    pub color_label: Option<String>,
    /// Canonical hierarchical keyword paths (`"Parent > Child"` or `"Tag"`).
    pub keywords: Vec<String>,
}

pub fn normalize_color_label(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "" | "none" => Some("none"),
        "red" => Some("red"),
        "yellow" => Some("yellow"),
        "green" => Some("green"),
        "blue" => Some("blue"),
        _ => match raw.trim() {
            "无" => Some("none"),
            "红色" | "红" => Some("red"),
            "黄色" | "黄" => Some("yellow"),
            "绿色" | "绿" => Some("green"),
            "蓝色" | "蓝" => Some("blue"),
            _ => None,
        },
    }
}

pub fn xmp_label_value(color_label: &str) -> Option<&'static str> {
    match color_label {
        "red" => Some("Red"),
        "yellow" => Some("Yellow"),
        "green" => Some("Green"),
        "blue" => Some("Blue"),
        _ => None,
    }
}

pub fn normalize_keyword_path(raw: &str) -> Option<String> {
    let parts: Vec<&str> = raw
        .split(['>', '|', '/'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if parts.is_empty() || parts.len() > 8 {
        return None;
    }
    let joined = parts.join(" > ");
    if joined.chars().count() > 160 {
        return None;
    }
    Some(joined)
}

/// Best-effort discovery only. An ambiguous or unsafe candidate is not usable.
/// Reads and writes use the fallible lookup directly so errors never mean "create".
pub fn find_sidecar_for_read(image_path: &Path) -> Option<PathBuf> {
    local::lookup(image_path).ok()?.existing_path()
}

/// Target `.xmp` path for writing: reuse an existing sidecar filename if present, else `<stem>.xmp`.
pub fn sidecar_path_for_write(image_path: &Path) -> Result<PathBuf> {
    Ok(local::lookup(image_path)?.path)
}

/// Candidate `.xmp` sidecar keys for a portable slash-separated `source_key`,
/// ordered to match `find_sidecar_for_read` (`<stem>.xmp`, `<stem>.XMP`, `<filename>.xmp`, `<filename>.XMP`).
pub fn sidecar_candidates_for_key(key: &str) -> Option<Vec<String>> {
    let (dir, filename) = match key.rsplit_once('/') {
        Some((dir, name)) => (Some(dir), name),
        None => (None, key),
    };
    if filename.is_empty() {
        return None;
    }
    let stem = Path::new(filename)
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())?;
    let qualify = |leaf: String| match dir {
        Some(dir) if !dir.is_empty() => format!("{dir}/{leaf}"),
        _ => leaf,
    };
    let mut out = Vec::with_capacity(4);
    for leaf in [
        format!("{stem}.xmp"),
        format!("{stem}.XMP"),
        format!("{filename}.xmp"),
        format!("{filename}.XMP"),
    ] {
        let candidate = qualify(leaf);
        if !out.contains(&candidate) {
            out.push(candidate);
        }
    }
    Some(out)
}

/// Default `.xmp` sidecar key (`<dir>/<stem>.xmp`) when creating a new remote sidecar.
pub fn default_sidecar_key_for_write(key: &str) -> Option<String> {
    sidecar_candidates_for_key(key).and_then(|mut list| list.drain(..).next())
}

/// Parse an `.xmp` sidecar from bounded UTF-8 bytes.
pub fn parse_xmp_bytes(bytes: &[u8]) -> Result<SidecarData> {
    ensure!(
        bytes.len() as u64 <= MAX_XMP_BYTES,
        "E_LIMIT: XMP sidecar exceeds 2 MiB limit"
    );
    let xml = std::str::from_utf8(bytes).context("E_INVALID: XMP sidecar is not valid UTF-8")?;
    parse_xmp_str(xml)
}

/// Parse rating, pick/reject flag, label, and axis-aligned normalized crop from an image's `.xmp`.
pub fn read_sidecar_for_image(image_path: &Path) -> Result<Option<SidecarData>> {
    let target = local::lookup(image_path)?;
    let Some(content) = target.read()? else {
        return Ok(None);
    };
    let mut parsed = parse_xmp_str(&content)?;
    parsed.path = target.path;
    Ok(Some(parsed))
}

pub fn parse_xmp_str(xml: &str) -> Result<SidecarData> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);

    let mut raw_rating: Option<i32> = None;
    let mut neb_flag: Option<String> = None;
    let mut dm_pick: Option<i32> = None;
    let mut label: Option<String> = None;
    let mut has_crop: Option<bool> = None;
    let mut crop_left: Option<f64> = None;
    let mut crop_top: Option<f64> = None;
    let mut crop_right: Option<f64> = None;
    let mut crop_bottom: Option<f64> = None;
    let mut crop_angle: Option<f64> = None;
    let mut dc_subjects: Vec<String> = Vec::new();
    let mut lr_subjects: Vec<String> = Vec::new();
    let mut curve_rgb: Vec<[f64; 2]> = Vec::new();
    let mut curve_red: Vec<[f64; 2]> = Vec::new();
    let mut curve_green: Vec<[f64; 2]> = Vec::new();
    let mut curve_blue: Vec<[f64; 2]> = Vec::new();

    // Camera Raw & Lumen non-destructive edit fields
    let mut neb_edit_recipe: Option<EditRecipe> = None;
    let mut crs_recipe = EditRecipe::default();
    let mut explicit_wb_mode: Option<String> = None;
    let mut saw_wb_temp_or_tint = false;
    let mut saw_crs_edit = false;
    let mut has_external_advanced = false;
    let mut element_external_advanced = false;

    let mut tag_stack: Vec<String> = Vec::new();

    let mut apply_kv = |key: &str, val: &str| {
        let local = local_prop_name(key);
        let v = val.trim();
        if local.0 == "crs" && is_external_advanced_crs_tag(local.1) {
            has_external_advanced = true;
        }
        match local {
            ("xmp" | "", "Rating") => {
                if let Ok(n) = v.parse::<i32>() {
                    raw_rating = Some(n);
                }
            }
            ("neb", "Flag") => {
                if matches!(v, "none" | "pick" | "reject") {
                    neb_flag = Some(v.to_owned());
                }
            }
            ("neb", "EditRecipe") => {
                if let Ok(mut parsed) = serde_json::from_str::<EditRecipe>(v) {
                    parsed.canonicalize();
                    if parsed.validate().is_ok() {
                        neb_edit_recipe = Some(parsed);
                    }
                }
            }
            ("xmpDM", "pick") => {
                if let Ok(n) = v.parse::<i32>() {
                    dm_pick = Some(n);
                }
            }
            ("xmp", "Label") => {
                label = Some(v.to_owned());
            }
            ("crs", "HasCrop") => {
                if v.eq_ignore_ascii_case("true") || v == "1" {
                    has_crop = Some(true);
                } else if v.eq_ignore_ascii_case("false") || v == "0" {
                    has_crop = Some(false);
                }
            }
            ("crs", "CropLeft") => crop_left = v.parse::<f64>().ok(),
            ("crs", "CropTop") => crop_top = v.parse::<f64>().ok(),
            ("crs", "CropRight") => crop_right = v.parse::<f64>().ok(),
            ("crs", "CropBottom") => crop_bottom = v.parse::<f64>().ok(),
            ("crs", "CropAngle") => crop_angle = v.parse::<f64>().ok(),
            ("crs", "WhiteBalance") => {
                let mapped = match v.to_ascii_lowercase().as_str() {
                    "as shot" | "as_shot" => Some("as_shot"),
                    "auto" => Some("auto"),
                    "custom" => Some("custom"),
                    "daylight" => Some("daylight"),
                    "cloudy" => Some("cloudy"),
                    "shade" => Some("shade"),
                    "tungsten" => Some("tungsten"),
                    "fluorescent" => Some("fluorescent"),
                    "flash" => Some("flash"),
                    _ => None,
                };
                if let Some(mode) = mapped {
                    explicit_wb_mode = Some(mode.to_owned());
                    if mode != "as_shot" {
                        saw_crs_edit = true;
                    }
                }
            }
            ("crs", "Temperature") => {
                if let Ok(n) = v.parse::<f64>() {
                    if n.is_finite() {
                        if (1800.0..=25000.0).contains(&n) {
                            crs_recipe.wb.temp = n.clamp(2000.0, 20000.0);
                            saw_wb_temp_or_tint = true;
                            saw_crs_edit = true;
                        } else if (-100.0..=100.0).contains(&n) && n.abs() > 1e-4 {
                            // Lightroom JPEG relative Temperature (-100..+100) maps around 5500K
                            crs_recipe.wb.temp = (5500.0 + n * 35.0).clamp(2000.0, 20000.0);
                            saw_wb_temp_or_tint = true;
                            saw_crs_edit = true;
                        }
                    }
                }
            }
            ("crs", "Tint") => {
                if let Ok(n) = v.parse::<f64>() {
                    if n.is_finite() {
                        crs_recipe.wb.tint = n.clamp(-150.0, 150.0);
                        if n.abs() > 1e-4 {
                            saw_wb_temp_or_tint = true;
                            saw_crs_edit = true;
                        }
                    }
                }
            }
            ("crs", "Exposure2012") => {
                if let Ok(n) = v.parse::<f64>() {
                    if n.is_finite() {
                        crs_recipe.tone.exposure = n.clamp(-5.0, 5.0);
                        if n.abs() > 1e-4 {
                            saw_crs_edit = true;
                        }
                    }
                }
            }
            ("crs", "Contrast2012") => {
                if let Ok(n) = v.parse::<f64>() {
                    if n.is_finite() {
                        crs_recipe.tone.contrast = n.clamp(-100.0, 100.0);
                        if n.abs() > 1e-4 {
                            saw_crs_edit = true;
                        }
                    }
                }
            }
            ("crs", "Highlights2012") => {
                if let Ok(n) = v.parse::<f64>() {
                    if n.is_finite() {
                        crs_recipe.tone.highlights = n.clamp(-100.0, 100.0);
                        if n.abs() > 1e-4 {
                            saw_crs_edit = true;
                        }
                    }
                }
            }
            ("crs", "Shadows2012") => {
                if let Ok(n) = v.parse::<f64>() {
                    if n.is_finite() {
                        crs_recipe.tone.shadows = n.clamp(-100.0, 100.0);
                        if n.abs() > 1e-4 {
                            saw_crs_edit = true;
                        }
                    }
                }
            }
            ("crs", "Whites2012") => {
                if let Ok(n) = v.parse::<f64>() {
                    if n.is_finite() {
                        crs_recipe.tone.whites = n.clamp(-100.0, 100.0);
                        if n.abs() > 1e-4 {
                            saw_crs_edit = true;
                        }
                    }
                }
            }
            ("crs", "Blacks2012") => {
                if let Ok(n) = v.parse::<f64>() {
                    if n.is_finite() {
                        crs_recipe.tone.blacks = n.clamp(-100.0, 100.0);
                        if n.abs() > 1e-4 {
                            saw_crs_edit = true;
                        }
                    }
                }
            }
            ("crs", "Vibrance") => {
                if let Ok(n) = v.parse::<f64>() {
                    if n.is_finite() {
                        crs_recipe.color.vibrance = n.clamp(-100.0, 100.0);
                        if n.abs() > 1e-4 {
                            saw_crs_edit = true;
                        }
                    }
                }
            }
            ("crs", "Saturation") => {
                if let Ok(n) = v.parse::<f64>() {
                    if n.is_finite() {
                        crs_recipe.color.saturation = n.clamp(-100.0, 100.0);
                        if n.abs() > 1e-4 {
                            saw_crs_edit = true;
                        }
                    }
                }
            }
            ("crs", "Dehaze") => {
                if let Ok(n) = v.parse::<f64>() {
                    if n.is_finite() {
                        crs_recipe.presence.dehaze = n.clamp(-100.0, 100.0);
                        if n.abs() > 1e-4 {
                            saw_crs_edit = true;
                        }
                    }
                }
            }
            ("crs", "Clarity2012") => {
                if let Ok(n) = v.parse::<f64>() {
                    if n.is_finite() {
                        crs_recipe.presence.clarity = n.clamp(-100.0, 100.0);
                        if n.abs() > 1e-4 {
                            saw_crs_edit = true;
                        }
                    }
                }
            }
            ("crs", "Texture") => {
                if let Ok(n) = v.parse::<f64>() {
                    if n.is_finite() {
                        crs_recipe.presence.texture = n.clamp(-100.0, 100.0);
                        if n.abs() > 1e-4 {
                            saw_crs_edit = true;
                        }
                    }
                }
            }
            ("crs", "PostCropVignetteAmount") => {
                if let Ok(n) = v.parse::<f64>() {
                    if n.is_finite() {
                        crs_recipe.vignette.amount = n.clamp(-100.0, 100.0);
                        if n.abs() > 1e-4 {
                            saw_crs_edit = true;
                        }
                    }
                }
            }
            ("crs", "PostCropVignetteMidpoint") => {
                if let Ok(n) = v.parse::<f64>() {
                    if n.is_finite() {
                        crs_recipe.vignette.midpoint = n.clamp(0.0, 100.0);
                    }
                }
            }
            ("crs", "PostCropVignetteRoundness") => {
                if let Ok(n) = v.parse::<f64>() {
                    if n.is_finite() {
                        crs_recipe.vignette.roundness = n.clamp(-100.0, 100.0);
                    }
                }
            }
            ("crs", "PostCropVignetteFeather") => {
                if let Ok(n) = v.parse::<f64>() {
                    if n.is_finite() {
                        crs_recipe.vignette.feather = n.clamp(0.0, 100.0);
                    }
                }
            }
            ("crs", "PostCropVignetteHighlightContrast") => {
                if let Ok(n) = v.parse::<f64>() {
                    if n.is_finite() {
                        crs_recipe.vignette.highlight_protect = n.clamp(0.0, 100.0);
                    }
                }
            }
            ("crs", "GrainAmount") => {
                if let Ok(n) = v.parse::<f64>() {
                    if n.is_finite() {
                        crs_recipe.grain.amount = n.clamp(0.0, 100.0);
                        if n > 1e-4 {
                            saw_crs_edit = true;
                        }
                    }
                }
            }
            ("crs", "GrainSize") => {
                if let Ok(n) = v.parse::<f64>() {
                    if n.is_finite() {
                        crs_recipe.grain.size = n.clamp(10.0, 100.0);
                    }
                }
            }
            ("crs", "GrainFrequency") => {
                if let Ok(n) = v.parse::<f64>() {
                    if n.is_finite() {
                        crs_recipe.grain.roughness = n.clamp(0.0, 100.0);
                    }
                }
            }
            ("crs", "ShadowTint") => {
                if let Ok(n) = v.parse::<f64>() {
                    if n.is_finite() {
                        crs_recipe.calibration.shadow_tint = n.clamp(-100.0, 100.0);
                        if n.abs() > 1e-4 {
                            saw_crs_edit = true;
                        }
                    }
                }
            }
            ("crs", "RedHue") => {
                if let Ok(n) = v.parse::<f64>() {
                    if n.is_finite() {
                        crs_recipe.calibration.red.hue = n.clamp(-100.0, 100.0);
                        if n.abs() > 1e-4 {
                            saw_crs_edit = true;
                        }
                    }
                }
            }
            ("crs", "RedSaturation") => {
                if let Ok(n) = v.parse::<f64>() {
                    if n.is_finite() {
                        crs_recipe.calibration.red.sat = n.clamp(-100.0, 100.0);
                        if n.abs() > 1e-4 {
                            saw_crs_edit = true;
                        }
                    }
                }
            }
            ("crs", "GreenHue") => {
                if let Ok(n) = v.parse::<f64>() {
                    if n.is_finite() {
                        crs_recipe.calibration.green.hue = n.clamp(-100.0, 100.0);
                        if n.abs() > 1e-4 {
                            saw_crs_edit = true;
                        }
                    }
                }
            }
            ("crs", "GreenSaturation") => {
                if let Ok(n) = v.parse::<f64>() {
                    if n.is_finite() {
                        crs_recipe.calibration.green.sat = n.clamp(-100.0, 100.0);
                        if n.abs() > 1e-4 {
                            saw_crs_edit = true;
                        }
                    }
                }
            }
            ("crs", "BlueHue") => {
                if let Ok(n) = v.parse::<f64>() {
                    if n.is_finite() {
                        crs_recipe.calibration.blue.hue = n.clamp(-100.0, 100.0);
                        if n.abs() > 1e-4 {
                            saw_crs_edit = true;
                        }
                    }
                }
            }
            ("crs", "BlueSaturation") => {
                if let Ok(n) = v.parse::<f64>() {
                    if n.is_finite() {
                        crs_recipe.calibration.blue.sat = n.clamp(-100.0, 100.0);
                        if n.abs() > 1e-4 {
                            saw_crs_edit = true;
                        }
                    }
                }
            }
            ("crs", "LuminanceSmoothing") => {
                if let Ok(n) = v.parse::<f64>() {
                    if n.is_finite() {
                        crs_recipe.detail.luma = n.clamp(0.0, 100.0);
                        if n > 1e-4 {
                            saw_crs_edit = true;
                        }
                    }
                }
            }
            ("crs", "LuminanceNoiseReductionDetail") => {
                if let Ok(n) = v.parse::<f64>() {
                    if n.is_finite() {
                        crs_recipe.detail.detail = n.clamp(0.0, 100.0);
                    }
                }
            }
            ("crs", "ColorNoiseReduction") => {
                if let Ok(n) = v.parse::<f64>() {
                    if n.is_finite() {
                        crs_recipe.detail.chroma = n.clamp(0.0, 100.0);
                        if n > 1e-4 {
                            saw_crs_edit = true;
                        }
                    }
                }
            }
            ("crs", "ColorNoiseReductionDetail") => {}
            ("crs", "Sharpness") => {
                if let Ok(n) = v.parse::<f64>() {
                    if n.is_finite() {
                        crs_recipe.detail.sharpness = n.clamp(0.0, 100.0);
                        if n > 1e-4 {
                            saw_crs_edit = true;
                        }
                    }
                }
            }
            ("crs", "LensProfileEnable") if v == "1" || v.eq_ignore_ascii_case("true") => {
                crs_recipe.optics.enabled = true;
                saw_crs_edit = true;
            }
            ("crs", "AutoLateralCA") if v == "1" || v.eq_ignore_ascii_case("true") => {
                crs_recipe.optics.tca_enabled = true;
                saw_crs_edit = true;
            }
            ("crs", prop)
                if prop.starts_with("HueAdjustment")
                    || prop.starts_with("SaturationAdjustment")
                    || prop.starts_with("LuminanceAdjustment") =>
            {
                if let Ok(n) = v.parse::<f64>() {
                    if n.is_finite() {
                        let clamped = n.clamp(-100.0, 100.0);
                        let (axis, band) = if let Some(b) = prop.strip_prefix("HueAdjustment") {
                            ('h', b)
                        } else if let Some(b) = prop.strip_prefix("SaturationAdjustment") {
                            ('s', b)
                        } else if let Some(b) = prop.strip_prefix("LuminanceAdjustment") {
                            ('l', b)
                        } else {
                            (' ', "")
                        };
                        let slot = match band {
                            "Red" => Some(&mut crs_recipe.hsl.red),
                            "Orange" => Some(&mut crs_recipe.hsl.orange),
                            "Yellow" => Some(&mut crs_recipe.hsl.yellow),
                            "Green" => Some(&mut crs_recipe.hsl.green),
                            "Aqua" => Some(&mut crs_recipe.hsl.aqua),
                            "Blue" => Some(&mut crs_recipe.hsl.blue),
                            "Purple" => Some(&mut crs_recipe.hsl.purple),
                            "Magenta" => Some(&mut crs_recipe.hsl.magenta),
                            _ => None,
                        };
                        if let Some(ch) = slot {
                            match axis {
                                'h' => ch.h = clamped,
                                's' => ch.s = clamped,
                                'l' => ch.l = clamped,
                                _ => {}
                            }
                            if clamped.abs() > 1e-4 {
                                saw_crs_edit = true;
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    };

    loop {
        match reader.read_event() {
            Ok(Event::Start(ref e)) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).into_owned();
                let (ns, prop) = local_prop_name(&name);
                if ns == "crs" && is_external_advanced_crs_tag(prop) {
                    element_external_advanced = true;
                }
                if is_rdf_description(&name) {
                    for attr in e.attributes().flatten() {
                        let k = String::from_utf8_lossy(attr.key.as_ref());
                        if let Ok(v) = attr.unescape_value() {
                            apply_kv(&k, &v);
                        }
                    }
                }
                tag_stack.push(name);
            }
            Ok(Event::Empty(ref e)) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).into_owned();
                let (ns, prop) = local_prop_name(&name);
                if ns == "crs" && is_external_advanced_crs_tag(prop) {
                    element_external_advanced = true;
                }
                if is_rdf_description(&name) {
                    for attr in e.attributes().flatten() {
                        let k = String::from_utf8_lossy(attr.key.as_ref());
                        if let Ok(v) = attr.unescape_value() {
                            apply_kv(&k, &v);
                        }
                    }
                }
            }
            Ok(Event::Text(ref e)) => {
                if let Some(tag) = tag_stack.last().map(String::as_str) {
                    if let Ok(text) = e.unescape() {
                        if local_prop_name(tag).1 == "li" {
                            if tag_stack.iter().any(|ancestor| {
                                local_prop_name(ancestor) == ("lr", "hierarchicalSubject")
                            }) {
                                if let Some(norm) = normalize_keyword_path(&text) {
                                    lr_subjects.push(norm);
                                }
                            } else if tag_stack
                                .iter()
                                .any(|ancestor| local_prop_name(ancestor) == ("dc", "subject"))
                            {
                                if let Some(norm) = normalize_keyword_path(&text) {
                                    dc_subjects.push(norm);
                                }
                            } else if let Some(pt) = parse_crs_curve_point(&text) {
                                if tag_stack.iter().any(|ancestor| {
                                    local_prop_name(ancestor) == ("crs", "ToneCurvePV2012")
                                }) {
                                    curve_rgb.push(pt);
                                } else if tag_stack.iter().any(|ancestor| {
                                    local_prop_name(ancestor) == ("crs", "ToneCurvePV2012Red")
                                }) {
                                    curve_red.push(pt);
                                } else if tag_stack.iter().any(|ancestor| {
                                    local_prop_name(ancestor) == ("crs", "ToneCurvePV2012Green")
                                }) {
                                    curve_green.push(pt);
                                } else if tag_stack.iter().any(|ancestor| {
                                    local_prop_name(ancestor) == ("crs", "ToneCurvePV2012Blue")
                                }) {
                                    curve_blue.push(pt);
                                }
                            }
                        } else {
                            apply_kv(tag, &text);
                        }
                    }
                }
            }
            Ok(Event::End(_)) => {
                tag_stack.pop();
            }
            Ok(Event::Eof) => break,
            Err(err) => bail!("E_INVALID: Malformed XMP XML: {err}"),
            _ => {}
        }
    }

    let mut rating = None;
    let mut flag = neb_flag;

    if let Some(r) = raw_rating {
        if r < 0 {
            rating = Some(0);
            if flag.is_none() {
                flag = Some("reject".into());
            }
        } else {
            rating = Some(r.clamp(0, 5) as u8);
        }
    }

    if flag.is_none() {
        if let Some(pick) = dm_pick {
            flag = Some(
                if pick > 0 {
                    "pick"
                } else if pick < 0 {
                    "reject"
                } else {
                    "none"
                }
                .into(),
            );
        }
    }

    let color_label = label
        .as_deref()
        .and_then(|raw| normalize_color_label(raw).map(str::to_owned));
    if label.as_deref().is_some_and(|s| s.trim().is_empty()) {
        label = None;
    }

    let mut keywords: Vec<String> = Vec::new();
    for kw in &lr_subjects {
        if !keywords.contains(kw) {
            keywords.push(kw.clone());
        }
    }
    for kw in dc_subjects {
        let covered_by_hierarchy = lr_subjects.iter().any(|hier| {
            hier == &kw
                || hier
                    .split(" > ")
                    .any(|segment| segment.eq_ignore_ascii_case(&kw))
        });
        if !covered_by_hierarchy && !keywords.contains(&kw) {
            keywords.push(kw);
        }
    }

    let parsed_bounds = match (crop_left, crop_top, crop_right, crop_bottom) {
        (Some(l), Some(t), Some(r), Some(b)) => {
            let candidate = Crop {
                x: l,
                y: t,
                width: r - l,
                height: b - t,
            };
            if candidate.validate().is_ok() {
                if (candidate.x).abs() < 1e-6
                    && (candidate.y).abs() < 1e-6
                    && (candidate.width - 1.0).abs() < 1e-6
                    && (candidate.height - 1.0).abs() < 1e-6
                {
                    Some(None)
                } else {
                    Some(Some(candidate))
                }
            } else {
                None
            }
        }
        _ => None,
    };

    let angle_zero = crop_angle.is_none_or(|a| a.is_finite() && a.abs() < 1e-4);
    // Keep legacy `SidecarData::crop` strictly axis-aligned (None when rotated).
    let crop = match has_crop {
        Some(false) => Some(None),
        Some(true) if angle_zero => parsed_bounds,
        _ => None,
    };

    // Build `edit`: prefer lossless `neb:EditRecipe`, else synthesize from `crs:*` tags.
    let edit = if let Some(mut r) = neb_edit_recipe {
        r.canonicalize();
        (!r.is_identity()).then_some(r)
    } else {
        if has_crop == Some(true) {
            if let Some(Some(bounds)) = parsed_bounds {
                crs_recipe.geometry.crop = Some(bounds);
                saw_crs_edit = true;
            }
            if let Some(angle) = crop_angle.filter(|a| a.is_finite() && (-45.0..=45.0).contains(a))
            {
                if angle.abs() >= 1e-4 {
                    crs_recipe.geometry.angle = angle;
                    saw_crs_edit = true;
                }
            }
        }
        if !curve_rgb.is_empty() {
            crs_recipe.curve.rgb = curve_rgb;
            saw_crs_edit = true;
        }
        if !curve_red.is_empty() {
            crs_recipe.curve.red = curve_red;
            saw_crs_edit = true;
        }
        if !curve_green.is_empty() {
            crs_recipe.curve.green = curve_green;
            saw_crs_edit = true;
        }
        if !curve_blue.is_empty() {
            crs_recipe.curve.blue = curve_blue;
            saw_crs_edit = true;
        }
        if let Some(mode) = explicit_wb_mode {
            crs_recipe.wb.mode = mode;
        } else if saw_wb_temp_or_tint {
            crs_recipe.wb.mode = "custom".to_owned();
        }
        if saw_crs_edit {
            crs_recipe.canonicalize();
            if crs_recipe.validate().is_ok() && !crs_recipe.is_identity() {
                Some(crs_recipe)
            } else {
                None
            }
        } else {
            None
        }
    };

    Ok(SidecarData {
        path: PathBuf::new(),
        rating,
        flag,
        crop,
        edit,
        has_external_advanced: has_external_advanced || element_external_advanced,
        label,
        color_label,
        keywords,
    })
}

/// Atomically write or update `<stem>.xmp` next to `image_path` while preserving third-party tags.
/// Returns `Ok(None)` when no sidecar existed and the asset has only default state (`0 / none / uncropped`).
pub fn write_sidecar_for_image(
    image_path: &Path,
    rating: u8,
    flag: &str,
    crop: Option<Crop>,
) -> Result<Option<PathBuf>> {
    write_sidecar_for_image_with_tags(image_path, rating, flag, None, crop, None)
}

/// Validate and serialize updated or newly created `.xmp` bytes from catalog metadata.
/// Returns `Ok(None)` when no sidecar existed and the asset has only default state.
pub fn prepare_sidecar_bytes(
    existing_xml: Option<&str>,
    rating: u8,
    flag: &str,
    color_label: Option<&str>,
    crop: Option<Crop>,
    keywords: Option<&[String]>,
) -> Result<Option<Vec<u8>>> {
    prepare_sidecar_bytes_with_edit(
        existing_xml,
        rating,
        flag,
        color_label,
        crop,
        None,
        keywords,
    )
}

/// Validate and serialize updated or newly created `.xmp` bytes including non-destructive `EditRecipe`.
#[allow(clippy::too_many_arguments)]
pub fn prepare_sidecar_bytes_with_edit(
    existing_xml: Option<&str>,
    rating: u8,
    flag: &str,
    color_label: Option<&str>,
    crop: Option<Crop>,
    edit: Option<&EditRecipe>,
    keywords: Option<&[String]>,
) -> Result<Option<Vec<u8>>> {
    ensure!(rating <= 5, "E_INVALID: Rating must be 0..=5");
    ensure!(
        matches!(flag, "none" | "pick" | "reject"),
        "E_INVALID: Flag must be none, pick or reject"
    );
    let normalized_label = match color_label {
        Some(raw) => Some(
            normalize_color_label(raw)
                .context("E_INVALID: Color label must be none, red, yellow, green or blue")?,
        ),
        None => None,
    };
    if let Some(c) = crop {
        c.validate()?;
    }
    let normalized_edit = match edit {
        Some(e) => {
            let mut cloned = e.clone();
            if cloned.geometry.crop.is_none() {
                cloned.geometry.crop = crop;
            }
            cloned.into_non_identity()?
        }
        None => None,
    };

    let cleaned_keywords: Option<Vec<String>> = keywords.map(|list| {
        let mut out = Vec::new();
        for item in list {
            if let Some(norm) = normalize_keyword_path(item) {
                if !out.contains(&norm) {
                    out.push(norm);
                }
            }
        }
        out
    });

    let is_default_label = normalized_label.is_none_or(|l| l == "none");
    let is_empty_keywords = cleaned_keywords.as_ref().is_none_or(Vec::is_empty);
    if existing_xml.is_none()
        && rating == 0
        && flag == "none"
        && is_default_label
        && crop.is_none()
        && normalized_edit.is_none()
        && is_empty_keywords
    {
        return Ok(None);
    }

    let now = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
    let xml_bytes = if let Some(original_xml) = existing_xml {
        ensure!(
            original_xml.len() as u64 <= MAX_XMP_BYTES,
            "E_LIMIT: Existing XMP sidecar exceeds 2 MiB limit"
        );
        merge_xmp_str_with_edit(
            original_xml,
            rating,
            flag,
            normalized_label,
            crop,
            normalized_edit.as_ref(),
            cleaned_keywords.as_deref(),
            &now,
        )?
    } else {
        fresh_xmp_packet_with_edit(
            rating,
            flag,
            normalized_label,
            crop,
            normalized_edit.as_ref(),
            cleaned_keywords.as_deref(),
            &now,
        )
        .into_bytes()
    };
    Ok(Some(xml_bytes))
}

/// Atomically write or update `<stem>.xmp` including color label (`xmp:Label`) and hierarchical keywords.
pub fn write_sidecar_for_image_with_tags(
    image_path: &Path,
    rating: u8,
    flag: &str,
    color_label: Option<&str>,
    crop: Option<Crop>,
    keywords: Option<&[String]>,
) -> Result<Option<PathBuf>> {
    write_sidecar_for_image_with_edit(image_path, rating, flag, color_label, crop, None, keywords)
}

/// Atomically write or update `<stem>.xmp` including `EditRecipe` (`crs:*` + `neb:EditRecipe`).
#[allow(clippy::too_many_arguments)]
pub fn write_sidecar_for_image_with_edit(
    image_path: &Path,
    rating: u8,
    flag: &str,
    color_label: Option<&str>,
    crop: Option<Crop>,
    edit: Option<&EditRecipe>,
    keywords: Option<&[String]>,
) -> Result<Option<PathBuf>> {
    let target = local::lookup(image_path)?;
    let existing_xml = target.read()?;

    let Some(xml_bytes) = prepare_sidecar_bytes_with_edit(
        existing_xml.as_deref(),
        rating,
        flag,
        color_label,
        crop,
        edit,
        keywords,
    )?
    else {
        return Ok(None);
    };

    target
        .publish(image_path, existing_xml.as_deref(), &xml_bytes)
        .map(Some)
}

pub fn merge_xmp_str(
    original_xml: &str,
    rating: u8,
    flag: &str,
    crop: Option<Crop>,
    metadata_date: &str,
) -> Result<Vec<u8>> {
    merge_xmp_str_with_edit(
        original_xml,
        rating,
        flag,
        None,
        crop,
        None,
        None,
        metadata_date,
    )
}

pub fn merge_xmp_str_with_tags(
    original_xml: &str,
    rating: u8,
    flag: &str,
    color_label: Option<&str>,
    crop: Option<Crop>,
    keywords: Option<&[String]>,
    metadata_date: &str,
) -> Result<Vec<u8>> {
    merge_xmp_str_with_edit(
        original_xml,
        rating,
        flag,
        color_label,
        crop,
        None,
        keywords,
        metadata_date,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn merge_xmp_str_with_edit(
    original_xml: &str,
    rating: u8,
    flag: &str,
    color_label: Option<&str>,
    crop: Option<Crop>,
    edit: Option<&EditRecipe>,
    keywords: Option<&[String]>,
    metadata_date: &str,
) -> Result<Vec<u8>> {
    // Only overwrite Camera Raw basic develop tags when Lumen owns an active edit recipe
    // or when resetting a recipe previously authored by Lumen (`neb:EditRecipe`).
    // Third-party Lightroom edits are left completely untouched during rating/flag/crop-only saves.
    let had_lumen_recipe = original_xml.contains("neb:EditRecipe");
    let manage_edit = edit.is_some() || had_lumen_recipe;
    let effective_crop = edit.and_then(|e| e.geometry.crop).or(crop);
    let preserve_existing_crop =
        effective_crop.is_none() && edit.is_none() && has_non_zero_crop_angle(original_xml);
    let manage_label = color_label.is_some();
    let manage_keywords = keywords.is_some();
    let keyword_list = keywords.unwrap_or(&[]);

    let mut reader = Reader::from_str(original_xml);
    let mut writer = Writer::new(Vec::with_capacity(original_xml.len() + 768));

    let mut patched_description = false;
    let mut skip_depth: usize = 0;
    let mut declared_xmp = original_xml.contains("xmlns:xmp=");
    let mut declared_dm = original_xml.contains("xmlns:xmpDM=");
    let mut declared_crs = original_xml.contains("xmlns:crs=");
    let mut declared_dc = original_xml.contains("xmlns:dc=");
    let mut declared_lr = original_xml.contains("xmlns:lr=");
    let mut declared_neb = original_xml.contains("xmlns:neb=");

    loop {
        let event = reader
            .read_event()
            .map_err(|e| anyhow::anyhow!("E_INVALID: Existing XMP XML is malformed: {e}"))?;
        match event {
            Event::Eof => break,
            Event::Start(ref e) if skip_depth > 0 => {
                skip_depth += 1;
                let _ = e;
            }
            Event::End(_) if skip_depth > 0 => {
                skip_depth -= 1;
            }
            Event::Empty(_) | Event::Text(_) | Event::CData(_) if skip_depth > 0 => {}
            Event::Start(ref e) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).into_owned();
                let managed_curve_elem =
                    manage_edit && is_managed_curve_child_element(&name, edit, had_lumen_recipe);
                if managed_curve_elem
                    || is_managed_child_element(
                        &name,
                        preserve_existing_crop,
                        manage_label,
                        manage_keywords,
                        manage_edit,
                    )
                {
                    skip_depth = 1;
                    continue;
                }
                if !patched_description && is_rdf_description(&name) {
                    let rebuilt = rebuild_description_tag(
                        e,
                        rating,
                        flag,
                        color_label,
                        effective_crop,
                        edit,
                        manage_edit,
                        !keyword_list.is_empty(),
                        metadata_date,
                        preserve_existing_crop,
                        &mut declared_xmp,
                        &mut declared_dm,
                        &mut declared_crs,
                        &mut declared_dc,
                        &mut declared_lr,
                        &mut declared_neb,
                    )?;
                    writer.write_event(Event::Start(rebuilt))?;
                    if !keyword_list.is_empty() {
                        write_keyword_elements(&mut writer, keyword_list)?;
                    }
                    if manage_edit {
                        if let Some(rec) = edit {
                            write_curve_elements(&mut writer, &rec.curve)?;
                        }
                    }
                    patched_description = true;
                } else {
                    writer.write_event(Event::Start(e.clone()))?;
                }
            }
            Event::Empty(ref e) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).into_owned();
                let managed_curve_elem =
                    manage_edit && is_managed_curve_child_element(&name, edit, had_lumen_recipe);
                if managed_curve_elem
                    || is_managed_child_element(
                        &name,
                        preserve_existing_crop,
                        manage_label,
                        manage_keywords,
                        manage_edit,
                    )
                {
                    continue;
                }
                if !patched_description && is_rdf_description(&name) {
                    let rebuilt = rebuild_description_tag(
                        e,
                        rating,
                        flag,
                        color_label,
                        effective_crop,
                        edit,
                        manage_edit,
                        !keyword_list.is_empty(),
                        metadata_date,
                        preserve_existing_crop,
                        &mut declared_xmp,
                        &mut declared_dm,
                        &mut declared_crs,
                        &mut declared_dc,
                        &mut declared_lr,
                        &mut declared_neb,
                    )?;
                    let has_curve = manage_edit && edit.is_some_and(|r| !r.curve.is_identity());
                    if !keyword_list.is_empty() || has_curve {
                        writer.write_event(Event::Start(rebuilt))?;
                        if !keyword_list.is_empty() {
                            write_keyword_elements(&mut writer, keyword_list)?;
                        }
                        if has_curve {
                            if let Some(rec) = edit {
                                write_curve_elements(&mut writer, &rec.curve)?;
                            }
                        }
                        writer.write_event(Event::End(BytesEnd::new(name)))?;
                    } else {
                        writer.write_event(Event::Empty(rebuilt))?;
                    }
                    patched_description = true;
                } else {
                    writer.write_event(Event::Empty(e.clone()))?;
                }
            }
            Event::End(ref e) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).into_owned();
                if !patched_description && name.ends_with("RDF") {
                    let mut desc = BytesStart::new("rdf:Description");
                    desc.push_attribute(("rdf:about", ""));
                    inject_managed_attributes(
                        &mut desc,
                        rating,
                        flag,
                        color_label,
                        effective_crop,
                        edit,
                        manage_edit,
                        !keyword_list.is_empty(),
                        metadata_date,
                        true,
                        &mut declared_xmp,
                        &mut declared_dm,
                        &mut declared_crs,
                        &mut declared_dc,
                        &mut declared_lr,
                        &mut declared_neb,
                    );
                    let has_curve = manage_edit && edit.is_some_and(|r| !r.curve.is_identity());
                    if !keyword_list.is_empty() || has_curve {
                        writer.write_event(Event::Start(desc))?;
                        if !keyword_list.is_empty() {
                            write_keyword_elements(&mut writer, keyword_list)?;
                        }
                        if has_curve {
                            if let Some(rec) = edit {
                                write_curve_elements(&mut writer, &rec.curve)?;
                            }
                        }
                        writer.write_event(Event::End(BytesEnd::new("rdf:Description")))?;
                    } else {
                        writer.write_event(Event::Empty(desc))?;
                    }
                    patched_description = true;
                }
                writer.write_event(Event::End(BytesEnd::new(name)))?;
            }
            other => {
                writer.write_event(other)?;
            }
        }
    }

    if !patched_description {
        return Ok(fresh_xmp_packet_with_edit(
            rating,
            flag,
            color_label,
            effective_crop,
            edit,
            keywords,
            metadata_date,
        )
        .into_bytes());
    }
    Ok(writer.into_inner())
}

fn write_keyword_elements(writer: &mut Writer<Vec<u8>>, keywords: &[String]) -> Result<()> {
    let mut flat_subjects: Vec<String> = Vec::new();
    let mut hier_subjects: Vec<String> = Vec::new();
    for kw in keywords {
        let parts: Vec<&str> = kw
            .split(" > ")
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        if parts.is_empty() {
            continue;
        }
        for part in &parts {
            if !flat_subjects.iter().any(|existing| existing == part) {
                flat_subjects.push((*part).to_owned());
            }
        }
        let pipe = parts.join("|");
        if !hier_subjects.contains(&pipe) {
            hier_subjects.push(pipe);
        }
    }
    if !flat_subjects.is_empty() {
        writer.write_event(Event::Start(BytesStart::new("dc:subject")))?;
        writer.write_event(Event::Start(BytesStart::new("rdf:Bag")))?;
        for item in &flat_subjects {
            writer.write_event(Event::Start(BytesStart::new("rdf:li")))?;
            writer.write_event(Event::Text(BytesText::new(item)))?;
            writer.write_event(Event::End(BytesEnd::new("rdf:li")))?;
        }
        writer.write_event(Event::End(BytesEnd::new("rdf:Bag")))?;
        writer.write_event(Event::End(BytesEnd::new("dc:subject")))?;
    }
    if !hier_subjects.is_empty() {
        writer.write_event(Event::Start(BytesStart::new("lr:hierarchicalSubject")))?;
        writer.write_event(Event::Start(BytesStart::new("rdf:Bag")))?;
        for item in &hier_subjects {
            writer.write_event(Event::Start(BytesStart::new("rdf:li")))?;
            writer.write_event(Event::Text(BytesText::new(item)))?;
            writer.write_event(Event::End(BytesEnd::new("rdf:li")))?;
        }
        writer.write_event(Event::End(BytesEnd::new("rdf:Bag")))?;
        writer.write_event(Event::End(BytesEnd::new("lr:hierarchicalSubject")))?;
    }
    Ok(())
}

fn parse_crs_curve_point(raw: &str) -> Option<[f64; 2]> {
    let mut parts = raw.split(',');
    let x = parts.next()?.trim().parse::<f64>().ok()?;
    let y = parts.next()?.trim().parse::<f64>().ok()?;
    if parts.next().is_some() || !x.is_finite() || !y.is_finite() {
        return None;
    }
    Some([(x / 255.0).clamp(0.0, 1.0), (y / 255.0).clamp(0.0, 1.0)])
}

fn is_managed_curve_child_element(
    name: &str,
    edit: Option<&EditRecipe>,
    had_lumen_recipe: bool,
) -> bool {
    let is_curve_tag = matches!(
        local_prop_name(name),
        (
            "crs",
            "ToneCurvePV2012"
                | "ToneCurvePV2012Red"
                | "ToneCurvePV2012Green"
                | "ToneCurvePV2012Blue"
        )
    );
    if !is_curve_tag {
        return false;
    }
    // When Lumen previously authored the recipe (`neb:EditRecipe`), resetting a channel
    // or the entire recipe must also strip the stale Lumen-written `crs:ToneCurvePV2012*` tags.
    if had_lumen_recipe {
        return true;
    }
    let Some(rec) = edit else {
        return false;
    };
    match local_prop_name(name) {
        ("crs", "ToneCurvePV2012") => !rec.curve.rgb.is_empty(),
        ("crs", "ToneCurvePV2012Red") => !rec.curve.red.is_empty(),
        ("crs", "ToneCurvePV2012Green") => !rec.curve.green.is_empty(),
        ("crs", "ToneCurvePV2012Blue") => !rec.curve.blue.is_empty(),
        _ => false,
    }
}

fn write_curve_elements(
    writer: &mut Writer<Vec<u8>>,
    curve: &crate::edit::CurveEdit,
) -> Result<()> {
    let channels: [(&str, &[[f64; 2]]); 4] = [
        ("crs:ToneCurvePV2012", &curve.rgb),
        ("crs:ToneCurvePV2012Red", &curve.red),
        ("crs:ToneCurvePV2012Green", &curve.green),
        ("crs:ToneCurvePV2012Blue", &curve.blue),
    ];
    for (tag, pts) in channels {
        if pts.len() < 2 {
            continue;
        }
        writer.write_event(Event::Start(BytesStart::new(tag)))?;
        writer.write_event(Event::Start(BytesStart::new("rdf:Seq")))?;
        for pt in pts {
            let x = (pt[0].clamp(0.0, 1.0) * 255.0).round() as u8;
            let y = (pt[1].clamp(0.0, 1.0) * 255.0).round() as u8;
            let text = format!("{x}, {y}");
            writer.write_event(Event::Start(BytesStart::new("rdf:li")))?;
            writer.write_event(Event::Text(BytesText::new(&text)))?;
            writer.write_event(Event::End(BytesEnd::new("rdf:li")))?;
        }
        writer.write_event(Event::End(BytesEnd::new("rdf:Seq")))?;
        writer.write_event(Event::End(BytesEnd::new(tag)))?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn rebuild_description_tag(
    original: &BytesStart<'_>,
    rating: u8,
    flag: &str,
    color_label: Option<&str>,
    crop: Option<Crop>,
    edit: Option<&EditRecipe>,
    manage_edit: bool,
    need_keyword_ns: bool,
    metadata_date: &str,
    preserve_existing_crop: bool,
    declared_xmp: &mut bool,
    declared_dm: &mut bool,
    declared_crs: &mut bool,
    declared_dc: &mut bool,
    declared_lr: &mut bool,
    declared_neb: &mut bool,
) -> Result<BytesStart<'static>> {
    let tag_name = String::from_utf8_lossy(original.name().as_ref()).into_owned();
    let mut rebuilt = BytesStart::new(tag_name);
    let mut had_has_crop = false;
    let manage_label = color_label.is_some();

    for attr in original.attributes() {
        let attr = attr.context("E_INVALID: Malformed XMP attribute")?;
        let key = String::from_utf8_lossy(attr.key.as_ref());
        if key == "crs:HasCrop" {
            had_has_crop = true;
        }
        if is_managed_attr(&key, preserve_existing_crop, manage_label, manage_edit) {
            continue;
        }
        let val = attr
            .unescape_value()
            .context("E_INVALID: Malformed XMP attribute value")?;
        rebuilt.push_attribute((key.as_ref(), val.as_ref()));
    }

    let has_angle = edit.is_some_and(|e| e.geometry.angle.abs() >= 1e-4);
    inject_managed_attributes(
        &mut rebuilt,
        rating,
        flag,
        color_label,
        crop,
        edit,
        manage_edit,
        need_keyword_ns,
        metadata_date,
        !preserve_existing_crop && (crop.is_some() || has_angle || had_has_crop),
        declared_xmp,
        declared_dm,
        declared_crs,
        declared_dc,
        declared_lr,
        declared_neb,
    );
    Ok(rebuilt)
}

#[allow(clippy::too_many_arguments)]
fn inject_managed_attributes(
    tag: &mut BytesStart<'_>,
    rating: u8,
    flag: &str,
    color_label: Option<&str>,
    crop: Option<Crop>,
    edit: Option<&EditRecipe>,
    manage_edit: bool,
    need_keyword_ns: bool,
    metadata_date: &str,
    write_crop_attrs: bool,
    declared_xmp: &mut bool,
    declared_dm: &mut bool,
    declared_crs: &mut bool,
    declared_dc: &mut bool,
    declared_lr: &mut bool,
    declared_neb: &mut bool,
) {
    let need_crs = write_crop_attrs || edit.is_some();
    if !*declared_xmp {
        tag.push_attribute(("xmlns:xmp", NS_XMP));
        *declared_xmp = true;
    }
    if !*declared_dm {
        tag.push_attribute(("xmlns:xmpDM", NS_XMP_DM));
        *declared_dm = true;
    }
    if need_crs && !*declared_crs {
        tag.push_attribute(("xmlns:crs", NS_CRS));
        *declared_crs = true;
    }
    if need_keyword_ns && !*declared_dc {
        tag.push_attribute(("xmlns:dc", NS_DC));
        *declared_dc = true;
    }
    if need_keyword_ns && !*declared_lr {
        tag.push_attribute(("xmlns:lr", NS_LR));
        *declared_lr = true;
    }
    if !*declared_neb {
        tag.push_attribute(("xmlns:neb", NS_NEB));
        *declared_neb = true;
    }

    // Adobe Bridge / ACR / Photo Mechanic convention: unrated reject uses xmp:Rating="-1";
    // rated photos keep 1..5 while xmpDM:pick and neb:Flag carry exact pick/reject state.
    let xmp_rating = if flag == "reject" && rating == 0 {
        "-1".to_owned()
    } else {
        rating.to_string()
    };
    let dm_pick = match flag {
        "pick" => "1",
        "reject" => "-1",
        _ => "0",
    };

    tag.push_attribute(("xmp:Rating", xmp_rating.as_str()));
    tag.push_attribute(("xmp:MetadataDate", metadata_date));
    tag.push_attribute(("xmpDM:pick", dm_pick));
    tag.push_attribute(("neb:Flag", flag));
    if let Some(label_val) = color_label.and_then(xmp_label_value) {
        tag.push_attribute(("xmp:Label", label_val));
    }

    let angle = edit.map(|e| e.geometry.angle).unwrap_or(0.0);
    if write_crop_attrs {
        if crop.is_some() || angle.abs() >= 1e-4 {
            let c = crop.unwrap_or(Crop {
                x: 0.0,
                y: 0.0,
                width: 1.0,
                height: 1.0,
            });
            let left = format!("{:.6}", c.x);
            let top = format!("{:.6}", c.y);
            let right = format!("{:.6}", (c.x + c.width).min(1.0));
            let bottom = format!("{:.6}", (c.y + c.height).min(1.0));
            let angle_str = if angle.abs() < 1e-4 {
                "0".to_owned()
            } else {
                format!("{angle:.3}")
            };
            tag.push_attribute(("crs:HasCrop", "True"));
            tag.push_attribute(("crs:CropLeft", left.as_str()));
            tag.push_attribute(("crs:CropTop", top.as_str()));
            tag.push_attribute(("crs:CropRight", right.as_str()));
            tag.push_attribute(("crs:CropBottom", bottom.as_str()));
            tag.push_attribute(("crs:CropAngle", angle_str.as_str()));
        } else {
            tag.push_attribute(("crs:HasCrop", "False"));
        }
    }

    if manage_edit {
        if let Some(recipe) = edit {
            tag.push_attribute(("crs:HasSettings", "True"));
            if !recipe.wb.is_identity() {
                let wb_label = match recipe.wb.mode.as_str() {
                    "auto" => "Auto",
                    "daylight" => "Daylight",
                    "cloudy" => "Cloudy",
                    "shade" => "Shade",
                    "tungsten" => "Tungsten",
                    "fluorescent" => "Fluorescent",
                    "flash" => "Flash",
                    "custom" => "Custom",
                    _ => "As Shot",
                };
                tag.push_attribute(("crs:WhiteBalance", wb_label));
                let temp = format!("{}", recipe.wb.temp.round() as i64);
                let tint = format_signed_int(recipe.wb.tint.round() as i64);
                tag.push_attribute(("crs:Temperature", temp.as_str()));
                tag.push_attribute(("crs:Tint", tint.as_str()));
            }
            if recipe.tone.exposure.abs() >= 1e-4 {
                let s = format!("{:+.2}", recipe.tone.exposure);
                tag.push_attribute(("crs:Exposure2012", s.as_str()));
            }
            if recipe.tone.contrast.abs() >= 1e-4 {
                let s = format_signed_int(recipe.tone.contrast.round() as i64);
                tag.push_attribute(("crs:Contrast2012", s.as_str()));
            }
            if recipe.tone.highlights.abs() >= 1e-4 {
                let s = format_signed_int(recipe.tone.highlights.round() as i64);
                tag.push_attribute(("crs:Highlights2012", s.as_str()));
            }
            if recipe.tone.shadows.abs() >= 1e-4 {
                let s = format_signed_int(recipe.tone.shadows.round() as i64);
                tag.push_attribute(("crs:Shadows2012", s.as_str()));
            }
            if recipe.tone.whites.abs() >= 1e-4 {
                let s = format_signed_int(recipe.tone.whites.round() as i64);
                tag.push_attribute(("crs:Whites2012", s.as_str()));
            }
            if recipe.tone.blacks.abs() >= 1e-4 {
                let s = format_signed_int(recipe.tone.blacks.round() as i64);
                tag.push_attribute(("crs:Blacks2012", s.as_str()));
            }
            if recipe.color.vibrance.abs() >= 1e-4 {
                let s = format_signed_int(recipe.color.vibrance.round() as i64);
                tag.push_attribute(("crs:Vibrance", s.as_str()));
            }
            if recipe.color.saturation.abs() >= 1e-4 {
                let s = format_signed_int(recipe.color.saturation.round() as i64);
                tag.push_attribute(("crs:Saturation", s.as_str()));
            }
            if recipe.presence.dehaze.abs() >= 1e-4 {
                let s = format_signed_int(recipe.presence.dehaze.round() as i64);
                tag.push_attribute(("crs:Dehaze", s.as_str()));
            }
            if recipe.presence.clarity.abs() >= 1e-4 {
                let s = format_signed_int(recipe.presence.clarity.round() as i64);
                tag.push_attribute(("crs:Clarity2012", s.as_str()));
            }
            if recipe.presence.texture.abs() >= 1e-4 {
                let s = format_signed_int(recipe.presence.texture.round() as i64);
                tag.push_attribute(("crs:Texture", s.as_str()));
            }
            if recipe.vignette.is_render_active() {
                let amt = format_signed_int(recipe.vignette.amount.round() as i64);
                let mid = format!("{}", recipe.vignette.midpoint.round() as i64);
                let rnd = format_signed_int(recipe.vignette.roundness.round() as i64);
                let fth = format!("{}", recipe.vignette.feather.round() as i64);
                let hp = format!("{}", recipe.vignette.highlight_protect.round() as i64);
                tag.push_attribute(("crs:PostCropVignetteAmount", amt.as_str()));
                tag.push_attribute(("crs:PostCropVignetteMidpoint", mid.as_str()));
                tag.push_attribute(("crs:PostCropVignetteRoundness", rnd.as_str()));
                tag.push_attribute(("crs:PostCropVignetteFeather", fth.as_str()));
                tag.push_attribute(("crs:PostCropVignetteHighlightContrast", hp.as_str()));
            }
            if recipe.grain.is_render_active() {
                let amt = format!("{}", recipe.grain.amount.round() as i64);
                let sz = format!("{}", recipe.grain.size.round() as i64);
                let frq = format!("{}", recipe.grain.roughness.round() as i64);
                tag.push_attribute(("crs:GrainAmount", amt.as_str()));
                tag.push_attribute(("crs:GrainSize", sz.as_str()));
                tag.push_attribute(("crs:GrainFrequency", frq.as_str()));
            }
            if !recipe.calibration.is_identity() {
                for (k, val) in [
                    ("crs:ShadowTint", recipe.calibration.shadow_tint),
                    ("crs:RedHue", recipe.calibration.red.hue),
                    ("crs:RedSaturation", recipe.calibration.red.sat),
                    ("crs:GreenHue", recipe.calibration.green.hue),
                    ("crs:GreenSaturation", recipe.calibration.green.sat),
                    ("crs:BlueHue", recipe.calibration.blue.hue),
                    ("crs:BlueSaturation", recipe.calibration.blue.sat),
                ] {
                    if val.abs() >= 1e-4 {
                        let s = format_signed_int(val.round() as i64);
                        tag.push_attribute((k, s.as_str()));
                    }
                }
            }
            if !recipe.hsl.is_identity() {
                let bands = [
                    ("Red", &recipe.hsl.red),
                    ("Orange", &recipe.hsl.orange),
                    ("Yellow", &recipe.hsl.yellow),
                    ("Green", &recipe.hsl.green),
                    ("Aqua", &recipe.hsl.aqua),
                    ("Blue", &recipe.hsl.blue),
                    ("Purple", &recipe.hsl.purple),
                    ("Magenta", &recipe.hsl.magenta),
                ];
                for (name, ch) in bands {
                    if ch.h.abs() >= 1e-4 {
                        let k = format!("crs:HueAdjustment{name}");
                        let v = format_signed_int(ch.h.round() as i64);
                        tag.push_attribute((k.as_str(), v.as_str()));
                    }
                    if ch.s.abs() >= 1e-4 {
                        let k = format!("crs:SaturationAdjustment{name}");
                        let v = format_signed_int(ch.s.round() as i64);
                        tag.push_attribute((k.as_str(), v.as_str()));
                    }
                    if ch.l.abs() >= 1e-4 {
                        let k = format!("crs:LuminanceAdjustment{name}");
                        let v = format_signed_int(ch.l.round() as i64);
                        tag.push_attribute((k.as_str(), v.as_str()));
                    }
                }
            }
            if recipe.detail.luma >= 1e-4 {
                let s = format!("{}", recipe.detail.luma.round() as i64);
                let d = format!("{}", recipe.detail.detail.round() as i64);
                tag.push_attribute(("crs:LuminanceSmoothing", s.as_str()));
                tag.push_attribute(("crs:LuminanceNoiseReductionDetail", d.as_str()));
            }
            if recipe.detail.chroma >= 1e-4 {
                let s = format!("{}", recipe.detail.chroma.round() as i64);
                tag.push_attribute(("crs:ColorNoiseReduction", s.as_str()));
                tag.push_attribute(("crs:ColorNoiseReductionDetail", "50"));
            }
            if recipe.detail.sharpness >= 1e-4 {
                let s = format!("{}", recipe.detail.sharpness.round() as i64);
                tag.push_attribute(("crs:Sharpness", s.as_str()));
            }
            if recipe.optics.enabled {
                tag.push_attribute(("crs:LensProfileEnable", "1"));
            }
            if recipe.optics.tca_enabled {
                tag.push_attribute(("crs:AutoLateralCA", "1"));
            }
            if let Ok(encoded) = serde_json::to_string(recipe) {
                tag.push_attribute(("neb:EditRecipe", encoded.as_str()));
            }
        }
    }
}

fn format_signed_int(v: i64) -> String {
    if v > 0 {
        format!("+{v}")
    } else {
        v.to_string()
    }
}

#[cfg(test)]
fn fresh_xmp_packet_with_tags(
    rating: u8,
    flag: &str,
    color_label: Option<&str>,
    crop: Option<Crop>,
    keywords: Option<&[String]>,
    metadata_date: &str,
) -> String {
    fresh_xmp_packet_with_edit(
        rating,
        flag,
        color_label,
        crop,
        None,
        keywords,
        metadata_date,
    )
}

fn fresh_xmp_packet_with_edit(
    rating: u8,
    flag: &str,
    color_label: Option<&str>,
    crop: Option<Crop>,
    edit: Option<&EditRecipe>,
    keywords: Option<&[String]>,
    metadata_date: &str,
) -> String {
    let base = "<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n\
<x:xmpmeta xmlns:x=\"adobe:ns:meta/\" x:xmptk=\"Lumen\">\n\
 <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n\
  <rdf:Description rdf:about=\"\"/>\n\
 </rdf:RDF>\n\
</x:xmpmeta>\n\
<?xpacket end=\"w\"?>\n";
    merge_xmp_str_with_edit(
        base,
        rating,
        flag,
        color_label,
        crop,
        edit,
        keywords,
        metadata_date,
    )
    .ok()
    .and_then(|bytes| String::from_utf8(bytes).ok())
    .unwrap_or_else(|| base.to_owned())
}

fn has_non_zero_crop_angle(xml: &str) -> bool {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);
    let mut in_angle = false;
    loop {
        match reader.read_event() {
            Ok(Event::Start(ref e)) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).into_owned();
                if is_rdf_description(&name) {
                    for attr in e.attributes().flatten() {
                        if attr.key.as_ref() == b"crs:CropAngle" {
                            if let Ok(v) = attr.unescape_value() {
                                if v.trim().parse::<f64>().is_ok_and(|a| a.abs() >= 1e-4) {
                                    return true;
                                }
                            }
                        }
                    }
                }
                in_angle = local_prop_name(&name) == ("crs", "CropAngle");
            }
            Ok(Event::Empty(ref e)) => {
                let name = String::from_utf8_lossy(e.name().as_ref()).into_owned();
                if is_rdf_description(&name) {
                    for attr in e.attributes().flatten() {
                        if attr.key.as_ref() == b"crs:CropAngle" {
                            if let Ok(v) = attr.unescape_value() {
                                if v.trim().parse::<f64>().is_ok_and(|a| a.abs() >= 1e-4) {
                                    return true;
                                }
                            }
                        }
                    }
                }
            }
            Ok(Event::Text(ref e)) if in_angle => {
                if let Ok(t) = e.unescape() {
                    if t.trim().parse::<f64>().is_ok_and(|a| a.abs() >= 1e-4) {
                        return true;
                    }
                }
            }
            Ok(Event::End(_)) => in_angle = false,
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    false
}

fn is_rdf_description(name: &str) -> bool {
    name == "rdf:Description" || name.ends_with(":Description")
}

fn local_prop_name(name: &str) -> (&str, &str) {
    match name.split_once(':') {
        Some((ns, prop)) => (ns, prop),
        None => ("", name),
    }
}

fn is_external_advanced_crs_tag(prop: &str) -> bool {
    matches!(
        prop,
        "ToneCurvePV2012"
            | "ToneCurvePV2012Red"
            | "ToneCurvePV2012Green"
            | "ToneCurvePV2012Blue"
            | "MaskGroupBasedCorrections"
            | "RetouchAreas"
            | "PaintBasedCorrections"
            | "CircularGradientBasedCorrections"
            | "GradientBasedCorrections"
            | "Look"
    ) || prop.starts_with("SplitToning")
        || prop.starts_with("ColorGrade")
}

fn is_managed_attr(
    key: &str,
    preserve_existing_crop: bool,
    manage_label: bool,
    manage_edit: bool,
) -> bool {
    if matches!(
        key,
        "xmp:Rating" | "xmp:MetadataDate" | "xmpDM:pick" | "neb:Flag"
    ) {
        return true;
    }
    if manage_label && key == "xmp:Label" {
        return true;
    }
    if !preserve_existing_crop
        && matches!(
            key,
            "crs:HasCrop"
                | "crs:CropLeft"
                | "crs:CropTop"
                | "crs:CropRight"
                | "crs:CropBottom"
                | "crs:CropAngle"
        )
    {
        return true;
    }
    if manage_edit
        && (matches!(
            key,
            "neb:EditRecipe"
                | "crs:HasSettings"
                | "crs:WhiteBalance"
                | "crs:Temperature"
                | "crs:Tint"
                | "crs:Exposure2012"
                | "crs:Contrast2012"
                | "crs:Highlights2012"
                | "crs:Shadows2012"
                | "crs:Whites2012"
                | "crs:Blacks2012"
                | "crs:Vibrance"
                | "crs:Saturation"
                | "crs:Dehaze"
                | "crs:Clarity2012"
                | "crs:Texture"
                | "crs:PostCropVignetteAmount"
                | "crs:PostCropVignetteMidpoint"
                | "crs:PostCropVignetteRoundness"
                | "crs:PostCropVignetteFeather"
                | "crs:PostCropVignetteHighlightContrast"
                | "crs:GrainAmount"
                | "crs:GrainSize"
                | "crs:GrainFrequency"
                | "crs:ShadowTint"
                | "crs:RedHue"
                | "crs:RedSaturation"
                | "crs:GreenHue"
                | "crs:GreenSaturation"
                | "crs:BlueHue"
                | "crs:BlueSaturation"
                | "crs:LuminanceSmoothing"
                | "crs:LuminanceNoiseReductionDetail"
                | "crs:ColorNoiseReduction"
                | "crs:ColorNoiseReductionDetail"
                | "crs:Sharpness"
                | "crs:LensProfileEnable"
                | "crs:AutoLateralCA"
        ) || key.starts_with("crs:HueAdjustment")
            || key.starts_with("crs:SaturationAdjustment")
            || key.starts_with("crs:LuminanceAdjustment"))
    {
        return true;
    }
    false
}

fn is_managed_child_element(
    name: &str,
    preserve_existing_crop: bool,
    manage_label: bool,
    manage_keywords: bool,
    manage_edit: bool,
) -> bool {
    if is_managed_attr(name, preserve_existing_crop, manage_label, manage_edit) {
        return true;
    }
    if manage_keywords
        && matches!(
            local_prop_name(name),
            ("dc", "subject") | ("lr", "hierarchicalSubject")
        )
    {
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_camera_raw_and_dc_subject_tags_losslessly() {
        let lr_xmp = r#"<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/" x:xmptk="Adobe XMP Core 7.0-c000">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:xmp="http://ns.adobe.com/xap/1.0/"
    xmlns:dc="http://purl.org/dc/elements/1.1/"
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
    xmp:Rating="2"
    crs:Version="16.5"
    crs:Exposure2012="+0.85"
    crs:Contrast2012="+18"
    crs:Highlights2012="-45">
   <dc:subject>
    <rdf:Bag>
     <rdf:li>Kyoto</rdf:li>
     <rdf:li>Editorial</rdf:li>
    </rdf:Bag>
   </dc:subject>
   <crs:ToneCurvePV2012>
    <rdf:Seq>
     <rdf:li>0, 0</rdf:li>
     <rdf:li>255, 255</rdf:li>
    </rdf:Seq>
   </crs:ToneCurvePV2012>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>
<?xpacket end="w"?>"#;

        let crop = Crop {
            x: 0.1,
            y: 0.2,
            width: 0.6,
            height: 0.5,
        };
        let merged = String::from_utf8(
            merge_xmp_str(lr_xmp, 5, "pick", Some(crop), "2026-11-12T14:00:00Z").unwrap(),
        )
        .unwrap();

        assert!(merged.contains(r#"crs:Exposure2012="+0.85""#));
        assert!(merged.contains(r#"crs:Contrast2012="+18""#));
        assert!(merged.contains(r#"crs:Highlights2012="-45""#));
        assert!(merged.contains("<rdf:li>Kyoto</rdf:li>"));
        assert!(merged.contains("<crs:ToneCurvePV2012>"));

        let parsed = parse_xmp_str(&merged).unwrap();
        assert_eq!(parsed.rating, Some(5));
        assert_eq!(parsed.flag.as_deref(), Some("pick"));
        assert_eq!(parsed.keywords, vec!["Kyoto", "Editorial"]);
        let read_crop = parsed.crop.unwrap().unwrap();
        assert!((read_crop.x - 0.1).abs() < 1e-5);
        assert!((read_crop.y - 0.2).abs() < 1e-5);
        assert!((read_crop.width - 0.6).abs() < 1e-5);
        assert!((read_crop.height - 0.5).abs() < 1e-5);
    }

    #[test]
    fn roundtrips_color_label_and_hierarchical_keywords_with_adobe_conventions() {
        let keywords = vec!["人像 > 客片".to_owned(), "街拍".to_owned()];
        let packet = fresh_xmp_packet_with_tags(
            4,
            "pick",
            Some("green"),
            None,
            Some(&keywords),
            "2026-11-13T09:00:00Z",
        );
        assert!(packet.contains(r#"xmp:Label="Green""#));
        assert!(packet.contains("<lr:hierarchicalSubject>"));
        assert!(packet.contains("<rdf:li>人像|客片</rdf:li>"));
        assert!(packet.contains("<dc:subject>"));
        assert!(packet.contains("<rdf:li>人像</rdf:li>"));
        assert!(packet.contains("<rdf:li>客片</rdf:li>"));

        let parsed = parse_xmp_str(&packet).unwrap();
        assert_eq!(parsed.color_label.as_deref(), Some("green"));
        assert_eq!(parsed.keywords, vec!["人像 > 客片", "街拍"]);

        // Clearing color_label to "none" removes xmp:Label while preserving keywords
        let cleared = String::from_utf8(
            merge_xmp_str_with_tags(
                &packet,
                4,
                "pick",
                Some("none"),
                None,
                None,
                "2026-11-13T09:05:00Z",
            )
            .unwrap(),
        )
        .unwrap();
        assert!(!cleared.contains("xmp:Label="));
        let reparsed = parse_xmp_str(&cleared).unwrap();
        assert_eq!(reparsed.color_label, None);
        assert_eq!(reparsed.keywords, vec!["人像 > 客片", "街拍"]);
    }

    #[test]
    fn negative_one_rating_maps_to_reject_and_preserves_rotated_crop_when_uncropped() {
        let rotated_xmp = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:xmp="http://ns.adobe.com/xap/1.0/"
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
    xmp:Rating="-1"
    crs:HasCrop="True"
    crs:CropLeft="0.1"
    crs:CropTop="0.1"
    crs:CropRight="0.9"
    crs:CropBottom="0.9"
    crs:CropAngle="4.25"/>
 </rdf:RDF>
</x:xmpmeta>"#;

        let parsed = parse_xmp_str(rotated_xmp).unwrap();
        assert_eq!(parsed.rating, Some(0));
        assert_eq!(parsed.flag.as_deref(), Some("reject"));
        // Rotated crop is not flattened into axis-aligned crop.
        assert_eq!(parsed.crop, None);

        // Updating rating while Nebulume crop is None keeps the rotated CRS crop intact!
        let merged = String::from_utf8(
            merge_xmp_str(rotated_xmp, 4, "pick", None, "2026-11-12T15:00:00Z").unwrap(),
        )
        .unwrap();
        assert!(merged.contains(r#"crs:CropAngle="4.25""#));
        assert!(merged.contains(r#"crs:CropLeft="0.1""#));
        assert!(merged.contains(r#"xmp:Rating="4""#));
    }

    #[test]
    fn roundtrips_edit_recipe_to_crs_and_preserves_lightroom_advanced_tags() {
        let lr_xmp = r#"<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
    crs:Exposure2012="+0.50"
    crs:Shadows2012="+30"
    crs:ColorNoiseReduction="25">
   <crs:ToneCurvePV2012>
    <rdf:Seq><rdf:li>0, 0</rdf:li><rdf:li>255, 255</rdf:li></rdf:Seq>
   </crs:ToneCurvePV2012>
   <crs:MaskGroupBasedCorrections>
    <rdf:Seq><rdf:li>Mask1</rdf:li></rdf:Seq>
   </crs:MaskGroupBasedCorrections>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>
<?xpacket end="w"?>"#;

        let parsed_lr = parse_xmp_str(lr_xmp).unwrap();
        assert!(parsed_lr.has_external_advanced);
        let imported = parsed_lr.edit.expect("parsed crs edit");
        assert!((imported.tone.exposure - 0.5).abs() < 1e-4);
        assert!((imported.tone.shadows - 30.0).abs() < 1e-4);
        assert!((imported.detail.chroma - 25.0).abs() < 1e-4);

        let mut recipe = EditRecipe::default();
        recipe.geometry.angle = -2.25;
        recipe.geometry.rotate_90 = 90;
        recipe.geometry.crop = Some(Crop {
            x: 0.1,
            y: 0.1,
            width: 0.8,
            height: 0.8,
        });
        recipe.wb.mode = "custom".into();
        recipe.wb.temp = 6200.0;
        recipe.wb.tint = 8.0;
        recipe.tone.exposure = 0.75;
        recipe.tone.highlights = -40.0;
        recipe.color.vibrance = 22.0;
        recipe.detail.luma = 18.0;
        recipe.optics.enabled = true;
        recipe.optics.tca_enabled = true;

        let merged = String::from_utf8(
            merge_xmp_str_with_edit(
                lr_xmp,
                5,
                "pick",
                Some("blue"),
                recipe.geometry.crop,
                Some(&recipe),
                None,
                "2026-11-30T12:00:00Z",
            )
            .unwrap(),
        )
        .unwrap();

        assert!(merged.contains(r#"crs:Exposure2012="+0.75""#));
        assert!(merged.contains(r#"crs:Highlights2012="-40""#));
        assert!(merged.contains(r#"crs:Temperature="6200""#));
        assert!(merged.contains(r#"crs:Tint="+8""#));
        assert!(merged.contains(r#"crs:CropAngle="-2.250""#));
        assert!(merged.contains(r#"crs:LuminanceSmoothing="18""#));
        assert!(merged.contains(r#"crs:LensProfileEnable="1""#));
        assert!(merged.contains(r#"crs:AutoLateralCA="1""#));
        assert!(merged.contains("neb:EditRecipe="));
        // Advanced LR elements must remain intact!
        assert!(merged.contains("<crs:ToneCurvePV2012>"));
        assert!(merged.contains("<crs:MaskGroupBasedCorrections>"));

        let reparsed = parse_xmp_str(&merged).unwrap();
        assert!(reparsed.has_external_advanced);
        let back = reparsed.edit.expect("lossless neb:EditRecipe roundtrip");
        assert_eq!(back.geometry.rotate_90, 90);
        assert!((back.geometry.angle - (-2.25)).abs() < 1e-4);
        assert!((back.tone.exposure - 0.75).abs() < 1e-4);
        assert!((back.color.vibrance - 22.0).abs() < 1e-4);
    }
}
