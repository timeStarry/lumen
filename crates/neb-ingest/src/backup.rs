//! A backup failure never changes a successful primary receipt. Preflight
//! the complete selected sidecar group before copying its first member.
use super::{
    collision_key, existing_match, preflight_companion_targets, verified_source_sha, ImportItem,
    VerifiedSourceReader,
};
use anyhow::{bail, ensure, Result};
use neb_storage::{ScopedDestination, ScopedSource};
use same_file::Handle;
use std::fs::File;

/// The receipt can refer to a different name after deduplication or collision.
/// Remote primaries have no local file handle.
type Primary<'a> = Option<(&'a ScopedDestination, &'a str)>;

fn require_independent(
    source: &ScopedSource,
    item: &ImportItem,
    verified: File,
    primary: Primary<'_>,
) -> Result<()> {
    let candidate = Handle::from_file(verified)?;
    ensure!(
        candidate != Handle::from_file(source.open_file(&item.source_relative_path)?)?,
        "E_INVALID: 副盘文件与源文件是同一文件的硬链接，请选择独立备份目录。"
    );
    if let Some((scope, key)) = primary {
        ensure!(
            candidate != Handle::from_file(scope.reader(key)?)?,
            "E_INVALID: 副盘文件与主文件是同一文件的硬链接，请选择独立备份目录。"
        );
    }
    Ok(())
}

#[derive(Default)]
pub(super) struct BackupGroup {
    checked: bool,
    stopped: Option<String>,
}

impl BackupGroup {
    pub(super) fn copy(
        &mut self,
        source: &ScopedSource,
        backup: &ScopedDestination,
        item: &ImportItem,
        companions: Option<&[&ImportItem]>,
        primary_sha: Option<&str>,
        primary: Primary<'_>,
    ) -> Result<bool> {
        let Some(members) = companions else {
            return copy_item(source, backup, item, false, primary_sha, primary);
        };
        if let Some(error) = &self.stopped {
            bail!("Backup companion group stopped: {error}");
        }
        let result = (|| {
            if !self.checked {
                preflight_companion_targets(source, backup, members, true, |member, file| {
                    // Companion groups keep their names. Later members may
                    // still be pending on the primary at preflight time.
                    let corresponding = match primary {
                        Some((scope, _)) if scope.exists(&member.relative_path)? => {
                            Some((scope, member.relative_path.as_str()))
                        }
                        _ => None,
                    };
                    require_independent(source, member, file, corresponding)
                })?;
                self.checked = true;
            }
            copy_item(source, backup, item, true, primary_sha, primary)
        })();
        if let Err(error) = &result {
            self.stopped = Some(format!("{error:#}"));
        }
        result
    }
}

fn copy_item(
    source: &ScopedSource,
    backup: &ScopedDestination,
    item: &ImportItem,
    preserve_name: bool,
    primary_sha: Option<&str>,
    primary: Primary<'_>,
) -> Result<bool> {
    if !backup.exists(&item.relative_path)? {
        let mut reader = VerifiedSourceReader::open(source, item)?;
        backup.publish_checked(&mut reader, &item.relative_path, primary_sha, |_, _| {
            VerifiedSourceReader::open(source, item).map(drop)
        })?;
        return Ok(true);
    }
    if let Some(verified) = existing_match(source, backup, &item.relative_path, item, primary_sha)?
    {
        require_independent(source, item, verified.file, primary)?;
        return Ok(false);
    }
    if preserve_name {
        bail!(
            "Backup conflict in XMP companion group at {}",
            item.relative_path
        );
    }
    let sha = match primary_sha {
        Some(sha) => sha.to_owned(),
        None => verified_source_sha(source, item)?,
    };
    for attempt in 1..100 {
        let key = collision_key(&item.relative_path, &sha, attempt)?;
        if backup.exists(&key)? {
            if let Some(verified) = existing_match(source, backup, &key, item, Some(&sha))? {
                require_independent(source, item, verified.file, primary)?;
                return Ok(false);
            }
            continue;
        }
        let mut reader = VerifiedSourceReader::open(source, item)?;
        backup.publish_checked(&mut reader, &key, Some(&sha), |_, _| {
            VerifiedSourceReader::open(source, item).map(drop)
        })?;
        return Ok(true);
    }
    bail!("Too many filename conflicts on backup destination")
}
