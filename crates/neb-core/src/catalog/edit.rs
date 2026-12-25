use anyhow::{bail, ensure, Context, Result};
use chrono::Utc;
use rusqlite::{params, OptionalExtension, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::{Crop, EditBatchSummary, EditPreset, EditRecipe, EditSnapshot};

use super::{id, parse, Core};

const DEFAULT_PRESET_SECTIONS: &[&str] = &["wb", "tone", "curve", "color", "hsl", "detail"];

#[derive(Debug, Serialize, Deserialize)]
struct BatchEditItem {
    asset_id: String,
    before_edit_json: Option<String>,
    before_crop_json: Option<String>,
    after_edit_json: Option<String>,
    after_crop_json: Option<String>,
}

fn validate_source(source: &str) -> Result<()> {
    ensure!(
        matches!(source, "user" | "auto" | "ai"),
        "E_INVALID: Source must be user, auto or ai"
    );
    Ok(())
}

fn validate_sections(sections: &[String]) -> Result<()> {
    for section in sections {
        ensure!(
            section == "all" || crate::edit::EDIT_SECTIONS.contains(&section.as_str()),
            "E_INVALID: Unknown edit section {section}"
        );
    }
    Ok(())
}

fn parse_effective_edit_columns(
    edit_json: Option<&str>,
    crop_json: Option<&str>,
) -> Result<Option<EditRecipe>> {
    let mut recipe = match edit_json {
        Some(raw) => Some(serde_json::from_str::<EditRecipe>(raw)?),
        None => None,
    };
    let crop = match crop_json {
        Some(raw) => Some(serde_json::from_str::<Crop>(raw)?),
        None => None,
    };
    match (&mut recipe, crop) {
        (Some(edit), Some(c)) => {
            if edit.geometry.crop.is_none() {
                edit.geometry.crop = Some(c);
            }
        }
        (None, Some(c)) => {
            recipe = Some(EditRecipe::from_crop(c));
        }
        _ => {}
    }
    if let Some(mut edit) = recipe {
        edit.canonicalize();
        return Ok((!edit.is_identity()).then_some(edit));
    }
    Ok(None)
}

fn serialize_synced_edit(recipe: Option<EditRecipe>) -> Result<(Option<String>, Option<String>)> {
    let normalized = match recipe {
        Some(r) => r.into_non_identity()?,
        None => None,
    };
    match normalized {
        Some(edit) => {
            let crop_json = edit
                .geometry
                .crop
                .map(|c| serde_json::to_string(&c))
                .transpose()?;
            let edit_json = Some(serde_json::to_string(&edit)?);
            Ok((edit_json, crop_json))
        }
        None => Ok((None, None)),
    }
}

/// A paired RAW becoming edited (or unedited) changes the representative even
/// when no file or mark changed. All writers, including XMP, must invalidate
/// the same structural revision in the transaction that writes the recipe.
pub(super) fn invalidate_pair_edit_change(
    tx: &Transaction<'_>,
    asset_id: &str,
    will_have_edits: bool,
) -> Result<()> {
    tx.prepare_cached(
        "UPDATE catalog_revision SET structural_value=structural_value+1
         WHERE id=1 AND EXISTS(
            SELECT 1 FROM assets a JOIN libraries l ON l.id=a.library_id
            WHERE a.id=?1 AND l.pair_raw_jpeg=1
            AND (a.kind='raw' OR lower(a.extension) IN ('jpg','jpeg'))
            AND (a.edit_json IS NOT NULL OR a.crop_json IS NOT NULL) <> ?2
         )",
    )?
    .execute(params![asset_id, will_have_edits])?;
    Ok(())
}

fn persist_asset_edit_tx(
    tx: &Transaction<'_>,
    asset_id: &str,
    edit_json: Option<&str>,
    crop_json: Option<&str>,
) -> Result<()> {
    invalidate_pair_edit_change(tx, asset_id, edit_json.is_some() || crop_json.is_some())?;
    let changed = tx
        .prepare_cached(
            "UPDATE assets SET edit_json=?1, crop_json=?2 WHERE id=?3 AND trashed_at IS NULL",
        )?
        .execute(params![edit_json, crop_json, asset_id])?;
    ensure!(changed == 1, "E_NOT_FOUND: Asset does not exist");
    Ok(())
}

impl Core {
    pub(super) fn dispatch_edit(&self, command: &str, params: Value) -> Result<Option<Value>> {
        let value = match command {
            "edit.get" => self.edit_get(&id(&params)?)?,
            "edit.set" => self.edit_set(params)?,
            "edit.reset" => self.edit_reset(params)?,
            "edit.analyze" => self.edit_analyze(&id(&params)?)?,
            "edit.auto" => self.edit_auto(params)?,
            "edit.batch_auto" => self.edit_batch_auto(params)?,
            "edit.batch_apply" => self.edit_batch_apply(params)?,
            "edit.batch_undo" => self.edit_batch_undo(params)?,
            "edit.batch_list" => self.edit_batch_list(params)?,
            "edit.snapshot.list" => self.edit_snapshot_list(params)?,
            "edit.snapshot.create" => self.edit_snapshot_create(params)?,
            "edit.snapshot.restore" => self.edit_snapshot_restore(&id(&params)?)?,
            "edit.snapshot.delete" => self.edit_snapshot_delete(&id(&params)?)?,
            "edit.preset.list" => self.edit_preset_list(params)?,
            "edit.preset.save" => self.edit_preset_save(params)?,
            "edit.preset.delete" => self.edit_preset_delete(&id(&params)?)?,
            _ => return Ok(None),
        };
        Ok(Some(value))
    }

    /// Synchronizes legacy `asset.crop` / `asset.reset_crop` into both `crop_json` and `edit_json`.
    pub(super) fn set_asset_crop_synced(
        &self,
        asset_id: &str,
        crop: Option<Crop>,
    ) -> Result<Value> {
        if let Some(c) = crop {
            c.validate()?;
        }
        let current = self.asset(asset_id)?;
        ensure!(
            current.kind != "video",
            "E_UNSUPPORTED: 视频暂不支持画面裁剪"
        );
        let mut recipe = current.effective_edit().unwrap_or_default();
        recipe.geometry.crop = crop;
        let (edit_json, crop_json) = serialize_synced_edit(Some(recipe))?;
        {
            let mut db = self.db()?;
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            persist_asset_edit_tx(&tx, asset_id, edit_json.as_deref(), crop_json.as_deref())?;
            tx.commit()?;
        }
        self.previews.remove_prefix(&format!("{asset_id}:"));
        self.sync_xmp_if_enabled(&[asset_id.to_owned()]);
        Ok(serde_json::to_value(self.asset(asset_id)?)?)
    }

    fn edit_get(&self, asset_id: &str) -> Result<Value> {
        let asset = self.asset(asset_id)?;
        let effective = asset.effective_edit();
        let mut external_xmp_advanced = asset.external_xmp_advanced;
        if !external_xmp_advanced {
            if let Ok(path) = self.checked_asset_path(&asset) {
                if let Ok(Some(sidecar)) = crate::xmp::read_sidecar_for_image(&path) {
                    external_xmp_advanced = sidecar.has_external_advanced;
                }
            }
        }
        let edit_hash = effective.as_ref().map(EditRecipe::stable_hash);
        Ok(json!({
            "id": asset.id,
            "edit": effective,
            "has_edits": effective.is_some(),
            "edit_hash": edit_hash,
            "external_xmp_advanced": external_xmp_advanced,
        }))
    }

    fn edit_analyze(&self, asset_id: &str) -> Result<Value> {
        let asset = self.asset(asset_id)?;
        ensure!(
            asset.kind != "video",
            "E_UNSUPPORTED: 视频暂不支持图像诊断分析"
        );
        let path = self.checked_asset_path(&asset)?;
        let effective = asset.effective_edit();
        let analysis =
            crate::imaging::analyze_image_file(&path, effective.as_ref(), &asset.metadata)?;
        let optical = crate::imaging::analyze_optical_file(
            &path,
            &asset.metadata,
            &asset.kind,
            &asset.extension,
        )?;
        Ok(json!({
            "id": asset.id,
            "analysis": analysis,
            "optical": optical,
        }))
    }

    fn edit_auto(&self, params: Value) -> Result<Value> {
        #[derive(Deserialize)]
        struct AutoArgs {
            id: String,
            #[serde(default)]
            actions: Vec<String>,
            #[serde(default)]
            style: Option<String>,
            #[serde(default)]
            strength: Option<f64>,
            #[serde(default)]
            target_param: Option<String>,
            #[serde(default)]
            apply: Option<bool>,
            #[serde(default)]
            force_optics_on_jpeg: Option<bool>,
        }
        let args: AutoArgs = parse(params)?;
        ensure!(!args.id.is_empty(), "E_INVALID: Asset id is required");
        let current = self.asset(&args.id)?;
        ensure!(
            current.kind != "video",
            "E_UNSUPPORTED: 视频暂不支持一键智能编辑"
        );
        let path = self.checked_asset_path(&current)?;
        let optical = crate::imaging::analyze_optical_file(
            &path,
            &current.metadata,
            &current.kind,
            &current.extension,
        )?;
        let base_recipe = current.effective_edit().unwrap_or_default();
        let aspect = match (current.width, current.height) {
            (Some(w), Some(h)) if w > 0 && h > 0 => (w as f64) / (h as f64),
            _ => (optical.analyzed_width as f64) / (optical.analyzed_height.max(1) as f64),
        };
        let options = crate::AutoEditOptions {
            actions: args.actions,
            style: crate::AutoStyle::parse(args.style.as_deref()),
            strength: args.strength.unwrap_or(80.0).clamp(0.0, 100.0),
            target_param: args.target_param,
            force_optics_on_jpeg: args.force_optics_on_jpeg.unwrap_or(false),
        };
        let report =
            crate::run_auto_edit(&base_recipe, &optical, &current.metadata, aspect, &options);
        let should_apply = args.apply.unwrap_or(true);
        let updated_asset = if should_apply {
            let (edit_json, crop_json) = serialize_synced_edit(Some(report.recipe.clone()))?;
            {
                let mut db = self.db()?;
                let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
                persist_asset_edit_tx(&tx, &args.id, edit_json.as_deref(), crop_json.as_deref())?;
                tx.commit()?;
            }
            self.previews.remove_prefix(&format!("{}:", args.id));
            self.sync_xmp_if_enabled(std::slice::from_ref(&args.id));
            self.asset(&args.id)?
        } else {
            current
        };
        Ok(json!({
            "id": args.id,
            "applied": should_apply,
            "asset": updated_asset,
            "recipe": report.recipe,
            "applied_actions": report.applied_actions,
            "skipped": report.skipped,
            "optical": report.analysis,
        }))
    }

    /// Commits a per-asset map of computed recipes as one atomic `edit_batches` transaction
    /// (shared by local `edit.batch_auto` and `neb-service` remote batch auto-editing).
    pub fn commit_edit_batch_recipes(
        &self,
        entries: &[(String, Option<EditRecipe>)],
        skipped: &[String],
        label: &str,
        source: &str,
    ) -> Result<Value> {
        validate_source(source)?;
        let label = label.trim();
        let label = if label.is_empty() {
            "批量一键优化"
        } else {
            label
        };
        ensure!(
            label.chars().count() <= 120,
            "E_INVALID: Batch label must be at most 120 characters"
        );
        let batch_id = Uuid::new_v4().to_string();
        let now = Utc::now().to_rfc3339();
        let mut items = Vec::with_capacity(entries.len());
        let mut updated_ids = Vec::with_capacity(entries.len());

        {
            let mut db = self.db()?;
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            for (asset_id, next_recipe) in entries {
                let row: Option<(Option<String>, Option<String>)> = tx
                    .query_row(
                        "SELECT crop_json, edit_json FROM assets WHERE id=?1 AND trashed_at IS NULL",
                        [asset_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let Some((before_crop_json, before_edit_json)) = row else {
                    bail!("E_NOT_FOUND: Asset {asset_id} does not exist");
                };
                let (after_edit_json, after_crop_json) =
                    serialize_synced_edit(next_recipe.clone())?;
                persist_asset_edit_tx(
                    &tx,
                    asset_id,
                    after_edit_json.as_deref(),
                    after_crop_json.as_deref(),
                )?;
                items.push(BatchEditItem {
                    asset_id: asset_id.clone(),
                    before_edit_json,
                    before_crop_json,
                    after_edit_json,
                    after_crop_json,
                });
                updated_ids.push(asset_id.clone());
            }
            if !items.is_empty() {
                let items_json = serde_json::to_string(&items)?;
                tx.execute(
                    "INSERT INTO edit_batches(id, label, source, items_json, undone, created_at)
                     VALUES(?1, ?2, ?3, ?4, 0, ?5)",
                    params![batch_id, label, source, items_json, now],
                )?;
            }
            tx.commit()?;
        }

        for asset_id in &updated_ids {
            self.previews.remove_prefix(&format!("{asset_id}:"));
        }
        if !updated_ids.is_empty() {
            self.sync_xmp_if_enabled(&updated_ids);
        }
        Ok(json!({
            "batch_id": if updated_ids.is_empty() { Value::Null } else { json!(batch_id) },
            "updated": updated_ids.len(),
            "skipped": skipped,
        }))
    }

    fn edit_batch_auto(&self, params: Value) -> Result<Value> {
        #[derive(Deserialize)]
        struct BatchAutoArgs {
            ids: Vec<String>,
            #[serde(default)]
            actions: Vec<String>,
            #[serde(default)]
            style: Option<String>,
            #[serde(default)]
            strength: Option<f64>,
            #[serde(default)]
            label: Option<String>,
            #[serde(default)]
            source: Option<String>,
            #[serde(default)]
            force_optics_on_jpeg: Option<bool>,
        }
        let args: BatchAutoArgs = parse(params)?;
        ensure!(
            (1..=1000).contains(&args.ids.len()),
            "E_INVALID: A batch must contain 1 to 1000 assets"
        );
        let source = args.source.unwrap_or_else(|| "auto".to_owned());
        validate_source(&source)?;
        let label = args.label.unwrap_or_else(|| "批量一键优化".to_owned());
        let options = crate::AutoEditOptions {
            actions: args.actions,
            style: crate::AutoStyle::parse(args.style.as_deref()),
            strength: args.strength.unwrap_or(80.0).clamp(0.0, 100.0),
            target_param: None,
            force_optics_on_jpeg: args.force_optics_on_jpeg.unwrap_or(false),
        };

        let mut unique_ids = Vec::with_capacity(args.ids.len());
        for raw_id in &args.ids {
            if !unique_ids.contains(raw_id) {
                unique_ids.push(raw_id.clone());
            }
        }

        let mut computed = Vec::new();
        let mut skipped = Vec::new();
        for asset_id in &unique_ids {
            let asset = self.asset(asset_id)?;
            if asset.kind == "video" {
                skipped.push(asset_id.clone());
                continue;
            }
            let path = self.checked_asset_path(&asset)?;
            let optical = crate::imaging::analyze_optical_file(
                &path,
                &asset.metadata,
                &asset.kind,
                &asset.extension,
            )?;
            let base = asset.effective_edit().unwrap_or_default();
            let aspect = match (asset.width, asset.height) {
                (Some(w), Some(h)) if w > 0 && h > 0 => (w as f64) / (h as f64),
                _ => (optical.analyzed_width as f64) / (optical.analyzed_height.max(1) as f64),
            };
            let report = crate::run_auto_edit(&base, &optical, &asset.metadata, aspect, &options);
            computed.push((asset_id.clone(), Some(report.recipe)));
        }

        self.commit_edit_batch_recipes(&computed, &skipped, &label, &source)
    }

    fn edit_set(&self, params: Value) -> Result<Value> {
        let asset_id = id(&params)?;
        let current = self.asset(&asset_id)?;
        ensure!(
            current.kind != "video",
            "E_UNSUPPORTED: 视频暂不支持调色与裁剪编辑"
        );
        let has_recipe = params.get("recipe").is_some();
        let has_patch = params.get("patch").is_some();
        let has_delta = params.get("delta").is_some();
        let mode_count = usize::from(has_recipe) + usize::from(has_patch) + usize::from(has_delta);
        ensure!(
            mode_count == 1,
            "E_INVALID: edit.set requires exactly one of recipe, patch, or delta"
        );

        let locked_fields: Vec<String> = match params.get("locked_fields") {
            Some(v) if !v.is_null() => serde_json::from_value(v.clone())
                .context("E_INVALID: locked_fields must be an array of strings")?,
            _ => Vec::new(),
        };
        let expected_hash: Option<String> = match params.get("expected_edit_hash") {
            None => None,
            Some(Value::Null) => Some(String::new()),
            Some(Value::String(s)) => Some(s.trim().to_owned()),
            Some(_) => bail!("E_INVALID: expected_edit_hash must be a string or null"),
        };

        let current_effective = current.effective_edit();
        let actual_hash = current_effective.as_ref().map(EditRecipe::stable_hash);
        if let Some(ref exp) = expected_hash {
            let matches = if exp.is_empty() || exp.eq_ignore_ascii_case("none") {
                actual_hash.is_none()
            } else {
                actual_hash.as_deref() == Some(exp.as_str())
            };
            ensure!(
                matches,
                "E_CONFLICT: Asset recipe changed concurrently (expected {}, actual {})",
                if exp.is_empty() { "none" } else { exp.as_str() },
                actual_hash.as_deref().unwrap_or("none")
            );
        }

        let baseline = current_effective.unwrap_or_default();
        let mut clamped_fields: Vec<String> = Vec::new();
        let mut next_mut = if let Some(recipe_val) = params.get("recipe") {
            if recipe_val.is_null() {
                EditRecipe::default()
            } else {
                EditRecipe::from_input(recipe_val.clone())?
            }
        } else if let Some(patch) = params.get("patch") {
            let mut recipe = baseline.clone();
            recipe.merge_patch(patch)?;
            recipe
        } else {
            let delta = params.get("delta").expect("checked above");
            let mut recipe = baseline.clone();
            clamped_fields = recipe.apply_delta(delta)?;
            recipe
        };

        let blocked_locked_fields = if locked_fields.is_empty() {
            Vec::new()
        } else {
            next_mut.enforce_locked_fields(&baseline, &locked_fields)
        };
        let next_recipe = next_mut.into_non_identity()?;
        let next_hash = next_recipe.as_ref().map(EditRecipe::stable_hash);

        let (edit_json, crop_json) = serialize_synced_edit(next_recipe)?;
        {
            let mut db = self.db()?;
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            if expected_hash.is_some() {
                let row: Option<(Option<String>, Option<String>)> = tx
                    .query_row(
                        "SELECT crop_json, edit_json FROM assets WHERE id=?1 AND trashed_at IS NULL",
                        [&asset_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let Some((cur_crop, cur_edit)) = row else {
                    bail!("E_NOT_FOUND: Asset does not exist");
                };
                let cur_eff =
                    parse_effective_edit_columns(cur_edit.as_deref(), cur_crop.as_deref())?;
                let tx_hash = cur_eff.as_ref().map(EditRecipe::stable_hash);
                ensure!(
                    tx_hash == actual_hash,
                    "E_CONFLICT: Asset recipe changed concurrently during commit"
                );
            }
            persist_asset_edit_tx(&tx, &asset_id, edit_json.as_deref(), crop_json.as_deref())?;
            tx.commit()?;
        }
        self.previews.remove_prefix(&format!("{asset_id}:"));
        self.sync_xmp_if_enabled(std::slice::from_ref(&asset_id));
        let mut out = serde_json::to_value(self.asset(&asset_id)?)?;
        if let Some(map) = out.as_object_mut() {
            map.insert("edit_hash".into(), json!(next_hash));
            if !clamped_fields.is_empty() {
                map.insert("clamped_fields".into(), json!(clamped_fields));
            }
            if !blocked_locked_fields.is_empty() {
                map.insert("blocked_locked_fields".into(), json!(blocked_locked_fields));
            }
        }
        Ok(out)
    }

    fn edit_reset(&self, params: Value) -> Result<Value> {
        #[derive(Deserialize)]
        struct ResetArgs {
            id: String,
            #[serde(default)]
            sections: Vec<String>,
        }
        let args: ResetArgs = parse(params)?;
        ensure!(!args.id.is_empty(), "E_INVALID: Asset id is required");
        validate_sections(&args.sections)?;
        let current = self.asset(&args.id)?;
        let next_recipe = if args.sections.is_empty() || args.sections.iter().any(|s| s == "all") {
            None
        } else {
            let mut recipe = current.effective_edit().unwrap_or_default();
            recipe.reset_sections(&args.sections)?;
            recipe.into_non_identity()?
        };
        let (edit_json, crop_json) = serialize_synced_edit(next_recipe)?;
        {
            let mut db = self.db()?;
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            persist_asset_edit_tx(&tx, &args.id, edit_json.as_deref(), crop_json.as_deref())?;
            tx.commit()?;
        }
        self.previews.remove_prefix(&format!("{}:", args.id));
        self.sync_xmp_if_enabled(std::slice::from_ref(&args.id));
        Ok(serde_json::to_value(self.asset(&args.id)?)?)
    }

    fn edit_batch_apply(&self, params: Value) -> Result<Value> {
        fn deserialize_some_value<'de, D>(
            deserializer: D,
        ) -> std::result::Result<Option<Value>, D::Error>
        where
            D: serde::Deserializer<'de>,
        {
            Value::deserialize(deserializer).map(Some)
        }
        #[derive(Deserialize)]
        struct BatchApplyItemArg {
            id: String,
            #[serde(default, deserialize_with = "deserialize_some_value")]
            recipe: Option<Value>,
            #[serde(default)]
            patch: Option<Value>,
            #[serde(default)]
            delta: Option<Value>,
            #[serde(default)]
            sections: Vec<String>,
            #[serde(default)]
            locked_fields: Vec<String>,
        }
        #[derive(Deserialize)]
        struct BatchApplyArgs {
            #[serde(default)]
            ids: Vec<String>,
            #[serde(default)]
            items: Vec<BatchApplyItemArg>,
            #[serde(default, deserialize_with = "deserialize_some_value")]
            recipe: Option<Value>,
            #[serde(default)]
            patch: Option<Value>,
            #[serde(default)]
            delta: Option<Value>,
            #[serde(default)]
            sections: Vec<String>,
            #[serde(default)]
            locked_fields: Vec<String>,
            #[serde(default)]
            label: Option<String>,
            #[serde(default)]
            source: Option<String>,
        }
        #[derive(Clone)]
        enum ResolvedTargetSpec {
            Reset,
            Recipe(Box<EditRecipe>),
            Patch(Value),
            Delta(Value),
        }
        struct ResolvedBatchEntry {
            asset_id: String,
            spec: ResolvedTargetSpec,
            sections: Vec<String>,
            locked_fields: Vec<String>,
        }
        fn parse_spec(
            recipe: Option<&Value>,
            patch: Option<&Value>,
            delta: Option<&Value>,
        ) -> Result<ResolvedTargetSpec> {
            ensure!(
                recipe.is_some() || patch.is_some() || delta.is_some(),
                "E_INVALID: edit.batch_apply requires recipe, patch, or delta"
            );
            match (recipe, patch, delta) {
                (Some(v), _, _) if v.is_null() => Ok(ResolvedTargetSpec::Reset),
                (Some(v), _, _) => {
                    let r = EditRecipe::from_input(v.clone())?;
                    Ok(ResolvedTargetSpec::Recipe(Box::new(r)))
                }
                (None, Some(p), _) => {
                    ensure!(p.is_object(), "E_INVALID: Edit patch must be a JSON object");
                    Ok(ResolvedTargetSpec::Patch(p.clone()))
                }
                (None, None, Some(d)) => {
                    ensure!(d.is_object(), "E_INVALID: Edit delta must be a JSON object");
                    Ok(ResolvedTargetSpec::Delta(d.clone()))
                }
                (None, None, None) => unreachable!(),
            }
        }

        let args: BatchApplyArgs = parse(params)?;
        ensure!(
            args.ids.is_empty() || args.items.is_empty(),
            "E_INVALID: Specify either ids (shared patch/recipe) or items (per-asset recipes/patches), not both"
        );
        validate_sections(&args.sections)?;
        let source = args.source.unwrap_or_else(|| "user".to_owned());
        validate_source(&source)?;
        let label = args
            .label
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("批量编辑")
            .to_owned();
        ensure!(
            label.chars().count() <= 120,
            "E_INVALID: Batch label must be at most 120 characters"
        );

        let mut entries: Vec<ResolvedBatchEntry> = Vec::new();
        if !args.items.is_empty() {
            ensure!(
                (1..=1000).contains(&args.items.len()),
                "E_INVALID: A batch must contain 1 to 1000 assets"
            );
            let mut seen = std::collections::HashSet::with_capacity(args.items.len());
            for item in &args.items {
                ensure!(!item.id.trim().is_empty(), "E_INVALID: Item id is required");
                ensure!(
                    seen.insert(item.id.clone()),
                    "E_INVALID: Duplicate asset id {} in edit.batch_apply items",
                    item.id
                );
                let item_sections = if item.sections.is_empty() {
                    args.sections.clone()
                } else {
                    validate_sections(&item.sections)?;
                    item.sections.clone()
                };
                let spec = parse_spec(
                    item.recipe.as_ref().or(args.recipe.as_ref()),
                    item.patch.as_ref().or(args.patch.as_ref()),
                    item.delta.as_ref().or(args.delta.as_ref()),
                )?;
                let mut merged_locks = args.locked_fields.clone();
                for lf in &item.locked_fields {
                    if !merged_locks.contains(lf) {
                        merged_locks.push(lf.clone());
                    }
                }
                entries.push(ResolvedBatchEntry {
                    asset_id: item.id.clone(),
                    spec,
                    sections: item_sections,
                    locked_fields: merged_locks,
                });
            }
        } else {
            ensure!(
                (1..=1000).contains(&args.ids.len()),
                "E_INVALID: A batch must contain 1 to 1000 assets"
            );
            // Validate shared recipe/patch/delta once up front and clone for each target asset.
            let shared_spec = parse_spec(
                args.recipe.as_ref(),
                args.patch.as_ref(),
                args.delta.as_ref(),
            )?;
            let mut unique_ids = Vec::with_capacity(args.ids.len());
            for raw_id in &args.ids {
                if !unique_ids.contains(raw_id) {
                    unique_ids.push(raw_id.clone());
                }
            }
            for asset_id in unique_ids {
                entries.push(ResolvedBatchEntry {
                    asset_id,
                    spec: shared_spec.clone(),
                    sections: args.sections.clone(),
                    locked_fields: args.locked_fields.clone(),
                });
            }
        }

        let batch_id = Uuid::new_v4().to_string();
        let now = Utc::now().to_rfc3339();
        let mut items = Vec::new();
        let mut updated_ids = Vec::new();
        let mut skipped = Vec::new();
        let mut blocked_locked_by_asset: std::collections::BTreeMap<String, Vec<String>> =
            std::collections::BTreeMap::new();

        {
            let mut db = self.db()?;
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            for entry in &entries {
                let asset_id = &entry.asset_id;
                let row: Option<(String, Option<String>, Option<String>)> = tx
                    .query_row(
                        "SELECT kind, crop_json, edit_json FROM assets WHERE id=?1 AND trashed_at IS NULL",
                        [asset_id],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?;
                let Some((kind, before_crop_json, before_edit_json)) = row else {
                    bail!("E_NOT_FOUND: Asset {asset_id} does not exist");
                };
                if kind == "video" {
                    skipped.push(asset_id.clone());
                    continue;
                }
                let before_effective = parse_effective_edit_columns(
                    before_edit_json.as_deref(),
                    before_crop_json.as_deref(),
                )?;
                let baseline = before_effective.clone().unwrap_or_default();
                let mut next_mut = match &entry.spec {
                    ResolvedTargetSpec::Reset => {
                        if entry.sections.is_empty() || entry.sections.iter().any(|s| s == "all") {
                            EditRecipe::default()
                        } else {
                            let mut base = baseline.clone();
                            base.reset_sections(&entry.sections)?;
                            base
                        }
                    }
                    ResolvedTargetSpec::Recipe(src) => {
                        if entry.sections.is_empty() || entry.sections.iter().any(|s| s == "all") {
                            (**src).clone()
                        } else {
                            let mut base = baseline.clone();
                            base.apply_sections(src, &entry.sections)?;
                            base
                        }
                    }
                    ResolvedTargetSpec::Patch(patch) => {
                        let mut base = baseline.clone();
                        base.merge_patch(patch)?;
                        base
                    }
                    ResolvedTargetSpec::Delta(delta) => {
                        let mut base = baseline.clone();
                        base.apply_delta(delta)?;
                        base
                    }
                };
                if !entry.locked_fields.is_empty() {
                    let blocked = next_mut.enforce_locked_fields(&baseline, &entry.locked_fields);
                    if !blocked.is_empty() {
                        blocked_locked_by_asset.insert(asset_id.clone(), blocked);
                    }
                }
                let next_recipe = next_mut.into_non_identity()?;
                let (after_edit_json, after_crop_json) = serialize_synced_edit(next_recipe)?;
                persist_asset_edit_tx(
                    &tx,
                    asset_id,
                    after_edit_json.as_deref(),
                    after_crop_json.as_deref(),
                )?;
                items.push(BatchEditItem {
                    asset_id: asset_id.clone(),
                    before_edit_json,
                    before_crop_json,
                    after_edit_json,
                    after_crop_json,
                });
                updated_ids.push(asset_id.clone());
            }

            if !items.is_empty() {
                let items_json = serde_json::to_string(&items)?;
                tx.execute(
                    "INSERT INTO edit_batches(id, label, source, items_json, undone, created_at)
                     VALUES(?1, ?2, ?3, ?4, 0, ?5)",
                    params![batch_id, label, source, items_json, now],
                )?;
            }
            tx.commit()?;
        }

        for asset_id in &updated_ids {
            self.previews.remove_prefix(&format!("{asset_id}:"));
        }
        if !updated_ids.is_empty() {
            self.sync_xmp_if_enabled(&updated_ids);
        }

        let mut res = json!({
            "batch_id": if updated_ids.is_empty() { Value::Null } else { json!(batch_id) },
            "updated": updated_ids.len(),
            "updated_ids": updated_ids,
            "skipped": skipped,
        });
        if !blocked_locked_by_asset.is_empty() {
            res["blocked_locked_fields"] = json!(blocked_locked_by_asset);
        }
        Ok(res)
    }

    fn edit_batch_undo(&self, params: Value) -> Result<Value> {
        #[derive(Deserialize)]
        struct BatchUndoArgs {
            batch_id: String,
        }
        let args: BatchUndoArgs = parse(params)?;
        ensure!(!args.batch_id.is_empty(), "E_INVALID: batch_id is required");

        let mut restored_ids = Vec::new();
        {
            let mut db = self.db()?;
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let row: Option<(String, bool)> = tx
                .query_row(
                    "SELECT items_json, undone FROM edit_batches WHERE id=?1",
                    [&args.batch_id],
                    |r| Ok((r.get(0)?, r.get::<_, i64>(1)? != 0)),
                )
                .optional()?;
            let Some((items_json, undone)) = row else {
                bail!("E_NOT_FOUND: Edit batch does not exist");
            };
            ensure!(!undone, "E_CONFLICT: Edit batch has already been undone");
            let items: Vec<BatchEditItem> = serde_json::from_str(&items_json)?;
            // An older batch must never overwrite a later edit, including a crop
            // made in a different window or process. Compare the exact columns
            // this batch wrote (including NULLs), not unrelated marks or EXIF.
            {
                let mut check = tx.prepare(
                    "SELECT edit_json IS ?2 AND crop_json IS ?3 FROM assets WHERE id=?1 AND trashed_at IS NULL",
                )?;
                for item in &items {
                    let matches: bool = check
                        .query_row(
                            params![item.asset_id, item.after_edit_json, item.after_crop_json],
                            |row| row.get(0),
                        )
                        .optional()?
                        .with_context(|| {
                            format!(
                                "E_NOT_FOUND: 照片 {} 已不在图库中，整批编辑未撤销。",
                                item.asset_id
                            )
                        })?;
                    ensure!(
                        matches,
                        "E_CONFLICT: 照片 {} 在批量编辑后又被修改。请先撤销后续编辑，再重试整批撤销。",
                        item.asset_id
                    );
                }
            }
            for item in items {
                persist_asset_edit_tx(
                    &tx,
                    &item.asset_id,
                    item.before_edit_json.as_deref(),
                    item.before_crop_json.as_deref(),
                )?;
                restored_ids.push(item.asset_id);
            }
            let changed = tx.execute(
                "UPDATE edit_batches SET undone=1 WHERE id=?1 AND undone=0",
                [&args.batch_id],
            )?;
            ensure!(
                changed == 1,
                "E_CONFLICT: Edit batch history changed during undo"
            );
            tx.commit()?;
        }

        for asset_id in &restored_ids {
            self.previews.remove_prefix(&format!("{asset_id}:"));
        }
        if !restored_ids.is_empty() {
            self.sync_xmp_if_enabled(&restored_ids);
        }

        Ok(json!({
            "batch_id": args.batch_id,
            "restored": restored_ids.len(),
            "restored_ids": restored_ids,
        }))
    }

    fn edit_batch_list(&self, params: Value) -> Result<Value> {
        let limit = params
            .get("limit")
            .and_then(Value::as_u64)
            .unwrap_or(20)
            .clamp(1, 100) as i64;
        let db = self.db()?;
        let mut stmt = db.prepare(
            "SELECT id, label, source, items_json, undone, created_at
             FROM edit_batches ORDER BY created_at DESC LIMIT ?1",
        )?;
        let rows = stmt
            .query_map([limit], |row| {
                let items_json: String = row.get(3)?;
                let count = serde_json::from_str::<Vec<Value>>(&items_json)
                    .map(|v| v.len())
                    .unwrap_or(0);
                Ok(EditBatchSummary {
                    id: row.get(0)?,
                    label: row.get(1)?,
                    source: row.get(2)?,
                    count,
                    undone: row.get::<_, i64>(4)? != 0,
                    created_at: row.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(serde_json::to_value(rows)?)
    }

    fn edit_snapshot_list(&self, params: Value) -> Result<Value> {
        #[derive(Deserialize)]
        struct Args {
            asset_id: String,
        }
        let args: Args = parse(params)?;
        self.asset(&args.asset_id)?;
        let db = self.db()?;
        let mut stmt = db.prepare(
            "SELECT id, asset_id, name, source, edit_json, created_at
             FROM edit_snapshots WHERE asset_id=?1 ORDER BY created_at DESC, id DESC",
        )?;
        let rows = stmt
            .query_map([&args.asset_id], |row| {
                let raw: Option<String> = row.get(4)?;
                let edit = raw
                    .map(|s| serde_json::from_str::<EditRecipe>(&s))
                    .transpose()
                    .map_err(|err| {
                        rusqlite::Error::FromSqlConversionFailure(
                            4,
                            rusqlite::types::Type::Text,
                            Box::new(err),
                        )
                    })?;
                Ok(EditSnapshot {
                    id: row.get(0)?,
                    asset_id: row.get(1)?,
                    name: row.get(2)?,
                    source: row.get(3)?,
                    edit,
                    created_at: row.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(serde_json::to_value(rows)?)
    }

    fn edit_snapshot_create(&self, params: Value) -> Result<Value> {
        #[derive(Deserialize)]
        struct Args {
            asset_id: String,
            name: String,
            #[serde(default)]
            source: Option<String>,
        }
        let args: Args = parse(params)?;
        let name = args.name.trim();
        ensure!(
            !name.is_empty() && name.chars().count() <= 120,
            "E_INVALID: Snapshot name must contain 1 to 120 characters"
        );
        let source = args.source.unwrap_or_else(|| "user".to_owned());
        validate_source(&source)?;
        let asset = self.asset(&args.asset_id)?;
        ensure!(asset.kind != "video", "E_UNSUPPORTED: 视频暂不支持编辑快照");
        let effective = asset.effective_edit();
        let edit_json = effective.as_ref().map(serde_json::to_string).transpose()?;
        let snapshot = EditSnapshot {
            id: Uuid::new_v4().to_string(),
            asset_id: asset.id,
            name: name.to_owned(),
            source,
            edit: effective,
            created_at: Utc::now().to_rfc3339(),
        };
        self.db()?.execute(
            "INSERT INTO edit_snapshots(id, asset_id, name, source, edit_json, created_at)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                snapshot.id,
                snapshot.asset_id,
                snapshot.name,
                snapshot.source,
                edit_json,
                snapshot.created_at
            ],
        )?;
        Ok(serde_json::to_value(snapshot)?)
    }

    fn edit_snapshot_restore(&self, snapshot_id: &str) -> Result<Value> {
        let (asset_id, raw_edit): (String, Option<String>) = self
            .db()?
            .query_row(
                "SELECT asset_id, edit_json FROM edit_snapshots WHERE id=?1",
                [snapshot_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?
            .context("E_NOT_FOUND: Snapshot does not exist")?;
        let recipe = raw_edit
            .as_deref()
            .map(serde_json::from_str::<EditRecipe>)
            .transpose()?;
        let (edit_json, crop_json) = serialize_synced_edit(recipe)?;
        {
            let mut db = self.db()?;
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            persist_asset_edit_tx(&tx, &asset_id, edit_json.as_deref(), crop_json.as_deref())?;
            tx.commit()?;
        }
        self.previews.remove_prefix(&format!("{asset_id}:"));
        self.sync_xmp_if_enabled(std::slice::from_ref(&asset_id));
        Ok(serde_json::to_value(self.asset(&asset_id)?)?)
    }

    fn edit_snapshot_delete(&self, snapshot_id: &str) -> Result<Value> {
        let deleted = self
            .db()?
            .execute("DELETE FROM edit_snapshots WHERE id=?1", [snapshot_id])?;
        ensure!(deleted == 1, "E_NOT_FOUND: Snapshot does not exist");
        Ok(json!({"id": snapshot_id, "deleted": true}))
    }

    fn edit_preset_list(&self, params: Value) -> Result<Value> {
        let category = params
            .get("category")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let db = self.db()?;
        let mut presets = Vec::new();
        let sql = if category.is_some() {
            "SELECT id, name, category, edit_json, sections_json, created_at, updated_at
             FROM edit_presets WHERE category=?1 ORDER BY name ASC, created_at ASC"
        } else {
            "SELECT id, name, category, edit_json, sections_json, created_at, updated_at
             FROM edit_presets ORDER BY category ASC, name ASC, created_at ASC"
        };
        let mut stmt = db.prepare(sql)?;
        let map_row = |row: &rusqlite::Row<'_>| -> rusqlite::Result<EditPreset> {
            let edit_raw: String = row.get(3)?;
            let sections_raw: String = row.get(4)?;
            let recipe = serde_json::from_str::<EditRecipe>(&edit_raw).map_err(|err| {
                rusqlite::Error::FromSqlConversionFailure(
                    3,
                    rusqlite::types::Type::Text,
                    Box::new(err),
                )
            })?;
            let sections = serde_json::from_str::<Vec<String>>(&sections_raw).map_err(|err| {
                rusqlite::Error::FromSqlConversionFailure(
                    4,
                    rusqlite::types::Type::Text,
                    Box::new(err),
                )
            })?;
            Ok(EditPreset {
                id: row.get(0)?,
                name: row.get(1)?,
                category: row.get(2)?,
                recipe,
                sections,
                created_at: row.get(5)?,
                updated_at: row.get(6)?,
            })
        };
        if let Some(cat) = category {
            for row in stmt.query_map([cat], map_row)? {
                presets.push(row?);
            }
        } else {
            for row in stmt.query_map([], map_row)? {
                presets.push(row?);
            }
        }
        Ok(serde_json::to_value(presets)?)
    }

    fn edit_preset_save(&self, params: Value) -> Result<Value> {
        #[derive(Deserialize)]
        struct Args {
            #[serde(default)]
            id: Option<String>,
            name: String,
            #[serde(default)]
            category: Option<String>,
            recipe: Value,
            #[serde(default)]
            sections: Vec<String>,
        }
        let args: Args = parse(params)?;
        let name = args.name.trim().to_owned();
        ensure!(
            !name.is_empty() && name.chars().count() <= 120,
            "E_INVALID: Preset name must contain 1 to 120 characters"
        );
        let category = args
            .category
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("自定义")
            .to_owned();
        ensure!(
            category.chars().count() <= 64,
            "E_INVALID: Preset category must be at most 64 characters"
        );
        let sections = if args.sections.is_empty() {
            DEFAULT_PRESET_SECTIONS
                .iter()
                .map(|s| (*s).to_owned())
                .collect()
        } else {
            validate_sections(&args.sections)?;
            args.sections
        };
        let extracted = EditRecipe::from_input(args.recipe)?.extract_sections(&sections)?;
        let now = Utc::now().to_rfc3339();
        let edit_json = serde_json::to_string(&extracted)?;
        let sections_json = serde_json::to_string(&sections)?;
        let db = self.db()?;
        let (preset_id, created_at) = if let Some(existing_id) = args.id.filter(|s| !s.is_empty()) {
            let existing_created: Option<String> = db
                .query_row(
                    "SELECT created_at FROM edit_presets WHERE id=?1",
                    [&existing_id],
                    |row| row.get(0),
                )
                .optional()?;
            let created = existing_created.unwrap_or_else(|| now.clone());
            db.execute(
                "INSERT INTO edit_presets(id, name, category, edit_json, sections_json, created_at, updated_at)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(id) DO UPDATE SET name=excluded.name, category=excluded.category,
                 edit_json=excluded.edit_json, sections_json=excluded.sections_json, updated_at=excluded.updated_at",
                params![existing_id, name, category, edit_json, sections_json, created, now],
            )?;
            (existing_id, created)
        } else {
            let new_id = Uuid::new_v4().to_string();
            db.execute(
                "INSERT INTO edit_presets(id, name, category, edit_json, sections_json, created_at, updated_at)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![new_id, name, category, edit_json, sections_json, now, now],
            )?;
            (new_id, now.clone())
        };
        Ok(serde_json::to_value(EditPreset {
            id: preset_id,
            name,
            category,
            recipe: extracted,
            sections,
            created_at,
            updated_at: now,
        })?)
    }

    fn edit_preset_delete(&self, preset_id: &str) -> Result<Value> {
        let deleted = self
            .db()?
            .execute("DELETE FROM edit_presets WHERE id=?1", [preset_id])?;
        ensure!(deleted == 1, "E_NOT_FOUND: Preset does not exist");
        Ok(json!({"id": preset_id, "deleted": true}))
    }
}
