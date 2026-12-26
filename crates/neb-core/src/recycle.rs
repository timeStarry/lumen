//! Moving originals to the system Trash and putting them back.
//!
//! macOS asks `NSFileManager` directly: it reports where each item landed, so an
//! undo moves that exact file back and no Finder automation permission is needed.
//! Windows requires a verified Shell receipt and a temporary recovery link.
//! Linux uses the freedesktop Trash through `trash`.
use anyhow::{ensure, Context, Result};
use std::path::{Path, PathBuf};

#[cfg(windows)]
#[path = "recycle/windows.rs"]
mod windows_trash;

pub(crate) const REMOTE_ERROR: &str = "E_REMOTE: 网络存储上的照片不能通过本机废纸篓移除或恢复。";

/// Permanently remove an ordinary local file without using the system Trash.
/// Only invoked after explicit user confirmation on drives without a Recycle Bin.
pub fn permanent_delete(path: &Path) -> Result<()> {
    require_local(path)?;
    let metadata = std::fs::symlink_metadata(path)?;
    ensure!(metadata.is_file(), "E_TRASH: Expected an ordinary file");
    std::fs::remove_file(path)
        .context("E_TRASH: 无法永久删除原片，请检查文件权限或是否被其他程序占用。")?;
    Ok(())
}

/// Detect whether a local library root sits on a removable / external mount
/// and return `(is_removable, volume_label, relocatable_path)`.
pub fn detect_removable_mount(root: &Path, online: bool) -> (bool, Option<String>, Option<String>) {
    #[cfg(windows)]
    {
        let win = windows_trash::detect_removable_mount_windows(root, online);
        if win.0 {
            return win;
        }
    }
    let components: Vec<String> = root
        .components()
        .filter_map(|c| match c {
            std::path::Component::Normal(s) => s.to_str().map(str::to_owned),
            _ => None,
        })
        .collect();
    if components.len() >= 2 && matches!(components[0].as_str(), "Volumes" | "media" | "mnt") {
        let mount_base = Path::new("/").join(&components[0]);
        let volume_label = components[1].clone();
        let relative: PathBuf = components[2..].iter().collect();
        let relocatable = if !online && !relative.as_os_str().is_empty() && mount_base.is_dir() {
            std::fs::read_dir(&mount_base)
                .ok()
                .into_iter()
                .flatten()
                .flatten()
                .take(64)
                .filter_map(|entry| {
                    let candidate = entry.path().join(&relative);
                    candidate
                        .is_dir()
                        .then(|| candidate.to_string_lossy().into_owned())
                })
                .next()
        } else {
            None
        };
        return (true, Some(volume_label), relocatable);
    }
    (false, None, None)
}

fn require_local(path: &Path) -> Result<()> {
    ensure!(
        !crate::is_network_path(&path.to_string_lossy()),
        REMOTE_ERROR
    );
    Ok(())
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Receipt {
    #[serde(default)]
    operation: Option<String>,
    key: String,
    landed: Option<PathBuf>,
}

fn file_key(path: &Path) -> Result<String> {
    let metadata = std::fs::symlink_metadata(path)?;
    ensure!(metadata.is_file(), "E_TRASH: Expected an ordinary file");
    #[cfg(windows)]
    {
        windows_trash::identity(path)
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        metadata_key(&metadata, metadata.dev(), metadata.ino())
    }
}

fn metadata_key(metadata: &std::fs::Metadata, volume: u64, index: u64) -> Result<String> {
    let modified = metadata.modified()?;
    let stamp = modified
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as i128)
        .unwrap_or_else(|error| -(error.duration().as_nanos() as i128));
    Ok(format!("v1:{volume}:{index}:{}:{stamp}", metadata.len()))
}

/// Return an opaque receipt for SQLite's existing trash_path field. Never infer
/// the deleted object's identity from the name or deletion timestamp.
pub fn move_to_trash(path: &Path) -> Result<Option<PathBuf>> {
    require_local(path)?;
    let key = file_key(path).context("E_TRASH: Could not verify the original")?;
    #[cfg(windows)]
    let landed = Some(windows_trash::recycle(path, &key)?);
    #[cfg(not(windows))]
    let landed = platform::move_to_trash(path)?;
    Ok(Some(
        serde_json::to_string(&Receipt {
            key,
            landed,
            operation: Some(uuid::Uuid::new_v4().to_string()),
        })?
        .into(),
    ))
}

/// An opaque action identifier is safe to return to a client. Never expose
/// the private system receipt, which can include a recovery path.
pub(crate) fn operation_id(trashed: &Path) -> Option<String> {
    serde_json::from_str::<Receipt>(trashed.to_str()?)
        .ok()?
        .operation
}

/// A file appearing at the original name might be a new import. Compare the
/// same physical identity used by put_back, without opening any recycle path.
pub(crate) fn verify_external_restore(original: &Path, token: Option<&str>) -> Result<()> {
    let receipt = token
        .and_then(|value| serde_json::from_str::<Receipt>(value).ok())
        .context("E_CONFLICT: 无法核实旧回收记录，原标记已保留。请核对文件，若是新照片请改名后重新扫描。")?;
    ensure!(
        file_key(original).is_ok_and(|key| key == receipt.key),
        "E_CONFLICT: 同名文件与回收的原片身份不符或无法核实。请先将新文件改名，核对并还原原片后重新扫描。"
    );
    Ok(())
}

pub fn put_back(original: &Path, trashed: Option<&Path>) -> Result<()> {
    require_local(original)?;
    match std::fs::symlink_metadata(original) {
        Ok(_) => anyhow::bail!("E_EXISTS: 原路径已有文件或链接，未覆盖。"),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error).context("E_TRASH: 无法检查原路径"),
    }
    let receipt: Receipt = trashed
        .and_then(Path::to_str)
        .and_then(|value| serde_json::from_str(value).ok())
        .context("E_TRASH: 缺少可靠的回收记录，请在系统废纸篓手动核实并还原。")?;
    #[cfg(windows)]
    windows_trash::restore(original, &receipt)?;
    #[cfg(not(windows))]
    platform::put_back(original, &receipt)?;
    ensure!(
        file_key(original).is_ok_and(|key| key == receipt.key),
        "E_TRASH: 未在原路径找到对应文件，请检查同名文件和系统废纸篓。"
    );
    Ok(())
}

#[cfg(unix)]
fn restore_exclusive(source: &Path, original: &Path) -> Result<()> {
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "android"))]
    {
        use rustix::fs::{renameat_with, RenameFlags};
        let parent =
            std::fs::File::open(original.parent().context("E_PATH: No destination folder")?)?;
        let bin = std::fs::File::open(source.parent().context("E_PATH: No recycle folder")?)?;
        renameat_with(
            &bin,
            source.file_name().context("E_PATH: Missing source")?,
            &parent,
            original.file_name().context("E_PATH: Missing name")?,
            RenameFlags::NOREPLACE,
        )
        .context("E_TRASH: Cannot safely restore the photo")?;
        Ok(())
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "android")))]
    {
        let _ = (source, original);
        anyhow::bail!("E_UNSUPPORTED: 请从系统废纸篓还原文件。")
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;
    use anyhow::bail;
    use objc2_foundation::{NSFileManager, NSString, NSURL};

    pub fn move_to_trash(path: &Path) -> Result<Option<PathBuf>> {
        let text = path.to_str().context("E_PATH: Path is not valid UTF-8")?;
        let url = NSURL::fileURLWithPath(&NSString::from_str(text));
        let manager = NSFileManager::defaultManager();
        let mut resulting = None;
        if let Err(error) =
            manager.trashItemAtURL_resultingItemURL_error(&url, Some(&mut resulting))
        {
            bail!("E_TRASH: {}", error.localizedDescription());
        }
        Ok(resulting
            .and_then(|url| url.path())
            .map(|path| PathBuf::from(path.to_string())))
    }

    pub fn put_back(original: &Path, receipt: &Receipt) -> Result<()> {
        let trashed = receipt
            .landed
            .as_deref()
            .context("E_TRASH: 缺少废纸篓路径。")?;
        ensure!(
            file_key(trashed)? == receipt.key,
            "E_TRASH: 废纸篓中的同名文件已经变更。"
        );
        restore_exclusive(trashed, original)
    }
}

#[cfg(all(not(target_os = "macos"), any(not(windows), test)))]
mod platform {
    use super::*;

    #[cfg(not(windows))]
    pub fn move_to_trash(path: &Path) -> Result<Option<PathBuf>> {
        trash::delete(path).map_err(|error| anyhow::anyhow!("E_TRASH: {error}"))?;
        Ok(None)
    }

    /// The same place on disk, however the platform spells it (Windows short names,
    /// letter case or a verbatim prefix in the recycle bin's record).
    pub(super) fn same_place(a: &Path, b: &Path) -> bool {
        if a == b {
            return true;
        }
        let (Some(a_name), Some(b_name)) = (a.file_name(), b.file_name()) else {
            return false;
        };
        let names_match = if cfg!(windows) {
            a_name
                .to_string_lossy()
                .eq_ignore_ascii_case(&b_name.to_string_lossy())
        } else {
            a_name == b_name
        };
        if !names_match {
            return false;
        }
        match (a.parent(), b.parent()) {
            (Some(a_dir), Some(b_dir)) => {
                match (dunce::canonicalize(a_dir), dunce::canonicalize(b_dir)) {
                    (Ok(a_dir), Ok(b_dir)) => a_dir == b_dir,
                    _ => false,
                }
            }
            _ => false,
        }
    }

    #[cfg(all(unix, not(target_os = "ios"), not(target_os = "android")))]
    pub fn put_back(original: &Path, receipt: &Receipt) -> Result<()> {
        let items =
            trash::os_limited::list().map_err(|error| anyhow::anyhow!("E_TRASH: {error}"))?;
        let mut matched = None;
        for item in items
            .into_iter()
            .filter(|item| same_place(&item.original_path(), original))
        {
            let path = recycled_file(&item);
            let Ok(path) = path else { continue };
            if file_key(&path).is_ok_and(|key| key == receipt.key) {
                ensure!(
                    matched.is_none(),
                    "E_TRASH: Multiple matching copies; restore manually"
                );
                matched = Some(item);
            }
        }
        let item = matched.context("E_TRASH: 在系统废纸篓找不到原文件，未还原其他同名文件。")?;
        {
            let source = recycled_file(&item)?;
            restore_exclusive(&source, original)?;
            // Failure to clean a stale freedesktop receipt does not mean the file is missing.
            let _ = std::fs::remove_file(item.id);
        }
        Ok(())
    }

    #[cfg(unix)]
    fn recycled_file(item: &trash::TrashItem) -> Result<PathBuf> {
        let info = Path::new(&item.id);
        let dir = info
            .parent()
            .context("E_PATH: Missing trash info directory")?;
        ensure!(
            dir.file_name().is_some_and(|name| name == "info")
                && info.extension().is_some_and(|ext| ext == "trashinfo"),
            "E_TRASH: Invalid trash entry"
        );
        let stem = info.file_stem().context("E_TRASH: Invalid trash name")?;
        ensure!(stem != "." && stem != "..", "E_TRASH: Invalid trash name");
        Ok(dir
            .parent()
            .context("E_TRASH: Missing trash directory")?
            .join("files")
            .join(stem))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn the_same_folder_spelled_differently_is_the_same_place() {
        let folder = tempfile::tempdir().unwrap();
        let canonical = dunce::canonicalize(folder.path()).unwrap();
        // A non-canonical spelling of the same folder, through "." and "..".
        let roundabout = canonical
            .join(".")
            .join("..")
            .join(canonical.file_name().unwrap());
        assert!(platform::same_place(
            &canonical.join("a.jpg"),
            &roundabout.join("a.jpg")
        ));
        assert!(!platform::same_place(
            &canonical.join("a.jpg"),
            &roundabout.join("b.jpg")
        ));
        let other = tempfile::tempdir().unwrap();
        assert!(!platform::same_place(
            &canonical.join("a.jpg"),
            &other.path().join("a.jpg")
        ));
    }

    #[test]
    fn refuses_missing_receipts_without_consulting_the_recycle_bin() {
        let folder = tempfile::tempdir().unwrap();
        let photo = folder.path().join("no-receipt.jpg");
        assert!(put_back(&photo, None)
            .unwrap_err()
            .to_string()
            .starts_with("E_TRASH:"));
        assert!(put_back(&photo, Some(Path::new("legacy"))).is_err());
    }

    #[test]
    fn two_versions_at_the_same_path_restore_by_identity_even_in_the_same_second() {
        let folder = tempfile::tempdir().unwrap();
        let photo = folder.path().join("two-versions.jpg");
        std::fs::write(&photo, b"first").unwrap();
        let older = move_to_trash(&photo).unwrap();
        std::fs::write(&photo, b"later").unwrap();
        let newer = move_to_trash(&photo).unwrap();
        assert_ne!(older, newer);
        put_back(&photo, older.as_deref()).unwrap();
        assert_eq!(std::fs::read(&photo).unwrap(), b"first");
        std::fs::remove_file(&photo).unwrap();
        assert!(put_back(&photo, older.as_deref()).is_err());
        put_back(&photo, newer.as_deref()).unwrap();
        assert_eq!(std::fs::read(&photo).unwrap(), b"later");
    }

    #[test]
    fn a_trashed_file_comes_back_to_its_place_and_never_overwrites() {
        let folder = tempfile::tempdir().unwrap();
        let photo = folder.path().join("trash-probe.jpg");
        std::fs::write(&photo, b"jpeg").unwrap();
        let trashed = move_to_trash(&photo).unwrap();
        assert!(!photo.exists());
        std::fs::write(&photo, b"other").unwrap();
        assert!(put_back(&photo, trashed.as_deref()).is_err());
        std::fs::remove_file(&photo).unwrap();
        put_back(&photo, trashed.as_deref()).unwrap();
        assert_eq!(std::fs::read(&photo).unwrap(), b"jpeg");
    }
}
