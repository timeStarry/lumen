mod keywords;
mod membership;
mod rules;

pub(super) use rules::parse_stored_smart_rules;
use std::collections::HashMap;

use anyhow::{bail, ensure, Context, Result};
use chrono::Utc;
use rusqlite::{params, Connection, OptionalExtension, Row, Transaction, TransactionBehavior};
use serde::Deserialize;
use serde_json::{json, Value};
use uuid::Uuid;

use crate::{xmp, Collection};

use super::{parse, query::AssetQuery, Core};

#[derive(Deserialize)]
pub(super) struct CollectionListArgs {
    pub library_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CollectionCreateArgs {
    pub library_id: String,
    pub name: String,
    #[serde(default = "default_manual_kind")]
    pub kind: String,
    #[serde(default)]
    pub rules: Option<Value>,
    #[serde(default)]
    pub asset_ids: Vec<String>,
}

fn default_manual_kind() -> String {
    "manual".to_owned()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CollectionUpdateArgs {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub rules: Option<Value>,
}

#[derive(Deserialize)]
pub(super) struct CollectionAssetsArgs {
    pub id: String,
    pub asset_ids: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct KeywordSetArgs {
    pub ids: Vec<String>,
    #[serde(default)]
    pub add: Vec<String>,
    #[serde(default)]
    pub remove: Vec<String>,
    #[serde(default)]
    pub replace: Option<Vec<String>>,
}

pub(super) fn load_keywords_for_asset(conn: &Connection, asset_id: &str) -> Result<Vec<String>> {
    let mut stmt = conn.prepare_cached(
        "SELECT k.path FROM asset_keywords ak
         JOIN keywords k ON k.id=ak.keyword_id
         WHERE ak.asset_id=?1
         ORDER BY k.path ASC",
    )?;
    let rows = stmt
        .query_map([asset_id], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

pub(super) fn load_keywords_for_assets(
    conn: &Connection,
    asset_ids: &[&String],
) -> Result<HashMap<String, Vec<String>>> {
    let mut map: HashMap<String, Vec<String>> = HashMap::new();
    if asset_ids.is_empty() {
        return Ok(map);
    }
    let placeholders = vec!["?"; asset_ids.len()].join(",");
    let mut stmt = conn.prepare(&format!(
        "SELECT ak.asset_id, k.path FROM asset_keywords ak
         JOIN keywords k ON k.id=ak.keyword_id
         WHERE ak.asset_id IN ({placeholders})
         ORDER BY k.path ASC"
    ))?;
    let rows = stmt.query_map(
        rusqlite::params_from_iter(asset_ids.iter().copied()),
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
    )?;
    for row in rows {
        let (asset_id, path) = row?;
        map.entry(asset_id).or_default().push(path);
    }
    Ok(map)
}

pub(super) fn replace_asset_keywords_tx(
    tx: &Transaction<'_>,
    library_id: &str,
    asset_id: &str,
    keywords: &[String],
) -> Result<()> {
    tx.execute("DELETE FROM asset_keywords WHERE asset_id=?1", [asset_id])?;
    let now = Utc::now().to_rfc3339();
    for raw in keywords {
        let Some(norm) = xmp::normalize_keyword_path(raw) else {
            continue;
        };
        let keyword_id: String = match tx
            .query_row(
                "SELECT id FROM keywords WHERE library_id=?1 AND path=?2",
                params![library_id, norm],
                |row| row.get(0),
            )
            .optional()?
        {
            Some(existing) => existing,
            None => {
                let id = Uuid::new_v4().to_string();
                tx.execute(
                    "INSERT INTO keywords(id,library_id,path,created_at) VALUES(?1,?2,?3,?4)",
                    params![id, library_id, norm, now],
                )?;
                id
            }
        };
        tx.execute(
            "INSERT OR IGNORE INTO asset_keywords(asset_id,keyword_id) VALUES(?1,?2)",
            params![asset_id, keyword_id],
        )?;
    }
    Ok(())
}

fn validate_collection_name(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    ensure!(
        !trimmed.is_empty() && trimmed.chars().count() <= 80,
        "E_INVALID: Collection name must contain 1 to 80 characters"
    );
    Ok(trimmed.to_owned())
}

struct StoredCollection {
    item: Collection,
    rules_json: Option<String>,
}

fn stored_collection(row: &Row<'_>) -> rusqlite::Result<StoredCollection> {
    Ok(StoredCollection {
        item: Collection {
            id: row.get(0)?,
            library_id: row.get(1)?,
            name: row.get(2)?,
            kind: row.get(3)?,
            rules: None,
            rule_error: None,
            item_count: 0,
            created_at: row.get(5)?,
        },
        rules_json: row.get(4)?,
    })
}

impl Core {
    pub(super) fn list_collections(&self, library_id: &str) -> Result<Vec<Collection>> {
        self.library(library_id)?;
        let rows = {
            let db = self.db()?;
            let mut stmt = db.prepare(
                "SELECT id,library_id,name,kind,rules_json,created_at
                 FROM collections WHERE library_id=?1
                 ORDER BY CASE kind WHEN 'smart' THEN 0 ELSE 1 END, created_at ASC, id ASC",
            )?;
            let result = stmt
                .query_map([library_id], stored_collection)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            result
        };
        rows.into_iter()
            .map(|entry| self.load_collection(entry))
            .collect()
    }

    pub(super) fn collection(&self, id: &str) -> Result<Collection> {
        let entry = self
            .db()?
            .query_row(
                "SELECT id,library_id,name,kind,rules_json,created_at FROM collections WHERE id=?1",
                [id],
                stored_collection,
            )
            .optional()?
            .context("E_NOT_FOUND: Collection does not exist")?;
        self.load_collection(entry)
    }

    fn load_collection(&self, row: StoredCollection) -> Result<Collection> {
        let mut item = row.item;
        if item.kind == "smart" {
            let result = (|| -> Result<usize> {
                let rules = parse_stored_smart_rules(row.rules_json.as_deref())?;
                let mut query: AssetQuery = serde_json::from_value(rules.clone())
                    .context("E_INVALID: 智能精选集的筛选条件类型错误。")?;
                query.library_id = Some(item.library_id.clone());
                let count = self.count_displayed_for_query(&query)?;
                item.rules = Some(rules);
                Ok(count)
            })();
            match result {
                Ok(count) => item.item_count = count,
                Err(error) if error.to_string().starts_with("E_INVALID:") => {
                    // Don't hide healthy albums or treat a broken rule as "all".
                    item.rule_error = Some("筛选条件无法识别，请重新编辑智能精选集。".to_owned());
                }
                Err(error) => return Err(error),
            }
        } else {
            let db = self.db()?;
            let tx = db.unchecked_transaction()?;
            return self.manual_collection_in(&tx, item);
        }
        Ok(item)
    }

    pub(super) fn create_collection(&self, args: CollectionCreateArgs) -> Result<Collection> {
        self.library(&args.library_id)?;
        let name = validate_collection_name(&args.name)?;
        ensure!(
            matches!(args.kind.as_str(), "manual" | "smart"),
            "E_INVALID: Collection kind must be manual or smart"
        );
        let rules_json = if args.kind == "smart" {
            ensure!(
                args.asset_ids.is_empty(),
                "E_INVALID: 智能精选集按条件更新，不能手动指定照片。"
            );
            let rules = args
                .rules
                .as_ref()
                .context("E_INVALID: Smart collection requires rules")?;
            Some(self.validate_smart_rules(rules, &args.library_id)?)
        } else {
            ensure!(
                args.rules.is_none(),
                "E_INVALID: 手动精选集不能指定筛选条件。"
            );
            None
        };
        let id = Uuid::new_v4().to_string();
        let created_at = Utc::now().to_rfc3339();
        let mut db = self.db()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO collections(id,library_id,name,kind,rules_json,created_at)
             VALUES(?1,?2,?3,?4,?5,?6)",
            params![id, args.library_id, name, args.kind, rules_json, created_at],
        )?;
        if args.kind == "manual" {
            self.insert_collection_members(
                &tx,
                &args.library_id,
                &id,
                &args.asset_ids,
                &created_at,
            )?;
            let item = Collection {
                id,
                library_id: args.library_id,
                name,
                kind: args.kind,
                rules: None,
                rule_error: None,
                item_count: 0,
                created_at,
            };
            let receipt = self.manual_collection_in(&tx, item)?;
            tx.commit()?;
            return Ok(receipt);
        }
        tx.commit()?;
        drop(db);
        self.collection(&id)
    }

    pub(super) fn update_collection(&self, args: CollectionUpdateArgs) -> Result<Collection> {
        let existing = self.collection(&args.id)?;
        let next_name = args
            .name
            .as_deref()
            .map(validate_collection_name)
            .transpose()?;
        let next_rules_json = match (&existing.kind[..], args.rules) {
            ("smart", Some(rules)) => {
                Some(self.validate_smart_rules(&rules, &existing.library_id)?)
            }
            ("smart", None) if existing.rule_error.is_some() => {
                bail!("E_INVALID: 请先修复智能精选集的筛选条件。");
            }
            (_, Some(_)) => bail!("E_INVALID: Manual collection cannot store smart rules"),
            (_, None) => None,
        };
        let changed = self.db()?.execute(
            "UPDATE collections SET name=COALESCE(?1,name),rules_json=COALESCE(?2,rules_json) WHERE id=?3",
            params![next_name, next_rules_json, args.id],
        )?;
        ensure!(changed == 1, "E_NOT_FOUND: Collection does not exist");
        self.collection(&args.id)
    }

    pub(super) fn delete_collection(&self, id: &str) -> Result<Value> {
        let changed = self
            .db()?
            .execute("DELETE FROM collections WHERE id=?1", [id])?;
        ensure!(changed == 1, "E_NOT_FOUND: Collection does not exist");
        Ok(json!({ "id": id }))
    }

    pub(super) fn dispatch_collection_or_keyword(
        &self,
        command: &str,
        params: Value,
    ) -> Result<Option<Value>> {
        match command {
            "collection.list" => {
                let args: CollectionListArgs = parse(params)?;
                Ok(Some(serde_json::to_value(
                    self.list_collections(&args.library_id)?,
                )?))
            }
            "collection.get" => {
                let id = super::id(&params)?;
                Ok(Some(serde_json::to_value(self.collection(&id)?)?))
            }
            "collection.create" => {
                let args: CollectionCreateArgs = parse(params)?;
                Ok(Some(serde_json::to_value(self.create_collection(args)?)?))
            }
            "collection.update" => {
                let args: CollectionUpdateArgs = parse(params)?;
                Ok(Some(serde_json::to_value(self.update_collection(args)?)?))
            }
            "collection.delete" => {
                let id = super::id(&params)?;
                Ok(Some(self.delete_collection(&id)?))
            }
            "collection.add_assets" => {
                let args: CollectionAssetsArgs = parse(params)?;
                Ok(Some(self.change_collection_members(args, true)?))
            }
            "collection.remove_assets" => {
                let args: CollectionAssetsArgs = parse(params)?;
                Ok(Some(self.change_collection_members(args, false)?))
            }
            "library.keywords" => {
                let args: CollectionListArgs = parse(params)?;
                Ok(Some(self.library_keywords(&args.library_id)?))
            }
            "asset.keywords.set" => Ok(Some(self.set_keywords_with_effects(params)?.0)),
            _ => Ok(None),
        }
    }
}
