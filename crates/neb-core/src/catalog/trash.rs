//! Keep the operating-system move and catalog state together. Each photo has
//! its own transaction so a partial OS failure can be reported and undone.
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

use anyhow::{ensure, Context, Result};
use rusqlite::{params, TransactionBehavior};
use serde_json::{json, Value};

use super::Core;
use original::Original;

mod original;
#[cfg(test)]
mod tests;

struct Recycle {
    move_file: fn(&Path) -> Result<Option<PathBuf>>,
    restore: fn(&Path, Option<&Path>) -> Result<()>,
}

const SYSTEM: Recycle = Recycle {
    move_file: crate::recycle::move_to_trash,
    restore: crate::recycle::put_back,
};

impl Core {
    pub(super) fn trash_assets(
        &self,
        ids: &[String],
        only_rejected: bool,
        reviewed: Option<&HashMap<String, Vec<String>>>,
        permanent: bool,
    ) -> Result<Value> {
        if permanent {
            self.trash_permanent_with(
                ids,
                crate::recycle::permanent_delete,
                only_rejected,
                reviewed,
            )
        } else {
            self.trash_with(ids, &SYSTEM, only_rejected, reviewed)
        }
    }

    pub(super) fn restore_assets(
        &self,
        ids: &[String],
        expected: Option<&HashMap<String, String>>,
    ) -> Result<Value> {
        self.restore_with(ids, &SYSTEM, expected)
    }

    /// Use the same unfiltered pair index as the grid. Resolve all IDs and
    /// reject remote selections before the first filesystem operation.
    fn trash_groups(&self, ids: &[String]) -> Result<Vec<Vec<Original>>> {
        let db = self.db()?;
        let tx = db.unchecked_transaction()?;
        let selected: HashSet<_> = ids.iter().collect();
        let mut seen = HashSet::new();
        let mut groups = Vec::new();
        let mut network_path = crate::network_path::network_path_checker();
        for id in ids {
            if seen.contains(id) {
                continue;
            }
            let mut group = Vec::new();
            for member in self.pair_members_in(&tx, std::slice::from_ref(id))? {
                let original = Original::load_with(&tx, &member, &mut network_path)?;
                // Do not search for or move an unavailable companion.
                if !original.missing || selected.contains(&member) {
                    group.push(original);
                }
                seen.insert(member);
            }
            groups.push(group);
        }
        Ok(groups)
    }

    fn trash_with(
        &self,
        ids: &[String],
        bin: &Recycle,
        only_rejected: bool,
        reviewed: Option<&HashMap<String, Vec<String>>>,
    ) -> Result<Value> {
        if let Some(snapshot) = reviewed {
            ensure!(
                snapshot.len() == ids.len()
                    && ids.iter().collect::<HashSet<_>>().len() == ids.len()
                    && ids.iter().all(|id| snapshot.get(id).is_some_and(|files| {
                        (1..=2).contains(&files.len())
                            && files.contains(id)
                            && files.iter().all(|file| !file.is_empty())
                            && (files.len() == 1 || files[0] != files[1])
                    })),
                "E_INVALID: Each reviewed photo must include its own ID and at most one companion"
            );
        }
        let mut trashed = Vec::new();
        let mut tokens = HashMap::new();
        let mut failed = Vec::new();
        for group in self.trash_groups(ids)? {
            // A second window can enable pairing or replace a companion after
            // confirmation without changing either reject flag. Check the exact
            // immutable set that will be handed to the OS, before the first move.
            if let Some(snapshot) = reviewed {
                let changed = group.iter().any(|item| {
                    snapshot.get(&item.id).is_some_and(|files| {
                        files.len() != group.len()
                            || group.iter().any(|actual| !files.contains(&actual.id))
                    })
                });
                if changed {
                    for item in group.iter().filter(|item| snapshot.contains_key(&item.id)) {
                        failed.push(json!({
                            "id": item.id,
                            "message": "E_CONFLICT: 配对文件已变化，原片已保留。请刷新图库并核对文件。"
                        }));
                    }
                    continue;
                }
            }
            // A stale or redirected selection must not remove its companion.
            if let Err(error) = group.iter().try_for_each(Original::preflight) {
                for original in group {
                    failed.push(json!({"id":original.id,"message":format!("{error:#}")}));
                }
                continue;
            }
            for original in &group {
                match self.trash_one(original, bin, only_rejected.then_some(group.as_slice())) {
                    Ok(operation) => {
                        if let Some(token) = operation {
                            tokens.insert(original.id.clone(), token);
                        }
                        trashed.push(original.id.clone());
                    }
                    Err(error) => {
                        failed.push(json!({"id":original.id,"message":format!("{error:#}")}))
                    }
                }
            }
        }
        Ok(json!({"trashed":trashed,"failed":failed,"tokens":tokens}))
    }

    fn trash_one(
        &self,
        original: &Original,
        bin: &Recycle,
        rejected_group: Option<&[Original]>,
    ) -> Result<Option<String>> {
        let mut db = self.db()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(group) = rejected_group {
            // The entire pair must still be rejected. Check under the same SQLite
            // writer lock as each move, including after a previous member moved.
            let mut read = tx.prepare_cached("SELECT flag FROM assets WHERE id=?1")?;
            for member in group {
                let flag: String = read.query_row([&member.id], |row| row.get(0))?;
                ensure!(
                    flag == "reject",
                    "E_CONFLICT: 照片或配对原片的淘汰标记已更改，已保留该文件。请核对后再移走。"
                );
            }
        }
        ensure!(
            Original::load(&tx, &original.id)? == *original,
            "E_CONFLICT: 照片记录已更新，请刷新后重试。"
        );
        // Acquire the writer and stage the row first. A busy database, failed
        // trigger or invalid source leaves both sides unchanged.
        let changed = tx.execute(
            "UPDATE assets SET availability='missing',trashed_at=datetime('now'),trash_path=NULL
             WHERE id=?1 AND trashed_at IS NULL",
            [&original.id],
        )?;
        ensure!(changed == 1, "E_CONFLICT: 照片已在废纸篓中。");
        original.check_source_metadata()?;
        let landed = (bin.move_file)(&original.path)?;
        let finish = (|| -> Result<()> {
            if let Some(token) = &landed {
                let token = token.to_str().context("E_PATH: 系统回收项标识无效。")?;
                let written = tx.execute(
                    "UPDATE assets SET trash_path=?1 WHERE id=?2",
                    params![token, original.id],
                )?;
                ensure!(written == 1, "E_CONFLICT: 未能保存系统回收项标识。");
            }
            tx.commit()?;
            Ok(())
        })();
        if let Err(write_error) = finish {
            let compensate = (|| {
                original.check_destination()?;
                let token = landed.as_deref().context("缺少系统回收项标识。")?;
                (bin.restore)(&original.path, Some(token))
            })();
            match compensate {
                Ok(()) => return Err(write_error).context("E_IO: 图片库未能更新，原片已放回原处。"),
                Err(restore_error) => anyhow::bail!(
                    "E_RECOVERY: 原片已移入废纸篓，但图片库未能更新。请在系统废纸篓中核实并恢复原片，再重新扫描图片库。{write_error:#} {restore_error:#}"
                ),
            }
        }
        Ok(landed.as_deref().and_then(crate::recycle::operation_id))
    }

    fn trash_permanent_with(
        &self,
        ids: &[String],
        remove_file: fn(&Path) -> Result<()>,
        only_rejected: bool,
        reviewed: Option<&HashMap<String, Vec<String>>>,
    ) -> Result<Value> {
        if let Some(snapshot) = reviewed {
            ensure!(
                snapshot.len() == ids.len()
                    && ids.iter().collect::<HashSet<_>>().len() == ids.len()
                    && ids.iter().all(|id| snapshot.get(id).is_some_and(|files| {
                        (1..=2).contains(&files.len())
                            && files.contains(id)
                            && files.iter().all(|file| !file.is_empty())
                            && (files.len() == 1 || files[0] != files[1])
                    })),
                "E_INVALID: Each reviewed photo must include its own ID and at most one companion"
            );
        }
        let mut trashed = Vec::new();
        let mut failed = Vec::new();
        for group in self.trash_groups(ids)? {
            if let Some(snapshot) = reviewed {
                let changed = group.iter().any(|item| {
                    snapshot.get(&item.id).is_some_and(|files| {
                        files.len() != group.len()
                            || group.iter().any(|actual| !files.contains(&actual.id))
                    })
                });
                if changed {
                    for item in group.iter().filter(|item| snapshot.contains_key(&item.id)) {
                        failed.push(json!({
                            "id": item.id,
                            "message": "E_CONFLICT: 配对文件已变化，原片已保留。请刷新图库并核对文件。"
                        }));
                    }
                    continue;
                }
            }
            if let Err(error) = group.iter().try_for_each(Original::preflight) {
                for original in group {
                    failed.push(json!({"id": original.id, "message": format!("{error:#}")}));
                }
                continue;
            }
            for original in &group {
                match self.trash_one_permanent(
                    original,
                    remove_file,
                    only_rejected.then_some(group.as_slice()),
                ) {
                    Ok(()) => trashed.push(original.id.clone()),
                    Err(error) => {
                        failed.push(json!({"id": original.id, "message": format!("{error:#}")}))
                    }
                }
            }
        }
        Ok(json!({"trashed": trashed, "failed": failed, "tokens": {}, "permanent": true}))
    }

    fn trash_one_permanent(
        &self,
        original: &Original,
        remove_file: fn(&Path) -> Result<()>,
        rejected_group: Option<&[Original]>,
    ) -> Result<()> {
        let mut db = self.db()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(group) = rejected_group {
            let mut read = tx.prepare_cached("SELECT flag FROM assets WHERE id=?1")?;
            for member in group {
                let flag: String = read.query_row([&member.id], |row| row.get(0))?;
                ensure!(
                    flag == "reject",
                    "E_CONFLICT: 照片或配对原片的淘汰标记已更改，已保留该文件。请核对后再删除。"
                );
            }
        }
        ensure!(
            Original::load(&tx, &original.id)? == *original,
            "E_CONFLICT: 照片记录已更新，请刷新后重试。"
        );
        let changed = tx.execute(
            "DELETE FROM assets WHERE id=?1 AND trashed_at IS NULL",
            [&original.id],
        )?;
        ensure!(changed == 1, "E_CONFLICT: 照片已移除或已在废纸篓中。");
        original.check_source_metadata()?;
        remove_file(&original.path)?;
        tx.commit().context(
            "E_RECOVERY: 原片已从磁盘永久删除，但图片库未能更新。请点击“扫描更新”同步图片库。",
        )?;
        Ok(())
    }

    fn restore_with(
        &self,
        ids: &[String],
        bin: &Recycle,
        expected: Option<&HashMap<String, String>>,
    ) -> Result<Value> {
        if let Some(tokens) = expected {
            ensure!(
                tokens.len() == ids.len()
                    && ids.iter().all(|id| {
                        tokens
                            .get(id)
                            .is_some_and(|token| uuid::Uuid::parse_str(token).is_ok())
                    }),
                "E_INVALID: Every restored photo must have its own action token"
            );
        }
        let mut restored = Vec::new();
        let mut failed = Vec::new();
        let mut seen = HashSet::new();
        for id in ids.iter().filter(|id| seen.insert(*id)) {
            match self.restore_one(id, bin, expected.and_then(|tokens| tokens.get(id))) {
                Ok(()) => restored.push(id),
                Err(error) => failed.push(json!({"id":id,"message":format!("{error:#}")})),
            }
        }
        Ok(json!({"restored":restored,"failed":failed}))
    }

    fn restore_one(&self, id: &str, bin: &Recycle, expected: Option<&String>) -> Result<()> {
        let mut db = self.db()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let original = Original::load(&tx, id)?;
        ensure!(original.trashed, "E_NOT_FOUND: 照片不在废纸篓中。");
        if let Some(token) = expected {
            let actual = original
                .trash_path
                .as_deref()
                .and_then(crate::recycle::operation_id);
            ensure!(
                actual.as_ref() == Some(token),
                "E_CONFLICT: 照片已被再次移到废纸篓，旧的撤销操作无法放回本次移除的照片。"
            );
        }
        let changed = tx.execute(
            "UPDATE assets SET availability='available',trashed_at=NULL,trash_path=NULL
             WHERE id=?1 AND trashed_at IS NOT NULL",
            [id],
        )?;
        ensure!(changed == 1, "E_CONFLICT: 未能恢复照片记录，请刷新后重试。");
        original.check_destination()?;
        (bin.restore)(&original.path, original.trash_path.as_deref())?;
        tx.commit()
            .context("E_RECOVERY: 原片已放回原处，但图片库未能更新。请重新扫描图片库。")
    }
}
