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
    #[arg(long, value_name = "JSON|@FILE|-")]
    pub recipe: Option<String>,
    /// Show the current edit and proposed recipe side by side.
    #[arg(long, requires = "recipe")]
    pub compare_before: bool,
}

#[derive(Args)]
#[command(
    after_help = "Examples:\n  lumen-cli preview --id ASSET_ID --tier t512 --out thumb.jpg\n  lumen-cli preview --id ASSET_ID --profile ai-edit --recipe @edit.json --compare-before --out check.jpg\n  lumen-cli preview --id ASSET_ID --profile ai-detail --base64\n\nWithout a profile, --recipe or --base64 alone selects ai-edit. Pass --tier explicitly to encode the catalog preview as base64."
)]
pub(crate) struct PreviewArgs {
    #[command(flatten)]
    pub options: ProxyArgs,
    /// Catalog tier: t256, t512, t1024, p2560 (default) or full.
    #[arg(long, conflicts_with_all = ["profile", "recipe"])]
    pub tier: Option<String>,
    /// Request the original frame without the saved crop.
    #[arg(long, conflicts_with_all = ["profile", "recipe"])]
    pub uncropped: bool,
    /// Prefer RAW development for a catalog tier, as in the desktop viewer.
    #[arg(long, conflicts_with_all = ["profile", "recipe"])]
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
