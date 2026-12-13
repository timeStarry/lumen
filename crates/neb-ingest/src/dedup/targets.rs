//! Bound the work and memory needed for cohorts of equal-size camera files.
//! Reuse already-read source headers to reject unrelated destination files.
use super::{dedup_identity, FileVersion, Planning};
use crate::capture::{prefix_hash, HEADER_WINDOW};
use anyhow::{ensure, Result};
use neb_storage::{quick_fingerprint_reader, ScopedSource};
use std::{
    collections::HashSet,
    io::{Read, Seek},
};

const PREFIX_THRESHOLD: usize = 8;
const BATCH: usize = 2048;

#[derive(Default)]
pub(crate) struct Group {
    pub(crate) paths: Vec<String>,
    headers: HashSet<Option<u64>>,
    sources: usize,
}

impl Group {
    pub(crate) fn add_source(&mut self, prefix: Option<u64>) {
        self.sources += 1;
        // Missing even one header means the larger sample is always needed.
        if self.paths.len() < PREFIX_THRESHOLD || self.headers.contains(&None) {
            return;
        }
        if prefix.is_none() {
            self.headers.clear();
        }
        self.headers.insert(prefix);
    }

    /// Count all same-size, same-format sources before sampling or removing
    /// failures. Exact-name and loose matches can overlap, so err on the side
    /// of the full index whenever there is more than one eligible stream.
    pub(super) fn single(&self) -> Option<&str> {
        match self.paths.as_slice() {
            [path] if self.sources == 1 => Some(path),
            _ => None,
        }
    }

    fn possible(&self, input: &mut impl Read) -> Result<bool> {
        if self.headers.is_empty() || self.headers.contains(&None) {
            return Ok(true);
        }
        let mut bytes = [0; HEADER_WINDOW];
        input.read_exact(&mut bytes)?;
        Ok(self.headers.contains(&Some(prefix_hash(&bytes))))
    }

    fn check_file(
        &self,
        destination: &ScopedSource,
        path: &str,
        len: u64,
        samples: &HashSet<String>,
        progress: &Planning<'_>,
    ) -> Result<Option<(String, String, FileVersion)>> {
        let (mut file, before) = destination.open_file_with_metadata(path)?;
        progress.check()?;
        ensure!(
            before.is_file() && before.len() == len,
            "File size changed during planning"
        );
        if !self.possible(&mut file)? {
            return Ok(None);
        }
        progress.check()?;
        // quick_fingerprint_reader seeks back to zero on the same open handle.
        let quick = quick_fingerprint_reader(&mut file, len)?;
        progress.check()?;
        if ![false, true]
            .into_iter()
            .any(|preserve| samples.contains(&dedup_identity(path, &quick, preserve)))
        {
            return Ok(None);
        }
        file.rewind()?;
        let (size, sha) = progress.digest(&mut file)?;
        progress.check()?;
        ensure!(
            size == len && file.metadata()?.modified()? == before.modified()?,
            "File changed during planning"
        );
        Ok(Some((
            quick,
            sha,
            FileVersion::from_metadata(&file, &before)?,
        )))
    }
}

/// Flatten short groups into one bounded work queue. In particular a directory
/// full of differently-sized videos should not serialize every network read.
pub(super) fn confirm<'a>(
    groups: impl Iterator<Item = (u64, &'a Group)>,
    destination: &ScopedSource,
    samples: &HashSet<String>,
    progress: &Planning<'_>,
    warnings: &mut Vec<String>,
    mut record: impl FnMut(&str, &str, &str, FileVersion),
) -> Result<()> {
    let mut jobs =
        groups.flat_map(|(len, group)| group.paths.iter().map(move |path| (group, len, path)));
    loop {
        progress.check()?;
        let batch: Vec<_> = jobs.by_ref().take(BATCH).collect();
        if batch.is_empty() {
            return Ok(());
        }
        let results = progress.batch(&batch, |&(group, len, path)| {
            let result = group.check_file(destination, path, len, samples, progress);
            progress.target_done();
            result
        })?;
        // Preserve stable duplicate-path choices independently of worker order.
        for ((_, _, path), result) in batch.into_iter().zip(results) {
            match result {
                Ok(Some((quick, sha, version))) => record(path, &quick, &sha, version),
                Ok(None) => {}
                Err(error) => warnings.push(format!("Cannot verify destination {path}: {error}")),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn mismatched_equal_size_targets_need_one_header_and_missing_evidence_disables_filter() {
        let mut group = Group::default();
        group.paths.resize(PREFIX_THRESHOLD, String::new());
        let known = vec![4; HEADER_WINDOW];
        group.add_source(Some(prefix_hash(&known)));
        let mut other = Cursor::new(vec![5; 128 * 1024]);
        assert!(!group.possible(&mut other).unwrap());
        assert_eq!(other.position(), HEADER_WINDOW as u64);
        assert!(group.possible(&mut Cursor::new(known)).unwrap());
        group.add_source(None);
        assert!(group.possible(&mut other).unwrap());
        assert_eq!(other.position(), HEADER_WINDOW as u64);
    }
}
