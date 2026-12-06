//! AI-native Vision Proxy helpers for `neb` CLI:
//! - `--profile ai-triage|ai-edit|ai-detail` token-efficient sRGB proxies
//! - `--recipe <json|@file>` sandbox rendering without catalog mutation
//! - `--compare-before` side-by-side Before/After verification sprite
//! - `neb contact-sheet` (up to 16 numbered tiles in 1 JPEG + JSON manifest)
//! - `neb ai-context` (single-call context bundle for multimodal AI Agents)

use std::{
    fs,
    path::{Path, PathBuf},
};

use neb_core::{AiProxyProfile, AiProxySource, EditRecipe};
use neb_service::{CommandError, Service};
use serde_json::{json, Value};

pub fn parse_recipe_arg(raw: &str) -> Result<EditRecipe, CommandError> {
    let trimmed = raw.trim();
    let json_text = if let Some(file_path) = trimmed.strip_prefix('@') {
        fs::read_to_string(file_path).map_err(|err| CommandError {
            code: "E_INVALID",
            message: format!("Cannot read recipe file {file_path}: {err}"),
        })?
    } else {
        trimmed.to_owned()
    };
    let mut recipe: EditRecipe = serde_json::from_str(&json_text).map_err(|err| CommandError {
        code: "E_INVALID",
        message: format!("Invalid --recipe JSON: {err}"),
    })?;
    recipe.canonicalize();
    recipe.validate().map_err(|err| CommandError {
        code: "E_INVALID",
        message: format!("{err:#}"),
    })?;
    Ok(recipe)
}

pub fn encode_base64(input: &[u8]) -> String {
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

#[allow(clippy::too_many_arguments)]
pub fn run_ai_preview(
    service: &Service,
    id: &str,
    profile_raw: &str,
    source_raw: &str,
    recipe_raw: Option<&str>,
    compare_before: bool,
    out: Option<&Path>,
    detail_out: Option<&Path>,
    as_base64: bool,
) -> Result<Option<Value>, CommandError> {
    let profile = AiProxyProfile::parse(profile_raw).ok_or_else(|| CommandError {
        code: "E_INVALID",
        message: format!(
            "E_INVALID: Unknown --profile {profile_raw} (expected ai-triage, ai-edit, or ai-detail)"
        ),
    })?;
    let source_mode = AiProxySource::parse(source_raw).ok_or_else(|| CommandError {
        code: "E_INVALID",
        message: format!(
            "E_INVALID: Unknown --source {source_raw} (expected auto, raw, or embedded)"
        ),
    })?;
    let sandbox_recipe = match recipe_raw {
        Some(raw) => Some(parse_recipe_arg(raw)?),
        None => None,
    };
    let rendered = service.render_ai_proxy(
        id,
        profile,
        source_mode,
        sandbox_recipe.as_ref(),
        compare_before,
    )?;

    if let Some(path) = out {
        fs::write(path, &rendered.jpeg).map_err(|err| CommandError {
            code: "E_OPERATION",
            message: format!("Cannot write {}: {err}", path.display()),
        })?;
    }
    if let (Some(detail_bytes), Some(d_path)) = (&rendered.detail_crop_jpeg, detail_out) {
        fs::write(d_path, detail_bytes).map_err(|err| CommandError {
            code: "E_OPERATION",
            message: format!("Cannot write {}: {err}", d_path.display()),
        })?;
    }

    if as_base64 || out.is_none() {
        let mut payload = json!({
            "id": id,
            "profile": profile.as_str(),
            "source_kind": rendered.source_kind,
            "compare_before": compare_before,
            "mime": "image/jpeg",
            "width": rendered.width,
            "height": rendered.height,
            "bytes": rendered.jpeg.len(),
            "analysis": rendered.analysis,
        });
        if as_base64 {
            payload["base64"] = json!(encode_base64(&rendered.jpeg));
            if let (Some(detail_bytes), Some((dw, dh))) =
                (&rendered.detail_crop_jpeg, rendered.detail_crop_size)
            {
                payload["detail_crop"] = json!({
                    "mime": "image/jpeg",
                    "width": dw,
                    "height": dh,
                    "bytes": detail_bytes.len(),
                    "base64": encode_base64(detail_bytes),
                });
            }
        }
        return Ok(Some(payload));
    }

    Ok(Some(json!({
        "id": id,
        "profile": profile.as_str(),
        "source_kind": rendered.source_kind,
        "out": out.map(|p| p.to_string_lossy().into_owned()),
        "detail_out": detail_out.filter(|_| rendered.detail_crop_jpeg.is_some()).map(|p| p.to_string_lossy().into_owned()),
        "width": rendered.width,
        "height": rendered.height,
        "bytes": rendered.jpeg.len(),
        "analysis": rendered.analysis,
    })))
}

pub fn run_contact_sheet(
    service: &Service,
    ids_csv: &str,
    tile: u32,
    out: &Path,
) -> Result<Value, CommandError> {
    let ids: Vec<String> = ids_csv
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    let (jpeg, width, height, manifest) = service.render_contact_sheet(&ids, tile)?;
    fs::write(out, &jpeg).map_err(|err| CommandError {
        code: "E_OPERATION",
        message: format!("Cannot write {}: {err}", out.display()),
    })?;
    Ok(json!({
        "out": out.to_string_lossy(),
        "width": width,
        "height": height,
        "bytes": jpeg.len(),
        "count": manifest.len(),
        "tiles": manifest,
    }))
}

pub fn run_ai_context(
    service: &Service,
    id: &str,
    profile_raw: &str,
    source_raw: &str,
    recipe_raw: Option<&str>,
    compare_before: bool,
    out_dir: &Path,
) -> Result<Value, CommandError> {
    let profile = AiProxyProfile::parse(profile_raw).ok_or_else(|| CommandError {
        code: "E_INVALID",
        message: format!(
            "E_INVALID: Unknown --profile {profile_raw} (expected ai-triage, ai-edit, or ai-detail)"
        ),
    })?;
    let source_mode = AiProxySource::parse(source_raw).ok_or_else(|| CommandError {
        code: "E_INVALID",
        message: format!(
            "E_INVALID: Unknown --source {source_raw} (expected auto, raw, or embedded)"
        ),
    })?;
    let sandbox_recipe = match recipe_raw {
        Some(raw) => Some(parse_recipe_arg(raw)?),
        None => None,
    };
    fs::create_dir_all(out_dir).map_err(|err| CommandError {
        code: "E_OPERATION",
        message: format!("Cannot create {}: {err}", out_dir.display()),
    })?;

    let asset = service.execute("asset.get", json!({"id": id}))?;
    let focus = service.execute("asset.focus", json!({"id": id})).ok();
    let optical = service
        .execute("edit.analyze", json!({"id": id}))
        .ok()
        .and_then(|v| v.get("optical").cloned());
    let rendered = service.render_ai_proxy(
        id,
        profile,
        source_mode,
        sandbox_recipe.as_ref(),
        compare_before,
    )?;

    let main_name = if compare_before {
        format!("{id}_{}_compare.jpg", profile.as_str())
    } else {
        format!("{id}_{}.jpg", profile.as_str())
    };
    let main_path: PathBuf = out_dir.join(main_name);
    fs::write(&main_path, &rendered.jpeg).map_err(|err| CommandError {
        code: "E_OPERATION",
        message: format!("Cannot write {}: {err}", main_path.display()),
    })?;

    let detail_path = if let Some(detail_bytes) = &rendered.detail_crop_jpeg {
        let p = out_dir.join(format!("{id}_detail_1to1.jpg"));
        fs::write(&p, detail_bytes).map_err(|err| CommandError {
            code: "E_OPERATION",
            message: format!("Cannot write {}: {err}", p.display()),
        })?;
        Some(p)
    } else {
        None
    };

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
        "proxy": {
            "profile": profile.as_str(),
            "source_kind": rendered.source_kind,
            "compare_before": compare_before,
            "path": main_path.to_string_lossy(),
            "width": rendered.width,
            "height": rendered.height,
            "bytes": rendered.jpeg.len(),
            "detail_path": detail_path.map(|p| p.to_string_lossy().into_owned()),
            "detail_size": rendered.detail_crop_size,
        }
    }))
}
