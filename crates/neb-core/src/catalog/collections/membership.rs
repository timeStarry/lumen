//! Selection-based mutations use one pairing snapshot and one writer lease.
//! No metadata reads or filesystem checks are needed to change virtual albums.
use anyhow::{ensure, Context, Result};
use chrono::Utc;
use rusqlite::{params, OptionalExtension, Transaction, TransactionBehavior};
use serde_json::{json, Value};

use super::{stored_collection, Collection, CollectionAssetsArgs, Core};
use crate::catalog::query::BROWSABLE_SOURCE;

const MAX_SELECTION: usize = 100_000;

impl Core {
    /// Every requested photo must still be part of the same catalog. Missing
    /// files can be organized offline, but a trashed member is never actionable.
    pub(super) fn active_members_in(
        &self,
        tx: &Transaction<'_>,
        library: Option<&str>,
        ids: &[String],
    ) -> Result<(String, Vec<String>)> {
        let mut lookup =
            tx.prepare_cached("SELECT library_id FROM assets WHERE id=?1 AND trashed_at IS NULL")?;
        let mut scope = library.map(str::to_owned);
        for id in ids {
            let current: String = lookup
                .query_row([id], |row| row.get(0))
                .optional()?
                .context("E_NOT_FOUND: 照片已移除或已在废纸篓中，请刷新后重试。")?;
            ensure!(
                *scope.get_or_insert_with(|| current.clone()) == current,
                "E_INVALID: 所选照片必须来自同一个图片库。"
            );
        }
        Ok((
            scope.context("E_INVALID: 请选择照片。")?,
            self.pair_members_in(tx, ids)?,
        ))
    }

    pub(super) fn insert_collection_members(
        &self,
        tx: &Transaction<'_>,
        library: &str,
        collection: &str,
        ids: &[String],
        now: &str,
    ) -> Result<usize> {
        ensure!(
            ids.len() <= MAX_SELECTION,
            "E_INVALID: 一次最多加入 100,000 张照片。"
        );
        if ids.is_empty() {
            return Ok(0);
        }
        let (_, expanded) = self.active_members_in(tx, Some(library), ids)?;
        let mut insert = tx.prepare_cached(
            "INSERT INTO collection_items(collection_id,asset_id,added_at) VALUES(?1,?2,?3)
             ON CONFLICT(collection_id,asset_id) DO NOTHING",
        )?;
        let mut added = 0;
        for id in expanded {
            added += insert.execute(params![collection, id, now])?;
        }
        Ok(added)
    }

    /// Compute the folded count before commit, so a later connection cannot
    /// change the returned action receipt or turn a success into a read error.
    pub(super) fn manual_collection_in(
        &self,
        tx: &Transaction<'_>,
        mut item: Collection,
    ) -> Result<Collection> {
        let mut select = tx.prepare_cached(&format!(
            "SELECT ci.asset_id FROM collection_items ci JOIN assets a ON a.id=ci.asset_id
             WHERE ci.collection_id=?1 AND a.library_id=?2 AND a.trashed_at IS NULL AND {BROWSABLE_SOURCE}",
        ))?;
        let ids = select
            .query_map(params![item.id, item.library_id], |row| row.get(0))?
            .collect::<rusqlite::Result<Vec<String>>>()?;
        if !ids.is_empty() {
            item.item_count = self
                .library_pairs(tx, &item.library_id)?
                .collapse(ids)
                .len();
        }
        Ok(item)
    }

    pub(super) fn change_collection_members(
        &self,
        args: CollectionAssetsArgs,
        add: bool,
    ) -> Result<Value> {
        ensure!(
            (1..=MAX_SELECTION).contains(&args.asset_ids.len()),
            "E_INVALID: 每次请选择 1 至 100,000 张照片。"
        );
        let mut db = self.db()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let item = tx
            .query_row(
                "SELECT id,library_id,name,kind,rules_json,created_at FROM collections WHERE id=?1",
                [&args.id],
                stored_collection,
            )
            .optional()?
            .context("E_NOT_FOUND: 精选集已移除，请刷新后重试。")?
            .item;
        let library = &item.library_id;
        ensure!(
            item.kind == "manual",
            "E_INVALID: 智能精选集按筛选条件更新，无法手动更改成员。"
        );
        let changed = if add {
            self.insert_collection_members(
                &tx,
                library,
                &args.id,
                &args.asset_ids,
                &Utc::now().to_rfc3339(),
            )?
        } else {
            let (_, expanded) = self.active_members_in(&tx, Some(library), &args.asset_ids)?;
            let mut delete = tx.prepare_cached(
                "DELETE FROM collection_items WHERE collection_id=?1 AND asset_id=?2",
            )?;
            let mut removed = 0;
            for id in expanded {
                removed += delete.execute(params![args.id, id])?;
            }
            removed
        };
        let collection = self.manual_collection_in(&tx, item)?;
        tx.commit()?;
        drop(db);
        // Keep the physical member count separate from the folded photo count.
        let mut result = json!({ "collection": collection });
        result[if add { "added" } else { "removed" }] = json!(changed);
        Ok(result)
    }
}
