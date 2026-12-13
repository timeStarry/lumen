//! Publish a completed sibling without racing another writer for the name.
use super::hard_link_unsupported;
use anyhow::{bail, Context, Result};
use cap_std::fs::Dir;
use std::{io, path::Path};

pub(super) enum Commit {
    /// The original temporary name still needs to be removed.
    Linked,
    /// The temporary name was consumed. Never unlink a new entry in its place.
    Renamed,
}

pub(super) fn commit(
    parent: &Dir,
    parent_path: &Path,
    is_unc: bool,
    temporary: &str,
    name: &str,
) -> Result<Commit> {
    #[cfg(windows)]
    let linked = if is_unc {
        super::ensure_dir_not_reparse(parent_path)?;
        std::fs::hard_link(parent_path.join(temporary), parent_path.join(name))
    } else {
        parent.hard_link(temporary, parent, name)
    };
    #[cfg(not(windows))]
    let linked = {
        let _ = is_unc;
        parent.hard_link(temporary, parent, name)
    };
    match linked {
        Ok(()) => Ok(Commit::Linked),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            bail!("Destination already exists; replacement is forbidden")
        }
        Err(error) if hard_link_unsupported(&error) => {
            // FAT/exFAT and many SMB servers reject hard links. A separate
            // existence check followed by ordinary rename can destroy a file
            // created by another writer in the meantime.
            match rename_noreplace(parent, parent_path, temporary, name) {
                Ok(()) => Ok(Commit::Renamed),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    bail!("Destination already exists; replacement is forbidden")
                }
                Err(error) => Err(error)
                    .context("Cannot safely publish without replacement on this destination"),
            }
        }
        Err(error) => Err(error).context("Safe publication failed while linking temporary file"),
    }
}

#[cfg(windows)]
fn rename_noreplace(
    _parent: &Dir,
    parent_path: &Path,
    temporary: &str,
    name: &str,
) -> io::Result<()> {
    // cap-std keeps the parent open without FILE_SHARE_DELETE. Use its
    // canonical long path for both local and UNC siblings. On Windows,
    // persist_noclobber uses MoveFileExW without MOVEFILE_REPLACE_EXISTING.
    super::ensure_dir_not_reparse(parent_path).map_err(io::Error::other)?;
    let parent_path = std::fs::canonicalize(parent_path)?;
    let mut staged = tempfile::TempPath::try_from_path(parent_path.join(temporary))?;
    // The caller alone owns cleanup, including on a failed commit.
    staged.disable_cleanup(true);
    staged
        .persist_noclobber(parent_path.join(name))
        .map_err(|error| error.error)
}

#[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
fn rename_noreplace(
    parent: &Dir,
    _parent_path: &Path,
    temporary: &str,
    name: &str,
) -> io::Result<()> {
    use rustix::fs::{renameat_with, RenameFlags};
    renameat_with(parent, temporary, parent, name, RenameFlags::NOREPLACE).map_err(Into::into)
}

#[cfg(not(any(
    windows,
    target_os = "linux",
    target_os = "android",
    target_vendor = "apple"
)))]
fn rename_noreplace(
    _parent: &Dir,
    _parent_path: &Path,
    _temporary: &str,
    _name: &str,
) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PreparedDestination;
    use std::{fs, io::Cursor};

    #[test]
    fn late_destination_conflict_preserves_the_other_writer_and_cleans_the_partial() {
        let folder = tempfile::tempdir().unwrap();
        let destination = PreparedDestination::new(&fs::canonicalize(folder.path()).unwrap())
            .unwrap()
            .materialize()
            .unwrap();
        let path = folder.path().join("photo.nef");
        let result =
            destination.publish_checked(&mut Cursor::new(b"planned"), "photo.nef", None, |_, _| {
                fs::write(&path, b"another writer")?;
                Ok(())
            });
        assert!(result.is_err());
        assert_eq!(fs::read(path).unwrap(), b"another writer");
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
    }

    #[cfg(any(
        windows,
        target_os = "linux",
        target_os = "android",
        target_vendor = "apple"
    ))]
    #[test]
    fn hard_link_fallback_has_one_winner_and_does_not_consume_a_loser() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path();
        let dir = Dir::open_ambient_dir(path, cap_std::ambient_authority()).unwrap();
        let name = "照片.nef";
        fs::write(path.join("first.partial"), b"first").unwrap();
        fs::write(path.join("second.partial"), b"second").unwrap();
        rename_noreplace(&dir, path, "first.partial", name).unwrap();
        assert!(!path.join("first.partial").exists());
        let error = rename_noreplace(&dir, path, "second.partial", name).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(path.join(name)).unwrap(), b"first");
        assert_eq!(fs::read(path.join("second.partial")).unwrap(), b"second");
    }

    #[cfg(any(
        windows,
        target_os = "linux",
        target_os = "android",
        target_vendor = "apple"
    ))]
    #[test]
    fn competing_fallback_renames_cannot_replace_the_first_success() {
        const WRITERS: usize = 6;
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path();
        let barrier = std::sync::Barrier::new(WRITERS);
        let directory = Dir::open_ambient_dir(path, cap_std::ambient_authority()).unwrap();
        for number in 0..WRITERS {
            fs::write(path.join(format!("{number}.partial")), [number as u8]).unwrap();
        }
        let winners = std::thread::scope(|scope| {
            let workers: Vec<_> = (0..WRITERS)
                .map(|number| {
                    let barrier = &barrier;
                    let dir = &directory;
                    scope.spawn(move || {
                        let temporary = format!("{number}.partial");
                        barrier.wait();
                        rename_noreplace(dir, path, &temporary, "one.nef")
                            .ok()
                            .map(|_| number as u8)
                    })
                })
                .collect();
            workers
                .into_iter()
                .filter_map(|worker| worker.join().unwrap())
                .collect::<Vec<_>>()
        });
        assert_eq!(winners.len(), 1);
        assert_eq!(fs::read(path.join("one.nef")).unwrap(), winners);
        assert_eq!(fs::read_dir(path).unwrap().count(), WRITERS);
    }
}
