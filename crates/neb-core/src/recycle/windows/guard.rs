//! The Windows Shell can choose permanent deletion when recycling is
//! unavailable. A second directory entry retains the same file, including its
//! streams and ACL, until a real recycle item has been positively identified.
use super::{file_info, file_key};
#[cfg(test)]
#[path = "guard_tests.rs"]
mod tests;
use anyhow::{bail, ensure, Context, Result};
use std::{
    fs,
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
};
use windows::Win32::{
    Foundation::HANDLE,
    Storage::FileSystem::{
        FileDispositionInfo, SetFileInformationByHandle, DELETE, FILE_DISPOSITION_INFO,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
    },
};

pub(super) fn recovery_path(original: &Path) -> Result<PathBuf> {
    let mut name = original
        .file_name()
        .context("E_PATH: 原片路径无效。")?
        .to_owned();
    name.push(format!(".lumen-{}.recovery", uuid::Uuid::new_v4().simple()));
    Ok(original.with_file_name(name))
}

pub(super) fn protect(
    original: &Path,
    key: &str,
    recovery: &Path,
    recycle: impl FnOnce() -> Result<PathBuf>,
) -> Result<PathBuf> {
    run(original, key, recovery, recycle, release)
}

fn run(
    original: &Path,
    key: &str,
    recovery: &Path,
    recycle: impl FnOnce() -> Result<PathBuf>,
    cleanup: impl FnOnce(&Path, &str) -> Result<()>,
) -> Result<PathBuf> {
    // hard_link creates a new name exclusively. Never adopt or truncate an
    // existing recovery file, even after a crash or a random-name collision.
    fs::hard_link(original, recovery)
        .context("E_TRASH: 无法在原目录创建保护链接。请检查文件系统和目录权限，原片未移动。")?;
    let outcome = (|| {
        ensure!(
            file_key(recovery)? == key && file_key(original)? == key,
            "E_CONFLICT: 操作前原片已被替换，已取消。"
        );
        let receipt = recycle()?;
        ensure!(
            matches!(fs::symlink_metadata(original), Err(e) if e.kind() == std::io::ErrorKind::NotFound),
            "E_TRASH: 原位置仍有文件，无法确认回收结果。"
        );
        Ok(receipt)
    })();
    if let Err(reason) = &outcome {
        if let Err(error) = restore_name(original, recovery, key) {
            bail!(
                "E_RECOVERY: 无法确认回收结果，未覆盖原位置。请核对保护文件「{}」并重新扫描图片库。{reason:#} {error:#}",
                recovery.display()
            );
        }
    }
    if let Err(error) = cleanup(recovery, key) {
        // Do not report success to SQLite when cleanup failed. Put the
        // original name back without replacing a newly arrived occupant.
        let restored = restore_name(original, recovery, key);
        let status = if restored.is_ok() {
            "原片已保留在原处。请核对原片和回收站后手动清理保护链接"
        } else {
            "请勿删除保护文件，请核对原位置及回收站并手动还原"
        };
        bail!("E_RECOVERY: {status}「{}」。{error:#}", recovery.display());
    }
    outcome
}

fn restore_name(original: &Path, recovery: &Path, key: &str) -> Result<()> {
    ensure!(file_key(recovery)? == key, "保护链接已变化。");
    match fs::symlink_metadata(original) {
        Ok(_) => ensure!(file_key(original)? == key, "原位置已有其他文件。"),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            fs::hard_link(recovery, original)?;
            ensure!(file_key(original)? == key, "未能核实还原后的文件。");
        }
        Err(error) => return Err(error.into()),
    }
    Ok(())
}

/// Unlink only the verified handle. A renamed/replaced guard or the last
/// surviving link is never unlinked by pathname.
fn release(path: &Path, key: &str) -> Result<()> {
    let file = fs::OpenOptions::new()
        .access_mode((DELETE | FILE_READ_ATTRIBUTES).0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)?;
    let info = file_info(&file)?;
    let expected = super::key_for_handle(&file, &info)?;
    ensure!(
        expected == key && info.nNumberOfLinks >= 2,
        "保护链接身份或副本数量已变化。"
    );
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: file owns the checked handle and disposition is the matching
    // fixed-size FILE_DISPOSITION_INFO for the duration of this call.
    unsafe {
        SetFileInformationByHandle(
            HANDLE(file.as_raw_handle()),
            FileDispositionInfo,
            std::ptr::from_ref(&disposition).cast(),
            std::mem::size_of_val(&disposition) as u32,
        )?;
    }
    drop(file);
    ensure!(
        matches!(fs::symlink_metadata(path), Err(e) if e.kind()==std::io::ErrorKind::NotFound),
        "保护链接仍在使用中。"
    );
    Ok(())
}
