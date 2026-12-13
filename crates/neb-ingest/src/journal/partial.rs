//! An atomic .json snapshot is the only commit point. Each appended frame
//! ends in its byte count and commits to the previous frame's SHA-256. Read
//! backwards from a trusted head, never scanning or trusting a loose tail.
use crate::{ImportResult, ItemResult};
use anyhow::{ensure, Context, Result};
use neb_storage::{atomic_json, hash_reader, ScopedSource};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
};

const MAX_FRAME: usize = 16 * 1024 * 1024;
const MAX_LOG: u64 = 2 * 1024 * 1024 * 1024;
const DAMAGED: &str = "E_IO: Incomplete import journal. Only verified checkpoints are shown.";

#[derive(Clone, Serialize, Deserialize)]
struct Head {
    end: u64,
    digest: String,
}

#[derive(Serialize, Deserialize)]
struct Commit {
    file_id: (u64, u64),
    head: Head,
    previous: Option<Head>,
}

#[derive(Serialize)]
struct Header<'a> {
    // Older readers see a normal interrupted import with its first receipt.
    #[serde(flatten)]
    first: &'a ImportResult,
    checkpoint_v1: &'a Commit,
}

#[derive(Serialize, Deserialize)]
struct Delta<I, E, D> {
    previous: D,
    offset: usize,
    items: I,
    backup_copied: usize,
    backup_errors: E,
}

type Frame = Delta<Vec<ItemResult>, Vec<String>, String>;

pub(super) struct Log {
    first: ImportResult,
    file: Option<File>,
    head: Option<Head>,
    items: usize,
    errors: usize,
}

impl Log {
    pub(super) fn new(first: &ImportResult) -> Self {
        Self {
            first: first.clone(),
            file: None,
            head: None,
            items: first.items.len(),
            errors: first.backup_errors.len(),
        }
    }

    /// False falls back to full snapshots for a batch exceeding recovery
    /// limits. Actual I/O failures must stop the job, not be silently retried.
    pub(super) fn append(&mut self, path: &Path, result: &ImportResult) -> Result<bool> {
        let bytes = serde_json::to_vec(&Delta {
            previous: self.head.as_ref().map_or(&self.first.id, |h| &h.digest),
            offset: self.items,
            items: &result.items[self.items..],
            backup_copied: result.backup_copied,
            backup_errors: &result.backup_errors[self.errors..],
        })?;
        let start = self.head.as_ref().map_or(0, |h| h.end);
        let end = start + bytes.len() as u64 + 4;
        if bytes.len() > MAX_FRAME || end > MAX_LOG {
            return Ok(false);
        }
        let partial = path.with_extension("partial");
        if self.file.is_none() {
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            self.file = Some(options.open(&partial)?);
        }
        let file = self.file.as_mut().context("Missing checkpoint handle")?;
        ensure!(file.metadata()?.len() == start, "Checkpoint size changed");
        file.write_all(&bytes)?;
        file.write_all(&(bytes.len() as u32).to_le_bytes())?;
        file.flush()?;
        file.sync_all()?;
        let commit = Commit {
            file_id: check_owned(file, &partial)?,
            head: Head {
                end,
                digest: hash_reader(&mut bytes.as_slice())?.1,
            },
            previous: self.head.clone(),
        };
        atomic_json(
            path,
            &Header {
                first: &self.first,
                checkpoint_v1: &commit,
            },
        )?;
        self.head = Some(commit.head);
        self.items = result.items.len();
        self.errors = result.backup_errors.len();
        Ok(true)
    }

    pub(super) fn cleanup(self, path: &Path) {
        if let Some(file) = self.file {
            let partial = path.with_extension("partial");
            if check_owned(&file, &partial).is_ok() {
                // A stale log cannot override a terminal snapshot.
                let _ = fs::remove_file(partial);
            }
        }
    }
}

fn open_partial(scope: &ScopedSource, path: &Path) -> Result<File> {
    ensure!(fs::symlink_metadata(path)?.is_file(), "Invalid checkpoint");
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .context("Invalid checkpoint")?;
    scope.open_file(name)
}

pub(super) fn check_owned(file: &File, path: &Path) -> Result<(u64, u64)> {
    let scope = ScopedSource::open(path.parent().context("Missing journal directory")?)?;
    let id = ScopedSource::file_identity(file)?;
    ensure!(
        ScopedSource::file_identity(&open_partial(&scope, path)?)? == id,
        "Checkpoint replaced"
    );
    Ok(id)
}

pub(super) fn recover(scope: &ScopedSource, path: &Path, bytes: &[u8], result: &mut ImportResult) {
    #[derive(Deserialize)]
    struct Index {
        checkpoint_v1: Option<Commit>,
    }
    if let Ok(index) = serde_json::from_slice::<Index>(bytes) {
        let Some(commit) = index.checkpoint_v1 else {
            return;
        };
        if let Ok((restored, latest)) = restore(scope, path, result, commit) {
            *result = restored;
            if latest {
                return;
            }
        }
    }
    result.journal_error = Some(DAMAGED.into());
}

fn restore(
    scope: &ScopedSource,
    path: &Path,
    first: &ImportResult,
    commit: Commit,
) -> Result<(ImportResult, bool)> {
    // Always derive the sibling from the actual directory entry, never a
    // path supplied by a journal. Files from other jobs are never replayed.
    ensure!(uuid::Uuid::parse_str(&first.id).is_ok());
    ensure!(path.file_stem().and_then(|s| s.to_str()) == Some(first.id.as_str()));
    ensure!(
        first
            .copied
            .checked_add(first.duplicates)
            .and_then(|n| n.checked_add(first.failed))
            == Some(1)
    );
    ensure!(first.backup_failed == first.backup_errors.len());
    ensure!(first.backup_copied.saturating_add(first.backup_failed) <= 1);
    let mut file = open_partial(scope, &path.with_extension("partial"))?;
    ensure!(ScopedSource::file_identity(&file)? == commit.file_id);
    if let Ok(result) = replay(&mut file, first, &commit.head) {
        return Ok((result, true));
    }
    let previous = commit.previous.context("No previous checkpoint")?;
    ensure!(previous.end < commit.head.end);
    Ok((replay(&mut file, first, &previous)?, false))
}

fn replay(file: &mut File, first: &ImportResult, head: &Head) -> Result<ImportResult> {
    let mut end = head.end;
    ensure!(end > 4 && end <= MAX_LOG && end <= file.metadata()?.len());
    let mut expected = head.digest.clone();
    let mut frames = Vec::new();
    let mut payload = Vec::new();
    while end > 0 {
        let footer = end.checked_sub(4).context("Missing checkpoint footer")?;
        file.seek(SeekFrom::Start(footer))?;
        let mut count = [0; 4];
        file.read_exact(&mut count)?;
        let len = u32::from_le_bytes(count) as usize;
        ensure!(len > 0 && len <= MAX_FRAME && len as u64 <= footer);
        end = footer - len as u64;
        file.seek(SeekFrom::Start(end))?;
        payload.resize(len, 0);
        file.read_exact(&mut payload)?;
        ensure!(hash_reader(&mut payload.as_slice())?.1 == expected);
        let frame: Frame = serde_json::from_slice(&payload)?;
        ensure!(!frame.items.is_empty() && frames.len() < first.total);
        expected = frame.previous.clone();
        frames.push(frame);
    }
    ensure!(expected == first.id);
    let mut result = first.clone();
    for frame in frames.into_iter().rev() {
        ensure!(frame.offset == result.items.len());
        ensure!(frame.items.len() <= result.total.saturating_sub(frame.offset));
        for item in &frame.items {
            match item.status.as_str() {
                "copied" => result.copied += 1,
                "failed" => result.failed += 1,
                "duplicate" | "likely_duplicate" => result.duplicates += 1,
                _ => anyhow::bail!("Invalid receipt"),
            }
        }
        result.items.extend(frame.items);
        result.backup_errors.extend(frame.backup_errors);
        result.backup_failed = result.backup_errors.len();
        ensure!(frame.backup_copied >= result.backup_copied);
        ensure!(frame.backup_copied.saturating_add(result.backup_failed) <= result.items.len());
        result.backup_copied = frame.backup_copied;
    }
    Ok(result)
}
