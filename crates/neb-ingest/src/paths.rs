//! Directory names are only a planning hint. Once both roots exist, compare
//! filesystem identities before copying or recording a successful backup.
use anyhow::{ensure, Context, Result};
use neb_storage::{PreparedDestination, ScopedDestination};
use same_file::Handle;
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

/// PreparedDestination pins an existing directory. If that directory is
/// renamed while a review is open, identical path text can now describe an
/// unrelated replacement while the pinned handle writes to the old directory.
pub(super) struct ReviewedRoot {
    target: PreparedDestination,
    anchor: PathBuf,
    identity: Handle,
}

impl ReviewedRoot {
    pub(super) fn new(path: &Path) -> Result<Self> {
        let anchor = path
            .ancestors()
            .find(|path| path.is_dir())
            .context("E_INVALID: 无法核实导入目录的上级路径。")?;
        let identity = Handle::from_path(anchor)?;
        let target = PreparedDestination::new(path)?;
        let root = Self {
            target,
            anchor: anchor.to_path_buf(),
            identity,
        };
        root.validate()?;
        Ok(root)
    }

    pub(super) fn validate(&self) -> Result<()> {
        let current = Handle::from_path(&self.anchor)
            .context("E_INVALID: 导入目录已不可用，请重新规划导入。")?;
        ensure!(
            current == self.identity,
            "E_INVALID: 导入目录在规划后已被替换，请重新规划导入。"
        );
        Ok(())
    }

    pub(super) fn materialize(&self) -> Result<ScopedDestination> {
        self.validate()?;
        let scope = self.target.materialize()?;
        self.validate()?;
        Ok(scope)
    }
}

pub(super) fn overlap_at_review(left: &Path, right: &Path) -> bool {
    if left.starts_with(right) || right.starts_with(left) {
        return true;
    }
    #[cfg(windows)]
    {
        // Canonicalization only normalizes existing components. In particular,
        // two pending siblings "Archive" and "archive" can become one folder.
        let left = left.to_string_lossy().to_lowercase();
        let right = right.to_string_lossy().to_lowercase();
        Path::new(&left).starts_with(&right) || Path::new(&right).starts_with(&left)
    }
    #[cfg(not(windows))]
    false
}

pub(super) fn separate_roots(
    source: &Path,
    primary: Option<&Path>,
    backup: Option<&Path>,
) -> Result<()> {
    let mut roots = vec![source];
    roots.extend(primary);
    roots.extend(backup);
    let handles = roots
        .iter()
        .map(Handle::from_path)
        .collect::<std::io::Result<Vec<_>>>()
        .context("E_INVALID: 无法核实导入目录，请确认来源、目标及副盘均可访问。")?;
    // Sibling targets often have a long shared path on a network volume.
    // Only open each common ancestor once per job.
    let mut checked = HashSet::new();
    for (index, path) in roots.iter().enumerate() {
        ensure!(
            !handles[..index].contains(&handles[index]),
            "E_INVALID: 来源、目标和副盘指向同一目录，请选择独立目录。"
        );
        for parent in path.ancestors().skip(1) {
            if !checked.insert(parent) {
                continue;
            }
            let ancestor = Handle::from_path(parent)
                .context("E_INVALID: 无法核实导入目录的上级路径，请检查目录权限。")?;
            ensure!(
                !handles.contains(&ancestor),
                "E_INVALID: 来源、目标和副盘目录不能互相包含，请选择独立目录。"
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn materialized_root_identity_rejects_equal_and_nested_directories() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        let primary = temp.path().join("primary");
        let child = primary.join("child");
        std::fs::create_dir(&source).unwrap();
        std::fs::create_dir_all(&child).unwrap();
        for (left, right) in [(&primary, &primary), (&primary, &child), (&child, &primary)] {
            assert!(separate_roots(&source, Some(left), Some(right)).is_err());
        }
        assert!(separate_roots(&source, None, Some(&source)).is_err());
        assert!(separate_roots(&source, Some(&primary), None).is_ok());
    }
}
