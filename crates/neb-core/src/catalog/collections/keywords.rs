//! Keep suggestions in the same scope as asset.list. Count an asset or
//! RAW/JPEG group only once per ancestor, even when both files have children.
use std::collections::{BTreeSet, HashMap, HashSet};

use anyhow::{ensure, Context, Result};
use rusqlite::TransactionBehavior;
use serde_json::{json, Value};

use super::{load_keywords_for_asset, parse, replace_asset_keywords_tx, xmp, Core, KeywordSetArgs};
use crate::catalog::query::BROWSABLE_SOURCE;

fn normalize(items: &[String]) -> Result<BTreeSet<String>> {
    items
        .iter()
        .map(|raw| {
            xmp::normalize_keyword_path(raw)
                .context("E_INVALID: 关键词路径需含 1 至 160 个字符，最多 8 层。")
        })
        .collect()
}

impl Core {
    pub(super) fn library_keywords(&self, library_id: &str) -> Result<Value> {
        self.library(library_id)?;
        let db = self.db()?;
        let tx = db.unchecked_transaction()?;
        let mut query = tx.prepare(&format!(
            "SELECT a.rowid, a.id, k.path FROM keywords k
             JOIN asset_keywords ak ON ak.keyword_id=k.id
             JOIN assets a ON a.id=ak.asset_id AND a.library_id=k.library_id
             WHERE k.library_id=?1 AND a.trashed_at IS NULL AND {BROWSABLE_SOURCE}",
        ))?;
        let mut rows = query.query([library_id])?;
        // Most libraries start with no tags. Don't build a pair index just to
        // populate an empty suggestion list on cold start.
        let Some(first) = rows.next()? else {
            return Ok(json!([]));
        };
        let pairs = self.library_pairs(&tx, library_id)?;
        let mut pair_keys = HashMap::new();
        let mut hits: HashMap<String, HashSet<i64>> = HashMap::new();
        let mut count = |row: &rusqlite::Row<'_>| -> Result<()> {
            let rowid: i64 = row.get(0)?;
            let id = row.get_ref(1)?.as_str()?;
            let key = match pairs.group_key(id) {
                Some(group) => *pair_keys.entry(group).or_insert(rowid),
                None => rowid,
            };
            let mut path = row.get_ref(2)?.as_str()?;
            loop {
                if let Some(set) = hits.get_mut(path) {
                    set.insert(key);
                } else {
                    hits.insert(path.to_owned(), HashSet::from([key]));
                }
                let Some((parent, _)) = path.rsplit_once(" > ") else {
                    break;
                };
                path = parent;
            }
            Ok(())
        };
        count(first)?;
        while let Some(row) = rows.next()? {
            count(row)?;
        }
        drop(rows);
        drop(query);
        drop(tx);
        drop(db);
        let mut counts: Vec<_> = hits
            .into_iter()
            .map(|(path, ids)| (path, ids.len()))
            .collect();
        counts.sort_unstable_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        Ok(Value::Array(
            counts
                .into_iter()
                .take(500)
                .map(|(path, count)| json!({ "path": path, "count": count }))
                .collect(),
        ))
    }

    /// Queue local and remote XMP only for committed changes. Re-adding a
    /// keyword or removing an absent keyword must not rewrite a sidecar.
    pub fn set_keywords_with_effects(&self, params: Value) -> Result<(Value, Vec<String>)> {
        let args: KeywordSetArgs = parse(params)?;
        ensure!(
            (1..=1000).contains(&args.ids.len()),
            "E_INVALID: 每次请选择 1 至 1,000 张照片。"
        );
        ensure!(
            args.replace.is_some() || !args.add.is_empty() || !args.remove.is_empty(),
            "E_INVALID: 请指定要添加、移除或替换的关键词。"
        );
        let add = normalize(&args.add)?;
        let remove = normalize(&args.remove)?;
        let replace = args.replace.as_deref().map(normalize).transpose()?;
        ensure!(
            add.is_disjoint(&remove),
            "E_INVALID: 不能同时添加和移除相同的关键词。"
        );
        let mut db = self.db()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (library, members) = self.active_members_in(&tx, None, &args.ids)?;
        let mut changed = Vec::new();
        for id in members {
            let before = load_keywords_for_asset(&tx, &id)?;
            let mut keys = replace
                .clone()
                .unwrap_or_else(|| before.iter().cloned().collect());
            for key in &remove {
                keys.remove(key);
            }
            keys.extend(add.iter().cloned());
            let after: Vec<_> = keys.into_iter().collect();
            if before != after {
                replace_asset_keywords_tx(&tx, &library, &id, &after)?;
                changed.push(id);
            }
        }
        if !changed.is_empty() {
            tx.execute(
                "DELETE FROM keywords WHERE library_id=?1 AND NOT EXISTS
                 (SELECT 1 FROM asset_keywords WHERE keyword_id=keywords.id)",
                [&library],
            )?;
        }
        let keywords = load_keywords_for_asset(&tx, &args.ids[0])?;
        tx.commit()?;
        drop(db);
        self.sync_xmp_with_keywords(&changed);
        Ok((
            json!({ "updated": changed.len(), "keywords": keywords }),
            changed,
        ))
    }
}
