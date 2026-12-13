//! Snapshot only the keys needed for explicit background indexes. A worker
//! loads one current asset at a time after acquiring the library lease.
use super::{asset_row, Asset, Core, ASSET_COLUMNS};
use crate::capture_time::{self, CaptureTime};
use anyhow::{ensure, Context, Result};
use rusqlite::{params, OptionalExtension, Row, TransactionBehavior};
use serde_json::{json, Value};
use std::{collections::BTreeMap, path::PathBuf};

pub struct IndexCandidate {
    pub id: String,
    pub filename: String,
    pub remote: bool,
}

#[derive(Clone, Copy)]
pub enum IndexKind {
    CaptureTime,
    Fingerprint,
}

impl Core {
    fn pending_index_rows<T>(
        &self,
        library_id: &str,
        kind: IndexKind,
        columns: &str,
        read: fn(&Row<'_>) -> rusqlite::Result<T>,
    ) -> Result<Vec<T>> {
        self.library(library_id)?;
        let pending = match kind {
            IndexKind::CaptureTime => "captured_at_checked=0",
            IndexKind::Fingerprint => "sha256 IS NULL",
        };
        let db = self.db()?;
        let mut statement = db.prepare(&format!(
            "SELECT {columns} FROM assets WHERE library_id=?1 AND trashed_at IS NULL
                AND availability<>'missing' AND {pending} ORDER BY path,id"
        ))?;
        let rows = statement
            .query_map([library_id], read)?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// Stable order, no EXIF JSON, edit recipes or full filesystem paths.
    pub fn index_queue(&self, library_id: &str, kind: IndexKind) -> Result<Vec<IndexCandidate>> {
        self.pending_index_rows(
            library_id,
            kind,
            "id,filename,source_key IS NOT NULL",
            |row| {
                Ok(IndexCandidate {
                    id: row.get(0)?,
                    filename: row.get(1)?,
                    remote: row.get(2)?,
                })
            },
        )
    }

    /// Preserve the detailed projection for callers that inspect whole assets.
    pub fn capture_index_candidates(&self, library_id: &str) -> Result<Vec<Asset>> {
        self.pending_index_rows(library_id, IndexKind::CaptureTime, ASSET_COLUMNS, asset_row)
    }

    pub fn fingerprint_candidates(&self, library_id: &str) -> Result<Vec<Asset>> {
        self.pending_index_rows(library_id, IndexKind::Fingerprint, ASSET_COLUMNS, asset_row)
    }

    pub fn fingerprint_stats(&self, library_id: &str) -> Result<Value> {
        // Progress and cancellation must be available while another process
        // is changing credentials. The location kind is catalog metadata.
        let db = self.db()?;
        let read = db.unchecked_transaction()?;
        let remote: bool = read
            .query_row(
                "SELECT COALESCE(s.kind IN ('webdav','s3'), l.storage_id IS NOT NULL)
             FROM libraries l LEFT JOIN locations s ON s.id=l.location_id WHERE l.id=?1",
                [library_id],
                |row| row.get(0),
            )
            .optional()?
            .context("E_NOT_FOUND: Library does not exist")?;
        let (total, known, pending, pending_bytes) = read.query_row(
            "SELECT COUNT(*),COALESCE(SUM(sha256 IS NOT NULL),0),
             COALESCE(SUM(sha256 IS NULL AND availability<>'missing'),0),
             COALESCE(SUM(CASE WHEN sha256 IS NULL AND availability<>'missing' THEN size ELSE 0 END),0)
             FROM assets WHERE library_id=?1 AND trashed_at IS NULL",
            [library_id],
            |row| {
                Ok((
                    row.get::<_, u64>(0)?,
                    row.get::<_, u64>(1)?,
                    row.get::<_, u64>(2)?,
                    row.get::<_, u64>(3)?,
                ))
            },
        )?;
        Ok(
            json!({"total":total,"known":known,"pending":pending,"pending_bytes":pending_bytes,"remote":remote}),
        )
    }

    /// Fetch the optional digest of a single indexed revision without scanning its library.
    pub fn asset_sha256(&self, id: &str) -> Result<Option<String>> {
        self.db()?
            .query_row("SELECT sha256 FROM assets WHERE id=?1", [id], |row| {
                row.get(0)
            })
            .optional()?
            .context("E_NOT_FOUND: Unknown asset")
    }

    /// Store a hash only if it still describes the revision that was read.
    pub fn record_asset_sha256(
        &self,
        id: &str,
        expected_fingerprint: &str,
        size: u64,
        sha256: &str,
    ) -> Result<bool> {
        ensure!(
            sha256.len() == 64 && sha256.bytes().all(|b| b.is_ascii_hexdigit()),
            "E_INVALID: SHA-256 must be 64 hexadecimal digits"
        );
        let changed = self.db()?.execute(
            "UPDATE assets SET sha256=?1 WHERE id=?2 AND modified_stamp=?3 AND (size=?4 OR size=0)
             AND trashed_at IS NULL AND availability<>'missing'",
            params![
                sha256.to_ascii_lowercase(),
                id,
                expected_fingerprint,
                size as i64
            ],
        )?;
        Ok(changed == 1)
    }

    /// The checked on-disk original of a local asset.
    pub fn local_original_path(&self, id: &str) -> Result<PathBuf> {
        let asset = self.asset(id)?;
        ensure!(
            asset.source_key.is_none(),
            "E_INVALID: This asset is stored remotely"
        );
        self.checked_asset_path(&asset)
    }

    pub fn capture_index_stats(&self, library_id: &str) -> Result<Value> {
        self.library(library_id)?;
        let (total, known, missing, pending) = self.db()?.query_row(
            "SELECT COUNT(*),COALESCE(SUM(captured_at<>''),0),
             COALESCE(SUM(captured_at='' AND captured_at_checked=1),0),
             COALESCE(SUM(captured_at='' AND captured_at_checked=0),0)
             FROM assets WHERE library_id=?1 AND trashed_at IS NULL",
            [library_id],
            |row| {
                Ok((
                    row.get::<_, u64>(0)?,
                    row.get::<_, u64>(1)?,
                    row.get::<_, u64>(2)?,
                    row.get::<_, u64>(3)?,
                ))
            },
        )?;
        Ok(json!({"total":total,"known":known,"missing":missing,"pending":pending}))
    }

    pub fn read_local_capture_time(&self, id: &str) -> Result<CaptureTime> {
        let asset = self.asset(id)?;
        ensure!(
            asset.source_key.is_none(),
            "E_INVALID: Local capture indexing requires a local asset"
        );
        let path = self.checked_asset_path(&asset)?;
        capture_time::read_path(&path)
    }

    /// Publish one bounded EXIF read only if it still describes the captured
    /// revision and no newer inspection has already indexed its capture tags.
    pub fn record_capture_time(
        &self,
        id: &str,
        expected_fingerprint: &str,
        capture: &CaptureTime,
    ) -> Result<bool> {
        let mut database = self.db()?;
        let transaction = database.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let old: Option<String> = transaction.query_row(
            "SELECT metadata_json FROM assets WHERE id=?1 AND modified_stamp=?2 AND captured_at_checked=0
             AND trashed_at IS NULL AND availability<>'missing'",
            params![id, expected_fingerprint],
            |row| row.get(0),
        ).optional()?;
        let Some(old) = old else {
            return Ok(false);
        };
        let mut metadata: BTreeMap<String, String> = serde_json::from_str(&old)?;
        // Replace just DateTimeOriginal/SubSecTimeOriginal/OffsetTimeOriginal
        // aliases. Arbitrary fields from a worker result cannot erase or replace
        // existing camera data, ratings, crop recipes or dimensions.
        for key in [
            "Captured",
            "EXIF DateTimeOriginal",
            "Capture Subsecond",
            "EXIF SubSecTimeOriginal",
            "Capture Time Zone",
            "EXIF OffsetTimeOriginal",
        ] {
            metadata.remove(key);
        }
        for key in ["Captured", "Capture Subsecond", "Capture Time Zone"] {
            if let Some(value) = capture.metadata.get(key) {
                metadata.insert(key.to_owned(), value.clone());
            }
        }
        let changed = transaction.execute(
            "UPDATE assets SET metadata_json=?1,captured_at=?2,captured_at_checked=1
             WHERE id=?3 AND modified_stamp=?4 AND captured_at_checked=0",
            params![
                serde_json::to_string(&metadata)?,
                capture.captured_at,
                id,
                expected_fingerprint
            ],
        )?;
        if changed > 0 {
            transaction.execute(
                "UPDATE catalog_revision SET structural_value=structural_value+1 WHERE id=1",
                [],
            )?;
        }
        transaction.commit()?;
        Ok(changed == 1)
    }
}
