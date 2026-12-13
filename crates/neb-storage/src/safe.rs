use anyhow::{bail, Context, Result};
use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::fs::{Dir, OpenOptions};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom, Write},
    path::{Component, Path, PathBuf},
};

#[cfg(test)]
mod open_tests;
mod publish;
mod transfer;

/// Storage keys are portable relative paths, not filesystem paths or URLs.
pub fn validate_key(key: &str, allow_empty: bool) -> Result<()> {
    if key.is_empty() {
        if allow_empty {
            return Ok(());
        }
        bail!("Empty storage key");
    }
    if !allow_empty && key.ends_with('/') {
        bail!("File keys must not end with a separator");
    }
    if key.starts_with('/') || key.contains(['\\', ':', '\0', '?', '*', '"', '<', '>', '|']) {
        bail!("Invalid storage key");
    }
    for part in key.trim_end_matches('/').split('/') {
        if part.is_empty()
            || part == "."
            || part == ".."
            || part.ends_with(['.', ' '])
            || part.chars().any(char::is_control)
        {
            bail!("Unsafe storage key component");
        }
        let stem = part.split('.').next().unwrap_or("").to_uppercase();
        if ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str())
            || (stem.len() == 4
                && (stem.starts_with("COM") || stem.starts_with("LPT"))
                && matches!(stem.as_bytes()[3], b'1'..=b'9'))
        {
            bail!("Reserved filename");
        }
    }
    Ok(())
}

pub(crate) fn is_reparse(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        let _ = metadata;
        false
    }
}

fn open_child_dir(parent: &Dir, name: &str) -> std::io::Result<Dir> {
    let dir = parent.open_dir_nofollow(name)?;
    // Windows has reparse tags that aren't symlinks. Inspect the pinned
    // handle, never another lookup under a potentially changed name.
    #[cfg(windows)]
    let dir = {
        let handle = dir.into_std_file();
        // Only a missing child at open time should trigger directory creation.
        let meta = handle.metadata().map_err(std::io::Error::other)?;
        if is_reparse(&meta) {
            return Err(std::io::Error::other("Directory is a reparse point"));
        }
        Dir::from_std_file(handle)
    };
    Ok(dir)
}

/// Reject links, reparse points and components outside the selected root.
pub fn safe_join(root: &Path, key: &str, allow_empty: bool) -> Result<PathBuf> {
    validate_key(key, allow_empty)?;
    let root = fs::canonicalize(root).context("Storage root is unavailable")?;
    let mut current = root.clone();
    for part in Path::new(key).components() {
        match part {
            Component::Normal(name) => current.push(name),
            _ => bail!("Invalid relative path"),
        }
        if let Ok(metadata) = fs::symlink_metadata(&current) {
            if metadata.file_type().is_symlink() || is_reparse(&metadata) {
                bail!("Links and reparse points are not followed");
            }
            if !fs::canonicalize(&current)?.starts_with(&root) {
                bail!("Path escaped the storage root");
            }
        }
    }
    Ok(current)
}

pub fn open_scoped(root: &Path, key: &str) -> Result<File> {
    safe_join(root, key, false)?;
    // Capability-relative open also confines a concurrently replaced ancestor.
    let dir = cap_std::fs::Dir::open_ambient_dir(root, cap_std::ambient_authority())?;
    Ok(dir.open(key)?.into_std())
}

pub fn hash_reader(reader: &mut impl Read) -> Result<(u64, String)> {
    let mut hasher = Sha256::new();
    let mut size = 0;
    let mut buffer = [0u8; 128 * 1024];
    loop {
        let count = reader.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
        size += count as u64;
    }
    Ok((size, hex::encode(hasher.finalize())))
}

/// Bounded sample fingerprint: SHA-256 of first 64 KiB + last 64 KiB + 8-byte LE file size.
/// Files up to 128 KiB are hashed in full. Reads at most 128 KiB regardless of file size.
pub fn quick_fingerprint_reader(reader: &mut (impl Read + Seek), size: u64) -> Result<String> {
    const CHUNK: u64 = 64 * 1024;
    reader.seek(SeekFrom::Start(0))?;
    let mut hasher = Sha256::new();
    if size <= CHUNK * 2 {
        let mut buf = Vec::with_capacity(size as usize);
        reader.take(CHUNK * 2 + 1).read_to_end(&mut buf)?;
        if buf.len() as u64 != size {
            bail!("File size changed while sampling fingerprint");
        }
        hasher.update(&buf);
    } else {
        let mut head = vec![0u8; CHUNK as usize];
        reader.read_exact(&mut head)?;
        hasher.update(&head);
        reader.seek(SeekFrom::Start(size - CHUNK))?;
        let mut tail = vec![0u8; CHUNK as usize];
        reader.read_exact(&mut tail)?;
        hasher.update(&tail);
    }
    hasher.update(size.to_le_bytes());
    Ok(hex::encode(hasher.finalize()))
}

/// Pinned capability handle to a canonicalized import source root.
/// Opens relative keys via `O_NOFOLLOW` directory descriptors without per-file `canonicalize`.
pub struct ScopedSource {
    directory: Dir,
}

impl ScopedSource {
    pub fn open(root: &Path) -> Result<Self> {
        let directory = Dir::open_ambient_dir(root, cap_std::ambient_authority())
            .context("Import source is unavailable")?;
        Ok(Self { directory })
    }

    /// Capture the identity of the opened directory, without keeping the
    /// volume open for the lifetime of an import review.
    pub fn identity(&self) -> Result<(u64, u64)> {
        use cap_fs_ext::MetadataExt;
        let metadata = self.directory.dir_metadata()?;
        Ok((metadata.dev(), metadata.ino()))
    }

    /// The file must be the actual descriptor used for the subsequent read.
    /// On Windows the volume serial and file index require handle metadata.
    pub fn file_identity(file: &File) -> Result<(u64, u64)> {
        use cap_fs_ext::MetadataExt;
        let metadata = cap_std::fs::Metadata::from_file(file)?;
        Ok((metadata.dev(), metadata.ino()))
    }

    pub fn open_file(&self, key: &str) -> Result<File> {
        self.open_file_with_metadata(key).map(|(file, _)| file)
    }

    /// Return the descriptor and its opening snapshot together. Callers that
    /// read from it must still recheck the file after the read.
    pub fn open_file_with_metadata(&self, key: &str) -> Result<(File, fs::Metadata)> {
        validate_key(key, false)?;
        let mut parts = key.split('/');
        let filename = parts.next_back().context("Missing source filename")?;
        let mut current = None;
        for part in parts {
            current = Some(
                open_child_dir(current.as_ref().unwrap_or(&self.directory), part)
                    .context("Source directory is unavailable or is a link")?,
            );
        }
        let mut options = OpenOptions::new();
        options.read(true).follow(FollowSymlinks::No);
        let file = current
            .as_ref()
            .unwrap_or(&self.directory)
            .open_with(filename, &options)
            .context("Links and reparse points are not followed")?
            .into_std();
        let meta = file.metadata()?;
        if meta.is_symlink() || is_reparse(&meta) {
            bail!("Links and reparse points are not followed");
        }
        Ok((file, meta))
    }
}

/// Stream to an owned sibling temporary file, fsync, and atomically publish
/// without replacement in a single pass. Original sources are never removed.
pub fn publish_reader(
    reader: &mut dyn Read,
    destination: &Path,
    expected: Option<&str>,
) -> Result<(u64, String)> {
    let parent = destination
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .context("Destination must have a parent directory")?;
    if !parent.is_dir() {
        bail!("Destination parent does not exist");
    }
    let parent = fs::canonicalize(parent)?;
    let name = destination
        .file_name()
        .context("Destination filename is missing")?;
    validate_key(&name.to_string_lossy(), false)?;
    PreparedDestination::new(&parent)?.materialize()?.publish(
        reader,
        &name.to_string_lossy(),
        expected,
    )
}

/// Holds the nearest existing ancestor during review. No directories are made
/// until execution; each missing component is then created/opened without links.
pub struct PreparedDestination {
    ancestor: Dir,
    ancestor_path: PathBuf,
    is_unc: bool,
    missing: Vec<String>,
}

fn is_windows_unc(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::path::Prefix;
        matches!(
            path.components().next(),
            Some(Component::Prefix(prefix))
                if matches!(prefix.kind(), Prefix::UNC(..) | Prefix::VerbatimUNC(..))
        )
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        false
    }
}

#[cfg(windows)]
fn ensure_dir_not_reparse(path: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(path)
        .context("Target directory is unavailable or was replaced by a link")?;
    if !meta.is_dir() || meta.file_type().is_symlink() || is_reparse(&meta) {
        bail!("Target directory was replaced by a link");
    }
    Ok(())
}

/// On Windows, `cap-primitives`'s `get_path` strips `\\?\` from handle paths,
/// turning `\\?\UNC\host\share\...` into invalid relative `UNC\host\share\...`
/// (`ERROR_PATH_NOT_FOUND` / os error 3) in `create_dir`, `hard_link`, `rename`,
/// and `remove_file`. For UNC / mapped-SMB paths we still pin and traverse via
/// `open_dir_nofollow` (which uses `NtCreateFile` relative to the handle) and
/// guard every step against reparse points, while executing those four metadata
/// ops against the verified canonical `\\?\UNC\...` path.
fn create_child_dir(dir: &Dir, dir_path: &Path, is_unc: bool, name: &str) -> Result<()> {
    #[cfg(windows)]
    if is_unc {
        ensure_dir_not_reparse(dir_path)?;
        match fs::create_dir(dir_path.join(name)) {
            Ok(()) => return Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => return Ok(()),
            Err(error) => return Err(error.into()),
        }
    }
    let _ = (dir_path, is_unc);
    match dir.create_dir(name) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn remove_child_file(dir: &Dir, dir_path: &Path, is_unc: bool, name: &str) {
    #[cfg(windows)]
    if is_unc {
        if ensure_dir_not_reparse(dir_path).is_ok() {
            let _ = fs::remove_file(dir_path.join(name));
        }
        return;
    }
    let _ = (dir_path, is_unc);
    let _ = dir.remove_file(name);
}

impl PreparedDestination {
    pub fn new(path: &Path) -> Result<Self> {
        let absolute = if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir()?.join(path)
        };
        let mut anchor = PathBuf::new();
        let mut names = Vec::new();
        for component in absolute.components() {
            match component {
                Component::Prefix(prefix) => anchor.push(prefix.as_os_str()),
                Component::RootDir => anchor.push(component.as_os_str()),
                Component::Normal(name) => {
                    let name = name.to_str().context("Destination must be valid Unicode")?;
                    validate_key(name, false)?;
                    names.push(name.to_string());
                }
                _ => bail!("Destination must not contain traversal components"),
            }
        }
        let mut ancestor = Dir::open_ambient_dir(&anchor, cap_std::ambient_authority())?;
        let mut ancestor_path = anchor;
        for (index, name) in names.iter().enumerate() {
            match open_child_dir(&ancestor, name) {
                Ok(directory) => {
                    ancestor = directory;
                    ancestor_path.push(name);
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    let canonical_ancestor =
                        fs::canonicalize(&ancestor_path).unwrap_or_else(|_| ancestor_path.clone());
                    let is_unc = is_windows_unc(&absolute) || is_windows_unc(&canonical_ancestor);
                    return Ok(Self {
                        ancestor,
                        ancestor_path: if is_unc {
                            canonical_ancestor
                        } else {
                            ancestor_path
                        },
                        is_unc,
                        missing: names[index..].to_vec(),
                    });
                }
                Err(error) => {
                    return Err(error).context("Destination ancestor is inaccessible or is a link")
                }
            }
        }
        let canonical_ancestor =
            fs::canonicalize(&ancestor_path).unwrap_or_else(|_| ancestor_path.clone());
        let is_unc = is_windows_unc(&absolute) || is_windows_unc(&canonical_ancestor);
        Ok(Self {
            ancestor,
            ancestor_path: if is_unc {
                canonical_ancestor
            } else {
                ancestor_path
            },
            is_unc,
            missing: Vec::new(),
        })
    }

    pub fn materialize(&self) -> Result<ScopedDestination> {
        let mut directory = self.ancestor.try_clone()?;
        let mut root_path = self.ancestor_path.clone();
        for name in &self.missing {
            create_child_dir(&directory, &root_path, self.is_unc, name)?;
            directory = open_child_dir(&directory, name)
                .context("Destination directory was replaced by a link")?;
            root_path.push(name);
        }
        Ok(ScopedDestination {
            directory,
            root_path,
            is_unc: self.is_unc,
        })
    }
}

/// All target filesystem operations are relative to pinned directory handles.
pub struct ScopedDestination {
    directory: Dir,
    root_path: PathBuf,
    is_unc: bool,
}

impl ScopedDestination {
    fn parent(&self, key: &str, create: bool) -> Result<(Dir, PathBuf, String)> {
        validate_key(key, false)?;
        let mut parts = key.split('/');
        let filename = parts
            .next_back()
            .context("Missing target filename")?
            .to_string();
        let mut directory = self.directory.try_clone()?;
        let mut current_path = self.root_path.clone();
        for part in parts {
            // Keep the canonical-path checks on shares. For a local album,
            // take the common existing-folder path without a failed mkdir.
            if create && self.is_unc {
                create_child_dir(&directory, &current_path, self.is_unc, part)?;
            }
            directory = match open_child_dir(&directory, part) {
                Err(error)
                    if create && !self.is_unc && error.kind() == std::io::ErrorKind::NotFound =>
                {
                    create_child_dir(&directory, &current_path, self.is_unc, part)?;
                    open_child_dir(&directory, part)
                }
                result => result,
            }
            .context("Target directory is unavailable or was replaced by a link")?;
            current_path.push(part);
        }
        Ok((directory, current_path, filename))
    }

    pub fn exists(&self, key: &str) -> Result<bool> {
        match self
            .parent(key, false)
            .and_then(|(directory, _, name)| Ok(directory.symlink_metadata(name)?))
        {
            Ok(_) => Ok(true),
            Err(error)
                if error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
            {
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }

    pub fn reader(&self, key: &str) -> Result<File> {
        let (directory, _, name) = self.parent(key, false)?;
        let mut options = OpenOptions::new();
        options.read(true).follow(FollowSymlinks::No);
        Ok(directory.open_with(name, &options)?.into_std())
    }

    pub fn publish(
        &self,
        reader: &mut dyn Read,
        key: &str,
        expected: Option<&str>,
    ) -> Result<(u64, String)> {
        self.publish_checked(reader, key, expected, |_, _| Ok(()))
    }

    pub fn publish_checked<F>(
        &self,
        reader: &mut dyn Read,
        key: &str,
        expected: Option<&str>,
        verify_source: F,
    ) -> Result<(u64, String)>
    where
        F: FnOnce(u64, &str) -> Result<()>,
    {
        self.publish_observed(reader, key, expected, verify_source, |_| {})
    }

    /// Reports bytes accepted by the private staging file, before synchronization
    /// and no-replace publication. Only the return value is a completed receipt.
    pub fn publish_observed(
        &self,
        reader: &mut dyn Read,
        key: &str,
        expected: Option<&str>,
        verify_source: impl FnOnce(u64, &str) -> Result<()>,
        written: impl FnMut(u64),
    ) -> Result<(u64, String)> {
        self.publish_inspected(reader, key, expected, verify_source, |_| (), written)
            .map(|(size, sha, ())| (size, sha))
    }

    /// Inspect the private, synced file descriptor rather than a path that may
    /// have been rebound after publication. The witness is returned only if
    /// source verification and the no-replace commit both succeed.
    pub fn publish_inspected<T>(
        &self,
        reader: &mut dyn Read,
        key: &str,
        expected: Option<&str>,
        verify_source: impl FnOnce(u64, &str) -> Result<()>,
        inspect: impl FnOnce(&File) -> T,
        written: impl FnMut(u64),
    ) -> Result<(u64, String, T)> {
        let (parent, parent_path, name) = self.parent(key, true)?;
        match parent.symlink_metadata(&name) {
            Ok(_) => bail!("Destination already exists; replacement is forbidden"),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error).context("Cannot inspect the destination"),
        }
        let temporary_name = format!(".nebulume-{}.partial", uuid::Uuid::new_v4());
        let mut options = OpenOptions::new();
        options
            .write(true)
            .create_new(true)
            .follow(FollowSymlinks::No);
        let mut temporary = Some(parent.open_with(&temporary_name, &options)?.into_std());
        let mut cleanup = true;
        let outcome = (|| -> Result<(u64, String, T)> {
            let (size, hash, witness) = {
                let file = temporary.as_mut().expect("temporary file is open");
                let (size, hash) = transfer::stage(reader, file, written)?;
                (size, hash, inspect(file))
            };
            // Close the temporary descriptor before linking/renaming (required on Windows/SMB).
            drop(temporary.take());
            if expected.is_some_and(|expected| expected != hash) {
                bail!("Source content changed after planning");
            }
            verify_source(size, &hash)?;
            cleanup = matches!(
                publish::commit(&parent, &parent_path, self.is_unc, &temporary_name, &name)?,
                publish::Commit::Linked
            );
            Ok((size, hash, witness))
        })();
        drop(temporary);
        // Only this operation's randomized temporary name is removed, through
        // the same pinned parent capability; no ambient or discovered paths.
        if cleanup {
            remove_child_file(&parent, &parent_path, self.is_unc, &temporary_name);
        }
        outcome
    }
}

fn hard_link_unsupported(error: &std::io::Error) -> bool {
    if matches!(
        error.kind(),
        std::io::ErrorKind::Unsupported
            | std::io::ErrorKind::PermissionDenied
            | std::io::ErrorKind::InvalidInput
    ) {
        return true;
    }
    #[cfg(unix)]
    if let Some(raw) = error.raw_os_error() {
        // ENOTSUP (45 on macOS, 95 on Linux), EOPNOTSUPP, EXDEV, EPERM, ENOSYS, EINVAL
        if matches!(raw, 1 | 18 | 22 | 38 | 45 | 95 | 102) {
            return true;
        }
    }
    #[cfg(windows)]
    if let Some(raw) = error.raw_os_error() {
        // ERROR_INVALID_FUNCTION (1), ERROR_ACCESS_DENIED (5), ERROR_NOT_SAME_DEVICE (17),
        // ERROR_NOT_SUPPORTED (50), ERROR_INVALID_PARAMETER (87), ERROR_CALL_NOT_IMPLEMENTED (120),
        // ERROR_EAS_NOT_SUPPORTED (282), ERROR_FILE_INVALID (1006)
        if matches!(raw, 1 | 5 | 17 | 50 | 87 | 120 | 282 | 1006) {
            return true;
        }
    }
    false
}

pub fn atomic_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let parent = path.parent().context("JSON destination needs a parent")?;
    fs::create_dir_all(parent)?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    {
        // Import journals include one receipt per file. Coalesce the serializer's
        // tiny writes, and propagate flush errors before sync and atomic replace.
        let mut buffered = std::io::BufWriter::with_capacity(64 * 1024, &mut temporary);
        serde_json::to_writer_pretty(&mut buffered, value)?;
        buffered.write_all(b"\n")?;
        buffered.flush()?;
    }
    temporary.as_file().sync_all()?;
    temporary.persist(path).map_err(|error| error.error)?;
    Ok(())
}

#[cfg(test)]
mod unc_and_publish_tests {
    use super::*;

    #[test]
    fn windows_unc_detection_and_hard_link_fallback_codes() {
        #[cfg(windows)]
        {
            assert!(is_windows_unc(Path::new(r"\\192.0.2.10\photos\project")));
            assert!(is_windows_unc(Path::new(
                r"\\?\UNC\192.0.2.10\photos\project"
            )));
            assert!(!is_windows_unc(Path::new(r"C:\Photos\Z30")));
            assert!(!is_windows_unc(Path::new(r"\\?\C:\Photos\Z30")));
            for code in [1, 5, 17, 50, 87, 120, 282, 1006] {
                assert!(
                    hard_link_unsupported(&std::io::Error::from_raw_os_error(code)),
                    "Windows error code {code} should trigger safe rename fallback"
                );
            }
        }
        assert!(hard_link_unsupported(&std::io::Error::from(
            std::io::ErrorKind::Unsupported
        )));
    }
}
