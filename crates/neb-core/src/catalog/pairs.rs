//! One index per library scope and structural revision. An unfiltered pair must
//! remain unambiguous regardless of the active sort, search or rating filter.
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::Arc,
};

use anyhow::{Context, Result};
use rusqlite::{params_from_iter, OptionalExtension, Transaction};
use serde::Serialize;
use serde_json::Value;

use super::{
    query::{visible_scope, BROWSABLE_SOURCE},
    Core,
};
use crate::Asset;

#[derive(Serialize)]
pub(super) struct PairVariant {
    id: String,
    filename: String,
    extension: String,
    kind: String,
    has_edits: bool,
    missing: bool,
    size: u64,
    #[serde(skip)]
    import_batch: Option<String>,
    #[serde(skip)]
    browsable: bool,
}

pub(super) struct PairIndex {
    library_id: Option<String>,
    revision: i64,
    // A pair is allocated once, shared by both of its keys and every view.
    by_member: HashMap<String, Arc<[PairVariant; 2]>>,
}

impl PairIndex {
    fn load(db: &Transaction<'_>, library_id: Option<&str>, revision: i64) -> Result<Self> {
        let mut index = Self {
            library_id: library_id.map(str::to_owned),
            revision,
            by_member: HashMap::new(),
        };
        if let Some(id) = library_id {
            let enabled: bool = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM libraries WHERE id=?1 AND pair_raw_jpeg=1)",
                [id],
                |row| row.get(0),
            )?;
            if !enabled {
                return Ok(index);
            }
        }
        let (scope, params) = visible_scope(library_id);
        let mut stmt = db.prepare(&format!(
            "SELECT id,library_id,COALESCE(source_key,path),filename,extension,kind,
                    (edit_json IS NOT NULL OR crop_json IS NOT NULL),availability='missing',size,import_batch_id,
                    {BROWSABLE_SOURCE}
             FROM assets WHERE {scope} AND library_id IN (SELECT id FROM libraries WHERE pair_raw_jpeg=1)
             AND (kind='raw' OR lower(extension) IN ('jpg','jpeg'))"
        ))?;
        let mut groups: HashMap<(String, PathBuf), Vec<PairVariant>> = HashMap::new();
        let mut rows = stmt.query(params_from_iter(params.iter()))?;
        while let Some(row) = rows.next()? {
            let mut stem = PathBuf::from(row.get::<_, String>(2)?);
            if !stem.set_extension("") {
                continue;
            }
            let group = groups.entry((row.get(1)?, stem)).or_default();
            // A third member makes a group ambiguous. No need to retain more.
            if group.len() < 3 {
                group.push(PairVariant {
                    id: row.get(0)?,
                    filename: row.get(3)?,
                    extension: row.get(4)?,
                    kind: row.get(5)?,
                    has_edits: row.get(6)?,
                    missing: row.get(7)?,
                    size: row.get(8)?,
                    import_batch: row.get(9)?,
                    browsable: row.get(10)?,
                });
            }
        }
        for group in groups.into_values() {
            let Ok(mut pair) = <[PairVariant; 2]>::try_from(group) else {
                continue;
            };
            // Keep missing paths in the ambiguity check above. Losing a third
            // file must never silently pair two previously independent photos.
            if pair.iter().any(|member| !member.browsable) {
                continue;
            }
            if pair[0].kind != "raw" {
                pair.swap(0, 1);
            }
            if pair[0].kind != "raw" || pair[1].kind == "raw" {
                continue;
            }
            // A filename is not authority to mark, edit or trash a different
            // import. Keep the ordinary rule for two scanned files (None/None).
            // Check this only after rejecting ambiguous stems across the library.
            if pair[0].import_batch != pair[1].import_batch {
                continue;
            }
            let pair = Arc::new(pair);
            index
                .by_member
                .insert(pair[0].id.clone(), Arc::clone(&pair));
            index.by_member.insert(pair[1].id.clone(), pair);
        }
        Ok(index)
    }

    pub(super) fn get(&self, id: &str) -> Option<&[PairVariant; 2]> {
        self.by_member.get(id).map(Arc::as_ref)
    }

    /// Mirror trash_groups: a missing companion will never be moved implicitly.
    pub(super) fn companion_id(&self, id: &str) -> Option<&str> {
        self.get(id)?
            .iter()
            .find(|member| member.id != id && !member.missing)
            .map(|member| member.id.as_str())
    }

    /// A stable identifier for both members, independent of which one is displayed.
    pub(super) fn group_key(&self, id: &str) -> Option<&str> {
        self.get(id).map(|[raw, _]| raw.id.as_str())
    }

    pub(super) fn collapse(&self, ids: Vec<String>) -> Vec<String> {
        if self.by_member.is_empty() {
            return ids;
        }
        let matches: HashSet<&str> = ids.iter().map(String::as_str).collect();
        ids.iter()
            .filter(|id| {
                let Some([raw, jpeg]) = self.get(id) else {
                    return true;
                };
                // Only collapse if both members match. Prefer the member still
                // on disk, then edited RAW, then the camera JPEG.
                if !matches.contains(raw.id.as_str()) || !matches.contains(jpeg.id.as_str()) {
                    return true;
                }
                let show_raw = if raw.missing == jpeg.missing {
                    raw.has_edits
                } else {
                    jpeg.missing
                };
                *id == if show_raw { &raw.id } else { &jpeg.id }
            })
            .cloned()
            .collect()
    }
}

impl Core {
    pub(super) fn pair_index(
        &self,
        tx: &Transaction<'_>,
        library_id: Option<&str>,
        revision: i64,
    ) -> Result<Arc<PairIndex>> {
        if let Ok(cache) = self.pair_memo.lock() {
            if let Some(index) = cache.as_ref().filter(|index| {
                index.revision == revision && index.library_id.as_deref() == library_id
            }) {
                return Ok(Arc::clone(index));
            }
        }
        // A previously visited library may still be held by a different
        // filter's snapshot even though it is no longer the active scope.
        let retained = self.list_memo.lock().ok().and_then(|memo| {
            memo.iter()
                .map(|entry| &entry.snapshot.pairs)
                .find(|index| {
                    index.revision == revision && index.library_id.as_deref() == library_id
                })
                .cloned()
        });
        let index = match retained {
            Some(index) => index,
            None => Arc::new(PairIndex::load(tx, library_id, revision)?),
        };
        if let Ok(mut cache) = self.pair_memo.lock() {
            *cache = Some(Arc::clone(&index));
        }
        Ok(index)
    }

    pub(super) fn library_pairs(
        &self,
        tx: &Transaction<'_>,
        library_id: &str,
    ) -> Result<Arc<PairIndex>> {
        self.pair_index(tx, Some(library_id), structural_revision(tx)?)
    }

    pub fn asset_variants(&self, asset: &Asset) -> Result<Option<Value>> {
        if asset.library_id.is_empty()
            || (asset.kind != "raw" && !matches!(asset.extension.as_str(), "jpg" | "jpeg"))
        {
            return Ok(None);
        }
        let db = self.db()?;
        let tx = db.unchecked_transaction()?;
        let pairs = self.pair_index(&tx, Some(&asset.library_id), structural_revision(&tx)?)?;
        Ok(pairs.get(&asset.id).map(serde_json::to_value).transpose()?)
    }

    /// Resolve a whole batch in the same snapshot as the eventual mutation.
    /// Loading EXIF, recipes or keywords per asset is unnecessary for identity.
    pub(super) fn pair_members_in(
        &self,
        tx: &Transaction<'_>,
        ids: &[String],
    ) -> Result<Vec<String>> {
        let mut members = Vec::with_capacity(ids.len());
        let mut seen = HashSet::with_capacity(ids.len());
        let revision = structural_revision(tx)?;
        let mut indexes: HashMap<String, Arc<PairIndex>> = HashMap::new();
        let mut lookup = tx.prepare_cached("SELECT library_id FROM assets WHERE id=?1")?;
        for id in ids {
            if !seen.insert(id.clone()) {
                continue;
            }
            let library_id: String = lookup
                .query_row([id], |row| row.get(0))
                .optional()?
                .context("E_NOT_FOUND: Asset does not exist")?;
            members.push(id.clone());
            let pairs = match indexes.entry(library_id) {
                std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::hash_map::Entry::Vacant(entry) => {
                    let pairs = self.pair_index(tx, Some(entry.key()), revision)?;
                    entry.insert(pairs)
                }
            };
            if let Some([raw, jpeg]) = pairs.get(id) {
                let other = if *id == raw.id { &jpeg.id } else { &raw.id };
                if seen.insert(other.clone()) {
                    members.push(other.clone());
                }
            }
        }
        Ok(members)
    }

    pub fn expand_pair_members(&self, ids: &[String]) -> Result<Vec<String>> {
        let db = self.db()?;
        let tx = db.unchecked_transaction()?;
        self.pair_members_in(&tx, ids)
    }
}

fn structural_revision(tx: &Transaction<'_>) -> Result<i64> {
    Ok(tx.query_row(
        "SELECT structural_value FROM catalog_revision WHERE id=1",
        [],
        |row| row.get(0),
    )?)
}
