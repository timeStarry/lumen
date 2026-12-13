//! Catalog previews, sRGB proxies, contact sheets and context bundles.

use std::{fs, path::Path};

use neb_core::{AiProxyProfile, AiProxySource, EditRecipe, PreviewTier};
use neb_service::Service;
use serde_json::{json, Value};

use crate::{
    args::{PreviewArgs, ProxyArgs},
    error, input,
    output::Outputs,
    CliResult,
};

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = if chunk.len() > 1 {
            u32::from(chunk[1])
        } else {
            0
        };
        let b2 = if chunk.len() > 2 {
            u32::from(chunk[2])
        } else {
            0
        };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 0x3F) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 0x3F) as usize] as char
        } else {
            '='
        });
    }
    out
}

struct Request {
    profile: AiProxyProfile,
    source: AiProxySource,
    recipe: Option<EditRecipe>,
}

fn source(raw: &str) -> CliResult<AiProxySource> {
    AiProxySource::parse(raw)
        .ok_or_else(|| error("E_INVALID", "Expected --source auto, raw or embedded"))
}

impl Request {
    fn parse(options: &ProxyArgs) -> CliResult<Self> {
        let profile = AiProxyProfile::parse(options.profile.as_deref().unwrap_or("ai-edit"))
            .ok_or_else(|| {
                error(
                    "E_INVALID",
                    "Expected --profile ai-triage, ai-edit or ai-detail",
                )
            })?;
        Ok(Self {
            profile,
            source: source(&options.source)?,
            recipe: options.recipe.as_deref().map(input::recipe).transpose()?,
        })
    }

    fn render(&self, service: &Service, options: &ProxyArgs) -> CliResult<neb_core::AiProxyRender> {
        service.render_ai_proxy(
            &options.id,
            self.profile,
            self.source,
            self.recipe.as_ref(),
            options.compare_before,
        )
    }
}

fn catalog_preview(service: &Service, args: &PreviewArgs) -> CliResult<Option<Value>> {
    let tier = PreviewTier::parse(args.tier.as_deref().unwrap_or("p2560")).ok_or_else(|| {
        error(
            "E_INVALID",
            "Expected --tier t256, t512, t1024, p2560 or full",
        )
    })?;
    if args.out.is_none() && !args.base64 {
        return Err(error(
            "E_INVALID",
            "--out is required unless --base64 is set",
        ));
    }
    let mode = source(&args.options.source)?;
    if args.prefer_raw && mode == AiProxySource::Embedded {
        return Err(error(
            "E_INVALID",
            "--prefer-raw conflicts with --source embedded",
        ));
    }
    let outputs = Outputs::new(args.out.as_deref(), None)?;
    let image = service.preview_image_with_mode(
        &args.options.id,
        tier,
        args.uncropped,
        args.prefer_raw || mode == AiProxySource::Raw,
    )?;
    outputs.publish(&image.jpeg, None)?;
    Ok(args.base64.then(|| {
        json!({
            "id": args.options.id,
            "tier": tier.as_str(),
            "source_kind": image.source,
            "width": image.width,
            "height": image.height,
            "bytes": image.jpeg.len(),
            "out": args.out.as_deref().map(Path::to_string_lossy),
            "mime": "image/jpeg",
            "base64": encode_base64(&image.jpeg),
        })
    }))
}

pub(crate) fn preview(service: &Service, args: &PreviewArgs) -> CliResult<Option<Value>> {
    let options = &args.options;
    // Keep the established --base64 shorthand for ai-edit. An explicit tier
    // or viewer option must always use the catalog path and its color profile.
    if options.profile.is_none()
        && options.recipe.is_none()
        && (!args.base64 || args.tier.is_some() || args.prefer_raw || args.uncropped)
    {
        return catalog_preview(service, args);
    }
    let request = Request::parse(options)?;
    if args.detail_out.is_some() && request.profile != AiProxyProfile::AiDetail {
        return Err(error(
            "E_INVALID",
            "--detail-out requires --profile ai-detail",
        ));
    }
    let outputs = Outputs::new(args.out.as_deref(), args.detail_out.as_deref())?;
    let rendered = request.render(service, options)?;
    outputs.publish(&rendered.jpeg, rendered.detail_crop_jpeg.as_deref())?;
    let mut payload = json!({
        "id": options.id,
        "profile": request.profile.as_str(),
        "source_kind": rendered.source_kind,
        "compare_before": options.compare_before,
        "out": args.out.as_deref().map(Path::to_string_lossy),
        "detail_out": args.detail_out.as_deref().map(Path::to_string_lossy),
        "mime": "image/jpeg",
        "width": rendered.width,
        "height": rendered.height,
        "bytes": rendered.jpeg.len(),
        "analysis": rendered.analysis,
    });
    if args.base64 {
        payload["base64"] = Value::String(encode_base64(&rendered.jpeg));
        if let (Some(bytes), Some((width, height))) =
            (&rendered.detail_crop_jpeg, rendered.detail_crop_size)
        {
            payload["detail_crop"] = json!({
                "mime": "image/jpeg",
                "width": width,
                "height": height,
                "bytes": bytes.len(),
                "base64": encode_base64(bytes),
            });
        }
    }
    Ok(Some(payload))
}

pub(crate) fn contact_sheet(
    service: &Service,
    ids_csv: &str,
    tile: u32,
    out: &Path,
) -> CliResult<Value> {
    let ids: Vec<_> = ids_csv.split(',').map(|id| id.trim().to_owned()).collect();
    if ids.iter().any(String::is_empty) || ids.len() > 16 {
        return Err(error(
            "E_INVALID",
            "Expected 1 to 16 non-empty comma-separated asset IDs",
        ));
    }
    let outputs = Outputs::new(Some(out), None)?;
    let (jpeg, width, height, manifest) = service.render_contact_sheet(&ids, tile)?;
    outputs.publish(&jpeg, None)?;
    Ok(json!({
        "out": out.to_string_lossy(),
        "width": width,
        "height": height,
        "bytes": jpeg.len(),
        "count": manifest.len(),
        "tiles": manifest,
    }))
}

pub(crate) fn context(service: &Service, options: &ProxyArgs, out_dir: &Path) -> CliResult<Value> {
    let request = Request::parse(options)?;
    let id = &options.id;
    // Catalog IDs become filenames here. Do not allow a legacy/custom ID to
    // introduce path separators, drive prefixes or alternate data streams.
    if id.is_empty()
        || !id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
    {
        return Err(error("E_INVALID", "Asset ID cannot be used as a filename"));
    }
    let asset = service.execute("asset.get", json!({"id": id}))?;
    fs::create_dir_all(out_dir)
        .map_err(|e| error("E_IO", format!("Cannot create {}: {e}", out_dir.display())))?;
    let suffix = if options.compare_before {
        "_compare"
    } else {
        ""
    };
    let main_path = out_dir.join(format!("{id}_{}{suffix}.jpg", request.profile.as_str()));
    let detail_path = (request.profile == AiProxyProfile::AiDetail)
        .then(|| out_dir.join(format!("{id}_detail_1to1{suffix}.jpg")));
    let outputs = Outputs::new(Some(&main_path), detail_path.as_deref())?;
    let mut warnings = Vec::new();
    let mut optional = |command: &str| {
        service
            .execute(command, json!({"id": id}))
            .unwrap_or_else(|e| {
                warnings.push(json!({"command": command, "code": e.code}));
                Value::Null
            })
    };
    let focus = optional("asset.focus");
    let optical = optional("edit.analyze")["optical"].take();
    let rendered = request.render(service, options)?;
    outputs.publish(&rendered.jpeg, rendered.detail_crop_jpeg.as_deref())?;

    Ok(json!({
        "asset": {
            "id": asset["id"],
            "filename": asset["filename"],
            "kind": asset["kind"],
            "width": asset["width"],
            "height": asset["height"],
            "rating": asset["rating"],
            "flag": asset["flag"],
            "color_label": asset["color_label"],
            "has_edits": asset["has_edits"],
            "metadata": asset["metadata"],
            "edit": asset["edit"],
        },
        "focus": focus,
        "analysis": rendered.analysis,
        "optical": optical,
        "warnings": warnings,
        "proxy": {
            "profile": request.profile.as_str(),
            "source_kind": rendered.source_kind,
            "compare_before": options.compare_before,
            "path": main_path.to_string_lossy(),
            "width": rendered.width,
            "height": rendered.height,
            "bytes": rendered.jpeg.len(),
            "detail_path": detail_path.as_deref().map(Path::to_string_lossy),
            "detail_size": rendered.detail_crop_size,
        }
    }))
}
