//! Import receipts are a partial observation. They can add or refresh rows,
//! never establish absence, reconcile renames, or advance folder watermarks.
use super::{
    file_created_at, file_stamp, imaging, inspect_chunk, is_package_bundle_name, known_local_row,
    path_is_within, path_key, prepare_discovered_upsert, verify_returned_original, Core,
    DiscoveredLocalFile, KnownLocalAsset, Library, PreparedLocalUpsert, ScanError,
    INSPECTION_CHUNK,
};
use crate::{ingest_records::LocalImportTag, LocalImportFile, LocalImportIndex};
use anyhow::{ensure, Context, Result};
use rusqlite::{params, OptionalExtension};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::Path,
    time::SystemTime,
};

impl Library {
    /// Both inputs must be canonical. Accept equivalent Windows drive and UNC
    /// prefix representations without probing other registered volumes.
    pub fn contains_local_path(&self, path: &Path) -> bool {
        path_is_within(path, Path::new(&self.root))
    }
}

#[derive(Default)]
struct ImportSnapshot {
    known: HashMap<String, KnownLocalAsset>,
    changed: HashSet<String>,
}

struct Candidate<'a> {
    receipt: LocalImportFile<'a>,
    key: String,
    extension: String,
    kind: &'static str,
}

fn candidates<'a>(files: &[LocalImportFile<'a>]) -> Vec<Candidate<'a>> {
    let mut unique = Vec::<Candidate<'a>>::new();
    let mut positions = HashMap::<String, usize>::new();
    for &receipt in files {
        let extension = receipt
            .path
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let Some(kind) = imaging::kind(&extension) else {
            continue;
        };
        let key = path_key(&dunce::simplified(receipt.path).to_string_lossy());
        if let Some(&index) = positions.get(&key) {
            // Two identical card files can resolve to one publication. Keep
            // the copy's receipt even if a duplicate was encountered first.
            if receipt.copied {
                unique[index].receipt = receipt;
            }
            continue;
        }
        positions.insert(key.clone(), unique.len());
        unique.push(Candidate {
            receipt,
            key,
            extension,
            kind,
        });
    }
    unique
}

impl Core {
    /// Index only media published or verified by this transfer. Ignore sidecars
    /// as assets; the ordinary first-inspection code reads them next to new
    /// photos. Pair membership is derived from the catalog's structural revision.
    pub fn index_import_files(
        &self,
        library_id: &str,
        destination: &Path,
        files: &[LocalImportFile<'_>],
        mut progress: impl FnMut(usize, usize),
    ) -> Result<LocalImportIndex> {
        let mut index = LocalImportIndex::default();
        let work = candidates(files);
        if work.is_empty() {
            return Ok(index);
        }
        progress(0, work.len());
        let library = self.library(library_id)?;
        let root = dunce::canonicalize(&library.root)?;
        ensure!(
            path_key(&root.to_string_lossy()) == path_key(&library.root)
                && library.contains_local_path(destination)
                && dunce::canonicalize(destination)? == dunce::simplified(destination),
            "E_PATH: Import destination changed after copying; refresh the library"
        );
        let mut processed = 0;
        for chunk in work.chunks(INSPECTION_CHUNK) {
            let known = self.import_snapshot(library_id, chunk)?;
            let outcomes = inspect_chunk(chunk, |item| {
                prepare_import(&library, destination, item, &known)
            })?;
            let mut upserts = Vec::with_capacity(chunk.len());
            for (item, outcome) in chunk.iter().zip(outcomes) {
                match outcome {
                    Ok(Some((upsert, verified))) => {
                        if upsert.prior_trashed {
                            if let Err(error) = verify_returned_original(
                                &*self.db()?,
                                &upsert.id,
                                Path::new(&upsert.path_string),
                            ) {
                                index.report.errors.push(ScanError {
                                    path: upsert.path_string,
                                    message: format!("{error:#}"),
                                });
                                continue;
                            }
                        }
                        if item.receipt.copied {
                            index.tags.push(LocalImportTag {
                                verified,
                                id: upsert.id.clone(),
                                path_key: upsert.path_key.clone(),
                                stamp: upsert.stamp.clone(),
                                size: upsert.size,
                                sha256: item.receipt.sha256.to_owned(),
                            });
                        }
                        upserts.push(upsert);
                    }
                    Ok(None) => index.report.skipped += 1,
                    Err(error) => index.report.errors.push(ScanError {
                        path: item.receipt.path.to_string_lossy().into_owned(),
                        message: format!("{error:#}"),
                    }),
                }
            }
            if !upserts.is_empty() {
                self.flush_scan_batch(&mut upserts, &mut Vec::new(), &mut index.report)?;
            }
            processed += chunk.len();
            progress(processed, work.len());
        }
        Ok(index)
    }

    fn import_snapshot(&self, library_id: &str, chunk: &[Candidate<'_>]) -> Result<ImportSnapshot> {
        let db = self.db()?;
        let mut query = db.prepare_cached(
            "SELECT path_key,id,path,size,modified_stamp,availability,created_at,created_at_checked,captured_at_checked,quick_hash,trashed_at IS NOT NULL,sha256
             FROM assets WHERE library_id=?1 AND path_key=?2 AND source_key IS NULL",
        )?;
        let mut snapshot = ImportSnapshot::default();
        for item in chunk {
            if let Some(((key, asset), sha)) = query
                .query_row(params![library_id, item.key], |row| {
                    Ok((known_local_row(row)?, row.get::<_, Option<String>>(11)?))
                })
                .optional()?
            {
                if sha
                    .as_deref()
                    .is_some_and(|hash| hash != item.receipt.sha256)
                {
                    snapshot.changed.insert(key.clone());
                }
                snapshot.known.insert(key, asset);
            }
        }
        Ok(snapshot)
    }
}

fn prepare_import(
    library: &Library,
    destination: &Path,
    item: &Candidate<'_>,
    snapshot: &ImportSnapshot,
) -> Result<Option<(PreparedLocalUpsert, crate::ingest_records::VerifiedFile)>> {
    let path = item.receipt.path;
    ensure!(
        path_is_within(path, destination)
            && path
                .components()
                .skip(Path::new(&library.root).components().count())
                .all(|part| matches!(part, std::path::Component::Normal(_))),
        "E_PATH: Invalid local import receipt"
    );
    let canonical = dunce::canonicalize(path)?;
    let path_string = canonical
        .to_str()
        .context("E_INVALID: Invalid image filename")?;
    ensure!(
        path_key(path_string) == item.key
            && library.contains_local_path(&canonical)
            && canonical.parent().is_some_and(|parent| parent
                .components()
                .skip(Path::new(&library.root).components().count())
                .all(|part| {
                    let name = part.as_os_str().to_string_lossy();
                    !name.starts_with('.') && !is_package_bundle_name(&name)
                })),
        "E_PATH: Imported photo resolves to a different or excluded location"
    );
    let metadata = fs::symlink_metadata(&canonical)?;
    ensure!(
        metadata.is_file() && metadata.len() == item.receipt.size,
        "E_CONFLICT: Imported file changed after copying; refresh the library"
    );
    let stamp = file_stamp(item.kind, &metadata);
    let created_at = file_created_at(&metadata);
    if !item.receipt.copied
        && !snapshot.changed.contains(&item.key)
        && snapshot.known.get(&item.key).is_some_and(|old| {
            !old.trashed
                && old.size == metadata.len()
                && old.modified_stamp == stamp
                && old.quick_hash.is_some()
                && old.captured_at_checked
                && old.created_at_checked
                && old.created_at == created_at
                && matches!(old.availability.as_str(), "available" | "unsupported")
        })
    {
        item.receipt.verify(&canonical, metadata.modified()?)?;
        return Ok(None);
    }
    let discovered = DiscoveredLocalFile {
        path_string: path_string.to_owned(),
        path: canonical,
        path_key: item.key.clone(),
        kind: item.kind,
        extension: item.extension.clone(),
        size: metadata.len(),
        modified: metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH),
        created_at,
        stamp,
        folder_label: String::new(),
        prehashed: None,
        moved_from: None,
    };
    let mut prepared = prepare_discovered_upsert(
        library,
        Path::new(&library.root),
        &discovered,
        &snapshot.known,
        None,
    )?;
    prepared.verified_sha256 = Some(item.receipt.sha256.to_owned());
    let after = fs::symlink_metadata(&discovered.path)?;
    ensure!(
        after.is_file()
            && after.len() == discovered.size
            && file_stamp(item.kind, &after) == discovered.stamp,
        "E_CONFLICT: Imported file changed during indexing; refresh the library"
    );
    let verified = item.receipt.verify(&discovered.path, after.modified()?)?;
    Ok(Some((prepared, verified)))
}
