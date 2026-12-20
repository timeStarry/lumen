use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::SystemTime,
};

use anyhow::ensure;
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use rusqlite::{params, TransactionBehavior};
use sha2::{Digest, Sha256};
use uuid::Uuid;
use walkdir::WalkDir;

use crate::{
    capture_time::{self, CaptureStatus},
    imaging,
    model::{ScanError, ScanProgress, ScanReport},
    Asset, Library,
};

use super::{
    collections, file_created_at, location_key, path_is_within, path_key, Core, INSPECTION_VERSION,
    VIDEO_INSPECTION_VERSION,
};

mod import;
mod reconcile;

const SCAN_BATCH_SIZE: usize = 250;

pub(super) fn is_package_bundle_name(name: &str) -> bool {
    let Some((_, ext)) = name.rsplit_once('.') else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "photoslibrary"
            | "photolibrary"
            | "aplibrary"
            | "lrdata"
            | "lrcat-data"
            | "fcpbundle"
            | "app"
            | "bundle"
            | "framework"
    )
}

fn has_sub_bundle_ancestor(canonical_root: &Path, asset_path: &Path) -> bool {
    let Ok(rel) = asset_path.strip_prefix(canonical_root) else {
        return false;
    };
    let Some(parent) = rel.parent() else {
        return false;
    };
    parent
        .components()
        .filter_map(|c| match c {
            std::path::Component::Normal(s) => s.to_str(),
            _ => None,
        })
        .any(is_package_bundle_name)
}

struct KnownLocalAsset {
    id: String,
    path: String,
    size: u64,
    modified_stamp: String,
    availability: String,
    created_at: String,
    created_at_checked: bool,
    captured_at_checked: bool,
    quick_hash: Option<String>,
    trashed: bool,
}

fn known_local_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<(String, KnownLocalAsset)> {
    Ok((
        row.get(0)?,
        KnownLocalAsset {
            id: row.get(1)?,
            path: row.get(2)?,
            size: row.get(3)?,
            modified_stamp: row.get(4)?,
            availability: row.get(5)?,
            created_at: row.get(6)?,
            created_at_checked: row.get(7)?,
            captured_at_checked: row.get(8)?,
            quick_hash: row.get(9)?,
            trashed: row.get(10)?,
        },
    ))
}

const INSPECTION_CHUNK: usize = 64;

/// Bound filesystem concurrency and preserve discovery order for both bulk
/// scans and post-copy indexing. Never hold a SQLite lock during inspection.
fn inspect_chunk<T: Sync, U: Send>(
    items: &[T],
    inspect: impl Fn(&T) -> U + Sync,
) -> Result<Vec<U>> {
    if items.len() < 4 {
        return Ok(items.iter().map(inspect).collect());
    }
    let workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(2, 6);
    std::thread::scope(|scope| {
        let inspect = &inspect;
        let handles: Vec<_> = items
            .chunks(items.len().div_ceil(workers))
            .map(|slice| scope.spawn(move || slice.iter().map(inspect).collect::<Vec<_>>()))
            .collect();
        let mut merged = Vec::with_capacity(items.len());
        for handle in handles {
            merged.extend(handle.join().map_err(|_| {
                anyhow::anyhow!("E_IO: Image inspection worker stopped unexpectedly")
            })?);
        }
        Ok(merged)
    })
}

struct InspectedFile {
    width: Option<u32>,
    height: Option<u32>,
    metadata_json: String,
    availability: &'static str,
    captured_at: String,
    capture_checked: bool,
    error: Option<String>,
}

struct PreparedLocalUpsert {
    id: String,
    is_new: bool,
    moved_from: Option<String>,
    prior_stamp: Option<String>,
    prior_trashed: bool,
    /// A verified local receipt also detects replacements with restored timestamps.
    verified_sha256: Option<String>,
    library_id: String,
    path_string: String,
    path_key: String,
    filename: String,
    extension: String,
    kind: String,
    size: u64,
    modified_at: String,
    stamp: String,
    inspected: InspectedFile,
    created_at: String,
    location_key: Option<String>,
    quick_hash: Option<String>,
    initial_rating: Option<u8>,
    initial_flag: Option<String>,
    initial_color_label: Option<String>,
    initial_crop_json: Option<String>,
    initial_edit_json: Option<String>,
    initial_keywords: Vec<String>,
}

enum PendingPatch {
    CreatedAt { id: String, created_at: String },
    QuickHash { id: String, hash: String },
}

const LOCAL_UPSERT_SQL: &str = "\
INSERT INTO assets(id,library_id,path,path_key,filename,extension,kind,size,modified_at,modified_stamp,width,height,metadata_json,availability,created_at,created_at_checked,captured_at,captured_at_checked,key,quick_hash)
VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,1,?16,?17,?18,?19)
ON CONFLICT(library_id,path_key) DO UPDATE SET path=excluded.path,key=excluded.key,
sha256=CASE WHEN assets.size=excluded.size AND assets.modified_stamp=excluded.modified_stamp
              AND (?22 IS NULL OR assets.sha256=?22) THEN assets.sha256 ELSE NULL END,
quick_hash=CASE WHEN ?22 IS NULL AND assets.size=excluded.size AND assets.modified_stamp=excluded.modified_stamp
                THEN assets.quick_hash ELSE excluded.quick_hash END,
filename=excluded.filename,extension=excluded.extension,
kind=excluded.kind,size=excluded.size,modified_at=excluded.modified_at,modified_stamp=excluded.modified_stamp,
width=excluded.width,height=excluded.height,metadata_json=excluded.metadata_json,availability=excluded.availability,
captured_at=excluded.captured_at,captured_at_checked=excluded.captured_at_checked,
created_at=CASE WHEN assets.source_key IS NULL THEN excluded.created_at ELSE assets.created_at END,
created_at_checked=CASE WHEN assets.source_key IS NULL THEN 1 ELSE assets.created_at_checked END,
trashed_at=NULL,trash_path=NULL
WHERE assets.id=excluded.id AND assets.modified_stamp=?20 AND (assets.trashed_at IS NOT NULL)=?21";

/// Only queried for previously trashed rows whose paths have reappeared.
/// Keep receipts out of the in-memory snapshot of the entire library.
fn verify_returned_original(db: &rusqlite::Connection, id: &str, path: &Path) -> Result<()> {
    use rusqlite::OptionalExtension;
    let receipt: Option<String> = db
        .query_row(
            "SELECT trash_path FROM assets WHERE id=?1 AND path_key=?2
         AND source_key IS NULL AND trashed_at IS NOT NULL",
            params![id, path_key(&path.to_string_lossy())],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    crate::recycle::verify_external_restore(path, receipt.as_deref())
}

struct DiscoveredLocalFile {
    path: PathBuf,
    path_string: String,
    path_key: String,
    kind: &'static str,
    extension: String,
    size: u64,
    modified: SystemTime,
    created_at: String,
    stamp: String,
    folder_label: String,
    prehashed: Option<String>,
    moved_from: Option<String>,
}

fn dir_mtime_nanos(info: &fs::Metadata) -> i64 {
    info.modified()
        .ok()
        .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}

fn relative_folder_label(canonical_root: &Path, path: &Path) -> String {
    let parent = path.parent().unwrap_or(canonical_root);
    parent
        .strip_prefix(canonical_root)
        .ok()
        .map(|rel| rel.to_string_lossy().replace('\\', "/"))
        .unwrap_or_default()
}

fn has_xmp_sidecar(xmp_keys: &HashSet<String>, image_path: &Path) -> bool {
    if xmp_keys.is_empty() {
        return false;
    }
    let stem_xmp = image_path.with_extension("xmp");
    if let Some(s) = stem_xmp.to_str() {
        if xmp_keys.contains(&path_key(s)) {
            return true;
        }
    }
    let mut full = image_path.as_os_str().to_os_string();
    full.push(".xmp");
    Path::new(&full)
        .to_str()
        .is_some_and(|s| xmp_keys.contains(&path_key(s)))
}

impl Core {
    pub fn scan(&self, library_id: &str) -> Result<ScanReport> {
        self.scan_with_progress(library_id, None, |_| {})
    }

    /// Fast directory-mtime watermark check for automatic background sync.
    /// Skips unchanged directories in milliseconds; falls back to full incremental
    /// scan whenever any directory was added, removed, or modified.
    pub fn scan_changed_dirs<F>(
        &self,
        library_id: &str,
        cancel: Option<&AtomicBool>,
        on_progress: F,
    ) -> Result<ScanReport>
    where
        F: FnMut(ScanProgress),
    {
        let library = self.library(library_id)?;
        let root = Path::new(&library.root);
        ensure!(
            root.is_dir(),
            "E_OFFLINE: Library root is disconnected or unavailable"
        );
        let canonical_root = dunce::canonicalize(root)?;
        ensure!(
            path_key(&canonical_root.to_string_lossy()) == path_key(&library.root),
            "E_PATH: Library root now resolves to a different directory"
        );
        let stored: HashMap<String, i64> = {
            let db = self.db()?;
            let mut stmt = db.prepare(
                "SELECT dir_key, mtime_nanos FROM library_dir_watermarks WHERE library_id=?1",
            )?;
            let rows = stmt.query_map([library_id], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })?;
            rows.collect::<rusqlite::Result<HashMap<_, _>>>()?
        };
        if !stored.is_empty() {
            let mut dirty = false;
            let mut dir_count = 0usize;
            for entry in WalkDir::new(&canonical_root)
                .follow_links(false)
                .into_iter()
                .filter_entry(|entry| {
                    if entry.depth() == 0 {
                        return true;
                    }
                    if entry.file_type().is_dir() {
                        let name = entry.file_name().to_string_lossy();
                        return !name.starts_with('.') && !is_package_bundle_name(&name);
                    }
                    false
                })
            {
                if cancel.is_some_and(|flag| flag.load(Ordering::Acquire)) {
                    return Ok(ScanReport {
                        cancelled: true,
                        ..ScanReport::default()
                    });
                }
                let Ok(entry) = entry else {
                    dirty = true;
                    break;
                };
                if !entry.file_type().is_dir() {
                    continue;
                }
                let Some(path_str) = entry.path().to_str() else {
                    dirty = true;
                    break;
                };
                let Ok(meta) = entry.metadata() else {
                    dirty = true;
                    break;
                };
                dir_count += 1;
                let key = path_key(path_str);
                let mtime = dir_mtime_nanos(&meta);
                if stored.get(&key).copied() != Some(mtime) {
                    dirty = true;
                    break;
                }
            }
            if !dirty && dir_count == stored.len() {
                return Ok(ScanReport::default());
            }
        }
        self.scan_with_progress(library_id, cancel, on_progress)
    }

    pub fn scan_with_progress<F>(
        &self,
        library_id: &str,
        cancel: Option<&AtomicBool>,
        mut on_progress: F,
    ) -> Result<ScanReport>
    where
        F: FnMut(ScanProgress),
    {
        let is_cancelled = || cancel.is_some_and(|flag| flag.load(Ordering::Acquire));
        let library = self.library(library_id)?;
        let root = Path::new(&library.root);
        // A disconnected volume is not an empty library. Preserve the catalog.
        ensure!(
            root.is_dir(),
            "E_OFFLINE: Library root is disconnected or unavailable"
        );
        let canonical_root = dunce::canonicalize(root)?;
        ensure!(
            path_key(&canonical_root.to_string_lossy()) == path_key(&library.root),
            "E_PATH: Library root now resolves to a different directory"
        );
        let mut report = ScanReport::default();

        // Snapshot existing state once so unchanged files skip without per-file SQL or locks.
        let known_local = {
            let db = self.db()?;
            // A cancelled, failed or interrupted pass must not let the next
            // quick scan accept the last successful pass's watermarks.
            db.execute(
                "DELETE FROM library_dir_watermarks WHERE library_id=?1",
                [library_id],
            )?;
            let mut local_stmt = db.prepare(
                "SELECT path_key,id,path,size,modified_stamp,availability,created_at,created_at_checked,captured_at_checked,quick_hash,trashed_at IS NOT NULL \
                 FROM assets WHERE library_id=?1 AND source_key IS NULL",
            )?;
            let mut map = HashMap::new();
            let rows = local_stmt.query_map([library_id], known_local_row)?;
            for row in rows {
                let (key, asset) = row?;
                map.insert(key, asset);
            }
            map
        };

        let mut seen_keys: HashSet<String> = HashSet::with_capacity(known_local.len());
        let mut pending_upserts: Vec<PreparedLocalUpsert> = Vec::new();
        let mut pending_patches: Vec<PendingPatch> = Vec::new();
        let mut xmp_keys: HashSet<String> = HashSet::new();
        let mut dir_watermarks: HashMap<String, i64> = HashMap::new();
        let mut to_inspect: Vec<DiscoveredLocalFile> = Vec::new();
        let mut discovered = 0usize;
        let mut complete = true;

        on_progress(ScanProgress {
            library_id: library_id.to_owned(),
            phase: "discovering".into(),
            discovered: 0,
            processed: 0,
            indexed: 0,
            skipped: 0,
            total: 0,
            current_folder: String::new(),
        });

        for entry in WalkDir::new(&canonical_root)
            .follow_links(false)
            .into_iter()
            .filter_entry(|entry| {
                if entry.depth() == 0 {
                    return true;
                }
                if entry.file_type().is_dir() {
                    let name = entry.file_name().to_string_lossy();
                    if name.starts_with('.') || is_package_bundle_name(&name) {
                        return false;
                    }
                }
                true
            })
        {
            if is_cancelled() {
                if !pending_patches.is_empty() {
                    self.flush_scan_batch(&mut pending_upserts, &mut pending_patches, &mut report)?;
                }
                report.cancelled = true;
                return Ok(report);
            }
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    complete = false;
                    report.errors.push(ScanError {
                        path: error.path().unwrap_or(root).to_string_lossy().into(),
                        message: error.to_string(),
                    });
                    continue;
                }
            };
            if entry.file_type().is_dir() {
                if let (Some(path_str), Ok(meta)) = (entry.path().to_str(), entry.metadata()) {
                    dir_watermarks.insert(path_key(path_str), dir_mtime_nanos(&meta));
                } else {
                    complete = false;
                }
                continue;
            }
            if !entry.file_type().is_file() {
                continue;
            }
            let path = entry.path();
            let extension = path
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .to_ascii_lowercase();
            if extension == "xmp" {
                if let Some(path_str) = path.to_str() {
                    xmp_keys.insert(path_key(path_str));
                }
                continue;
            }
            let Some(kind) = imaging::kind(&extension) else {
                report.skipped += 1;
                continue;
            };
            discovered += 1;

            let info = match entry.metadata() {
                Ok(info) => info,
                Err(error) => {
                    complete = false;
                    report.errors.push(ScanError {
                        path: path.to_string_lossy().into(),
                        message: error.to_string(),
                    });
                    continue;
                }
            };
            let Some(path_str) = path.to_str() else {
                complete = false;
                report.errors.push(ScanError {
                    path: path.to_string_lossy().into(),
                    message: "E_INVALID: Image path is not valid Unicode".into(),
                });
                continue;
            };
            let key = path_key(path_str);
            let stamp = file_stamp(kind, &info);
            let folder_label = relative_folder_label(&canonical_root, path);

            // Fast in-memory check for unchanged files under canonical_root.
            if let Some(known) = known_local.get(&key) {
                seen_keys.insert(key.clone());
                if known.trashed {
                    if let Err(error) = verify_returned_original(&*self.db()?, &known.id, path) {
                        // Keep the old receipt, marks and cache attached to the
                        // hidden row. Continue inspecting unrelated new files.
                        complete = false;
                        report.errors.push(ScanError {
                            path: path_str.to_owned(),
                            message: format!("{error:#}"),
                        });
                        continue;
                    }
                }
                if !known.trashed
                    && known.size == info.len()
                    && known.modified_stamp == stamp
                    && matches!(known.availability.as_str(), "available" | "unsupported")
                {
                    let created_at = file_created_at(&info);
                    if !known.created_at_checked || known.created_at != created_at {
                        pending_patches.push(PendingPatch::CreatedAt {
                            id: known.id.clone(),
                            created_at,
                        });
                    }
                    if known.quick_hash.is_none() {
                        if let Some(hash) = quick_hash(path, info.len()) {
                            pending_patches.push(PendingPatch::QuickHash {
                                id: known.id.clone(),
                                hash,
                            });
                        }
                    }
                    if !known.captured_at_checked {
                        if let Ok(capture) = capture_time::read_path(path) {
                            self.record_capture_time(&known.id, &known.modified_stamp, &capture)?;
                        }
                    }
                    report.skipped += 1;
                    if pending_patches.len() >= SCAN_BATCH_SIZE {
                        self.flush_scan_batch(
                            &mut pending_upserts,
                            &mut pending_patches,
                            &mut report,
                        )?;
                    }
                    if discovered.is_multiple_of(200) {
                        on_progress(ScanProgress {
                            library_id: library_id.to_owned(),
                            phase: "discovering".into(),
                            discovered,
                            processed: report.skipped,
                            indexed: report.indexed,
                            skipped: report.skipped,
                            total: 0,
                            current_folder: folder_label,
                        });
                    }
                    continue;
                }
            }

            to_inspect.push(DiscoveredLocalFile {
                path: path.to_path_buf(),
                path_string: path_str.to_owned(),
                path_key: key,
                kind,
                extension,
                size: info.len(),
                modified: info.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                created_at: file_created_at(&info),
                stamp,
                folder_label,
                prehashed: None,
                moved_from: None,
            });
            if discovered.is_multiple_of(150) {
                on_progress(ScanProgress {
                    library_id: library_id.to_owned(),
                    phase: "discovering".into(),
                    discovered,
                    processed: 0,
                    indexed: 0,
                    skipped: report.skipped,
                    total: 0,
                    current_folder: to_inspect
                        .last()
                        .map(|f| f.folder_label.clone())
                        .unwrap_or_default(),
                });
            }
        }

        if !pending_patches.is_empty() {
            self.flush_scan_batch(&mut pending_upserts, &mut pending_patches, &mut report)?;
        }

        let Some(absent) = reconcile::Absences::plan(
            &canonical_root,
            &known_local,
            &seen_keys,
            &mut to_inspect,
            is_cancelled,
        ) else {
            report.cancelled = true;
            return Ok(report);
        };

        // Phase 2: Bounded parallel inspection of new/modified files in progressive 64-file
        // batches so SMB / NAS latency is hidden and newly indexed photos appear live in UI.
        let total_to_inspect = to_inspect.len();
        let mut processed_new = 0usize;
        if total_to_inspect > 0 {
            on_progress(ScanProgress {
                library_id: library_id.to_owned(),
                phase: "indexing".into(),
                discovered,
                processed: 0,
                indexed: report.indexed,
                skipped: report.skipped,
                total: total_to_inspect,
                current_folder: to_inspect[0].folder_label.clone(),
            });
            for chunk in to_inspect.chunks(INSPECTION_CHUNK) {
                if is_cancelled() {
                    report.cancelled = true;
                    return Ok(report);
                }
                let outcomes = inspect_chunk(chunk, |item| {
                    prepare_discovered_upsert(
                        &library,
                        &canonical_root,
                        item,
                        &known_local,
                        Some(&xmp_keys),
                    )
                    .map_err(|error| ScanError {
                        path: item.path_string.clone(),
                        message: format!("{error:#}"),
                    })
                })?;
                for outcome in outcomes {
                    match outcome {
                        Ok(upsert) => pending_upserts.push(upsert),
                        Err(err) => {
                            complete = false;
                            report.errors.push(err);
                        }
                    }
                }
                processed_new += chunk.len();
                if !pending_upserts.is_empty() {
                    self.flush_scan_batch(&mut pending_upserts, &mut pending_patches, &mut report)?;
                }
                on_progress(ScanProgress {
                    library_id: library_id.to_owned(),
                    phase: "indexing".into(),
                    discovered,
                    processed: processed_new,
                    indexed: report.indexed,
                    skipped: report.skipped,
                    total: total_to_inspect,
                    current_folder: chunk
                        .last()
                        .map(|f| f.folder_label.clone())
                        .unwrap_or_default(),
                });
            }
        }

        if is_cancelled() {
            report.cancelled = true;
            return Ok(report);
        }

        on_progress(ScanProgress {
            library_id: library_id.to_owned(),
            phase: "finalizing".into(),
            discovered,
            processed: total_to_inspect,
            indexed: report.indexed,
            skipped: report.skipped,
            total: total_to_inspect,
            current_folder: String::new(),
        });

        if is_cancelled() {
            report.cancelled = true;
            return Ok(report);
        }
        ensure!(
            root.is_dir(),
            "E_OFFLINE: Library root was disconnected during scanning"
        );
        ensure!(
            path_key(&dunce::canonicalize(root)?.to_string_lossy()) == path_key(&library.root),
            "E_PATH: Library root changed during scanning"
        );
        // Only a complete enumeration can conclude that entries disappeared.
        // Unknown codecs still count as enumerated files, not scan interruptions.
        if complete {
            let mut db = self.db()?;
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            report.missing = absent.apply(&tx)?;
            {
                let mut ins = tx.prepare_cached(
                    "INSERT INTO library_dir_watermarks(library_id,dir_key,mtime_nanos) VALUES(?1,?2,?3)",
                )?;
                for (dir_key, mtime_nanos) in dir_watermarks {
                    ins.execute(params![library_id, dir_key, mtime_nanos])?;
                }
            }
            tx.commit()?;
        }
        Ok(report)
    }

    fn flush_scan_batch(
        &self,
        upserts: &mut Vec<PreparedLocalUpsert>,
        patches: &mut Vec<PendingPatch>,
        report: &mut ScanReport,
    ) -> Result<()> {
        let mut db = self.db()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        {
            if !patches.is_empty() {
                let mut set_created = tx.prepare_cached(
                    "UPDATE assets SET created_at=?1,created_at_checked=1 \
                     WHERE id=?2 AND source_key IS NULL AND (created_at<>?1 OR created_at_checked=0)",
                )?;
                let mut set_hash = tx.prepare_cached(
                    "UPDATE assets SET quick_hash=?1 WHERE id=?2 AND quick_hash IS NULL",
                )?;
                for patch in patches.drain(..) {
                    match patch {
                        PendingPatch::CreatedAt { id, created_at } => {
                            set_created.execute(params![created_at, id])?;
                        }
                        PendingPatch::QuickHash { id, hash } => {
                            set_hash.execute(params![hash, id])?;
                        }
                    }
                }
            }
            if !upserts.is_empty() {
                // Discovery is intentionally outside the write transaction.
                // Never untrash a photo or overwrite a newer inspection that
                // was committed while this batch was being decoded.
                let mut upsert_stmt = tx.prepare_cached(LOCAL_UPSERT_SQL)?;
                // Rebind the old identity and write the refreshed file columns
                // together. A failed upsert also rolls back the key change.
                let mut move_key = tx.prepare_cached(
                    "UPDATE assets SET path_key=?1 WHERE id=?2 AND library_id=?3
                     AND path_key=?4 AND size=?5 AND quick_hash=?6
                     AND source_key IS NULL AND trashed_at IS NULL",
                )?;
                let mut sidecar_stmt = tx.prepare_cached(
                    "UPDATE assets SET rating=COALESCE(?1,rating),flag=COALESCE(?2,flag),color_label=COALESCE(?3,color_label),crop_json=COALESCE(?4,crop_json),edit_json=COALESCE(?5,edit_json) WHERE id=?6",
                )?;
                for item in upserts.drain(..) {
                    if item.prior_trashed {
                        // Recheck both the current receipt and the file under
                        // the SQLite writer lock after parallel inspection.
                        verify_returned_original(&tx, &item.id, Path::new(&item.path_string))?;
                    }
                    if let Some(old) = &item.moved_from {
                        let moved = move_key.execute(params![
                            item.path_key,
                            item.id,
                            item.library_id,
                            old,
                            item.size,
                            item.quick_hash,
                        ])?;
                        ensure!(
                            moved == 1,
                            "E_CONFLICT: Photo changed during scan; retry to reconcile the move"
                        );
                        report.moved += 1;
                    }
                    let changed = upsert_stmt.execute(params![
                        item.id,
                        item.library_id,
                        item.path_string,
                        item.path_key,
                        item.filename,
                        item.extension,
                        item.kind,
                        item.size,
                        item.modified_at,
                        item.stamp,
                        item.inspected.width,
                        item.inspected.height,
                        item.inspected.metadata_json,
                        item.inspected.availability,
                        item.created_at,
                        item.inspected.captured_at,
                        item.inspected.capture_checked,
                        item.location_key,
                        item.quick_hash,
                        item.prior_stamp,
                        item.prior_trashed,
                        item.verified_sha256,
                    ])?;
                    ensure!(
                        changed == 1,
                        "E_CONFLICT: Photo changed during scan; retry to reconcile the catalog"
                    );
                    if item.is_new {
                        if item.initial_rating.is_some()
                            || item.initial_flag.is_some()
                            || item.initial_color_label.is_some()
                            || item.initial_crop_json.is_some()
                            || item.initial_edit_json.is_some()
                        {
                            sidecar_stmt.execute(params![
                                item.initial_rating,
                                item.initial_flag,
                                item.initial_color_label,
                                item.initial_crop_json,
                                item.initial_edit_json,
                                item.id,
                            ])?;
                        }
                        if !item.initial_keywords.is_empty() {
                            collections::replace_asset_keywords_tx(
                                &tx,
                                &item.library_id,
                                &item.id,
                                &item.initial_keywords,
                            )?;
                        }
                    }
                    report.indexed += 1;
                    if let Some(message) = item.inspected.error {
                        report.errors.push(ScanError {
                            path: item.path_string,
                            message,
                        });
                    }
                }
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub(super) fn index_file(
        &self,
        library: &Library,
        path: &Path,
        kind: &str,
        extension: &str,
        registered_asset: Option<&Asset>,
    ) -> Result<(bool, Option<String>)> {
        use rusqlite::OptionalExtension;

        let path = dunce::canonicalize(path)?;
        ensure!(
            path_is_within(&path, Path::new(&library.root))
                || registered_asset
                    .filter(|asset| asset.source_key.is_some())
                    .is_some_and(|asset| {
                        self.db()
                            .ok()
                            .and_then(|database| {
                                crate::cache::resolve_asset_path(&database, &asset.id)
                                    .ok()
                                    .flatten()
                            })
                            .is_some_and(|managed| managed == path)
                    }),
            "E_PATH: File resolves outside the library root"
        );
        let info = fs::metadata(&path)?;
        let modified = info.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        let stamp = file_stamp(kind, &info);
        // A remote placeholder was registered before its file existed. On Windows
        // canonicalization may add a verbatim prefix only after that long cache
        // file exists. Keep the registered identity (including a refreshed cache
        // filename), while all inspection uses the checked canonical I/O path.
        let registered_remote = registered_asset.filter(|asset| asset.source_key.is_some());
        let path_string = match registered_remote {
            Some(asset) => asset.path.clone(),
            None => path
                .to_str()
                .context("E_INVALID: Image path is not valid Unicode")?
                .to_owned(),
        };
        let key = path_key(&path_string);
        let old: Option<(String, u64, String, String, bool, bool, bool)> = if let Some(asset) =
            registered_remote
        {
            Some(self.db()?.query_row(
                "SELECT id,size,modified_stamp,availability,captured_at_checked,quick_hash IS NULL,trashed_at IS NOT NULL FROM assets WHERE id=?1 AND library_id=?2 AND path=?3 AND source_key=?4",
                params![asset.id, library.id, path_string, asset.source_key],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?, row.get(6)?)),
            ).optional()?.context("E_CONFLICT: Remote cache changed while reading; retry the image")?)
        } else {
            self.db()?.query_row(
                "SELECT id,size,modified_stamp,availability,captured_at_checked,quick_hash IS NULL,trashed_at IS NOT NULL FROM assets WHERE library_id=?1 AND path_key=?2",
                params![library.id, key],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?, row.get(6)?)),
            ).optional()?
        };
        if let Some((
            old_id,
            size,
            old_stamp,
            availability,
            capture_checked,
            hash_missing,
            trashed,
        )) = &old
        {
            if !trashed
                && *size == info.len()
                && *old_stamp == stamp
                && matches!(availability.as_str(), "available" | "unsupported")
            {
                if registered_remote.is_none() {
                    let created_at = file_created_at(&info);
                    self.db()?.execute(
                        "UPDATE assets SET created_at=?1,created_at_checked=1 WHERE id=?2 AND source_key IS NULL AND (created_at<>?1 OR created_at_checked=0)",
                        params![created_at, old_id],
                    )?;
                }
                if *hash_missing && registered_remote.is_none() {
                    if let Some(hash) = quick_hash(&path, info.len()) {
                        self.db()?.execute(
                            "UPDATE assets SET quick_hash=?1 WHERE id=?2 AND quick_hash IS NULL",
                            params![hash, old_id],
                        )?;
                    }
                }
                if !capture_checked {
                    if let Ok(capture) = capture_time::read_path(&path) {
                        self.record_capture_time(old_id, old_stamp, &capture)?;
                    }
                }
                return Ok((false, None));
            }
        }
        let is_new = old.is_none();
        let prior_stamp = old.as_ref().map(|row| row.2.as_str());
        let prior_trashed = old.as_ref().is_some_and(|row| row.6);
        let id = old
            .as_ref()
            .map(|row| row.0.clone())
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        if prior_trashed && registered_remote.is_none() {
            verify_returned_original(&*self.db()?, &id, &path)?;
        }
        let inspected = inspect_file_metadata(&path, info.len())?;
        let filename = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        let modified_at: DateTime<Utc> = modified.into();
        if let Some(asset) = registered_remote {
            let source_key = asset.source_key.as_deref().expect("remote asset has a key");
            let changed = self.db()?.execute(
                "UPDATE assets SET filename=?1,extension=?2,kind=?3,size=?4,modified_at='',modified_stamp=?5,width=?6,height=?7,metadata_json=?8,availability=?9,captured_at=?14,captured_at_checked=?15
                 WHERE id=?10 AND library_id=?11 AND path=?12 AND source_key=?13",
                params![
                    source_key.rsplit('/').next().unwrap_or(source_key),
                    extension,
                    kind,
                    info.len(),
                    stamp,
                    inspected.width,
                    inspected.height,
                    inspected.metadata_json,
                    inspected.availability,
                    asset.id,
                    library.id,
                    path_string,
                    source_key,
                    inspected.captured_at,
                    inspected.capture_checked,
                ],
            )?;
            ensure!(
                changed == 1,
                "E_CONFLICT: Remote cache changed while reading; retry the image"
            );
            return Ok((true, inspected.error));
        }
        let hash = quick_hash(&path, info.len());
        let mut db = self.db()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if prior_trashed {
            verify_returned_original(&tx, &id, &path)?;
        }
        let indexed = tx.execute(
            LOCAL_UPSERT_SQL,
            params![
                id,
                library.id,
                path_string,
                key,
                filename,
                extension,
                kind,
                info.len(),
                modified_at.to_rfc3339(),
                stamp,
                inspected.width,
                inspected.height,
                inspected.metadata_json,
                inspected.availability,
                file_created_at(&info),
                inspected.captured_at,
                inspected.capture_checked,
                location_key(&library.source_prefix, Path::new(&library.root), &path),
                hash,
                prior_stamp,
                prior_trashed,
                Option::<&str>::None,
            ],
        )?;
        ensure!(
            indexed == 1,
            "E_CONFLICT: Photo changed while opening; retry to reconcile the catalog"
        );
        tx.commit()?;
        drop(db);
        if is_new {
            if let Ok(Some(sidecar)) = crate::xmp::read_sidecar_for_image(&path) {
                let crop_val = sidecar
                    .edit
                    .as_ref()
                    .and_then(|e| e.geometry.crop)
                    .or_else(|| sidecar.crop.and_then(|c| c));
                let crop_json = crop_val.and_then(|c| serde_json::to_string(&c).ok());
                let edit_json = sidecar
                    .edit
                    .as_ref()
                    .filter(|e| !e.is_identity())
                    .and_then(|e| serde_json::to_string(e).ok());
                if sidecar.rating.is_some()
                    || sidecar.flag.is_some()
                    || sidecar.color_label.is_some()
                    || crop_json.is_some()
                    || edit_json.is_some()
                {
                    self.db()?.execute(
                        "UPDATE assets SET rating=COALESCE(?1,rating),flag=COALESCE(?2,flag),color_label=COALESCE(?3,color_label),crop_json=COALESCE(?4,crop_json),edit_json=COALESCE(?5,edit_json) WHERE id=?6",
                        params![sidecar.rating, sidecar.flag, sidecar.color_label, crop_json, edit_json, id],
                    )?;
                }
                if !sidecar.keywords.is_empty() {
                    let mut db = self.db()?;
                    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
                    collections::replace_asset_keywords_tx(
                        &tx,
                        &library.id,
                        &id,
                        &sidecar.keywords,
                    )?;
                    tx.commit()?;
                }
            }
        }
        Ok((true, inspected.error))
    }

    /// Immediately indexes one newly created local image file (e.g. a derived super-resolution photo)
    /// inside an existing library without running a full directory scan.
    /// When `inherit_capture_from` is provided and the derived file lacks EXIF `captured_at` (e.g. PNG/TIFF),
    /// copies the source asset's `captured_at` so the derived photo sits right beside its original in date sort.
    pub fn index_single_file(
        &self,
        library_id: &str,
        path: &Path,
        inherit_capture_from: Option<&str>,
    ) -> Result<Asset> {
        let library = self.library(library_id)?;
        let canonical = dunce::canonicalize(path)?;
        ensure!(
            path_is_within(&canonical, Path::new(&library.root)),
            "E_PATH: Derived file resolves outside the library root"
        );
        let ext = canonical
            .extension()
            .and_then(|s| s.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        let kind = imaging::kind(&ext)
            .ok_or_else(|| anyhow::anyhow!("E_INVALID: Unsupported image extension '.{ext}'"))?;
        self.index_file(&library, &canonical, kind, &ext, None)?;
        let path_string = canonical
            .to_str()
            .context("E_INVALID: Image path is not valid Unicode")?;
        let key = path_key(path_string);
        let asset_id: String = self.db()?.query_row(
            "SELECT id FROM assets WHERE library_id=?1 AND path_key=?2",
            params![library.id, key],
            |row| row.get(0),
        )?;

        if let Some(source_id) = inherit_capture_from {
            let db = self.db()?;
            let current_row: Option<(String, String)> = db
                .query_row(
                    "SELECT COALESCE(captured_at, ''), COALESCE(metadata_json, '{}') FROM assets WHERE id=?1",
                    [&asset_id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .ok();
            let source_row: Option<(String, String)> = db
                .query_row(
                    "SELECT COALESCE(captured_at, ''), COALESCE(metadata_json, '{}') FROM assets WHERE id=?1",
                    [source_id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .ok();
            if let (Some((cur_cap, cur_meta_raw)), Some((src_cap, src_meta_raw))) =
                (current_row, source_row)
            {
                let next_cap = if cur_cap.trim().is_empty() && !src_cap.trim().is_empty() {
                    Some(src_cap)
                } else {
                    None
                };
                // Inherit non-geometric EXIF display tags (camera/lens/exposure) when derived image
                // has no embedded EXIF so Inspector & Camera/Lens filters remain complete.
                let mut cur_meta: std::collections::BTreeMap<String, String> =
                    serde_json::from_str(&cur_meta_raw).unwrap_or_default();
                let src_meta: std::collections::BTreeMap<String, String> =
                    serde_json::from_str(&src_meta_raw).unwrap_or_default();
                let mut meta_changed = false;
                for key in [
                    "EXIF Make",
                    "EXIF Model",
                    "EXIF LensModel",
                    "EXIF LensMake",
                    "EXIF DateTimeOriginal",
                    "EXIF ExposureTime",
                    "EXIF FNumber",
                    "EXIF PhotographicSensitivity",
                    "EXIF FocalLength",
                    "EXIF FocalLengthIn35mmFilm",
                ] {
                    if !cur_meta.contains_key(key) {
                        if let Some(val) = src_meta.get(key) {
                            cur_meta.insert(key.to_owned(), val.clone());
                            meta_changed = true;
                        }
                    }
                }
                if next_cap.is_some() || meta_changed {
                    let meta_json = if meta_changed {
                        serde_json::to_string(&cur_meta).ok()
                    } else {
                        None
                    };
                    let _ = db.execute(
                        "UPDATE assets SET captured_at=COALESCE(?1, captured_at), \
                         captured_at_checked=CASE WHEN ?1 IS NOT NULL THEN 1 ELSE captured_at_checked END, \
                         metadata_json=COALESCE(?2, metadata_json) WHERE id=?3",
                        params![next_cap, meta_json, asset_id],
                    );
                }
            }
        }

        // Intentionally do NOT overwrite `library_dir_watermarks` here: leaving the watermark
        // untouched guarantees any external photos dropped into the folder before the SR run
        // are still discovered on the next `scan_quick` (while this already-indexed SR file
        // is skipped in O(1) via matching size & modified_stamp).

        self.asset(&asset_id)
    }
}

pub(super) fn file_stamp(kind: &str, info: &fs::Metadata) -> String {
    let modified = info.modified().unwrap_or(SystemTime::UNIX_EPOCH);
    let modified_nanos = modified
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let version = if kind == "video" {
        VIDEO_INSPECTION_VERSION
    } else {
        INSPECTION_VERSION
    };
    format!("{version}:{modified_nanos}")
}

fn prepare_discovered_upsert(
    library: &Library,
    canonical_root: &Path,
    item: &DiscoveredLocalFile,
    known_local: &HashMap<String, KnownLocalAsset>,
    xmp_keys: Option<&HashSet<String>>,
) -> Result<PreparedLocalUpsert> {
    ensure!(
        path_is_within(&item.path, canonical_root),
        "E_PATH: File resolves outside the library root"
    );
    let original_key = item.moved_from.as_ref().unwrap_or(&item.path_key);
    let prior = known_local.get(original_key);
    let is_new = prior.is_none();
    let id = prior
        .map(|known| known.id.clone())
        .unwrap_or_else(|| Uuid::new_v4().to_string());
    if item.moved_from.is_some() {
        let metadata = fs::metadata(&item.path)?;
        ensure!(
            metadata.len() == item.size && file_stamp(item.kind, &metadata) == item.stamp,
            "E_CONFLICT: Renamed photo changed during scan; retry to reconcile the move"
        );
    }
    let mut inspected = inspect_file_metadata(&item.path, item.size)?;
    let (
        initial_rating,
        initial_flag,
        initial_color_label,
        initial_crop_json,
        initial_edit_json,
        initial_keywords,
    ) = if is_new && xmp_keys.is_none_or(|keys| has_xmp_sidecar(keys, &item.path)) {
        let sidecar = match crate::xmp::read_sidecar_for_image(&item.path) {
            Ok(sidecar) => sidecar,
            Err(error) => {
                // An invalid or ambiguous companion must not hide the photo.
                // Surface it on the import receipt so the user can repair it.
                if xmp_keys.is_none() {
                    let message = format!("XMP: {error:#}");
                    inspected.error = Some(match inspected.error {
                        Some(prior) => format!("{prior}\n{message}"),
                        None => message,
                    });
                }
                None
            }
        };
        match sidecar {
            Some(sidecar) => {
                let crop_val = sidecar
                    .edit
                    .as_ref()
                    .and_then(|e| e.geometry.crop)
                    .or_else(|| sidecar.crop.and_then(|c| c));
                let edit_json = sidecar
                    .edit
                    .as_ref()
                    .filter(|e| !e.is_identity())
                    .and_then(|e| serde_json::to_string(e).ok());
                (
                    sidecar.rating,
                    sidecar.flag,
                    sidecar.color_label,
                    crop_val.and_then(|c| serde_json::to_string(&c).ok()),
                    edit_json,
                    sidecar.keywords,
                )
            }
            None => (None, None, None, None, None, Vec::new()),
        }
    } else {
        (None, None, None, None, None, Vec::new())
    };
    let filename = item
        .path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_owned();
    let modified_at: DateTime<Utc> = item.modified.into();
    Ok(PreparedLocalUpsert {
        id,
        is_new,
        moved_from: item.moved_from.clone(),
        prior_stamp: prior.map(|old| old.modified_stamp.clone()),
        prior_trashed: prior.is_some_and(|old| old.trashed),
        verified_sha256: None,
        library_id: library.id.clone(),
        path_string: item.path_string.clone(),
        path_key: item.path_key.clone(),
        filename,
        extension: item.extension.clone(),
        kind: item.kind.to_owned(),
        size: item.size,
        modified_at: modified_at.to_rfc3339(),
        stamp: item.stamp.clone(),
        inspected,
        created_at: item.created_at.clone(),
        location_key: location_key(&library.source_prefix, canonical_root, &item.path),
        quick_hash: item
            .prehashed
            .clone()
            .or_else(|| quick_hash(&item.path, item.size)),
        initial_rating,
        initial_flag,
        initial_color_label,
        initial_crop_json,
        initial_edit_json,
        initial_keywords,
    })
}

fn inspect_file_metadata(path: &Path, size: u64) -> Result<InspectedFile> {
    let inspection = imaging::inspect(path);
    let (width, height, mut metadata, availability, error) = match inspection {
        Ok(info) => (
            Some(info.width),
            Some(info.height),
            info.metadata,
            "available",
            None,
        ),
        Err(error) => {
            let error = format!("{error:#}");
            let metadata = if size <= imaging::MAX_FILE_BYTES {
                imaging::read_exif(path)
            } else {
                BTreeMap::new()
            };
            (None, None, metadata, "unsupported", Some(error))
        }
    };
    if let Some(error) = &error {
        metadata.insert("Decode Status".into(), error.clone());
    }
    let inspected_capture = capture_time::from_metadata(&metadata);
    let capture = if matches!(inspected_capture.status, CaptureStatus::Missing) {
        capture_time::read_path(path).ok()
    } else {
        Some(inspected_capture)
    };
    let capture_checked = capture.is_some();
    if let Some(capture) = &capture {
        for key in ["Captured", "Capture Subsecond", "Capture Time Zone"] {
            if let Some(value) = capture.metadata.get(key) {
                metadata.insert(key.to_owned(), value.clone());
            }
        }
    }
    let captured_at = capture.map(|value| value.captured_at).unwrap_or_default();
    Ok(InspectedFile {
        width,
        height,
        metadata_json: serde_json::to_string(&metadata)?,
        availability,
        captured_at,
        capture_checked,
        error,
    })
}

/// SHA-256 of the first 64 KiB + last 64 KiB + file size as LE bytes.
/// For files smaller than 128 KiB, hashes the full content + size.
/// Returns None on any I/O error (the file may be locked or gone).
pub(super) fn quick_hash(path: &Path, size: u64) -> Option<String> {
    const CHUNK: u64 = 64 * 1024;
    let mut file = fs::File::open(path).ok()?;
    let mut hasher = Sha256::new();
    if size <= CHUNK * 2 {
        let mut buf = vec![0u8; size as usize];
        file.read_exact(&mut buf).ok()?;
        hasher.update(&buf);
    } else {
        let mut buf = [0u8; 64 * 1024];
        file.read_exact(&mut buf).ok()?;
        hasher.update(buf.as_slice());
        file.seek(SeekFrom::End(-(CHUNK as i64))).ok()?;
        file.read_exact(&mut buf).ok()?;
        hasher.update(buf.as_slice());
    }
    if file.metadata().ok()?.len() != size {
        return None;
    }
    hasher.update(size.to_le_bytes());
    Some(hex::encode(hasher.finalize()))
}
