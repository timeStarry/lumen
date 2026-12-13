//! The common repeat-card case has a single source and a single eligible
//! target of this size and format. Compare bytes as they pass, using the
//! same SHA-256 for the two byte-identical streams. No endpoint seeks, no
//! sample reopens, no dependence on a possibly stale catalog digest.
use super::{DestinationIndex, FileVersion, ImportItem, Planning, VerifiedSourceReader};
use crate::{extension_role, is_video_role, modified_nanos};
use anyhow::{ensure, Result};
use neb_storage::ScopedSource;
use sha2::{Digest, Sha256};
use std::io::Read;

// Large files with lookalike headers but unrelated tails still benefit
// from sampling before reading the payload, particularly on a network.
const DIRECT_MAX: u64 = 64 * 1024 * 1024;
const BLOCK: usize = 256 * 1024;
const HEAD: usize = 64 * 1024;

pub(crate) fn candidate<'a>(index: &'a DestinationIndex, item: &ImportItem) -> Option<&'a str> {
    if item.size > DIRECT_MAX || index.is_empty() {
        return None;
    }
    let role = extension_role(&item.relative_path);
    if is_video_role(&role) {
        return None;
    }
    index.get(&(item.size, role))?.single()
}

#[derive(Debug)]
enum Comparison<T = String> {
    Identical(T),
    Different(Option<String>),
    TargetError(anyhow::Error),
}

/// Stop on an unequal header. If the first sample matched, keep hashing the
/// source even after a differing middle byte. Its digest still binds the
/// review to those bytes if a writer later restores the old timestamp.
fn stream(
    source: &mut impl Read,
    target: &mut impl Read,
    size: u64,
    progress: &Planning<'_>,
) -> Result<Comparison> {
    let capacity = size.min(BLOCK as u64) as usize;
    let mut left = vec![0; capacity];
    let mut right = vec![0; capacity];
    let mut sha = Sha256::new();
    let mut same = true;
    let mut remaining = size;
    while remaining != 0 {
        progress.check()?;
        let first = remaining == size;
        let limit = if first { HEAD } else { BLOCK };
        let n = remaining.min(limit as u64) as usize;
        source.read_exact(&mut left[..n])?;
        if same {
            progress.check()?;
            if let Err(error) = target.read_exact(&mut right[..n]) {
                return Ok(Comparison::TargetError(error.into()));
            }
            if left[..n] != right[..n] {
                if first {
                    return Ok(Comparison::Different(None));
                }
                same = false;
            }
        }
        sha.update(&left[..n]);
        remaining -= n as u64;
    }
    progress.check()?;
    ensure!(source.read(&mut [0])? == 0, "Source grew during planning");
    if same {
        progress.check()?;
        match target.read(&mut [0]) {
            Ok(0) => {}
            Ok(_) => {
                return Ok(Comparison::TargetError(anyhow::anyhow!(
                    "Target grew during planning"
                )))
            }
            Err(error) => return Ok(Comparison::TargetError(error.into())),
        }
    }
    let digest = format!("{:x}", sha.finalize());
    Ok(if same {
        Comparison::Identical(digest)
    } else {
        Comparison::Different(Some(digest))
    })
}

fn compare(
    source: &ScopedSource,
    destination: &ScopedSource,
    item: &ImportItem,
    path: &str,
    progress: &Planning<'_>,
) -> Result<Comparison<(String, FileVersion)>> {
    let mut input = VerifiedSourceReader::open(source, item)?;
    progress.check()?;
    let (mut target, before) = match destination.open_file_with_metadata(path) {
        Ok(pair) => pair,
        Err(error) => return Ok(Comparison::TargetError(error)),
    };
    if !before.is_file() || before.len() != item.size {
        return Ok(Comparison::TargetError(anyhow::anyhow!(
            "Target changed during planning"
        )));
    }
    let result = stream(&mut input, &mut target, item.size, progress)?;
    progress.check()?;
    // Also validate after early exits where VerifiedSourceReader did not see EOF.
    let after = input.file.metadata()?;
    ensure!(
        after.len() == item.size && modified_nanos(&after)? == item.modified_nanos,
        "Source changed during planning"
    );
    progress.check()?;
    let unchanged = || -> Result<_> {
        let after = target.metadata()?;
        ensure!(
            after.len() == item.size && after.modified()? == before.modified()?,
            "Target changed during planning"
        );
        Ok(match result {
            Comparison::Identical(sha) => {
                Comparison::Identical((sha, FileVersion::from_metadata(&target, &after)?))
            }
            Comparison::Different(sha) => Comparison::Different(sha),
            Comparison::TargetError(error) => Comparison::TargetError(error),
        })
    };
    Ok(unchanged().unwrap_or_else(Comparison::TargetError))
}

pub(super) fn verify(
    source: &ScopedSource,
    destination: &ScopedSource,
    items: &mut [ImportItem],
    pairs: &[(usize, &str)],
    warnings: &mut Vec<String>,
    progress: &Planning<'_>,
    mut record: impl FnMut(&ImportItem, &str, FileVersion),
) -> Result<()> {
    for batch in pairs.chunks(1024) {
        let results = progress.batch(batch, |&(index, path)| {
            let item = &items[index];
            let result = compare(source, destination, item, path, progress);
            progress.pair_done(&item.source_relative_path);
            result
        })?;
        for (&(index, path), result) in batch.iter().zip(results) {
            let item = &mut items[index];
            match result {
                Ok(Comparison::Identical((sha, version))) => {
                    item.sha256 = sha;
                    record(item, path, version);
                }
                Ok(Comparison::Different(Some(sha))) => item.sha256 = sha,
                Ok(Comparison::Different(None)) => {}
                Ok(Comparison::TargetError(error)) => {
                    warnings.push(format!("Cannot verify destination {path}: {error}"));
                }
                Err(error) => {
                    item.source_identity = None;
                    warnings.push(format!("Skipped {}: {error}", item.source_relative_path));
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "direct_tests.rs"]
mod tests;
