//! A mark receipt is scoped to the original selection and the fields that
//! actually changed. Validate and apply it in one SQLite write transaction.
use std::collections::HashMap;

use anyhow::{ensure, Context, Result};
use rusqlite::{params, OptionalExtension, Transaction, TransactionBehavior};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{json, Value};

use super::{id, parse, Core};

#[derive(Default, Deserialize)]
struct Batch {
    ids: Vec<String>,
    rating: Option<u8>,
    flag: Option<String>,
    color_label: Option<String>,
    #[serde(default, deserialize_with = "present")]
    rating_delta: Option<i8>,
    #[serde(default)]
    return_changes: bool,
    #[serde(default, deserialize_with = "present")]
    restore: Option<Vec<Change>>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Change {
    id: String,
    before: Marks,
    after: Marks,
}

#[derive(Clone, Default, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields, default)]
struct Marks {
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    rating: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    flag: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "present")]
    color_label: Option<String>,
}

// An omitted receipt field is untouched. Explicit null must never bypass a
// precondition or accidentally switch a restore request into an ordinary edit.
fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

fn valid_change<T: PartialEq>(before: &Option<T>, after: &Option<T>) -> bool {
    matches!((before, after), (None, None))
        || matches!((before, after), (Some(a), Some(b)) if a != b)
}

impl Marks {
    fn validate(&self) -> Result<()> {
        ensure!(
            self.rating.is_none_or(|v| v <= 5),
            "E_INVALID: Rating must be an integer from 0 to 5"
        );
        ensure!(
            matches!(
                self.flag.as_deref(),
                None | Some("none" | "pick" | "reject")
            ),
            "E_INVALID: Flag must be none, pick or reject"
        );
        ensure!(
            matches!(
                self.color_label.as_deref(),
                None | Some("none" | "red" | "yellow" | "green" | "blue")
            ),
            "E_INVALID: Color label must be none, red, yellow, green or blue"
        );
        Ok(())
    }

    fn project(&self, fields: &Marks) -> Marks {
        Marks {
            rating: fields.rating.and(self.rating),
            flag: fields.flag.as_ref().and(self.flag.as_ref()).cloned(),
            color_label: fields
                .color_label
                .as_ref()
                .and(self.color_label.as_ref())
                .cloned(),
        }
    }

    fn omit_unchanged(&mut self, old: &Marks) {
        if self.rating == old.rating {
            self.rating = None;
        }
        if self.flag == old.flag {
            self.flag = None;
        }
        if self.color_label == old.color_label {
            self.color_label = None;
        }
    }
}

impl Batch {
    fn target(&self, current: &Marks) -> Marks {
        let old = current.rating.unwrap_or_default();
        let rating = self
            .rating_delta
            .map(|delta| old.saturating_add_signed(delta).min(5))
            .or(self.rating);
        Marks {
            rating,
            flag: self.flag.clone(),
            color_label: self.color_label.clone(),
        }
    }

    fn validate(&self) -> Result<HashMap<&str, &Change>> {
        ensure!(
            (1..=1000).contains(&self.ids.len()) && self.ids.iter().all(|id| !id.is_empty()),
            "E_INVALID: A batch must contain 1 to 1000 assets"
        );
        ensure!(
            self.rating_delta
                .is_none_or(|d| matches!(d, -1 | 1) && self.rating.is_none()),
            "E_INVALID: Use rating or rating_delta (+1 or -1)"
        );
        let fields = self.target(&Marks::default());
        fields.validate()?;
        let mut restore = HashMap::new();
        if let Some(changes) = &self.restore {
            ensure!(
                fields == Marks::default() && (1..=2 * self.ids.len()).contains(&changes.len()),
                "E_INVALID: Restore requires a nonempty receipt and no new marks"
            );
            for change in changes {
                change.before.validate()?;
                change.after.validate()?;
                ensure!(
                    !change.id.is_empty() && restore.insert(change.id.as_str(), change).is_none(),
                    "E_INVALID: Missing or duplicate receipt id"
                );
                let Change { before, after, .. } = change;
                ensure!(
                    *after != Marks::default()
                        && valid_change(&before.rating, &after.rating)
                        && valid_change(&before.flag, &after.flag)
                        && valid_change(&before.color_label, &after.color_label),
                    "E_INVALID: Receipt fields must match and have different values"
                );
            }
        } else {
            ensure!(
                fields != Marks::default(),
                "E_INVALID: A batch must set a rating, flag or color label"
            );
        }
        Ok(restore)
    }

    fn plan(
        &self,
        tx: &Transaction<'_>,
        members: &[String],
        mut restore: HashMap<&str, &Change>,
    ) -> Result<Vec<Change>> {
        let mut changes = Vec::with_capacity(members.len());
        let mut read = tx.prepare_cached(
            "SELECT library_id,rating,flag,color_label FROM assets WHERE id=?1 AND trashed_at IS NULL",
        )?;
        let mut library = None;
        for id in members {
            let (library_id, current) = read
                .query_row([id], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        Marks {
                            rating: Some(row.get(1)?),
                            flag: Some(row.get(2)?),
                            color_label: Some(row.get(3)?),
                        },
                    ))
                })
                .optional()?
                .context("E_NOT_FOUND: 照片已移除或已在废纸篓中，请刷新后重试。")?;
            ensure!(
                library.get_or_insert_with(|| library_id.clone()) == &library_id,
                "E_INVALID: A batch can only mark assets in one library"
            );
            let after = if self.restore.is_some() {
                let Some(change) = restore.remove(id.as_str()) else {
                    continue;
                };
                ensure!(
                    current.project(&change.after) == change.after,
                    "E_CONFLICT: 照片已有更新的标记。这批标记未撤销，请先撤销后续更改。"
                );
                change.before.clone()
            } else {
                let mut target = self.target(&current);
                target.omit_unchanged(&current);
                if target == Marks::default() {
                    continue;
                }
                target
            };
            changes.push(Change {
                id: id.clone(),
                before: current.project(&after),
                after,
            });
        }
        for id in restore.keys() {
            let exists: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM assets WHERE id=?1 AND trashed_at IS NULL)",
                [id],
                |row| row.get(0),
            )?;
            ensure!(
                exists,
                "E_NOT_FOUND: 原批次中有照片已移除或已在废纸篓中。这批标记未撤销。"
            );
        }
        ensure!(
            restore.is_empty(),
            "E_INVALID: 照片或配对关系已改变。这批标记未撤销，请核对配对设置。"
        );
        Ok(changes)
    }
}

impl Core {
    pub(super) fn mark_one(&self, command: &str, params: Value) -> Result<Value> {
        let asset_id = id(&params)?;
        let mut batch = Batch {
            ids: vec![asset_id.clone()],
            ..Batch::default()
        };
        match command {
            "asset.rate" => batch.rating = Some(parse(params["rating"].clone())?),
            "asset.flag" => batch.flag = Some(parse(params["flag"].clone())?),
            _ => batch.color_label = Some(parse(params["color_label"].clone())?),
        }
        self.apply_marks(batch)?;
        Ok(serde_json::to_value(self.asset(&asset_id)?)?)
    }

    /// The service queues remote sidecars for the same members as the local
    /// writer, even if the caller chose the compact response without receipts.
    pub fn mark_batch_with_effects(&self, params: Value) -> Result<(Value, Vec<String>)> {
        if let Some(obj) = params.as_object().filter(|obj| obj.contains_key("restore")) {
            ensure!(
                obj.keys()
                    .all(|key| matches!(key.as_str(), "ids" | "restore" | "return_changes")),
                "E_INVALID: Restore does not accept new marks or unrelated fields"
            );
        }
        self.apply_marks(parse(params)?)
    }

    fn apply_marks(&self, batch: Batch) -> Result<(Value, Vec<String>)> {
        let restore = batch.validate()?;
        let mut db = self.db()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let members = self.pair_members_in(&tx, &batch.ids)?;
        let changes = batch.plan(&tx, &members, restore)?;
        {
            let mut write = tx.prepare_cached(
                "UPDATE assets SET rating=COALESCE(?1,rating),flag=COALESCE(?2,flag),
                 color_label=COALESCE(?3,color_label) WHERE id=?4 AND trashed_at IS NULL",
            )?;
            for change in &changes {
                let after = &change.after;
                let written = write.execute(params![
                    after.rating,
                    after.flag,
                    after.color_label,
                    change.id
                ])?;
                ensure!(written == 1, "E_NOT_FOUND: Asset does not exist");
            }
        }
        tx.commit()?;
        drop(db);
        let updated = if batch.restore.is_some() {
            changes.len()
        } else {
            members.len()
        };
        let mut response = json!({"updated":updated});
        if batch.return_changes {
            response["changes"] = serde_json::to_value(&changes)?;
        }
        let changed: Vec<_> = changes.into_iter().map(|change| change.id).collect();
        self.sync_xmp_if_enabled(&changed);
        Ok((response, changed))
    }
}
