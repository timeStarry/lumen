mod ai_proxy;

use clap::{Parser, Subcommand};
use neb_core::PreviewTier;
use neb_service::{CommandError, Service};
use serde_json::{json, Value};
use std::{
    fs,
    io::{self, BufRead, Write},
    path::{Path, PathBuf},
};

#[derive(Parser)]
#[command(
    name = "lumen-cli",
    version,
    about = "Lumen headless photo catalog, non-destructive editing, and AI vision proxy CLI"
)]
struct Cli {
    #[arg(long, global = true)]
    data_dir: Option<PathBuf>,
    #[command(subcommand)]
    action: Action,
}
#[derive(Subcommand)]
enum Action {
    /// Run a version 1 command (see docs/API.md).
    Run {
        command: String,
        #[arg(long, default_value = "{}")]
        json: String,
    },
    /// Report runtime capabilities.
    Info,
    /// Keep one local command session over newline-delimited JSON stdin/stdout.
    /// Each input is {"id":...,"command":"...","params":{...}}. No network listener.
    Stdio,
    /// Write one preview tier (t256..full) or an AI Vision Proxy profile (ai-triage, ai-edit, ai-detail) as sRGB JPEG.
    Preview {
        #[arg(long)]
        id: String,
        #[arg(long)]
        tier: Option<String>,
        #[arg(long)]
        profile: Option<String>,
        /// Base pixel decode source for RAW proxies: auto (default: raw for ai-edit/ai-detail, embedded for ai-triage), raw, or embedded.
        #[arg(long, default_value = "auto")]
        source: String,
        /// Optional EditRecipe JSON string or @path/to/recipe.json for sandbox evaluation without mutating catalog.
        #[arg(long)]
        recipe: Option<String>,
        /// Render side-by-side Before | After comparison sprite (requires --profile).
        #[arg(long)]
        compare_before: bool,
        #[arg(long)]
        uncropped: bool,
        #[arg(long)]
        out: Option<PathBuf>,
        /// Optional output path for the 1:1 512px focus/center crop when --profile ai-detail is used.
        #[arg(long)]
        detail_out: Option<PathBuf>,
        /// Emit JSON containing base64 JPEG instead of writing only raw bytes.
        #[arg(long)]
        base64: bool,
    },
    /// Render up to 16 numbered sRGB tiles into one compact contact sheet JPEG for AI batch triage.
    ContactSheet {
        /// Comma-separated asset IDs (1 to 16).
        #[arg(long)]
        ids: String,
        #[arg(long, default_value_t = 384)]
        tile: u32,
        #[arg(long)]
        out: PathBuf,
    },
    /// Generate a single-call AI Agent context bundle (metadata + analysis + sRGB proxy JPEG(s)).
    AiContext {
        #[arg(long)]
        id: String,
        #[arg(long, default_value = "ai-edit")]
        profile: String,
        /// Base pixel decode source for RAW proxies: auto (default: raw for ai-edit/ai-detail, embedded for ai-triage), raw, or embedded.
        #[arg(long, default_value = "auto")]
        source: String,
        #[arg(long)]
        recipe: Option<String>,
        #[arg(long)]
        compare_before: bool,
        #[arg(long)]
        out_dir: PathBuf,
    },
    /// Run Lumen's built-in intelligent auto-editing engine (auto-level, FFCC WB, OKLab tone, denoise, optics).
    Auto {
        #[arg(long)]
        id: String,
        /// Comma-separated actions: all, level, wb, tone, color, denoise, optics.
        #[arg(long, default_value = "all")]
        actions: String,
        /// Style preset: natural, vivid, or portrait.
        #[arg(long, default_value = "natural")]
        style: String,
        /// Global auto strength (0..=100).
        #[arg(long, default_value_t = 80.0)]
        strength: f64,
        /// Compute and return recipe/diagnostics without persisting to catalog.
        #[arg(long)]
        dry_run: bool,
    },
    /// Generate a non-destructive 2x or 4x super-resolved derived copy (ONNX AI if installed, else built-in high-detail).
    Upscale {
        #[arg(long)]
        id: String,
        /// Upscale factor: 2 or 4.
        #[arg(long, default_value_t = 2)]
        scale: u32,
        /// Output format: jpg, png, or tiff.
        #[arg(long, default_value = "jpg")]
        format: String,
        /// JPEG quality (30..=100).
        #[arg(long, default_value_t = 95)]
        quality: u8,
        /// Color space: preserve, srgb, display_p3, or adobe_rgb.
        #[arg(long, default_value = "preserve")]
        color_space: String,
        /// Save inside a subfolder (`SuperRes/`) beside the original instead of alongside.
        #[arg(long)]
        subfolder: bool,
        /// Optional custom output directory (never overwrites existing files).
        #[arg(long)]
        output_dir: Option<PathBuf>,
        /// Skip non-destructive edits and upscale the unedited source frame.
        #[arg(long)]
        no_edits: bool,
    },
    /// Print the embedded AI Agent workflow & command guide (SKILL.md) for instant self-bootstrap.
    Skill {
        /// Output as JSON `{ "skill": "...", "version": "..." }` instead of raw Markdown.
        #[arg(long)]
        json: bool,
    },
}

const EMBEDDED_SKILL_MD: &str = include_str!("../../../docs/AI-EDITING-SKILL.md");

/// Renders (or reads from cache) one preview tier and writes its JPEG bytes.
fn write_preview(
    service: &Service,
    id: &str,
    tier: &str,
    uncropped: bool,
    out: &Path,
) -> Result<(), CommandError> {
    let tier = PreviewTier::parse(tier).ok_or_else(|| CommandError {
        code: "E_INVALID",
        message: format!("E_INVALID: Unknown preview tier {tier}"),
    })?;
    let image = service.preview_image(id, tier, uncropped)?;
    fs::write(out, &image.jpeg).map_err(|error| CommandError {
        code: "E_OPERATION",
        message: format!("Cannot write {}: {error}", out.display()),
    })
}
fn main() {
    // Image decoders can exceed the Windows executable's default stack in debug
    // builds. Give the command session an explicit, platform-independent budget.
    let result = std::thread::Builder::new()
        .name("neb-command-session".into())
        .stack_size(8 * 1024 * 1024)
        .spawn(run)
        .map_err(anyhow::Error::from)
        .and_then(|thread| {
            thread
                .join()
                .map_err(|_| anyhow::anyhow!("Command session terminated unexpectedly"))?
        });
    if let Err(error) = result {
        eprintln!(
            "{}",
            json!({"code":"E_CLI", "message":format!("{error:#}")})
        );
        std::process::exit(1);
    }
}
fn run() -> anyhow::Result<()> {
    let cli = Cli::parse();
    if let Action::Skill { json: as_json } = &cli.action {
        if *as_json {
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({
                    "version": env!("CARGO_PKG_VERSION"),
                    "binary": "lumen-cli",
                    "skill": EMBEDDED_SKILL_MD,
                }))?
            );
        } else {
            print!("{EMBEDDED_SKILL_MD}");
        }
        return Ok(());
    }
    let data_dir = cli
        .data_dir
        .or_else(|| dirs::data_local_dir().map(|d| d.join("app.nebulume.desktop")))
        .ok_or_else(|| anyhow::anyhow!("No application data directory; provide --data-dir"))?;
    let service = Service::open(data_dir)?;
    if matches!(cli.action, Action::Stdio) {
        let stdin = io::stdin();
        let mut stdout = io::stdout().lock();
        for line in stdin.lock().lines() {
            let line = line?;
            if line.trim().is_empty() {
                continue;
            }
            let response = match serde_json::from_str::<Value>(&line) {
                Ok(request) => {
                    let id = request.get("id").cloned().unwrap_or(Value::Null);
                    match request.get("command").and_then(Value::as_str) {
                        Some(command) => match service.execute(
                            command,
                            request.get("params").cloned().unwrap_or_else(|| json!({})),
                        ) {
                            Ok(result) => json!({"id":id,"result":result}),
                            Err(error) => json!({"id":id,"error":error}),
                        },
                        None => {
                            json!({"id":id,"error":{"code":"E_INVALID_PARAMS","message":"command is required"}})
                        }
                    }
                }
                Err(_) => {
                    json!({"id":null,"error":{"code":"E_INVALID_JSON","message":"Input must be one JSON object per line"}})
                }
            };
            writeln!(stdout, "{}", serde_json::to_string(&response)?)?;
            stdout.flush()?;
        }
        return Ok(());
    }
    if let Action::Preview {
        id,
        tier,
        profile,
        source,
        recipe,
        compare_before,
        uncropped,
        out,
        detail_out,
        base64,
    } = &cli.action
    {
        if profile.is_some() || recipe.is_some() || *compare_before || *base64 {
            let effective_profile = profile.as_deref().unwrap_or("ai-edit");
            match ai_proxy::run_ai_preview(
                &service,
                id,
                effective_profile,
                source,
                recipe.as_deref(),
                *compare_before,
                out.as_deref(),
                detail_out.as_deref(),
                *base64,
            ) {
                Ok(Some(value)) => println!("{}", serde_json::to_string_pretty(&value)?),
                Ok(None) => {}
                Err(error) => {
                    eprintln!("{}", serde_json::to_string(&error)?);
                    std::process::exit(1);
                }
            }
            return Ok(());
        }
        let tier_name = tier.as_deref().unwrap_or("p2560");
        let Some(out_path) = out.as_deref() else {
            eprintln!(
                "{}",
                serde_json::to_string(&CommandError {
                    code: "E_INVALID",
                    message: "E_INVALID: --out is required unless --base64 is set".into()
                })?
            );
            std::process::exit(1);
        };
        if let Err(error) = write_preview(&service, id, tier_name, *uncropped, out_path) {
            eprintln!("{}", serde_json::to_string(&error)?);
            std::process::exit(1);
        }
        return Ok(());
    }
    if let Action::ContactSheet { ids, tile, out } = &cli.action {
        match ai_proxy::run_contact_sheet(&service, ids, *tile, out) {
            Ok(result) => println!("{}", serde_json::to_string_pretty(&result)?),
            Err(error) => {
                eprintln!("{}", serde_json::to_string(&error)?);
                std::process::exit(1);
            }
        }
        return Ok(());
    }
    if let Action::AiContext {
        id,
        profile,
        source,
        recipe,
        compare_before,
        out_dir,
    } = &cli.action
    {
        match ai_proxy::run_ai_context(
            &service,
            id,
            profile,
            source,
            recipe.as_deref(),
            *compare_before,
            out_dir,
        ) {
            Ok(result) => println!("{}", serde_json::to_string_pretty(&result)?),
            Err(error) => {
                eprintln!("{}", serde_json::to_string(&error)?);
                std::process::exit(1);
            }
        }
        return Ok(());
    }
    let (command, params) = match cli.action {
        Action::Run { command, json } => (command, serde_json::from_str::<Value>(&json)?),
        Action::Info => ("system.info".into(), json!({})),
        Action::Auto {
            id,
            actions,
            style,
            strength,
            dry_run,
        } => {
            let list: Vec<String> = actions
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect();
            (
                "edit.auto".into(),
                json!({
                    "id": id,
                    "actions": list,
                    "style": style,
                    "strength": strength,
                    "apply": !dry_run,
                }),
            )
        }
        Action::Upscale {
            id,
            scale,
            format,
            quality,
            color_space,
            subfolder,
            output_dir,
            no_edits,
        } => {
            let output_mode = if output_dir.is_some() {
                "custom"
            } else if subfolder {
                "subfolder"
            } else {
                "alongside"
            };
            (
                "asset.super_res".into(),
                json!({
                    "id": id,
                    "scale": scale,
                    "format": format,
                    "quality": quality,
                    "color_space": color_space,
                    "output_mode": output_mode,
                    "output_dir": output_dir,
                    "apply_edits": !no_edits,
                }),
            )
        }
        Action::Stdio
        | Action::Preview { .. }
        | Action::ContactSheet { .. }
        | Action::AiContext { .. }
        | Action::Skill { .. } => unreachable!(),
    };
    match service.execute(&command, params) {
        Ok(result) => println!("{}", serde_json::to_string_pretty(&result)?),
        Err(error) => {
            eprintln!("{}", serde_json::to_string(&error)?);
            std::process::exit(1);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ppm(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = format!("P6\n{width} {height}\n255\n").into_bytes();
        for y in 0..height {
            for x in 0..width {
                bytes.extend_from_slice(&[(x % 256) as u8, (y % 256) as u8, 90]);
            }
        }
        bytes
    }

    #[test]
    fn preview_writes_jpeg_from_a_local_library() {
        let data = tempfile::tempdir().unwrap();
        let scratch = tempfile::tempdir().unwrap();
        let photos = tempfile::tempdir().unwrap();
        let service = Service::open(data.path()).unwrap();
        // A real JPEG, produced by the service from a synthetic PPM.
        let source = scratch.path().join("source.ppm");
        fs::write(&source, ppm(600, 300)).unwrap();
        let opened = service
            .execute("file.open", json!({"path":source}))
            .unwrap();
        let jpeg = service
            .preview_image(opened["id"].as_str().unwrap(), PreviewTier::T1024, false)
            .unwrap()
            .jpeg
            .clone();
        fs::write(photos.path().join("photo.jpg"), jpeg).unwrap();
        let library = service
            .execute("library.add", json!({"name":"Local","root":photos.path()}))
            .unwrap();
        service
            .execute("library.scan", json!({"library_id":library["id"]}))
            .unwrap();
        let assets = service
            .execute("asset.list", json!({"library_id":library["id"]}))
            .unwrap();
        let id = assets["items"][0]["id"].as_str().unwrap();

        let out = scratch.path().join("out.jpg");
        write_preview(&service, id, "t512", false, &out).unwrap();
        let bytes = fs::read(&out).unwrap();
        assert!(bytes.starts_with(&[0xFF, 0xD8]));

        let invalid = write_preview(&service, id, "t9999", false, &out).unwrap_err();
        assert_eq!(invalid.code, "E_INVALID");
        let missing = write_preview(&service, "0000-missing", "t512", false, &out).unwrap_err();
        assert_eq!(missing.code, "E_NOT_FOUND");

        // AI Vision Proxy: sandbox --recipe + --compare-before + ai-context + contact-sheet
        let compare_out = scratch.path().join("compare.jpg");
        let ai_meta = ai_proxy::run_ai_preview(
            &service,
            id,
            "ai-edit",
            "auto",
            Some(r#"{"tone":{"exposure":0.8,"contrast":20}}"#),
            true,
            Some(&compare_out),
            None,
            true,
        )
        .unwrap()
        .unwrap();
        assert!(fs::read(&compare_out).unwrap().starts_with(&[0xFF, 0xD8]));
        assert!(ai_meta["base64"].as_str().unwrap().len() > 100);
        assert!(ai_meta["source_kind"].as_str().is_some());
        // Sandbox preview must NOT mutate catalog edit state
        let after_sandbox = service.execute("edit.get", json!({"id": id})).unwrap();
        assert_eq!(after_sandbox["has_edits"], false);

        let ctx_dir = scratch.path().join("ctx");
        let ctx =
            ai_proxy::run_ai_context(&service, id, "ai-detail", "auto", None, false, &ctx_dir)
                .unwrap();
        assert!(ctx["proxy"]["source_kind"].as_str().is_some());
        assert!(Path::new(ctx["proxy"]["path"].as_str().unwrap()).is_file());
        assert!(Path::new(ctx["proxy"]["detail_path"].as_str().unwrap()).is_file());

        let sheet_out = scratch.path().join("sheet.jpg");
        let sheet = ai_proxy::run_contact_sheet(&service, id, 256, &sheet_out).unwrap();
        assert_eq!(sheet["count"], 1);
        assert!(fs::read(&sheet_out).unwrap().starts_with(&[0xFF, 0xD8]));
    }
}
