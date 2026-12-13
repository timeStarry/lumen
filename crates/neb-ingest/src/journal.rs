//! Keep small imports and the initial, first-receipt and final snapshots in
//! the original format. Large running jobs append only their new receipts.
use super::ImportResult;
use anyhow::{Context, Result};
use neb_storage::{atomic_json, ScopedSource};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

mod partial;
#[cfg(test)]
mod tests;
mod writer;

const FLUSH_ITEMS: usize = 32;
const FLUSH_INTERVAL: Duration = Duration::from_secs(1);
const SNAPSHOT_ITEMS: usize = 256;

pub(super) struct JournalCheckpoint {
    path: PathBuf,
    _writer: Option<writer::Lease>,
    items_since_flush: usize,
    last_flush: Instant,
    log: Option<Box<partial::Log>>,
}

impl JournalCheckpoint {
    pub(super) fn start(directory: &Path, result: &ImportResult) -> Result<Self> {
        let mut journal = Self::new(directory.join(format!("{}.json", result.id)));
        // Acquire ownership before publishing the first running snapshot.
        // The lease is separate from the JSON, which gets atomically replaced.
        journal._writer = Some(writer::Lease::acquire(&journal.path)?);
        journal.flush(result)?;
        Ok(journal)
    }

    pub(super) fn new(path: PathBuf) -> Self {
        Self {
            path,
            _writer: None,
            items_since_flush: 0,
            last_flush: Instant::now(),
            log: None,
        }
    }

    pub(super) fn record_item(&mut self, result: &mut ImportResult) {
        if result.journal_error.is_some() {
            return;
        }
        self.items_since_flush += 1;
        let elapsed = self.last_flush.elapsed();
        let checkpoint = (result.items.len() == 1 && result.total > 1)
            || (self.items_since_flush >= FLUSH_ITEMS && elapsed >= FLUSH_INTERVAL)
            || elapsed >= Duration::from_secs(5);
        if checkpoint {
            if let Err(error) = self.flush(result) {
                result.journal_error = Some(format!("{error:#}"));
            }
        }
    }

    pub(super) fn complete(&mut self, result: &mut ImportResult, cancelled: bool) {
        result.finish(cancelled);
        if let Err(error) = self.flush(result) {
            // Do not lose actual publications (including their indexing) or
            // turn a failed journal write into an invitation to copy again.
            result.journal_error = Some(format!("{error:#}"));
            result.finish(cancelled);
        }
    }

    pub(super) fn flush(&mut self, result: &ImportResult) -> Result<()> {
        self.save(result)
            .context("E_IO: Could not save the import journal")?;
        self.items_since_flush = 0;
        self.last_flush = Instant::now();
        Ok(())
    }

    fn save(&mut self, result: &ImportResult) -> Result<()> {
        let running = result.status == "running";
        if running {
            if let Some(log) = &mut self.log {
                if log.append(&self.path, result)? {
                    return Ok(());
                }
            }
        }
        // At completion use the live result, not the log: remote receipts
        // have now been reordered and a cancelled group may have finished.
        atomic_json(&self.path, result)?;
        if let Some(log) = self.log.take() {
            log.cleanup(&self.path);
        }
        if running && result.total > SNAPSHOT_ITEMS && result.items.len() == 1 {
            self.log = Some(Box::new(partial::Log::new(result)));
        }
        Ok(())
    }
}

fn snapshot(scope: &ScopedSource, name: &str) -> Result<(Vec<u8>, ImportResult)> {
    let mut bytes = Vec::new();
    scope.open_file(name)?.read_to_end(&mut bytes)?;
    let result = serde_json::from_slice(&bytes).context("Import journal is damaged")?;
    Ok((bytes, result))
}

pub(super) fn history<T>(
    directory: &Path,
    mut project: impl FnMut(ImportResult) -> Result<T>,
) -> Result<Vec<T>> {
    let scope = ScopedSource::open(directory)?;
    let mut history = Vec::new();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json")
            || !entry.file_type()?.is_file()
        {
            continue;
        }
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let (mut bytes, mut result) = snapshot(&scope, name)?;
        if result.status == "running" {
            if writer::active(&path)? {
                // A live transfer belongs to import.status, never to recovery.
                continue;
            }
            // A writer may have published the final snapshot and removed the
            // append log while we read the running snapshot above.
            (bytes, result) = snapshot(&scope, name)?;
        }
        if result.status == "running" {
            if result.items.len() == 1 {
                partial::recover(&scope, &path, &bytes, &mut result);
            }
            result.status = "interrupted".to_string();
        }
        drop(bytes);
        history.push((result.started_at.clone(), project(result)?));
    }
    history.sort_by(|a, b| b.0.cmp(&a.0));
    Ok(history.into_iter().map(|(_, row)| row).collect())
}
