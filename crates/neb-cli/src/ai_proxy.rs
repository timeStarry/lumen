//! Catalog previews, sRGB proxies, contact sheets and context bundles.

use std::{fs, path::Path};

use neb_core::{AiProxyProfile, AiProxySource, EditRecipe, InspectRegionSpec, PreviewTier};
use neb_service::Service;
use serde_json::{json, Value};

use crate::{
    args::{InspectArgs, PreviewArgs, ProxyArgs, SampleArgs, VariantsArgs},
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
    clamped_fields: Vec<String>,
    edit_hash: Option<String>,
}

fn source(raw: &str) -> CliResult<AiProxySource> {
    AiProxySource::parse(raw)
        .ok_or_else(|| error("E_INVALID", "Expected --source auto, raw or embedded"))
}

fn resolve_candidate(
    service: &Service,
    id: &str,
    recipe: Option<&str>,
    patch: Option<&str>,
    delta: Option<&str>,
) -> CliResult<(Option<EditRecipe>, Vec<String>, Option<String>)> {
    let full = recipe.map(input::recipe).transpose()?;
    let patch_val = patch.map(input::params).transpose()?;
    let delta_val = delta.map(input::params).transpose()?;
    service.resolve_sandbox_recipe(id, full.as_ref(), patch_val.as_ref(), delta_val.as_ref())
}

impl Request {
    fn parse(service: &Service, options: &ProxyArgs) -> CliResult<Self> {
        let has_candidate =
            options.recipe.is_some() || options.patch.is_some() || options.delta.is_some();
        if options.compare_before && !has_candidate {
            return Err(error(
                "E_INVALID",
                "--compare-before requires --recipe, --patch, or --delta",
            ));
        }
        let profile = AiProxyProfile::parse(options.profile.as_deref().unwrap_or("ai-edit"))
            .ok_or_else(|| {
                error(
                    "E_INVALID",
                    "Expected --profile ai-triage, ai-edit or ai-detail",
                )
            })?;
        let (recipe, clamped_fields, edit_hash) = resolve_candidate(
            service,
            &options.id,
            options.recipe.as_deref(),
            options.patch.as_deref(),
            options.delta.as_deref(),
        )?;
        Ok(Self {
            profile,
            source: source(&options.source)?,
            recipe,
            clamped_fields,
            edit_hash,
        })
    }

    fn render(&self, service: &Service, options: &ProxyArgs) -> CliResult<neb_core::AiProxyRender> {
        service.render_ai_proxy_ext(
            &options.id,
            self.profile,
            self.source,
            self.recipe.as_ref(),
            options.compare_before,
            options.compare_original,
            options.show_mask.as_deref(),
            options.clip_overlay,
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
    let protected = if args.overwrite {
        service.protected_roots_for_asset(&args.options.id)
    } else {
        Vec::new()
    };
    let outputs =
        Outputs::new_with_overwrite(args.out.as_deref(), None, args.overwrite, &protected)?;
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
    let has_candidate =
        options.recipe.is_some() || options.patch.is_some() || options.delta.is_some();
    if options.profile.is_none()
        && !has_candidate
        && !options.compare_original
        && options.show_mask.is_none()
        && !options.clip_overlay
        && (!args.base64 || args.tier.is_some() || args.prefer_raw || args.uncropped)
    {
        return catalog_preview(service, args);
    }
    let request = Request::parse(service, options)?;
    if args.detail_out.is_some() && request.profile != AiProxyProfile::AiDetail {
        return Err(error(
            "E_INVALID",
            "--detail-out requires --profile ai-detail",
        ));
    }
    let protected = if args.overwrite {
        service.protected_roots_for_asset(&options.id)
    } else {
        Vec::new()
    };
    let outputs = Outputs::new_with_overwrite(
        args.out.as_deref(),
        args.detail_out.as_deref(),
        args.overwrite,
        &protected,
    )?;
    let rendered = request.render(service, options)?;
    outputs.publish(&rendered.jpeg, rendered.detail_crop_jpeg.as_deref())?;
    let mut payload = json!({
        "id": options.id,
        "profile": request.profile.as_str(),
        "source_kind": rendered.source_kind,
        "compare_before": options.compare_before,
        "compare_original": options.compare_original,
        "edit_hash": request.edit_hash,
        "out": args.out.as_deref().map(Path::to_string_lossy),
        "detail_out": args.detail_out.as_deref().map(Path::to_string_lossy),
        "mime": "image/jpeg",
        "width": rendered.width,
        "height": rendered.height,
        "bytes": rendered.jpeg.len(),
        "analysis": rendered.analysis,
        "critic": rendered.critic,
    });
    if options.show_mask.is_some() {
        payload["shown_masks"] = json!(rendered.shown_masks);
    }
    if !rendered.missing_semantic_packs.is_empty() {
        payload["missing_semantic_packs"] = json!(rendered.missing_semantic_packs);
    }
    if !request.clamped_fields.is_empty() {
        payload["clamped_fields"] = json!(request.clamped_fields);
    }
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
    let request = Request::parse(service, options)?;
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
        "edit_hash": request.edit_hash,
        "focus": focus,
        "analysis": rendered.analysis,
        "critic": rendered.critic,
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

fn parse_boxes_shorthand(raw: &str) -> CliResult<Vec<InspectRegionSpec>> {
    let mut specs = Vec::new();
    for entry in raw.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        let (id, coords_str) = entry.split_once(':').ok_or_else(|| {
            error(
                "E_INVALID",
                format!("Expected name:x,y,w,h or name:x,y in --boxes, got '{entry}'"),
            )
        })?;
        let nums: Vec<f64> = coords_str
            .split(',')
            .map(|p| {
                p.trim().parse::<f64>().map_err(|_| {
                    error(
                        "E_INVALID",
                        format!("Invalid coordinate in --boxes entry '{entry}'"),
                    )
                })
            })
            .collect::<CliResult<Vec<_>>>()?;
        match nums.as_slice() {
            [x, y, w, h] => specs.push(InspectRegionSpec {
                id: id.trim().to_owned(),
                bbox: Some([*x, *y, *w, *h]),
                point: None,
            }),
            [px, py] => specs.push(InspectRegionSpec {
                id: id.trim().to_owned(),
                bbox: None,
                point: Some([*px, *py]),
            }),
            _ => {
                return Err(error(
                    "E_INVALID",
                    format!("Expected 2 (x,y) or 4 (x,y,w,h) numbers in --boxes entry '{entry}'"),
                ));
            }
        }
    }
    if specs.is_empty() || specs.len() > 4 {
        return Err(error("E_INVALID", "--boxes requires 1 to 4 regions"));
    }
    Ok(specs)
}

pub(crate) fn inspect(service: &Service, args: &InspectArgs) -> CliResult<Value> {
    let specs: Vec<InspectRegionSpec> = if let Some(ref raw_boxes) = args.boxes {
        parse_boxes_shorthand(raw_boxes)?
    } else if let Some(ref raw_regions) = args.regions {
        let val = input::json_value(raw_regions)?;
        serde_json::from_value(val).map_err(|e| {
            error(
                "E_INVALID",
                format!("Expected JSON array of regions [{{id, box|point}}]: {e}"),
            )
        })?
    } else {
        return Err(error("E_INVALID", "inspect requires --boxes or --regions"));
    };

    let mode = source(&args.source)?;
    let (candidate, clamped_fields, edit_hash) = resolve_candidate(
        service,
        &args.id,
        args.recipe.as_deref(),
        args.patch.as_deref(),
        args.delta.as_deref(),
    )?;
    let protected = if args.overwrite {
        service.protected_roots_for_asset(&args.id)
    } else {
        Vec::new()
    };
    let outputs =
        Outputs::new_with_overwrite(args.out.as_deref(), None, args.overwrite, &protected)?;
    let rendered = service.inspect_regions(
        &args.id,
        mode,
        candidate.as_ref(),
        &specs,
        args.out.is_some(),
    )?;
    if let Some(ref jpeg) = rendered.sheet_jpeg {
        outputs.publish(jpeg, None)?;
    }

    let mut payload = json!({
        "id": args.id,
        "source_kind": rendered.source_kind,
        "edit_hash": edit_hash,
        "out": args.out.as_deref().map(Path::to_string_lossy),
        "sheet_width": rendered.sheet_width,
        "sheet_height": rendered.sheet_height,
        "regions": rendered.regions,
        "contrast_ratios": rendered.contrast_ratios,
    });
    if !clamped_fields.is_empty() {
        payload["clamped_fields"] = json!(clamped_fields);
    }
    Ok(payload)
}

pub(crate) fn sample(service: &Service, args: &SampleArgs) -> CliResult<Value> {
    let coords: Vec<f64> = args
        .point
        .split(',')
        .map(|s| {
            s.trim()
                .parse::<f64>()
                .map_err(|_| error("E_INVALID", "Expected --point x,y as two numbers in 0..1"))
        })
        .collect::<CliResult<Vec<_>>>()?;
    let [px, py] = coords.as_slice() else {
        return Err(error(
            "E_INVALID",
            "Expected --point x,y as two numbers in 0..1",
        ));
    };
    let mode = source(&args.source)?;
    let (candidate, clamped_fields, edit_hash) = resolve_candidate(
        service,
        &args.id,
        args.recipe.as_deref(),
        args.patch.as_deref(),
        args.delta.as_deref(),
    )?;
    let (sampled, source_kind) =
        service.sample_point(&args.id, mode, candidate.as_ref(), *px, *py, args.radius)?;
    let mut payload = json!({
        "id": args.id,
        "source_kind": source_kind,
        "edit_hash": edit_hash,
        "sample": sampled,
    });
    if !clamped_fields.is_empty() {
        payload["clamped_fields"] = json!(clamped_fields);
    }
    Ok(payload)
}

pub(crate) fn variants(service: &Service, args: &VariantsArgs) -> CliResult<Value> {
    let use_patches = !args.patches.is_empty();
    let raw_specs = if use_patches {
        &args.patches
    } else {
        &args.recipes
    };
    // Expand `@a.json,@b.json` shorthand while keeping inline JSON objects (which contain commas) intact.
    let mut specs: Vec<String> = Vec::new();
    for item in raw_specs {
        let trimmed = item.trim();
        if let Some(rest) = trimmed.strip_prefix('@') {
            if rest.contains(',') && !Path::new(rest).exists() {
                for part in trimmed.split(',') {
                    let p = part.trim();
                    if !p.is_empty() {
                        specs.push(p.to_owned());
                    }
                }
                continue;
            }
        }
        specs.push(item.clone());
    }
    if specs.is_empty() || specs.len() > 3 {
        return Err(error(
            "E_INVALID",
            "variants requires 1 to 3 --patches or --recipes specs",
        ));
    }
    let mode = source(&args.source)?;
    let mut candidates: Vec<(String, EditRecipe)> = Vec::with_capacity(specs.len());
    for (idx, raw) in specs.iter().enumerate() {
        let label = raw
            .strip_prefix('@')
            .and_then(|p| Path::new(p).file_stem().and_then(|s| s.to_str()))
            .map(str::to_owned)
            .unwrap_or_else(|| format!("v{}", idx + 1));
        let (resolved, _, _) = if use_patches {
            resolve_candidate(service, &args.id, None, Some(raw.as_str()), None)?
        } else {
            resolve_candidate(service, &args.id, Some(raw.as_str()), None, None)?
        };
        candidates.push((label, resolved.unwrap_or_default()));
    }
    let protected = if args.overwrite {
        service.protected_roots_for_asset(&args.id)
    } else {
        Vec::new()
    };
    let outputs =
        Outputs::new_with_overwrite(Some(args.out.as_path()), None, args.overwrite, &protected)?;
    let rendered = service.render_variants_grid(&args.id, mode, &candidates, args.tile)?;
    outputs.publish(&rendered.jpeg, None)?;
    Ok(json!({
        "id": args.id,
        "source_kind": rendered.source_kind,
        "out": args.out.to_string_lossy(),
        "width": rendered.width,
        "height": rendered.height,
        "bytes": rendered.jpeg.len(),
        "variants": rendered.variants,
    }))
}
