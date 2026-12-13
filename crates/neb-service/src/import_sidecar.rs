//! Initial marks must describe the XMP that was uploaded, even when the card
//! is changed or removed between publication and final catalog registration.
use anyhow::{ensure, Context, Result};
use neb_core::xmp::{parse_xmp_bytes, SidecarData, MAX_XMP_BYTES};
use neb_ingest::ItemResult;
use neb_storage::ScopedSource;
use sha2::{Digest, Sha256};
use std::{collections::HashMap, io::Read, path::Path};

/// The directory and stem stay case-sensitive. Only the XMP suffix may vary.
fn stem(key: &str) -> &str {
    key.rsplit_once('.').map_or(key, |(base, _)| base)
}

/// Keep the exact remote key. None means that e.g. both .xmp and .XmP exist,
/// so neither a first-match GET nor the last page of a listing can pick one.
#[derive(Default)]
pub(super) struct SidecarIndex {
    by_stem: HashMap<String, Option<String>>,
}

impl SidecarIndex {
    pub(super) fn insert(&mut self, key: String) {
        self.by_stem
            .entry(stem(&key).to_owned())
            .and_modify(|seen| {
                if seen.as_ref() != Some(&key) {
                    *seen = None;
                }
            })
            .or_insert(Some(key));
    }

    pub(super) fn is_empty(&self) -> bool {
        self.by_stem.is_empty()
    }

    pub(super) fn clear(&mut self) {
        self.by_stem.clear();
    }

    pub(super) fn resolve(&self, source_key: &str) -> Result<Option<&str>> {
        let Some(candidates) = neb_core::xmp::sidecar_candidates_for_key(source_key) else {
            return Ok(None);
        };
        for candidate in candidates {
            if let Some(entry) = self.by_stem.get(stem(&candidate)) {
                return entry.as_deref().map(Some).context(
                    "E_CONFLICT: 找到多个仅扩展名大小写不同的 XMP，请确认保留哪份伴随文件后重试。",
                );
            }
        }
        Ok(None)
    }
}

pub(super) fn read_published(
    source: &ScopedSource,
    root: &Path,
    item: &ItemResult,
    remote: impl FnOnce() -> Result<Option<Vec<u8>>>,
) -> Result<SidecarData> {
    ensure!(
        item.size <= MAX_XMP_BYTES,
        "E_LIMIT: XMP exceeds the size limit"
    );
    let digest = item
        .sha256
        .as_deref()
        .context("E_CHECKSUM: XMP receipt has no SHA-256")?;
    let matches = |bytes: &[u8]| {
        bytes.len() as u64 == item.size && hex::encode(Sha256::digest(bytes)) == digest
    };
    let local = || -> Option<Vec<u8>> {
        let relative = Path::new(&item.source)
            .strip_prefix(root)
            .ok()?
            .to_str()?
            .replace('\\', "/");
        let file = source.open_file(&relative).ok()?;
        let mut bytes = Vec::new();
        file.take(item.size + 1).read_to_end(&mut bytes).ok()?;
        matches(&bytes).then_some(bytes)
    };
    let bytes = match local() {
        Some(bytes) => bytes,
        None => {
            let bytes = remote()?.context("E_NOT_FOUND: Published XMP is unavailable")?;
            ensure!(matches(&bytes), "E_CHECKSUM: The published XMP has changed");
            bytes
        }
    };
    parse_xmp_bytes(&bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn match_only_the_exact_parent_and_stem_and_reject_ambiguous_extensions() {
        let mut index = SidecarIndex::default();
        for key in [
            "A/Pic.XmP",
            "A/Pic.XmP",
            "a/Pic.xmp",
            "A/pic.XMP",
            "A/Alt.NEF.XmP",
        ] {
            index.insert(key.to_owned());
        }
        assert_eq!(index.resolve("A/Pic.NEF").unwrap(), Some("A/Pic.XmP"));
        assert_eq!(index.resolve("a/Pic.jpg").unwrap(), Some("a/Pic.xmp"));
        assert_eq!(index.resolve("A/pic.NEF").unwrap(), Some("A/pic.XMP"));
        assert_eq!(index.resolve("A/Alt.NEF").unwrap(), Some("A/Alt.NEF.XmP"));
        assert_eq!(index.resolve("a/pic.NEF").unwrap(), None);
        index.insert("A/Pic.xmp".into());
        index.insert("A/Pic.NEF.xmp".into());
        assert!(index
            .resolve("A/Pic.NEF")
            .unwrap_err()
            .to_string()
            .starts_with("E_CONFLICT"));
        assert_eq!(index.resolve("A/pic.NEF").unwrap(), Some("A/pic.XMP"));
    }

    #[test]
    fn changed_card_never_supplies_marks_for_a_different_publication() {
        let card = tempfile::tempdir().unwrap();
        let source = ScopedSource::open(card.path()).unwrap();
        let path = card.path().join("A.Xmp");
        let xmp = |rating| {
            neb_core::xmp::prepare_sidecar_bytes(None, rating, "none", None, None, None)
                .unwrap()
                .unwrap()
        };
        let first = xmp(3);
        let second = xmp(1);
        let mut item = ItemResult {
            source: path.to_str().unwrap().into(),
            destination: "album/A.Xmp".into(),
            status: "copied".into(),
            size: first.len() as u64,
            sha256: Some(hex::encode(Sha256::digest(&first))),
            error: None,
        };
        std::fs::write(&path, &first).unwrap();
        let local = read_published(&source, card.path(), &item, || panic!("unneeded GET")).unwrap();
        assert_eq!(local.rating, Some(3));
        std::fs::write(&path, &second).unwrap();
        let published = read_published(&source, card.path(), &item, || Ok(Some(first))).unwrap();
        assert_eq!(published.rating, Some(3));
        let error = read_published(&source, card.path(), &item, || Ok(Some(second))).unwrap_err();
        assert!(error.to_string().starts_with("E_CHECKSUM"));
        item.size = MAX_XMP_BYTES + 1;
        assert!(read_published(&source, card.path(), &item, || panic!("oversized GET")).is_err());
        assert_ne!(stem("A/image.xmp"), stem("a/image.xmp"));
        assert_ne!(stem("A/Image.xmp"), stem("A/image.xmp"));
        assert_eq!(stem("A/image.XmP"), stem("A/image.xmp"));
    }
}
