//! The catalog may be updated minutes after the first photo was published.
//! Keep descriptor evidence private to this execution. A journal read or a
//! filesystem without file IDs must take the full digest verification path.
use super::{identity, ImportResult};
use anyhow::{ensure, Context, Result};
use neb_core::LocalImportFile;
use neb_storage::{hash_reader, ScopedDestination, ScopedSource};
use std::{
    fs::{File, Metadata},
    path::Path,
    time::SystemTime,
};

#[derive(Clone, Copy, Debug)]
pub(super) struct FileVersion {
    id: Option<identity::FileId>,
    pub size: u64,
    modified: SystemTime,
}

impl FileVersion {
    pub fn read(file: &File) -> Result<Self> {
        Self::from_metadata(file, &file.metadata()?)
    }

    pub fn from_metadata(file: &File, meta: &Metadata) -> Result<Self> {
        ensure!(meta.is_file(), "E_CONFLICT: Target is not a regular file");
        Ok(Self {
            id: identity::opened(file, meta).ok().filter(|id| id.1 != 0),
            size: meta.len(),
            modified: meta.modified()?,
        })
    }

    pub fn staged(file: &File) -> Option<Self> {
        Self::read(file).ok()
    }

    /// A matching length and timestamp alone cannot identify the file at a
    /// pathname. A false result requires the full execution-time digest check.
    fn same_file(self, value: Self) -> Result<bool> {
        const CHANGED: &str = "E_CONFLICT: Destination changed during duplicate verification";
        ensure!(
            self.size == value.size && self.modified == value.modified,
            CHANGED
        );
        match (self.id, value.id) {
            (Some(original), Some(now)) => {
                ensure!(original == now, CHANGED);
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    pub fn still_named(self, scope: &ScopedSource, key: &str) -> Result<bool> {
        let (current, meta) = scope.open_file_with_metadata(key)?;
        self.same_file(Self::from_metadata(&current, &meta)?)
    }

    pub fn recheck(
        self,
        file: &File,
        scope: &ScopedDestination,
        key: &str,
        sha: &str,
    ) -> Result<()> {
        const CHANGED: &str = "E_CONFLICT: Destination changed during duplicate verification";
        // The open file might have been unlinked, or changed while reading a
        // slow source. Check both the original descriptor and the name.
        let mut current = scope.reader(key).context(CHANGED)?;
        let check = |handle: &File| self.same_file(Self::read(handle).context(CHANGED)?);
        let held = check(file)?;
        let named = check(&current)?;
        if !(held && named) {
            let (size, digest) = hash_reader(&mut current)?;
            ensure!(size == self.size && digest == sha, CHANGED);
            check(&current)?;
        }
        Ok(())
    }
}

pub(super) struct VerifiedDuplicate {
    pub sha: String,
    pub file: File,
    pub version: FileVersion,
}

impl ImportResult {
    /// Only actual copies claim a new batch. Verified duplicates carry their
    /// proof too, without changing the journal or the IPC receipt format.
    pub fn local_import_files(&self) -> Result<Vec<LocalImportFile<'_>>> {
        self.items
            .iter()
            .enumerate()
            .filter_map(|(index, item)| {
                let copied = match item.status.as_str() {
                    "copied" => true,
                    "duplicate" => false,
                    _ => return None,
                };
                let version = self
                    .local_versions
                    .get(index)
                    .copied()
                    .flatten()
                    .filter(|v| v.size == item.size);
                Some(
                    item.sha256
                        .as_deref()
                        .context("E_IO: Missing local verification receipt")
                        .map(|sha| {
                            let receipt = LocalImportFile::new(
                                Path::new(&item.destination),
                                item.size,
                                sha,
                                copied,
                            );
                            match version.and_then(|v| v.id.map(|id| (id, v.modified))) {
                                Some((id, modified)) => {
                                    receipt.with_version(id, modified, ScopedSource::file_identity)
                                }
                                None => receipt,
                            }
                        }),
                )
            })
            .collect()
    }
}

#[cfg(test)]
#[path = "publication_tests.rs"]
mod tests;
