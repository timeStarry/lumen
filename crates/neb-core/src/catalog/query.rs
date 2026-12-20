use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::Arc,
};

use anyhow::{bail, ensure, Context, Result};
use rusqlite::{OptionalExtension, Transaction};
use serde::Deserialize;
use serde_json::{json, Value};

use super::{collections, pairs::PairIndex, scan, workflows, Core};

mod cull_marks;
mod page;
mod review;
mod stats;
use review::ReviewState;

const LIST_MEMO_ENTRIES: usize = 8;

// Retain local absences for recovery by ID, outside of browsing and selection.
// A remote row may still have an offline snapshot, even after a remote scan.
pub(super) const BROWSABLE_SOURCE: &str = "(availability<>'missing' OR source_key IS NOT NULL)";

#[derive(Deserialize)]
pub(super) struct AssetQuery {
    /// Only `asset.ids` needs a compact snapshot of the selectable file pairs.
    pub include_companions: Option<bool>,
    pub review_state: Option<ReviewState>,
    pub library_id: Option<String>,
    /// Optional transient source guard, never a persisted smart-collection rule.
    pub workflow_id: Option<String>,
    pub query: Option<String>,
    pub rating: Option<u8>,
    pub limit: Option<u32>,
    pub offset: Option<u32>,
    pub format: Option<String>,
    pub sort_by: Option<String>,
    pub sort_direction: Option<String>,
    pub flag: Option<String>,
    #[serde(default)]
    pub color_label: Option<String>,
    #[serde(default)]
    pub collection_id: Option<String>,
    #[serde(default)]
    pub keyword: Option<String>,
    pub import_batch_id: Option<String>,
    /// Exact EXIF camera model, as listed by `asset.facets`.
    pub camera: Option<String>,
    /// Exact EXIF lens, as listed by `asset.facets`.
    pub lens: Option<String>,
    /// Inclusive capture-date bounds, `YYYY-MM-DD`, compared with the camera's local date.
    pub captured_from: Option<String>,
    pub captured_to: Option<String>,
    /// Library-relative folder (`a/b`); photos in it and its subfolders.
    #[serde(default)]
    pub folder: Option<String>,
    /// Highest rating to include, for "not yet rated".
    #[serde(default)]
    pub rating_max: Option<u8>,
    /// Inclusive focal length range in mm, from EXIF `Focal Length`.
    #[serde(default)]
    pub focal_min: Option<f64>,
    #[serde(default)]
    pub focal_max: Option<f64>,
    /// Inclusive ISO range.
    #[serde(default)]
    pub iso_min: Option<f64>,
    #[serde(default)]
    pub iso_max: Option<f64>,
}

pub(super) struct ListSnapshot {
    pub displayed: Vec<String>,
    pub file_total: usize,
    pub pairs: Arc<PairIndex>,
    review_members: Option<HashSet<String>>,
}

pub(super) struct ListMemo {
    pub key: QueryParts,
    pub revision: i64,
    pub snapshot: Arc<ListSnapshot>,
}

// The complete compiled predicate, bound parameters and order are the memo key.
// In particular two searches can share FTS tokens but differ in keyword LIKE.
#[derive(Clone, PartialEq)]
pub(super) struct QueryParts {
    library_id: Option<String>,
    order: String,
    where_sql: String,
    where_params: Vec<rusqlite::types::Value>,
    uses_full_revision: bool,
    review_state: Option<ReviewState>,
}

/// SQLite LIKE folds ASCII case and interprets '%' and '_'. The binary range
/// covers the exact key segment ('0' immediately follows '/') on the existing
/// (library_id, key) index. The caller passes the library-relative folder.
pub(super) fn folder_key_range(prefix: &str, folder: &str) -> (String, String) {
    let prefix = prefix.trim_matches('/');
    let effective = if prefix.is_empty() {
        folder.to_owned()
    } else {
        format!("{prefix}/{folder}")
    };
    (format!("{effective}/"), format!("{effective}0"))
}

pub(super) fn visible_scope(
    library_id: Option<&str>,
) -> (&'static str, Vec<rusqlite::types::Value>) {
    match library_id {
        Some(id) => (
            "trashed_at IS NULL AND library_id=?",
            vec![rusqlite::types::Value::Text(id.to_owned())],
        ),
        None => (
            "trashed_at IS NULL AND library_id IN (SELECT id FROM libraries WHERE hidden=0)",
            Vec::new(),
        ),
    }
}

impl Core {
    /// Camera models and lenses present in a library, most common first, for filter menus.
    pub(super) fn asset_facets(&self, library_id: &str) -> Result<Value> {
        self.library(library_id)?;
        let db = self.db()?;
        let facet = |column: &str| -> Result<Vec<Value>> {
            let mut statement = db.prepare(&format!(
                "SELECT {column} AS value,COUNT(*) FROM assets \
                 WHERE library_id=?1 AND trashed_at IS NULL AND availability<>'missing' \
                 AND {column} IS NOT NULL AND {column}<>'' \
                 GROUP BY {column} ORDER BY COUNT(*) DESC,{column} LIMIT 200"
            ))?;
            let rows = statement
                .query_map([library_id], |row| {
                    Ok(json!({"value": row.get::<_, String>(0)?, "count": row.get::<_, i64>(1)?}))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        };
        let cameras = facet("camera")?;
        let lenses = facet("lens")?;
        let (first, last): (Option<String>, Option<String>) = db.query_row(
            "SELECT MIN(substr(captured_at,1,10)),MAX(substr(captured_at,1,10)) \
             FROM assets WHERE library_id=?1 AND trashed_at IS NULL AND captured_at<>'' AND availability<>'missing'",
            [library_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        Ok(
            json!({"cameras": cameras, "lenses": lenses, "captured": {"first": first, "last": last}}),
        )
    }

    /// Validates an asset filter and builds minimal active WHERE and ORDER BY clauses
    /// so SQLite can pick composite `(library_id, ...)` B-tree indexes directly.
    pub(super) fn query_parts(&self, args: &AssetQuery) -> Result<QueryParts> {
        use rusqlite::types::Value as V;

        ensure!(
            valid_day(&args.captured_from) && valid_day(&args.captured_to),
            "E_INVALID: captured_from and captured_to must be YYYY-MM-DD dates"
        );
        ensure!(
            args.rating.is_none_or(|rating| rating <= 5)
                && args.rating_max.is_none_or(|rating| rating <= 5),
            "E_INVALID: Rating must be from 0 to 5"
        );
        let query = args.query.as_deref().unwrap_or_default();
        ensure!(
            query.chars().count() <= 256,
            "E_INVALID: Search query is too long"
        );
        let format = args.format.as_deref().unwrap_or("all");
        ensure!(
            ["all", "photo", "raw", "jpeg", "video"].contains(&format),
            "E_INVALID: Unknown image format filter"
        );
        let sort = match args.sort_by.as_deref().unwrap_or("captured_at") {
            "captured_at" => "captured_at",
            "modified_at" => "modified_at",
            "created_at" => "created_at",
            "filename" => "filename",
            "rating" => "rating",
            _ => bail!("E_INVALID: Unknown asset sort field"),
        };
        let flag = args.flag.as_deref().unwrap_or("any");
        ensure!(
            ["any", "pick", "none", "reject", "not_reject"].contains(&flag),
            "E_INVALID: Unknown flag filter"
        );
        let color_label = args.color_label.as_deref().unwrap_or("any");
        ensure!(
            ["any", "none", "red", "yellow", "green", "blue"].contains(&color_label),
            "E_INVALID: Unknown color label filter"
        );
        let direction = match args.sort_direction.as_deref().unwrap_or("desc") {
            "asc" => "ASC",
            "desc" => "DESC",
            _ => bail!("E_INVALID: Unknown asset sort direction"),
        };
        // A creation-date sort (also in a nested smart rule) may backfill file
        // timestamps before opening the read snapshot. Reject stale jobs first.
        if args.workflow_id.is_some() && (sort == "created_at" || args.collection_id.is_some()) {
            let db = self.db()?;
            workflows::verify_scope(&db, args)?;
        }
        if sort == "created_at" {
            self.backfill_created_at(args.library_id.as_deref())?;
        }
        let order = if matches!(sort, "created_at" | "captured_at") {
            format!("({sort}='') ASC,{sort} {direction},path ASC,id ASC")
        } else {
            format!("{sort} {direction},path ASC,id ASC")
        };
        let query = query.trim();

        let (scope_sql, mut where_params) = visible_scope(args.library_id.as_deref());
        let mut clauses = vec![scope_sql.to_owned(), BROWSABLE_SOURCE.to_owned()];
        let mut smart_uses_full_rev = false;

        if let Some(rating) = args.rating {
            clauses.push("rating>=?".to_owned());
            where_params.push(V::Integer(rating.into()));
        }
        if let Some(rating_max) = args.rating_max {
            clauses.push("rating<=?".to_owned());
            where_params.push(V::Integer(rating_max.into()));
        }
        if query.chars().any(char::is_alphanumeric) {
            // Quote all user terms: FTS operators cannot escape into the expression.
            let search = query
                .split(|c: char| !c.is_alphanumeric() && c != '_')
                .filter(|word| !word.is_empty())
                .map(|word| format!("\"{word}\"*"))
                .collect::<Vec<_>>()
                .join(" AND ");
            let like_pattern = format!(
                "%{}%",
                query
                    .replace('\\', "\\\\")
                    .replace('%', "\\%")
                    .replace('_', "\\_")
            );
            clauses.push(
                "(rowid IN (SELECT rowid FROM assets_fts WHERE assets_fts MATCH ?) OR id IN (SELECT ak.asset_id FROM asset_keywords ak JOIN keywords k ON k.id=ak.keyword_id WHERE k.path LIKE ? ESCAPE '\\'))"
                    .to_owned(),
            );
            where_params.push(V::Text(search));
            where_params.push(V::Text(like_pattern));
        } else if !query.is_empty() {
            // Emoji and punctuation (including '_') may have no FTS tokens.
            // Match them literally without broadening Select All to the library
            // or matching punctuation from serialized metadata's JSON syntax.
            clauses.push(
                "(instr(filename,?)>0 OR id IN (SELECT ak.asset_id FROM asset_keywords ak JOIN keywords k ON k.id=ak.keyword_id WHERE instr(k.path,?)>0))"
                    .to_owned(),
            );
            where_params.push(V::Text(query.to_owned()));
            where_params.push(V::Text(query.to_owned()));
        }
        match format {
            "photo" => clauses.push("kind<>'video'".to_owned()),
            "raw" => clauses.push("kind='raw'".to_owned()),
            "jpeg" => clauses.push("lower(extension) IN ('jpg','jpeg')".to_owned()),
            "video" => clauses.push("kind='video'".to_owned()),
            _ => {}
        }
        match flag {
            "any" => {}
            "not_reject" => clauses.push("flag<>'reject'".to_owned()),
            exact => {
                clauses.push("flag=?".to_owned());
                where_params.push(V::Text(exact.to_owned()));
            }
        }
        if color_label != "any" {
            clauses.push("color_label=?".to_owned());
            where_params.push(V::Text(color_label.to_owned()));
        }
        if let Some(raw_kw) = args.keyword.as_deref().filter(|k| !k.trim().is_empty()) {
            let norm_kw = crate::xmp::normalize_keyword_path(raw_kw)
                .context("E_INVALID: Invalid keyword filter")?;
            // A child must have the exact parent path, including its case.
            // SQLite LIKE folds ASCII and would merge e.g. Trip and trip.
            let child_prefix = format!("{norm_kw} > ");
            clauses.push(
                "id IN (SELECT ak.asset_id FROM asset_keywords ak JOIN keywords k ON k.id=ak.keyword_id WHERE k.path=? OR instr(k.path,?)=1)"
                    .to_owned(),
            );
            where_params.push(V::Text(norm_kw));
            where_params.push(V::Text(child_prefix));
        }
        if let Some(collection_id) = args
            .collection_id
            .as_deref()
            .filter(|id| !id.trim().is_empty())
        {
            let (coll_lib_id, coll_kind, rules_json): (String, String, Option<String>) = self
                .db()?
                .query_row(
                    "SELECT library_id,kind,rules_json FROM collections WHERE id=?1",
                    [collection_id],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?
                .context("E_NOT_FOUND: Collection does not exist")?;
            if coll_kind == "smart" {
                let mut rules_val = collections::parse_stored_smart_rules(rules_json.as_deref())?;
                if let Some(obj) = rules_val.as_object_mut() {
                    obj.insert("library_id".into(), json!(coll_lib_id));
                    obj.remove("collection_id");
                }
                let mut smart_query: AssetQuery = serde_json::from_value(rules_val)
                    .context("E_INVALID: Corrupted smart collection query")?;
                smart_query.collection_id = None;
                let smart_parts = self.query_parts(&smart_query)?;
                smart_uses_full_rev = true;
                clauses.push(format!("({})", smart_parts.where_sql));
                where_params.extend(smart_parts.where_params);
            } else {
                clauses.push(
                    "id IN (SELECT asset_id FROM collection_items WHERE collection_id=?)"
                        .to_owned(),
                );
                where_params.push(V::Text(collection_id.to_owned()));
                smart_uses_full_rev = true;
            }
        }
        if let Some(batch) = &args.import_batch_id {
            clauses.push("import_batch_id=?".to_owned());
            where_params.push(V::Text(batch.clone()));
        }
        if let Some(camera) = &args.camera {
            clauses.push("camera=?".to_owned());
            where_params.push(V::Text(camera.clone()));
        }
        if let Some(lens) = &args.lens {
            clauses.push("lens=?".to_owned());
            where_params.push(V::Text(lens.clone()));
        }
        if let Some(from) = &args.captured_from {
            clauses.push(
                "(captured_at<>'' AND captured_at>=? AND substr(captured_at,1,10)>=?)".to_owned(),
            );
            where_params.push(V::Text(from.clone()));
            where_params.push(V::Text(from.clone()));
        }
        if let Some(to) = &args.captured_to {
            clauses.push(
                "(captured_at<>'' AND captured_at<=? AND substr(captured_at,1,10)<=?)".to_owned(),
            );
            where_params.push(V::Text(format!("{to}\u{10ffff}")));
            where_params.push(V::Text(to.clone()));
        }
        if let Some(folder) = args
            .folder
            .as_deref()
            .map(|folder| folder.trim_matches('/'))
            .filter(|folder| !folder.is_empty())
        {
            let prefix = args
                .library_id
                .as_deref()
                .and_then(|id| self.library(id).ok())
                .map(|lib| lib.source_prefix)
                .unwrap_or_default();
            let (start, end) = folder_key_range(&prefix, folder);
            clauses.push("(key>=? AND key<?)".to_owned());
            where_params.push(V::Text(start));
            where_params.push(V::Text(end));
        }
        if let Some(focal_min) = args.focal_min {
            clauses.push("focal_length_mm>=?".to_owned());
            where_params.push(V::Real(focal_min));
        }
        if let Some(focal_max) = args.focal_max {
            clauses.push("focal_length_mm<=?".to_owned());
            where_params.push(V::Real(focal_max));
        }
        if let Some(iso_min) = args.iso_min {
            clauses.push("iso_value>=?".to_owned());
            where_params.push(V::Real(iso_min));
        }
        if let Some(iso_max) = args.iso_max {
            clauses.push("iso_value<=?".to_owned());
            where_params.push(V::Real(iso_max));
        }

        let uses_full_revision = args.review_state.is_some()
            || args.rating.is_some()
            || args.rating_max.is_some()
            || flag != "any"
            || color_label != "any"
            || args
                .keyword
                .as_deref()
                .is_some_and(|k| !k.trim().is_empty())
            || !query.is_empty()
            || smart_uses_full_rev
            || args.import_batch_id.is_some()
            || matches!(sort, "rating" | "created_at");

        Ok(QueryParts {
            library_id: args.library_id.clone(),
            order,
            where_sql: clauses.join(" AND "),
            where_params,
            uses_full_revision,
            review_state: args.review_state,
        })
    }

    pub(super) fn count_displayed_for_query(&self, args: &AssetQuery) -> Result<usize> {
        let parts = self.query_parts(args)?;
        let db = self.db()?;
        let read = db.unchecked_transaction()?;
        let snapshot = self.cached_snapshot(&read, &parts)?;
        Ok(snapshot.displayed.len())
    }

    fn cached_snapshot(
        &self,
        read: &Transaction<'_>,
        parts: &QueryParts,
    ) -> Result<Arc<ListSnapshot>> {
        let (full_rev, structural_rev): (i64, i64) = read.query_row(
            "SELECT value,structural_value FROM catalog_revision WHERE id=1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let expected_rev = if parts.uses_full_revision {
            full_rev
        } else {
            structural_rev
        };
        if let Ok(mut memo) = self.list_memo.lock() {
            memo.retain(|entry| {
                entry.revision
                    == if entry.key.uses_full_revision {
                        full_rev
                    } else {
                        structural_rev
                    }
            });
            if let Some(position) = memo.iter().position(|entry| entry.key == *parts) {
                let hit = memo.remove(position);
                let snapshot = Arc::clone(&hit.snapshot);
                memo.push(hit);
                return Ok(snapshot);
            }
        }
        let pairs = self.pair_index(read, parts.library_id.as_deref(), structural_rev)?;
        let snapshot = Arc::new(Self::list_snapshot(read, parts, pairs)?);
        if let Ok(mut memo) = self.list_memo.lock() {
            if memo.len() >= LIST_MEMO_ENTRIES {
                memo.remove(0);
            }
            memo.push(ListMemo {
                key: parts.clone(),
                revision: expected_rev,
                snapshot: Arc::clone(&snapshot),
            });
        }
        Ok(snapshot)
    }

    pub(super) fn list_assets(&self, args: AssetQuery) -> Result<Value> {
        let limit = args.limit.unwrap_or(200);
        ensure!(
            (1..=1000).contains(&limit),
            "E_INVALID: Query limit must be between 1 and 1000"
        );
        let parts = self.query_parts(&args)?;
        let db = self.db()?;
        // One read snapshot, so the revision and the rows it describes cannot disagree.
        let read = db.unchecked_transaction()?;
        workflows::verify_scope(&read, &args)?;
        let snapshot = self.cached_snapshot(&read, &parts)?;
        let file_total = snapshot.file_total;
        let total = snapshot.displayed.len();
        let page: Vec<&String> = snapshot
            .displayed
            .iter()
            .skip(args.offset.unwrap_or(0) as usize)
            .take(limit as usize)
            .collect();
        let assets = page::load(&read, &page)?;
        // Release the catalog before serializing large EXIF maps or recipes.
        drop(read);
        drop(db);
        let items = page::render(assets, |_| Some(snapshot.pairs.as_ref()))?;
        Ok(json!({"items": items, "total": total, "file_total": file_total}))
    }

    /// Ordered, pair-collapsed IDs matching the same filter as `asset.list`, without
    /// page slicing or per-row JSON hydration. Powers instant full-filter `⌘A`.
    pub(super) fn asset_ids(&self, args: AssetQuery) -> Result<Value> {
        let parts = self.query_parts(&args)?;
        let db = self.db()?;
        let read = db.unchecked_transaction()?;
        workflows::verify_scope(&read, &args)?;
        let snapshot = self.cached_snapshot(&read, &parts)?;
        drop(read);
        drop(db);
        let mut result = json!({
            "ids": snapshot.displayed.as_slice(),
            "total": snapshot.displayed.len(),
            "file_total": snapshot.file_total,
        });
        if args.include_companions == Some(true) {
            result["companions"] = Value::Object(
                snapshot
                    .displayed
                    .iter()
                    .filter_map(|id| {
                        let other = snapshot.pairs.companion_id(id)?;
                        Some((id.clone(), Value::String(other.to_owned())))
                    })
                    .collect(),
            );
        }
        Ok(result)
    }

    /// Overview numbers for the same filter the grid shows. Photo counts collapse
    /// RAW + JPEG pairs like the grid; `bytes` counts every file.
    pub(super) fn asset_stats(&self, args: AssetQuery) -> Result<Value> {
        let parts = self.query_parts(&args)?;
        let db = self.db()?;
        let read = db.unchecked_transaction()?;
        workflows::verify_scope(&read, &args)?;
        let snapshot = self.cached_snapshot(&read, &parts)?;
        let mut statement = read.prepare(&format!(
            "SELECT id,rating,flag,size,substr(captured_at,1,10),camera,lens,focal_length_mm,iso_value \
             FROM assets WHERE {}",
            parts.where_sql
        ))?;
        let mut rows = statement.query(rusqlite::params_from_iter(parts.where_params.iter()))?;
        let overview = stats::collect(&mut rows, &snapshot)?;
        drop(rows);
        drop(statement);
        drop(read);
        drop(db);
        Ok(overview.into_value(&snapshot, &args))
    }

    /// A library's child folders, nested, with photo counts that match the grid
    /// (a RAW + JPEG pair counts once). The library's own root directory (`source_prefix`)
    /// never appears in the tree; `path` is library-relative and matches `asset.list` `folder`.
    pub(super) fn library_folders(&self, library_id: &str) -> Result<Value> {
        let library = self.library(library_id)?;
        let prefix = library.source_prefix.trim_matches('/');
        let args: AssetQuery = serde_json::from_value(json!({"library_id": library_id}))?;
        let parts = self.query_parts(&args)?;
        let db = self.db()?;
        let read = db.unchecked_transaction()?;
        let snapshot = self.cached_snapshot(&read, &parts)?;
        let shown: HashSet<&str> = snapshot.displayed.iter().map(String::as_str).collect();
        let mut statement = read.prepare(
            "SELECT id,key FROM assets WHERE library_id=?1 AND trashed_at IS NULL AND key IS NOT NULL",
        )?;
        // Keys are location-relative; stripping the stored prefix is sufficient.
        // Looking up a similarly named directory on disk breaks offline trees and
        // can block the database mutex on a disconnected external drive.
        let mut counts: BTreeMap<String, u64> = BTreeMap::new();
        for row in statement.query_map([library_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })? {
            let (id, key) = row?;
            if !shown.contains(id.as_str()) {
                continue;
            }
            let Some(relative_key) = strip_library_prefix(&key, prefix) else {
                continue;
            };
            let segments: Vec<&str> = relative_key.split('/').filter(|s| !s.is_empty()).collect();
            if segments.len() > 1
                && segments[..segments.len() - 1]
                    .iter()
                    .any(|seg| scan::is_package_bundle_name(seg))
            {
                continue;
            }
            for depth in 1..segments.len() {
                *counts.entry(segments[..depth].join("/")).or_default() += 1;
            }
        }
        drop(statement);
        drop(read);
        drop(db);
        // Sorted descendants precede their parents in reverse order. Attaching
        // each node once avoids rescanning the entire folder set for every node.
        let mut children: HashMap<&str, Vec<Value>> = HashMap::new();
        for (path, count) in counts.iter().rev() {
            let (parent, name) = path.rsplit_once('/').unwrap_or(("", path.as_str()));
            let mut nested = children.remove(path.as_str()).unwrap_or_default();
            nested.reverse();
            let mut node = json!({"path": path, "name": name, "count": count});
            node["children"] = Value::Array(nested);
            children.entry(parent).or_default().push(node);
        }
        let mut folders = children.remove("").unwrap_or_default();
        folders.reverse();
        let mut result = json!({"library_id": library_id, "total": snapshot.displayed.len()});
        result["folders"] = Value::Array(folders);
        Ok(result)
    }

    /// The ordered, pair-collapsed ID list of one query. Recomputed only when the
    /// relevant catalog revision or the query changes, so paging costs one page of rows.
    fn list_snapshot(
        db: &Transaction<'_>,
        parts: &QueryParts,
        pairs: Arc<PairIndex>,
    ) -> Result<ListSnapshot> {
        if let Some(state) = parts.review_state {
            return review::snapshot(db, parts, pairs, state);
        }
        let mut statement = db.prepare(&format!(
            "SELECT id FROM assets WHERE {} ORDER BY {}",
            parts.where_sql, parts.order
        ))?;
        let ids = statement
            .query_map(
                rusqlite::params_from_iter(parts.where_params.iter()),
                |row| row.get::<_, String>(0),
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let file_total = ids.len();
        Ok(ListSnapshot {
            displayed: pairs.collapse(ids),
            review_members: None,
            file_total,
            pairs,
        })
    }
}

fn valid_day(day: &Option<String>) -> bool {
    day.as_deref().is_none_or(|day| {
        day.len() == 10 && chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d").is_ok()
    })
}

fn strip_library_prefix<'a>(key: &'a str, source_prefix: &str) -> Option<&'a str> {
    let key = key.trim_start_matches('/');
    let prefix = source_prefix.trim_matches('/');
    if prefix.is_empty() {
        Some(key)
    } else {
        key.strip_prefix(prefix)?.strip_prefix('/')
    }
}
