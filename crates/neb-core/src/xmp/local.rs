//! Local discovery never lists the image directory. Only the final three ASCII
//! letters vary, so even a miss costs at most sixteen candidate lookups.
use super::{
    local_file::{self, Source},
    MAX_XMP_BYTES,
};
use anyhow::{ensure, Context, Result};
use std::{
    ffi::OsStr,
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
    sync::Mutex,
};

const EXTENSIONS: [&str; 8] = ["xmp", "XMP", "xMp", "xmP", "xMP", "Xmp", "XmP", "XMp"];

pub(super) struct Target {
    pub path: PathBuf,
    source: Option<Source>,
}

fn directory(image: &Path) -> Result<&Path> {
    let parent = image
        .parent()
        .context("E_INVALID: Image path has no parent")?;
    Ok(if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    })
}

fn candidate(parent: &Path, base: &OsStr, extension: &str) -> PathBuf {
    let mut leaf = base.to_owned();
    leaf.push(".");
    leaf.push(extension);
    parent.join(leaf)
}

fn find_group(parent: &Path, base: &OsStr) -> Result<Option<Target>> {
    let mut found: Option<(PathBuf, Source)> = None;
    let mut aliases = false;
    for ext in EXTENSIONS {
        let path = candidate(parent, base, ext);
        let Some(source) = local_file::open(&path)? else {
            continue;
        };
        if let Some((_, first)) = &found {
            ensure!(
                source.id == first.id,
                "E_CONFLICT: 找到多份仅扩展名大小写不同的 XMP，请确认保留哪份伴随文件后重试。"
            );
            aliases = true;
        } else {
            found = Some((path, source));
        }
    }
    let Some((mut path, source)) = found else {
        return Ok(None);
    };
    if aliases {
        // Keep the original leaf spelling when the volume accepts every case.
        // Never move the operation into the canonicalized parent directory.
        let actual = dunce::canonicalize(&path).context("E_IO: Cannot resolve XMP filename")?;
        let leaf = actual.file_name().context("E_PATH: Invalid XMP filename")?;
        if path.file_name() != Some(leaf) {
            path.set_file_name(leaf);
            ensure!(
                path.extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case(OsStr::new("xmp")))
                    && local_file::open(&path)?.is_some_and(|file| file.id == source.id),
                "E_CONFLICT: XMP filename changed during lookup"
            );
        }
    }
    Ok(Some(Target {
        path,
        source: Some(source),
    }))
}

pub(super) fn lookup(image: &Path) -> Result<Target> {
    let parent = directory(image)?;
    let filename = image
        .file_name()
        .context("E_INVALID: Image path has no filename")?;
    let stem = image
        .file_stem()
        .filter(|s| !s.is_empty())
        .context("E_INVALID: Image path has no stem")?;
    if image
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case(OsStr::new("xmp")))
    {
        anyhow::bail!("E_INVALID: An XMP sidecar cannot be its own original");
    }
    local_file::check_parent(parent)?;
    // RAW+JPEG pairs share stem.xmp. Keep a camera's image.JPG.xmp when the
    // preferred group is absent, never when it exists but is unsafe.
    if let Some(target) = find_group(parent, stem)? {
        return Ok(target);
    }
    if filename != stem {
        if let Some(target) = find_group(parent, filename)? {
            return Ok(target);
        }
    }
    Ok(Target {
        path: candidate(parent, stem, "xmp"),
        source: None,
    })
}

impl Target {
    pub(super) fn existing_path(self) -> Option<PathBuf> {
        self.source.map(|_| self.path)
    }

    pub(super) fn read(&self) -> Result<Option<String>> {
        let Some(source) = &self.source else {
            return Ok(None);
        };
        let xml = source.read()?;
        super::local_packet::validate(&xml)?;
        Ok(Some(xml))
    }

    pub(super) fn publish(
        self,
        image: &Path,
        original: Option<&str>,
        bytes: &[u8],
    ) -> Result<PathBuf> {
        ensure!(
            bytes.len() as u64 <= MAX_XMP_BYTES,
            "E_LIMIT: Updated XMP exceeds 2 MiB limit"
        );
        super::local_packet::validate(std::str::from_utf8(bytes)?)?;
        let parent = directory(image)?;
        local_file::check_parent(parent)?;
        let mut temp = tempfile::Builder::new()
            .prefix(".neb-xmp-")
            .suffix(".tmp")
            .tempfile_in(parent)
            .context("E_IO: Cannot create temporary XMP file")?;
        temp.write_all(bytes)
            .context("E_IO: Cannot write temporary XMP file")?;
        temp.as_file()
            .sync_all()
            .context("E_IO: Cannot sync temporary XMP file")?;

        // Serialize the final check and rename within this process. A concurrent
        // Lightroom edit must not be lost just because its length is unchanged.
        static COMMIT: Mutex<()> = Mutex::new(());
        let _guard = COMMIT
            .lock()
            .map_err(|_| anyhow::anyhow!("E_IO: XMP writer unavailable"))?;
        let current = lookup(image)?;
        ensure!(
            current.path == self.path
                && current.source.as_ref().map(|s| s.id) == self.source.as_ref().map(|s| s.id)
                && current
                    .source
                    .as_ref()
                    .map(Source::read)
                    .transpose()?
                    .as_deref()
                    == original,
            "E_CONFLICT: XMP 已被其他操作改动，请重新读取后再保存。"
        );
        drop(current);
        let path = self.path;
        if self.source.is_some() {
            // Windows may refuse atomic replacement while the old handle is open.
            drop(self.source);
            temp.persist(&path)
                .map_err(|e| anyhow::anyhow!("E_IO: Cannot replace XMP sidecar: {}", e.error))?;
        } else {
            temp.persist_noclobber(&path).map_err(|e| {
                if e.error.kind() == ErrorKind::AlreadyExists {
                    anyhow::anyhow!("E_CONFLICT: Another application created this XMP sidecar")
                } else {
                    anyhow::anyhow!("E_IO: Cannot create XMP sidecar: {}", e.error)
                }
            })?;
        }
        Ok(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const XML: &str = r#"<rdf:Description xmp:Rating="1"/>"#;
    const UPDATED: &str = r#"<rdf:Description xmp:Rating="2"/>"#;

    fn assert_conflict(target: Target, image: &Path, previous: Option<&str>) {
        let error = target
            .publish(image, previous, UPDATED.as_bytes())
            .unwrap_err();
        assert!(error.to_string().starts_with("E_CONFLICT"), "{error:#}");
        assert!(fs::read_dir(image.parent().unwrap()).unwrap().all(|entry| {
            !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".neb-xmp-")
        }));
    }

    #[test]
    fn new_sidecar_appearing_after_lookup_is_not_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let image = dir.path().join("A.NEF");
        fs::write(&image, b"original").unwrap();
        let target = lookup(&image).unwrap();
        let sidecar = dir.path().join("A.XmP");
        fs::write(&sidecar, XML).unwrap();
        assert_conflict(target, &image, None);
        assert_eq!(fs::read_to_string(sidecar).unwrap(), XML);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn replacement_with_the_same_bytes_is_still_a_different_file() {
        let dir = tempfile::tempdir().unwrap();
        let image = dir.path().join("A.NEF");
        fs::write(&image, b"original").unwrap();
        let path = dir.path().join("A.xmp");
        fs::write(&path, XML).unwrap();
        let target = lookup(&image).unwrap();
        let previous = target.read().unwrap();
        fs::rename(&path, dir.path().join("previous.xml")).unwrap();
        fs::write(&path, XML).unwrap();
        assert_conflict(target, &image, previous.as_deref());
        assert_eq!(fs::read_to_string(path).unwrap(), XML);
    }

    #[cfg(unix)]
    #[test]
    fn in_place_same_length_edit_is_preserved() {
        let dir = tempfile::tempdir().unwrap();
        let image = dir.path().join("A.NEF");
        fs::write(&image, b"original").unwrap();
        let path = dir.path().join("A.xmp");
        fs::write(&path, XML).unwrap();
        let target = lookup(&image).unwrap();
        let previous = target.read().unwrap();
        let external = XML.replace('1', "3");
        fs::write(&path, &external).unwrap();
        assert_conflict(target, &image, previous.as_deref());
        assert_eq!(fs::read_to_string(path).unwrap(), external);
    }
}
