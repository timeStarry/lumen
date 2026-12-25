use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};

const DATA_DIR_HELP: &str = if crate::REVIEW_IDENTIFIER.is_some() {
    "Override the isolated review catalog. Review builds ignore NEBULUME_DATA_DIR."
} else {
    "Catalog directory. Overrides NEBULUME_DATA_DIR and the desktop default."
};

#[derive(Parser)]
#[command(
    name = "lumen-cli",
    version,
    about = "Browse a Lumen photo catalog, render previews and apply non-destructive edits",
    after_help = "Examples:\n  lumen-cli info\n  lumen-cli run library.list\n  lumen-cli run asset.list --json @query.json\n  lumen-cli preview --id ASSET_ID --tier t512 --out thumb.jpg\n  lumen-cli auto --id ASSET_ID --dry-run\n\nUse 'lumen-cli skill' for editing examples. Use a new output path for each preview."
)]
pub(crate) struct Cli {
    #[arg(long, global = true, help = DATA_DIR_HELP)]
    pub data_dir: Option<PathBuf>,
    /// Print each JSON result on one line. Stdio always uses this format.
    #[arg(long, global = true)]
    pub compact: bool,
    #[command(subcommand)]
    pub action: Action,
}

#[derive(Subcommand)]
pub(crate) enum Action {
    /// Run one API v1 command. Indexing, fingerprinting and cache migration wait for a result.
    #[command(
        after_help = "Examples:\n  lumen-cli run library.list\n  lumen-cli run edit.batch_apply --json @batch.json\n  lumen-cli run asset.list --json -\n\nUse stdin (-) for credentials. Use stdio for session-bound plans and stdio --live-import to poll or cancel a running import."
    )]
    Run {
        /// A service command such as library.list, asset.list or edit.get.
        command: String,
        /// One UTF-8 JSON object, @path to a JSON file, or - for stdin.
        #[arg(long, default_value = "{}", value_name = "JSON|@FILE|-")]
        json: String,
    },
    /// Report runtime capabilities and the active catalog directory.
    Info,
    /// Serve one local session over newline-delimited JSON. No network listener.
    #[command(
        after_help = "Write one request per line, e.g. {\"id\":1,\"command\":\"library.list\",\"params\":{}}.\nRead the result or error with the same id. Empty lines are ignored. EOF waits for all jobs.\nWith --live-import, send import.plan with a scan_id. Use that scan_id for import.plan.status or import.plan.cancel. Use the returned plan id for import.execute and import.cancel. Send import.status to check copying. One import.history request can run alongside a job. Use {\"summary\":true} to omit successful file receipts. Other commands wait for the jobs and block later controls. Read replies continuously and correlate by id."
    )]
    Stdio {
        /// Allow status and cancellation during an import. Every live request needs a distinct integer or nonblank string id (up to 128 bytes). Replies may arrive out of order.
        #[arg(long)]
        live_import: bool,
    },
    /// Render a catalog JPEG or a color-managed sRGB proxy.
    Preview(PreviewArgs),
    /// Render a numbered sRGB contact sheet and print a JSON tile manifest.
    ContactSheet {
        /// Comma-separated asset IDs (1 to 16).
        #[arg(long)]
        ids: String,
        /// Tile size in pixels (128 to 512).
        #[arg(long, default_value_t = 384, value_parser = clap::value_parser!(u32).range(128..=512))]
        tile: u32,
        /// New JPEG path. Existing files are never replaced.
        #[arg(long)]
        out: PathBuf,
    },
    /// Collect metadata, image analysis and an sRGB proxy (default ai-edit).
    AiContext {
        #[command(flatten)]
        options: ProxyArgs,
        /// Destination directory. Created if needed. Files are never replaced.
        #[arg(long)]
        out_dir: PathBuf,
    },
    /// Inspect 1 to 4 normalized regions at native 1:1 resolution with OKLab & EV contrast metrics.
    #[command(
        after_help = "Examples:\n  lumen-cli inspect --id ASSET_ID --boxes \"face:0.35,0.15,0.25,0.25;sky:0.0,0.0,1.0,0.25\" --out check_1to1.jpg\n  lumen-cli inspect --id ASSET_ID --boxes \"subject:0.4,0.3,0.2,0.2\" --patch '{\"tone\":{\"shadows\":25}}' --out sub.jpg\n  lumen-cli inspect --id ASSET_ID --regions '[{\"id\":\"eye\",\"point\":[0.5,0.3]}]' --out eye.jpg"
    )]
    Inspect(InspectArgs),
    /// Sample a normalized point (x,y) to get sRGB, OKLab, and ready-to-use color_range / luma_range mask suggestions.
    #[command(
        after_help = "Examples:\n  lumen-cli sample --id ASSET_ID --point 0.48,0.42\n  lumen-cli sample --id ASSET_ID --point 0.72,0.68 --radius 0.015 --patch '{\"wb\":{\"mode\":\"custom\",\"temp\":5800}}'"
    )]
    Sample(SampleArgs),
    /// Render Original (0) plus 1 to 3 candidate patches/recipes in a 2x2 labeled comparison grid with per-variant Critic scores.
    #[command(
        after_help = "Examples:\n  lumen-cli variants --id ASSET_ID --patches @warm.json,@cool.json,@film.json --out grid.jpg\n  lumen-cli variants --id ASSET_ID --recipes @r1.json,@r2.json --tile 512 --out grid.jpg --overwrite"
    )]
    Variants(VariantsArgs),
    /// Apply automatic edits to a photo. Use --dry-run to inspect them first.
    Auto {
        #[arg(long)]
        id: String,
        /// Comma-separated: all, level, wb, tone, color, denoise, optics.
        #[arg(long, default_value = "all", value_delimiter = ',', value_parser = parse_action)]
        actions: Vec<String>,
        #[arg(long, default_value = "natural", value_parser = ["natural", "vivid", "portrait"])]
        style: String,
        /// Global adjustment strength (0 to 100).
        #[arg(long, default_value_t = 80.0, value_parser = parse_strength)]
        strength: f64,
        /// Return recipe and diagnostics without saving edits to the catalog.
        #[arg(long)]
        dry_run: bool,
    },
    /// Create a 2x or 4x derived copy using a local model or built-in processing.
    Upscale {
        #[arg(long)]
        id: String,
        /// Upscale factor: 2 or 4.
        #[arg(long, default_value_t = 2, value_parser = parse_scale)]
        scale: u32,
        /// Output format: jpg, png, or tiff.
        #[arg(long, default_value = "jpg")]
        format: String,
        /// JPEG quality (30 to 100).
        #[arg(long, default_value_t = 95, value_parser = clap::value_parser!(u8).range(30..=100))]
        quality: u8,
        /// Color space: preserve, srgb, display_p3, or adobe_rgb.
        #[arg(long, default_value = "preserve")]
        color_space: String,
        /// Save in a SuperRes/ subfolder beside the original.
        #[arg(long, conflicts_with = "output_dir")]
        subfolder: bool,
        /// Custom output directory. Files are never replaced.
        #[arg(long)]
        output_dir: Option<PathBuf>,
        /// Upscale the unedited source frame.
        #[arg(long)]
        no_edits: bool,
    },
    /// Print the embedded editing and automation guide without opening a catalog.
    Skill {
        /// Emit JSON containing the version, binary name and Markdown guide.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Args)]
pub(crate) struct ProxyArgs {
    /// Asset ID from asset.list or file.open.
    #[arg(long)]
    pub id: String,
    /// sRGB proxy: ai-triage, ai-edit or ai-detail.
    #[arg(long)]
    pub profile: Option<String>,
    /// RAW decode preference: auto, raw or embedded.
    #[arg(long, default_value = "auto")]
    pub source: String,
    /// Preview a complete EditRecipe without saving it. Accepts JSON, @file or stdin (-).
    #[arg(long, value_name = "JSON|@FILE|-", group = "candidate")]
    pub recipe: Option<String>,
    /// Preview an incremental JSON merge patch on top of the saved recipe. Accepts JSON, @file or stdin (-).
    #[arg(long, value_name = "JSON|@FILE|-", group = "candidate")]
    pub patch: Option<String>,
    /// Preview additive numeric deltas on top of the saved recipe. Accepts JSON, @file or stdin (-).
    #[arg(long, value_name = "JSON|@FILE|-", group = "candidate")]
    pub delta: Option<String>,
    /// Show the current edit and proposed recipe/patch/delta side by side.
    #[arg(long, requires = "candidate", conflicts_with = "compare_original")]
    pub compare_before: bool,
    /// Show the unedited original photo beside the saved (or proposed) edit.
    #[arg(long, conflicts_with = "compare_before")]
    pub compare_original: bool,
    /// Overlay translucent ruby mask coverage for a mask ID, name, or "all".
    #[arg(long, value_name = "MASK_ID|NAME|all")]
    pub show_mask: Option<String>,
    /// Paint highlight (red) and shadow (blue) clipping indicators onto the preview.
    #[arg(long)]
    pub clip_overlay: bool,
}

#[derive(Args)]
pub(crate) struct SampleArgs {
    /// Asset ID from asset.list or file.open.
    #[arg(long)]
    pub id: String,
    /// Normalized coordinates "x,y" in 0..1 (top-left origin).
    #[arg(long, value_name = "X,Y")]
    pub point: String,
    /// Normalized sampling radius (0.002 to 0.25, default 0.02).
    #[arg(long, default_value_t = 0.02)]
    pub radius: f64,
    /// RAW decode preference: auto, raw or embedded.
    #[arg(long, default_value = "auto")]
    pub source: String,
    /// Evaluate with a complete candidate EditRecipe without saving.
    #[arg(long, value_name = "JSON|@FILE|-", conflicts_with_all = ["patch", "delta"])]
    pub recipe: Option<String>,
    /// Evaluate with an incremental JSON merge patch on top of the saved recipe.
    #[arg(long, value_name = "JSON|@FILE|-", conflicts_with_all = ["recipe", "delta"])]
    pub patch: Option<String>,
    /// Evaluate with additive numeric deltas on top of the saved recipe.
    #[arg(long, value_name = "JSON|@FILE|-", conflicts_with_all = ["recipe", "patch"])]
    pub delta: Option<String>,
}

#[derive(Args)]
pub(crate) struct VariantsArgs {
    /// Asset ID from asset.list or file.open.
    #[arg(long)]
    pub id: String,
    /// 1 to 3 merge patch specs (JSON or @file), merged onto the saved recipe. Repeat flag or separate @files with commas.
    #[arg(long, value_name = "JSON|@FILE", value_delimiter = ',', conflicts_with = "recipes")]
    pub patches: Vec<String>,
    /// 1 to 3 full EditRecipe specs (JSON or @file). Repeat flag or separate @files with commas.
    #[arg(long, value_name = "JSON|@FILE", value_delimiter = ',', conflicts_with = "patches")]
    pub recipes: Vec<String>,
    /// RAW decode preference: auto, raw or embedded.
    #[arg(long, default_value = "auto")]
    pub source: String,
    /// Max longest edge per tile (256 to 1024, default 512).
    #[arg(long, default_value_t = 512, value_parser = clap::value_parser!(u32).range(256..=1024))]
    pub tile: u32,
    /// Output JPEG path for the labeled 2x2 grid (0=original, 1..3=candidates).
    #[arg(long)]
    pub out: PathBuf,
    /// Allow overwriting an existing temporary output file (never overwrites catalog libraries or originals).
    #[arg(long)]
    pub overwrite: bool,
}

#[derive(Args)]
pub(crate) struct InspectArgs {
    /// Asset ID from asset.list or file.open.
    #[arg(long)]
    pub id: String,
    /// Shorthand semicolon-separated boxes: "name:x,y,w,h;name2:x,y,w,h" (or point "name:x,y").
    #[arg(long, conflicts_with = "regions")]
    pub boxes: Option<String>,
    /// JSON array of regions ([{"id":"face","box":[x,y,w,h]}, {"id":"eye","point":[x,y]}]), @file, or -.
    #[arg(long, value_name = "JSON|@FILE|-", conflicts_with = "boxes")]
    pub regions: Option<String>,
    /// RAW decode preference: auto, raw or embedded.
    #[arg(long, default_value = "auto")]
    pub source: String,
    /// Evaluate with a complete candidate EditRecipe without saving.
    #[arg(long, value_name = "JSON|@FILE|-", conflicts_with_all = ["patch", "delta"])]
    pub recipe: Option<String>,
    /// Evaluate with an incremental JSON merge patch on top of the saved recipe.
    #[arg(long, value_name = "JSON|@FILE|-", conflicts_with_all = ["recipe", "delta"])]
    pub patch: Option<String>,
    /// Evaluate with additive numeric deltas on top of the saved recipe.
    #[arg(long, value_name = "JSON|@FILE|-", conflicts_with_all = ["recipe", "patch"])]
    pub delta: Option<String>,
    /// Optional JPEG path for a Before|After 1:1 region comparison sheet. Existing files are never replaced unless --overwrite is set.
    #[arg(long)]
    pub out: Option<PathBuf>,
    /// Allow overwriting an existing temporary output file (never overwrites catalog libraries or originals).
    #[arg(long)]
    pub overwrite: bool,
}

#[derive(Args)]
#[command(
    after_help = "Examples:\n  lumen-cli preview --id ASSET_ID --tier t512 --out thumb.jpg\n  lumen-cli preview --id ASSET_ID --profile ai-edit --patch '{\"tone\":{\"exposure\":0.4}}' --compare-before --out check.jpg\n  lumen-cli preview --id ASSET_ID --profile ai-edit --delta '{\"tone\":{\"highlights\":-15}}' --compare-before --out nudge.jpg\n  lumen-cli preview --id ASSET_ID --profile ai-detail --base64\n\nWithout a profile, --recipe, --patch, --delta or --base64 alone selects ai-edit. Pass --tier explicitly to encode the catalog preview as base64."
)]
pub(crate) struct PreviewArgs {
    #[command(flatten)]
    pub options: ProxyArgs,
    /// Catalog tier: t256, t512, t1024, p2560 (default) or full.
    #[arg(long, conflicts_with_all = ["profile", "recipe", "patch", "delta", "compare_original", "show_mask", "clip_overlay"])]
    pub tier: Option<String>,
    /// Request the original frame without the saved crop.
    #[arg(long, conflicts_with_all = ["profile", "recipe", "patch", "delta", "compare_original", "show_mask", "clip_overlay"])]
    pub uncropped: bool,
    /// Prefer RAW development for a catalog tier, as in the desktop viewer.
    #[arg(long, conflicts_with_all = ["profile", "recipe", "patch", "delta", "compare_original", "show_mask", "clip_overlay"])]
    pub prefer_raw: bool,
    /// New JPEG path. Required for a catalog tier unless --base64 is set.
    #[arg(long)]
    pub out: Option<PathBuf>,
    /// New JPEG path for the 1:1 focus/center crop of --profile ai-detail.
    #[arg(long, requires = "profile")]
    pub detail_out: Option<PathBuf>,
    /// Include JPEG bytes as base64 in JSON. May be combined with --out.
    #[arg(long)]
    pub base64: bool,
    /// Allow overwriting an existing temporary preview file (never overwrites catalog libraries or originals).
    #[arg(long)]
    pub overwrite: bool,
}

fn parse_action(raw: &str) -> Result<String, &'static str> {
    match raw.trim() {
        value @ ("all" | "level" | "wb" | "tone" | "color" | "denoise" | "optics") => {
            Ok(value.to_owned())
        }
        _ => Err("expected all, level, wb, tone, color, denoise or optics"),
    }
}

fn parse_strength(raw: &str) -> Result<f64, &'static str> {
    raw.parse::<f64>()
        .ok()
        .filter(|v| (0.0..=100.0).contains(v))
        .ok_or("expected a finite value from 0 to 100")
}

fn parse_scale(raw: &str) -> Result<u32, &'static str> {
    raw.parse::<u32>()
        .ok()
        .filter(|v| matches!(v, 2 | 4))
        .ok_or("expected 2 or 4")
}
