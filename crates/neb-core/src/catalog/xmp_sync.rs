use std::{collections::HashSet, path::PathBuf};

use anyhow::{bail, ensure, Result};
use rusqlite::{params, OptionalExtension, TransactionBehavior};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{xmp, Asset, Crop, EditRecipe};

use super::{collections, Core};

const XMP_AUTO_WRITE_KEY: &str = "xmp.auto_write";

#[derive(Deserialize)]
pub(super) struct XmpTargetArgs {
    pub ids: Option<Vec<String>>,
    pub library_id: Option<String>,
}

impl Core {
    pub fn xmp_auto_write(&self) -> Result<bool> {
        let value: Option<String> = self
            .db()?
            .query_row(
                "SELECT value FROM app_settings WHERE key=?1",
                [XMP_AUTO_WRITE_KEY],
                |row| row.get(0),
            )
            .optional()?;
        Ok(value.as_deref() != Some("false"))
    }

    pub fn set_xmp_auto_write(&self, enabled: bool) -> Result<bool> {
        self.db()?.execute(
            "INSERT INTO app_settings(key,value) VALUES(?1,?2)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![XMP_AUTO_WRITE_KEY, if enabled { "true" } else { "false" }],
        )?;
        Ok(enabled)
    }

    /// Best-effort sidecar write when `xmp.auto_write` is enabled.
    /// Never fails the primary catalog mutation if a volume is read-only or offline.
    pub(super) fn sync_xmp_if_enabled(&self, ids: &[String]) {
        self.sync_xmp_internal(ids, false);
    }

    pub(super) fn sync_xmp_with_keywords(&self, ids: &[String]) {
        self.sync_xmp_internal(ids, true);
    }

    fn sync_xmp_internal(&self, ids: &[String], force_keywords: bool) {
        let Ok(true) = self.xmp_auto_write() else {
            return;
        };
        let mut seen_sidecars = HashSet::new();
        for id in ids {
            let Ok(asset) = self.asset(id) else {
                continue;
            };
            if asset.source_key.is_some() {
                continue;
            }
            let Ok(path) = self.checked_asset_path(&asset) else {
                continue;
            };
            if let Ok(target) = xmp::sidecar_path_for_write(&path) {
                if !seen_sidecars.insert(target) {
                    continue;
                }
            }
            let kw_arg = if force_keywords || !asset.keywords.is_empty() {
                Some(asset.keywords.as_slice())
            } else {
                None
            };
            let effective_edit = asset.effective_edit();
            let _ = xmp::write_sidecar_for_image_with_edit(
                &path,
                asset.rating,
                &asset.flag,
                Some(&asset.color_label),
                asset.crop,
                effective_edit.as_ref(),
                kw_arg,
            );
        }
    }

    /// Flush `.xmp` right before handing a local original to an external editor (`Open With`),
    /// so Lightroom / Capture One / Camera Raw immediately sees Nebulume's stars, flag, color label, keywords, and edits.
    pub fn flush_asset_xmp_for_handoff(&self, id: &str) -> Result<Option<PathBuf>> {
        let asset = self.asset(id)?;
        if asset.source_key.is_some() {
            return Ok(None);
        }
        let path = self.checked_asset_path(&asset)?;
        let kw_arg = if asset.keywords.is_empty() {
            None
        } else {
            Some(asset.keywords.as_slice())
        };
        let effective_edit = asset.effective_edit();
        xmp::write_sidecar_for_image_with_edit(
            &path,
            asset.rating,
            &asset.flag,
            Some(&asset.color_label),
            asset.crop,
            effective_edit.as_ref(),
            kw_arg,
        )
    }

    pub(super) fn write_xmp_sidecars(&self, args: XmpTargetArgs) -> Result<Value> {
        let assets = self.resolve_xmp_targets(args)?;
        let mut written = 0usize;
        let mut skipped = 0usize;
        let mut failed = Vec::new();
        let mut seen_sidecars = HashSet::new();

        for asset in assets {
            if asset.source_key.is_some() {
                skipped += 1;
                continue;
            }
            let path = match self.checked_asset_path(&asset) {
                Ok(path) => path,
                Err(error) => {
                    failed.push(json!({
                        "id": asset.id,
                        "path": asset.path,
                        "message": format!("{error:#}"),
                    }));
                    continue;
                }
            };
            if let Ok(target) = xmp::sidecar_path_for_write(&path) {
                if !seen_sidecars.insert(target) {
                    skipped += 1;
                    continue;
                }
            }
            let effective_edit = asset.effective_edit();
            match xmp::write_sidecar_for_image_with_edit(
                &path,
                asset.rating,
                &asset.flag,
                Some(&asset.color_label),
                asset.crop,
                effective_edit.as_ref(),
                Some(asset.keywords.as_slice()),
            ) {
                Ok(Some(_)) => written += 1,
                Ok(None) => skipped += 1,
                Err(error) => failed.push(json!({
                    "id": asset.id,
                    "path": asset.path,
                    "message": format!("{error:#}"),
                })),
            }
        }

        Ok(json!({
            "written": written,
            "skipped": skipped,
            "errors": failed,
        }))
    }
}

#[derive(Debug, Clone)]
pub struct PendingXmpUpdate {
    pub id: String,
    pub library_id: String,
    pub rating: u8,
    pub flag: String,
    pub color_label: String,
    pub crop: Option<Crop>,
    pub edit: Option<EditRecipe>,
    pub keywords: Option<Vec<String>>,
    pub crop_changed: bool,
}

pub fn compute_xmp_update(asset: &Asset, sidecar: xmp::SidecarData) -> Option<PendingXmpUpdate> {
    let next_rating = sidecar.rating.unwrap_or(asset.rating);
    let next_flag = sidecar.flag.unwrap_or_else(|| asset.flag.clone());
    let next_label = sidecar
        .color_label
        .unwrap_or_else(|| asset.color_label.clone());
    let current_edit = asset.effective_edit();
    let next_edit = if let Some(mut incoming) = sidecar.edit {
        incoming.canonicalize();
        (!incoming.is_identity()).then_some(incoming)
    } else if let Some(crop_opt) = sidecar.crop {
        let mut base = current_edit.clone().unwrap_or_default();
        base.geometry.crop = crop_opt;
        base.canonicalize();
        (!base.is_identity()).then_some(base)
    } else {
        current_edit.clone()
    };
    let next_crop = next_edit
        .as_ref()
        .and_then(|e| e.geometry.crop)
        .or(match sidecar.crop {
            Some(crop_opt) => crop_opt,
            None => asset.crop,
        });
    let mut next_keywords = sidecar.keywords;
    next_keywords.sort();
    let mut current_keywords = asset.keywords.clone();
    current_keywords.sort();
    let kw_changed = !next_keywords.is_empty() && next_keywords != current_keywords;
    let visual_changed = next_crop != asset.crop || next_edit != current_edit;
    if next_rating != asset.rating
        || next_flag != asset.flag
        || next_label != asset.color_label
        || visual_changed
        || kw_changed
    {
        Some(PendingXmpUpdate {
            id: asset.id.clone(),
            library_id: asset.library_id.clone(),
            rating: next_rating,
            flag: next_flag,
            color_label: next_label,
            crop: next_crop,
            edit: next_edit,
            keywords: kw_changed.then_some(next_keywords),
            crop_changed: visual_changed,
        })
    } else {
        None
    }
}

impl Core {
    pub fn apply_initial_remote_sidecar(
        &self,
        asset_id: &str,
        library_id: &str,
        sidecar: xmp::SidecarData,
    ) -> Result<()> {
        let crop_val = sidecar
            .edit
            .as_ref()
            .and_then(|e| e.geometry.crop)
            .or_else(|| sidecar.crop.and_then(|c| c));
        let crop_json = crop_val.map(|c| serde_json::to_string(&c)).transpose()?;
        let edit_json = sidecar
            .edit
            .as_ref()
            .filter(|e| !e.is_identity())
            .map(serde_json::to_string)
            .transpose()?;
        if sidecar.rating.is_some()
            || sidecar.flag.is_some()
            || sidecar.color_label.is_some()
            || crop_json.is_some()
            || edit_json.is_some()
        {
            self.db()?.execute(
                "UPDATE assets SET rating=COALESCE(?1,rating),flag=COALESCE(?2,flag),color_label=COALESCE(?3,color_label),crop_json=COALESCE(?4,crop_json),edit_json=COALESCE(?5,edit_json) WHERE id=?6",
                params![sidecar.rating, sidecar.flag, sidecar.color_label, crop_json, edit_json, asset_id],
            )?;
        }
        if !sidecar.keywords.is_empty() {
            let mut db = self.db()?;
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            collections::replace_asset_keywords_tx(&tx, library_id, asset_id, &sidecar.keywords)?;
            tx.commit()?;
        }
        Ok(())
    }

    pub fn apply_xmp_updates(
        &self,
        pending_updates: Vec<PendingXmpUpdate>,
    ) -> Result<(usize, Vec<String>)> {
        let mut updated = 0usize;
        if !pending_updates.is_empty() {
            let mut db = self.db()?;
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            {
                let mut stmt = tx.prepare_cached(
                    "UPDATE assets SET rating=?1,flag=?2,color_label=?3,crop_json=?4,edit_json=?5 WHERE id=?6",
                )?;
                for item in &pending_updates {
                    let crop_json = item.crop.map(|c| serde_json::to_string(&c)).transpose()?;
                    let edit_json = item
                        .edit
                        .as_ref()
                        .filter(|e| !e.is_identity())
                        .map(serde_json::to_string)
                        .transpose()?;
                    stmt.execute(params![
                        item.rating,
                        item.flag,
                        item.color_label,
                        crop_json,
                        edit_json,
                        item.id
                    ])?;
                    if let Some(kws) = &item.keywords {
                        collections::replace_asset_keywords_tx(
                            &tx,
                            &item.library_id,
                            &item.id,
                            kws,
                        )?;
                    }
                    updated += 1;
                }
            }
            tx.commit()?;
            drop(db);

            for item in &pending_updates {
                if item.crop_changed {
                    self.previews.remove_prefix(&format!("{}:", item.id));
                }
            }
        }
        let crop_changed_ids = pending_updates
            .into_iter()
            .filter_map(|item| item.crop_changed.then_some(item.id))
            .collect();
        Ok((updated, crop_changed_ids))
    }

    pub fn resolve_xmp_assets(
        &self,
        ids: Option<&[String]>,
        library_id: Option<&str>,
    ) -> Result<Vec<Asset>> {
        if let Some(ids) = ids {
            ensure!(
                (1..=5000).contains(&ids.len()),
                "E_INVALID: XMP batch must name 1 to 5000 assets"
            );
            let expanded = self.expand_pair_members(ids)?;
            let mut out = Vec::with_capacity(expanded.len());
            for id in expanded {
                out.push(self.asset(&id)?);
            }
            return Ok(out);
        }
        if let Some(library_id) = library_id {
            self.library(library_id)?;
            let ids = self.all_asset_ids(library_id)?;
            let mut out = Vec::with_capacity(ids.len());
            for id in ids {
                out.push(self.asset(&id)?);
            }
            return Ok(out);
        }
        bail!("E_INVALID: Provide ids or library_id for XMP operation")
    }

    pub(super) fn read_xmp_sidecars(&self, args: XmpTargetArgs) -> Result<Value> {
        let assets = self.resolve_xmp_targets(args)?;
        let mut skipped = 0usize;
        let mut failed = Vec::new();
        let mut pending_updates: Vec<PendingXmpUpdate> = Vec::new();

        for asset in assets {
            if asset.source_key.is_some() {
                skipped += 1;
                continue;
            }
            let path = match self.checked_asset_path(&asset) {
                Ok(path) => path,
                Err(error) => {
                    failed.push(json!({
                        "id": asset.id,
                        "path": asset.path,
                        "message": format!("{error:#}"),
                    }));
                    continue;
                }
            };
            match xmp::read_sidecar_for_image(&path) {
                Ok(Some(sidecar)) => {
                    if let Some(update) = compute_xmp_update(&asset, sidecar) {
                        pending_updates.push(update);
                    } else {
                        skipped += 1;
                    }
                }
                Ok(None) => skipped += 1,
                Err(error) => failed.push(json!({
                    "id": asset.id,
                    "path": asset.path,
                    "message": format!("{error:#}"),
                })),
            }
        }

        let (updated, crop_changed_ids) = self.apply_xmp_updates(pending_updates)?;

        Ok(json!({
            "updated": updated,
            "skipped": skipped,
            "errors": failed,
            "crop_changed_ids": crop_changed_ids,
        }))
    }

    fn resolve_xmp_targets(&self, args: XmpTargetArgs) -> Result<Vec<Asset>> {
        self.resolve_xmp_assets(args.ids.as_deref(), args.library_id.as_deref())
    }
}
