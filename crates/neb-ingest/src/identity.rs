//! A frozen source identity is a pair of numbers, not an open handle on an
//! ejectable card. Execution verifies the descriptors it will actually read.
use super::{capture, modified_nanos, DiscoveredFile, ImportItem, VerifiedSourceReader};
use anyhow::{Context, Result};
use neb_storage::ScopedSource;
use std::fs::{File, Metadata};

pub(super) type FileId = (u64, u64);

#[cfg(unix)]
fn from_metadata(metadata: &Metadata) -> FileId {
    use std::os::unix::fs::MetadataExt;
    (metadata.dev(), metadata.ino())
}

#[cfg(unix)]
pub(super) fn opened(_file: &File, metadata: &Metadata) -> Result<FileId> {
    Ok(from_metadata(metadata))
}

#[cfg(not(unix))]
pub(super) fn opened(file: &File, _metadata: &Metadata) -> Result<FileId> {
    ScopedSource::file_identity(file)
}

/// Unix directory metadata already includes the device and inode. Windows
/// resolves these on the descriptor used to read the capture date.
pub(super) fn listed(metadata: &Metadata) -> Option<FileId> {
    #[cfg(unix)]
    {
        Some(from_metadata(metadata))
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
        None
    }
}

pub(super) fn probe(
    scope: &ScopedSource,
    entry: &DiscoveredFile,
    need_date: bool,
    companion: bool,
) -> Result<(FileId, capture::Header)> {
    if let Some(id) = entry.source_identity {
        if !need_date && !companion {
            return Ok((id, capture::Header::default()));
        }
    }
    let (mut file, before) = scope.open_file_with_metadata(&entry.key)?;
    let matches = |metadata: &Metadata| -> Result<()> {
        anyhow::ensure!(
            metadata.is_file()
                && metadata.len() == entry.size
                && modified_nanos(metadata)? == entry.modified_nanos,
            "Source changed during planning"
        );
        Ok(())
    };
    matches(&before)?;
    let identity = opened(&file, &before)?;
    anyhow::ensure!(
        entry
            .source_identity
            .is_none_or(|expected| expected == identity),
        "Source changed during planning"
    );
    let header = if need_date {
        let value = capture::probe(&mut file, &entry.key, entry.size);
        matches(&file.metadata()?)?;
        value
    } else {
        capture::Header::default()
    };
    Ok((identity, header))
}

/// Check just this selected group before publishing its first member. The
/// actual copy, duplicate verification and backup reopen and check again.
pub(super) fn check_group(scope: &ScopedSource, members: &[&ImportItem]) -> Result<()> {
    for item in members {
        VerifiedSourceReader::open(scope, item)
            .with_context(|| format!("Cannot verify companion {}", item.source_relative_path))?;
    }
    Ok(())
}
