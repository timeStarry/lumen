use std::collections::BTreeMap;

use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};

use crate::edit::EditRecipe;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Library {
    pub id: String,
    pub name: String,
    pub root: String,
    pub created_at: String,
    pub storage_id: Option<String>,
    pub source_prefix: String,
    pub hidden: bool,
    #[serde(default)]
    pub pair_raw_jpeg: bool,
    /// The location that holds this library (v7). Local directories get an implicit one.
    #[serde(default)]
    pub location_id: Option<String>,
}

/// A storage location's non-secret identity. Credentials never enter the catalog.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Location {
    pub id: String,
    /// local, removable, webdav or s3.
    pub kind: String,
    pub name: String,
    pub endpoint: String,
    #[serde(default)]
    pub root: String,
    #[serde(default)]
    pub bucket: Option<String>,
    #[serde(default)]
    pub region: Option<String>,
    #[serde(default)]
    pub tls_certificate_sha256: Option<String>,
    /// Created automatically for a library added by choosing a folder.
    #[serde(default)]
    pub implicit: bool,
    #[serde(default)]
    pub created_at: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct Crop {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Crop {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            [self.x, self.y, self.width, self.height]
                .iter()
                .all(|v| v.is_finite()),
            "E_INVALID: Crop coordinates must be finite"
        );
        ensure!(
            self.x >= 0.0
                && self.y >= 0.0
                && self.width > 0.0
                && self.height > 0.0
                && self.x < 1.0
                && self.y < 1.0
                && self.x + self.width <= 1.0 + 1e-9
                && self.y + self.height <= 1.0 + 1e-9,
            "E_INVALID: Crop must fit within normalized oriented image bounds (0..1)"
        );
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Asset {
    pub id: String,
    pub library_id: String,
    pub path: String,
    pub filename: String,
    pub extension: String,
    pub kind: String,
    pub size: u64,
    pub modified_at: String,
    /// Source filesystem creation/birth time. Empty when the source cannot supply it.
    #[serde(default)]
    pub created_at: String,
    /// Camera-recorded DateTimeOriginal, as local wall-clock time without a guessed zone.
    #[serde(default)]
    pub captured_at: String,
    #[serde(default = "pending_capture_status")]
    pub capture_status: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub rating: u8,
    pub metadata: BTreeMap<String, String>,
    pub crop: Option<Crop>,
    /// Non-destructive editing recipe (v15). Omitted/None when unedited.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edit: Option<EditRecipe>,
    /// Fast indicator for grid badges and filters (`true` when `edit` or `crop` is active).
    #[serde(default)]
    pub has_edits: bool,
    /// True when the sidecar `.xmp` contains external advanced `crs:*` adjustments
    /// (such as tone curves or local masks) that Lumen preserves read-only.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub external_xmp_advanced: bool,
    pub availability: String,
    pub source_key: Option<String>,
    /// Culling flag: none, pick or reject.
    #[serde(default = "no_flag")]
    pub flag: String,
    /// Photographer color label: none, red, yellow, green or blue (v14).
    #[serde(default = "no_color_label")]
    pub color_label: String,
    /// Hierarchical keywords attached to this photo, e.g. `"人像 > 客片"` (v14).
    #[serde(default)]
    pub keywords: Vec<String>,
    /// Location-relative key including the library prefix, with `/` separators (v7).
    /// None only when an old path could not be expressed under its library root.
    #[serde(default)]
    pub key: Option<String>,
}

impl Asset {
    /// Returns the effective non-destructive edit recipe combining `edit` and legacy `crop`.
    /// Returns `None` when the photo is completely unedited.
    pub fn effective_edit(&self) -> Option<EditRecipe> {
        let mut recipe = match (&self.edit, self.crop) {
            (Some(edit), crop) => {
                let mut cloned = edit.clone();
                if cloned.geometry.crop.is_none() {
                    cloned.geometry.crop = crop;
                }
                cloned
            }
            (None, Some(crop)) => EditRecipe::from_crop(crop),
            (None, None) => return None,
        };
        recipe.canonicalize();
        (!recipe.is_identity()).then_some(recipe)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Collection {
    pub id: String,
    pub library_id: String,
    pub name: String,
    /// `manual` or `smart`.
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rules: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule_error: Option<String>,
    pub item_count: usize,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EditSnapshot {
    pub id: String,
    pub asset_id: String,
    pub name: String,
    /// `user`, `auto`, or `ai`.
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edit: Option<EditRecipe>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EditPreset {
    pub id: String,
    pub name: String,
    pub category: String,
    pub recipe: EditRecipe,
    pub sections: Vec<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EditBatchSummary {
    pub id: String,
    pub label: String,
    pub source: String,
    pub count: usize,
    pub undone: bool,
    pub created_at: String,
}

fn no_flag() -> String {
    "none".to_owned()
}

fn no_color_label() -> String {
    "none".to_owned()
}

fn pending_capture_status() -> String {
    "pending".to_owned()
}

#[derive(Debug, Serialize)]
pub struct ScanError {
    pub path: String,
    pub message: String,
}

#[derive(Debug, Default, Serialize)]
pub struct ScanReport {
    pub indexed: usize,
    pub skipped: usize,
    pub moved: usize,
    /// Local originals newly marked missing after a complete scan.
    pub missing: usize,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cancelled: bool,
    pub errors: Vec<ScanError>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ScanProgress {
    pub library_id: String,
    /// `discovering`, `indexing`, or `finalizing`.
    pub phase: String,
    pub discovered: usize,
    pub processed: usize,
    pub indexed: usize,
    pub skipped: usize,
    pub total: usize,
    pub current_folder: String,
}
