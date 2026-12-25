//! Headless photo catalog and rendering service shared by the desktop and CLI.
//!
//! Originals are read-only. Editing stores normalized recipes in SQLite; only
//! explicit exports create a new file. A catalog remains usable offline.

pub mod ai_packs;
pub mod auto_edit;
pub mod cache;
pub mod capture_time;
mod catalog;
mod cr3;
pub mod critic;
pub mod denoise_ai;
pub mod edit;
mod embedded_preview;
mod focus_points;
mod icc;
mod imaging;
mod ingest_records;
mod jpeg_range;
#[cfg(target_os = "macos")]
mod macos_imageio;
#[cfg(target_os = "macos")]
mod macos_video;
mod model;
mod network_path;
mod nikon_raw;
pub mod ort_runtime;
pub mod pipeline;
pub mod preview;
pub mod recycle;
mod remote_exif;
pub mod semantic_mask;
pub mod super_res;
pub mod video;
pub mod xmp;

pub use ai_packs::{
    find_pack_spec, AiPackCategory, AiPackManager, AiPackSpec, AiPackStatus, AiPackView,
    AiPacksSnapshot, AiRuntimeStatus, AI_PACK_CATALOG,
};
pub use auto_edit::{
    analyze_optical_image, match_lens_profile, run_auto_edit, AutoEditOptions, AutoEditReport,
    AutoLevelEstimate, AutoStyle, AutoWbEstimate, LensProfileMatch, OklabPercentiles,
    OpticalAnalysis,
};
pub use cache::{CacheLease, CacheManager, Reservation};
pub use catalog::{compute_xmp_update, Core, IndexCandidate, IndexKind, PendingXmpUpdate};
pub use critic::{
    compute_aesthetic_signature_rgb, evaluate_critic, evaluate_critic_with_person_mask,
    inspect_regions_rgb, sample_point_rgb, AestheticDiagnostics, AestheticSignature, ColorPole,
    CriticCheck, CriticReport, InspectRegionSpec, InspectRegionsRender, InspectedRegionItem,
    PointSampleResult, RegionColorMetric, RegionContrastRatio, SpatialLightFlow, TonePercentiles,
};
pub use edit::{
    build_curve_lut, constrain_rotated_crop, CalibrationEdit, CalibrationPrimary, ColorEdit,
    ColorGradingEdit, ColorWheel, CurveEdit, DetailEdit, EditRecipe, GeometryEdit, GrainEdit,
    HslChannel, HslEdit, MaskAdjustments, MaskLayer, MaskShape, OpticsEdit, PresenceEdit, ToneEdit,
    VignetteEdit, WhiteBalanceEdit, EDIT_RECIPE_VERSION, MAX_MASKS, MAX_SHAPES_PER_MASK,
};
pub use focus_points::read_from as remote_focus;
pub use focus_points::{FocusInfo, FocusRegion};
pub use icc::KnownGamut;
pub use imaging::{
    analyze_image_file, analyze_optical_file, analyze_optical_jpeg, apply_edit_to_preview_jpeg,
    detect_semantic_masks_file, detect_semantic_masks_from_jpeg, downsample_preview,
    encode_srgb_jpeg, export_original_file, export_original_from_reader, export_with_edit,
    fallback_video_slate, histogram_from_jpeg, prepare_super_res_base_for_path,
    preview_super_res_base_cached, preview_with_edit, remote_preview, remote_preview_bundle,
    render_ai_proxy, render_ai_proxy_ext, render_ai_proxy_from_jpeg,
    render_ai_proxy_from_jpeg_ext, render_ai_proxy_from_jpeg_with_semantic,
    render_ai_proxy_with_semantic, render_contact_sheet_from_jpegs, render_edited_rgb_from_jpeg,
    render_inspect_regions, render_inspect_regions_from_jpeg, render_point_sample,
    render_point_sample_from_jpeg, render_variants_grid_file, render_variants_grid_from_jpeg,
    stream_preview_from_bytes, AiProxyRender, ExportColorSpace, ExportOptions, OriginalIntegrity,
    PreparedSuperResBase, VariantEvalItem, VariantsGridRender,
};
pub use ingest_records::{
    Card, CardIdentity, ImportBatch, ImportPreset, LocalImportFile, LocalImportIndex,
};
pub use model::{
    Asset, Collection, Crop, EditBatchSummary, EditPreset, EditSnapshot, Library, Location,
    ScanProgress, ScanReport,
};
pub use network_path::is_network_path;
pub use pipeline::{AiProxyProfile, AiProxySource, ImageAnalysis};
pub use preview::{PreviewImage, PreviewMemory, PreviewTier};
pub use semantic_mask::{
    detect_semantic_masks_summary, resolve_semantic_masks_for_targets, AiSemanticMaskContext,
    SemanticMaskMap, SemanticMaskResolution, SemanticMaskTarget, SemanticMasksReport,
    SemanticTargetSummary, PACK_MASK_SCENE, PACK_MASK_SUBJECT, SEMANTIC_MASK_TARGETS,
};
pub use super_res::{
    super_res_file, validate_output_bounds, SuperResFormat, SuperResOptions, SuperResOutputMode,
    SuperResProgress, SuperResRenderResult, MAX_SR_OUTPUT_EDGE, MAX_SR_OUTPUT_PIXELS,
};

/// Pixel pipeline revision. Scope it to RAW derivatives, never to original-file identities.
pub const RAW_RENDER_REVISION: &str = ":sensor-v2";

pub fn image_kind(extension: &str) -> Option<&'static str> {
    imaging::kind(extension)
}

pub fn capabilities() -> serde_json::Value {
    let raster = if cfg!(target_os = "macos") {
        vec![
            "jpeg",
            "png",
            "webp",
            "gif_first_frame",
            "tiff",
            "bmp",
            "ico",
            "pnm",
            "heic",
            "heif",
            "avif",
        ]
    } else {
        vec![
            "jpeg",
            "png",
            "webp",
            "gif_first_frame",
            "tiff",
            "bmp",
            "ico",
            "pnm",
        ]
    };
    serde_json::json!({
        "catalog": "sqlite_fts5",
        "raster": raster,
        "raw": {
            "engine": "rawloader 0.37.2 + rawler 0.8.0 (Nikon Z5 II / Nikon Z 30) + bounded CR3/TIFF embedded preview",
            "mode": "embedded_camera_jpeg_default_with_optional_sensor_demosaic",
            "preview_fallback": "bounded_standard_tiff_and_cr3_embedded_jpeg; viewing and rendered RGB histograms only",
            "formats": ["dng", "cr2", "cr3", "nef", "arw", "raf", "orf", "rw2", "pef", "srw", "raw"],
            "limitations": "CR3 uses bounded ISO-BMFF EXIF (CMT1/CMT2) and camera-embedded JPEG previews on all platforms; raw sensor demosaicing and full-sensor RAW export are unavailable for CR3. HEIC/HEIF and AVIF decode natively via ImageIO on macOS only. Basic RAW sensor rendering is not a full developing suite."
        },
        "preview_tiers": ["t256", "t512", "t1024", "p2560", "full"],
        "histogram": "256-bin RGB and Rec.709 luma over the rendered crop, sampled at max 2048 pixels per side",
        "focus_points": {
            "source": "Nikon Type 3 MakerNote AFInfo2",
            "versions": ["0300", "0301", "0400", "0401", "0402"],
            "mode": "explicit recorded area coordinates, normalized to oriented full image",
            "limitations": "JPEG/classic TIFF only; selected area does not confirm achieved focus. Other vendors/versions and point-grid-only records are unsupported. No inferred positions or private MakerNote fields are returned."
        },
        "editing": [
            "normalized_non_destructive_crop",
            "straighten_and_rotate",
            "linear_tone_and_wb",
            "oklab_color",
            "wavelet_denoise_and_sharpen",
            "optics_correction",
            "edit_snapshots",
            "edit_presets",
            "atomic_edit_batch_undo",
            "reset_crop",
            "jpeg_export_no_overwrite",
            "xmp_sidecar_sync",
            "auto_edit_builtin",
            "optional_ai_packs"
        ],
        "ai_packs": {
            "managed_only": true,
            "catalog_ids": ai_packs::AI_PACK_CATALOG.iter().map(|p| p.id).collect::<Vec<_>>(),
            "fallback": "builtin_pure_rust"
        },
        "cli": {
            "binary": "lumen-cli",
            "skill_command": "lumen-cli skill",
            "vision_profiles": ["ai-triage", "ai-edit", "ai-detail"]
        },
        "export": {
            "formats": ["jpeg"],
            "color_spaces": ["preserve", "srgb", "display_p3", "adobe_rgb"],
            "quality_range": [30, 100],
            "max_edge_range": [256, 16384]
        },
        "color_management": "ICC profile passthrough + EXIF Adobe RGB (1998) ICC synthesis + linear-light sRGB / Display P3 / Adobe RGB export conversion",
        "video": {
            "formats": video::VIDEO_EXTENSIONS,
            "playback": "byte_range_webview_streaming_with_external_player_fallback",
            "poster": if cfg!(target_os = "macos") { "macos_avfoundation_with_slate_fallback" } else { "aspect_matched_slate_poster" }
        },
        "max_file_bytes": imaging::MAX_FILE_BYTES,
        "max_pixels": imaging::MAX_PIXELS
    })
}

/// Whether a file extension (any case, without the dot) is one Nebulume indexes.
pub fn is_image_extension(extension: &str) -> bool {
    imaging::kind(&extension.to_ascii_lowercase()).is_some()
}
