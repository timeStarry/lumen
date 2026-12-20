//! Match moves before publishing any provisional IDs. Previously a renamed file
//! was first inserted as a new row, then deleted while its path was transferred
//! to the old ID. A cancellation or crash between the two commits split the photo
//! permanently, and marks applied to the transient ID could be lost.
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::Path,
};

use anyhow::Result;
use rusqlite::{params, Transaction};

use super::{has_sub_bundle_ancestor, quick_hash, DiscoveredLocalFile, KnownLocalAsset};

pub(super) struct Absences<'a> {
    missing: Vec<(&'a str, &'a KnownLocalAsset)>,
    packages: Vec<(&'a str, &'a KnownLocalAsset)>,
}

struct Candidate<'a> {
    old_key: &'a str,
    new_index: Option<usize>,
    ambiguous: bool,
}

impl<'a> Absences<'a> {
    /// Only hash new paths of a size that could be a move. A move is accepted
    /// only if exactly one absent identity and one new path share the fingerprint.
    /// The precomputed hash is reused by the normal inspection pipeline.
    pub(super) fn plan(
        root: &Path,
        known: &'a HashMap<String, KnownLocalAsset>,
        seen: &HashSet<String>,
        files: &mut [DiscoveredLocalFile],
        cancelled: impl Fn() -> bool,
    ) -> Option<Self> {
        let mut absent = Self {
            missing: vec![],
            packages: vec![],
        };
        let mut candidates: HashMap<u64, HashMap<&str, Candidate<'_>>> = HashMap::new();
        for (key, old) in known {
            if cancelled() {
                return None;
            }
            if old.trashed || seen.contains(key) {
                continue;
            }
            if has_sub_bundle_ancestor(root, Path::new(&old.path)) {
                absent.packages.push((key, old));
                continue;
            }
            if !matches!(fs::metadata(&old.path), Err(ref e) if e.kind() == std::io::ErrorKind::NotFound)
            {
                continue;
            }
            absent.missing.push((key, old));
            if let Some(hash) = old.quick_hash.as_deref() {
                candidates
                    .entry(old.size)
                    .or_default()
                    .entry(hash)
                    .and_modify(|entry| entry.ambiguous = true)
                    .or_insert(Candidate {
                        old_key: key,
                        new_index: None,
                        ambiguous: false,
                    });
            }
        }
        if candidates.is_empty() {
            return Some(absent);
        }
        for (index, file) in files.iter_mut().enumerate() {
            if cancelled() {
                return None;
            }
            let Some(matches) = candidates.get_mut(&file.size) else {
                continue;
            };
            if matches.is_empty() || known.contains_key(&file.path_key) {
                continue;
            }
            let Some(hash) = quick_hash(&file.path, file.size) else {
                // An unreadable candidate means uniqueness cannot be established.
                matches.clear();
                continue;
            };
            if let Some(candidate) = matches.get_mut(hash.as_str()) {
                if candidate.new_index.replace(index).is_some() {
                    candidate.ambiguous = true;
                }
            }
            file.prehashed = Some(hash);
        }
        for candidate in candidates.into_values().flat_map(HashMap::into_values) {
            if let Some(index) = candidate.new_index.filter(|_| !candidate.ambiguous) {
                files[index].moved_from = Some(candidate.old_key.to_owned());
            }
        }
        Some(absent)
    }

    pub(super) fn apply(&self, tx: &Transaction<'_>) -> Result<usize> {
        // Compare the path key again. Successfully moved IDs now point to
        // their new paths, and another writer may already have trashed a row.
        let mut hide = tx.prepare_cached(
            "UPDATE assets SET availability='missing' WHERE id=?1 AND path_key=?2
             AND trashed_at IS NULL AND availability<>'missing'",
        )?;
        let mut missing = 0;
        for (key, old) in &self.missing {
            missing += hide.execute(params![old.id, key])?;
        }
        if self.packages.is_empty() {
            return Ok(missing);
        }
        // A batch reset can leave both recipe columns empty even though an
        // undoable before-image is the user's only remaining copy of the work.
        let mut history = tx.prepare(
            "SELECT DISTINCT json_extract(i.value,'$.asset_id')
             FROM edit_batches b, json_each(b.items_json) i WHERE b.undone=0",
        )?;
        let protected = history
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<HashSet<_>>>()?;
        let mut delete_untouched = tx.prepare_cached(
            "DELETE FROM assets WHERE id=?1 AND path_key=?2 AND trashed_at IS NULL
             AND rating=0 AND flag='none' AND color_label='none'
             AND crop_json IS NULL AND edit_json IS NULL AND import_batch_id IS NULL
             AND NOT EXISTS(SELECT 1 FROM edit_snapshots WHERE asset_id=assets.id)
             AND NOT EXISTS(SELECT 1 FROM collection_items WHERE asset_id=assets.id)
             AND NOT EXISTS(SELECT 1 FROM asset_keywords WHERE asset_id=assets.id)",
        )?;
        for (key, old) in &self.packages {
            if protected.contains(&old.id) || delete_untouched.execute(params![old.id, key])? == 0 {
                missing += hide.execute(params![old.id, key])?;
            }
        }
        Ok(missing)
    }
}
