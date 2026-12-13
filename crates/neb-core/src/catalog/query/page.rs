//! The caller owns selection and order. Hydrating explicit IDs must not
//! collapse a pair again or introduce files outside the requested page.
use std::collections::HashMap;

use anyhow::{Context, Result};
use rusqlite::{params_from_iter, Transaction};
use serde_json::Value;

use super::super::{asset_row, collections, pairs::PairIndex, ASSET_COLUMNS};
use crate::Asset;

pub(super) fn load(read: &Transaction<'_>, ids: &[&String]) -> Result<Vec<Asset>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let placeholders = vec!["?"; ids.len()].join(",");
    let mut statement = read.prepare(&format!(
        "SELECT {ASSET_COLUMNS} FROM assets WHERE id IN ({placeholders})"
    ))?;
    let mut assets = statement
        .query_map(params_from_iter(ids.iter().copied()), asset_row)?
        .map(|row| row.map(|asset| (asset.id.clone(), asset)))
        .collect::<rusqlite::Result<HashMap<_, _>>>()?;
    drop(statement);
    let mut keywords = collections::load_keywords_for_assets(read, ids)?;
    ids.iter()
        .map(|id| {
            let mut asset = assets
                .remove(id.as_str())
                .context("E_CONFLICT: Asset list changed while reading")?;
            if let Some(values) = keywords.remove(id.as_str()) {
                asset.keywords = values;
            }
            Ok(asset)
        })
        .collect()
}

pub(super) fn render<'a>(
    assets: Vec<Asset>,
    pairs_for: impl Fn(&Asset) -> Option<&'a PairIndex>,
) -> Result<Vec<Value>> {
    let mut network = crate::network_path::network_path_checker();
    assets
        .into_iter()
        .map(|asset| {
            let variants = pairs_for(&asset).and_then(|pairs| pairs.get(&asset.id));
            let on_share = asset.source_key.is_none() && network(&asset.path);
            let mut value = serde_json::to_value(asset)?;
            if on_share {
                value["network_path"] = Value::Bool(true);
            }
            if let Some(pair) = variants {
                value["variants"] = serde_json::to_value(pair)?;
            }
            Ok(value)
        })
        .collect()
}
