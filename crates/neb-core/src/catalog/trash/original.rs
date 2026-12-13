use std::{
    fs,
    path::{Component, Path, PathBuf},
};

use anyhow::{ensure, Context, Result};
use rusqlite::{Connection, OptionalExtension};
use sha2::{Digest, Sha256};

use super::super::{path_is_within, scan};
use crate::recycle::REMOTE_ERROR;

#[cfg(test)]
#[path = "original_tests.rs"]
mod tests;

/// Only identity and lifecycle columns belong here. A simultaneous rating or
/// keyword write must neither block the move nor be overwritten by it.
#[derive(PartialEq)]
pub(super) struct Original {
    pub id: String,
    pub path: PathBuf,
    pub missing: bool,
    pub trashed: bool,
    pub trash_path: Option<PathBuf>,
    root: PathBuf,
    kind: String,
    size: u64,
    stamp: String,
    quick_hash: Option<String>,
    sha256: Option<String>,
}

impl Original {
    pub fn load(db: &Connection, id: &str) -> Result<Self> {
        Self::load_with(db, id, &mut crate::network_path::network_path_checker())
    }

    /// Resolve the whole selection, including companions, before preflight
    /// opens any file. A shared folder may have no remote object key.
    pub(super) fn load_with(
        db: &Connection,
        id: &str,
        network_path: &mut impl FnMut(&str) -> bool,
    ) -> Result<Self> {
        let (source, remote) = db.prepare_cached(
            "SELECT a.path,l.root,a.kind,a.size,a.modified_stamp,a.quick_hash,a.sha256,
                    a.availability='missing',a.trashed_at IS NOT NULL,a.trash_path,a.source_key IS NOT NULL
             FROM assets a JOIN libraries l ON a.library_id=l.id WHERE a.id=?1",
        )?.query_row([id], |row| {
            Ok((Self {
                id: id.to_owned(),
                path: PathBuf::from(row.get::<_, String>(0)?),
                root: PathBuf::from(row.get::<_, String>(1)?),
                kind: row.get(2)?,
                size: row.get(3)?,
                stamp: row.get(4)?,
                quick_hash: row.get(5)?,
                sha256: row.get(6)?,
                missing: row.get(7)?,
                trashed: row.get(8)?,
                trash_path: row.get::<_, Option<String>>(9)?.map(PathBuf::from),
            }, row.get::<_, bool>(10)?))
        }).optional()?.context("E_NOT_FOUND: 照片已移除，请刷新后重试。")?;
        ensure!(!remote, REMOTE_ERROR);
        source.require_local(network_path)?;
        Ok(source)
    }

    fn require_local(&self, network_path: &mut impl FnMut(&str) -> bool) -> Result<()> {
        ensure!(
            !network_path(&self.root.to_string_lossy())
                && !network_path(&self.path.to_string_lossy()),
            REMOTE_ERROR
        );
        Ok(())
    }

    /// Check the recorded path itself. Canonicalizing the leaf and then passing
    /// that result to the OS could move another photo inside the same library.
    fn check_parents(&self) -> Result<()> {
        // A drive letter can be reassigned after the catalog lookup, including
        // before compensation for a failed commit. Do not reuse the batch cache.
        self.require_local(&mut crate::network_path::network_path_checker())?;
        let parent = self.path.parent().context("E_PATH: 原片路径无效。")?;
        ensure!(
            self.root.is_absolute()
                && path_is_within(parent, &self.root)
                && matches!(
                    self.path.components().next_back(),
                    Some(Component::Normal(_))
                ),
            "E_PATH: 原片路径不在当前图片库中，请核对图片库目录。"
        );
        check_directory(&self.root)?;
        let mut cursor = self.root.clone();
        for part in parent.components().skip(self.root.components().count()) {
            ensure!(
                matches!(part, Component::Normal(_)),
                "E_PATH: 原片目录路径无效。"
            );
            cursor.push(part);
            check_directory(&cursor)?;
        }
        let actual = dunce::canonicalize(parent).context("E_OFFLINE: 原片目录不可用。")?;
        ensure!(
            path_is_within(&actual, parent) && path_is_within(parent, &actual),
            "E_PATH: 原片路径已指向其他目录。请核对原片位置并重新扫描图片库。"
        );
        Ok(())
    }

    pub fn check_destination(&self) -> Result<()> {
        self.check_parents()?;
        match fs::symlink_metadata(&self.path) {
            Ok(_) => anyhow::bail!("E_EXISTS: 原处已有同名文件或链接，未覆盖。"),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e).context("E_PATH: 无法核实原片位置，请检查文件夹权限。"),
        }
    }

    pub fn check_source_metadata(&self) -> Result<()> {
        ensure!(!self.trashed, "E_CONFLICT: 照片已在废纸篓中。");
        ensure!(
            !self.missing,
            "E_OFFLINE: 原片丢失，请核实位置并重新扫描图片库。"
        );
        self.check_parents()?;
        let info = checked_metadata(&self.path)?;
        ensure!(info.is_file(), "E_PATH: 原片路径未指向普通文件。");
        ensure!(
            info.len() == self.size
                && info.modified().is_ok()
                && scan::file_stamp(&self.kind, &info) == self.stamp,
            "E_CONFLICT: 原片在扫描后发生变化。请核实文件并重新扫描图片库。"
        );
        Ok(())
    }

    pub fn preflight(&self) -> Result<()> {
        self.check_source_metadata()?;
        // Use a full digest when one was recorded. Otherwise compare the
        // scanner's head/tail fingerprint without reading an entire large RAW.
        let matches = if let Some(expected) = &self.sha256 {
            let mut file = fs::File::open(&self.path)
                .context("E_OFFLINE: 无法读取原片，请检查连接和文件权限。")?;
            let mut hash = Sha256::new();
            let size = std::io::copy(&mut file, &mut hash)?;
            size == self.size && hex::encode(hash.finalize()).eq_ignore_ascii_case(expected)
        } else if let Some(expected) = &self.quick_hash {
            scan::quick_hash(&self.path, self.size).as_ref() == Some(expected)
        } else {
            true
        };
        ensure!(
            matches,
            "E_CONFLICT: 原片内容已变化。请核实文件并重新扫描图片库。"
        );
        Ok(())
    }
}

fn check_directory(path: &Path) -> Result<()> {
    ensure!(
        checked_metadata(path)?.is_dir(),
        "E_PATH: 原片的上级路径不再是文件夹。"
    );
    Ok(())
}

fn checked_metadata(path: &Path) -> Result<fs::Metadata> {
    let info = fs::symlink_metadata(path)
        .context("E_OFFLINE: 原片或目录不可用，请检查连接和文件权限。")?;
    ensure!(
        !info.is_symlink(),
        "E_PATH: 原片路径包含符号链接，请核实实际位置并重新扫描图片库。"
    );
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        ensure!(
            info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
            "E_PATH: 原片路径包含 Windows 重解析点，请核实实际位置并重新扫描图片库。"
        );
    }
    Ok(info)
}
