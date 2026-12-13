//! Restore a remote grid from rendered previews only. Never enter the normal
//! render path: even an offline/pinned original is outside this request's scope.

use super::{etag_header_matches, CommandError, PreviewProtocolResponse, Service};
use anyhow::{bail, ensure, Context, Result};
use neb_core::{Asset, PreviewTier};
use std::sync::Arc;

/// Normalize only standard and verbatim UNC syntax. No filesystem calls:
/// either the catalog proves the binding, or the thumbnail is unavailable.
pub(super) fn share_path(path: &str) -> Option<String> {
    if !path.starts_with(r"\\") && !path.starts_with("//") {
        return None;
    }
    let normalized = path.replace('\\', "/");
    let mut path = normalized.strip_prefix("//")?;
    if let Some(verbatim) = path.strip_prefix("?/") {
        let (prefix, rest) = verbatim.split_once('/')?;
        if !prefix.eq_ignore_ascii_case("UNC") {
            return None;
        }
        path = rest;
    }
    let path = path.trim_end_matches('/');
    if !path.contains('/')
        || path.contains([':', '?'])
        || path.split('/').any(|part| matches!(part, "" | "." | ".."))
    {
        return None;
    }
    Some(path.to_owned())
}

impl Service {
    fn indexed_share_fingerprint(&self, asset: &Asset) -> Result<String> {
        let path = share_path(&asset.path).context("E_CACHE_MISS: Not a network thumbnail")?;
        let library = self.core.library(&asset.library_id)?;
        let root = share_path(&library.root).context("E_CACHE_MISS: No indexed share")?;
        let relative = path
            .strip_prefix(root.as_str())
            .and_then(|rest| rest.strip_prefix('/'))
            .context("E_CACHE_MISS: Thumbnail outside indexed share")?;
        let prefix = library.source_prefix.trim_matches('/');
        let key = if prefix.is_empty() {
            relative.to_owned()
        } else {
            format!("{prefix}/{relative}")
        };
        ensure!(
            asset.key.as_deref() == Some(key.as_str()),
            "E_CACHE_MISS: Unverified share key"
        );
        self.core.indexed_preview_fingerprint(asset)
    }

    /// The restricted interface deliberately has no RAW, crop, SR or original-file options.
    pub fn cached_remote_preview_response(
        &self,
        id: &str,
        tier: PreviewTier,
        if_none_match: Option<&str>,
    ) -> Result<PreviewProtocolResponse, CommandError> {
        self.cached_remote_grid(id, tier, if_none_match)
            .map_err(CommandError::from)
    }

    fn cached_remote_grid(
        &self,
        id: &str,
        tier: PreviewTier,
        if_none_match: Option<&str>,
    ) -> Result<PreviewProtocolResponse> {
        ensure!(tier.is_grid(), "E_INVALID: Expected a grid preview tier");
        let asset = self.core.asset(id)?;
        // Never call preview_key's live local branch, including during a
        // higher-tier fallback. Only a fully bound UNC catalog row may opt in.
        let indexed = if asset.source_key.is_none() {
            Some(self.indexed_share_fingerprint(&asset)?)
        } else {
            None
        };
        let key_for = |source| match &indexed {
            Some(fp) => Ok(Self::format_local_preview_key(&asset, fp, source, false)),
            None => self.preview_key(&asset, source, false),
        };
        let key = key_for(tier)?;
        let etag = Self::etag_for_key(&key);
        let tiers = std::iter::once(tier).chain(tier.higher_standard_tiers().iter().rev().copied());
        for source in tiers {
            let source_key = if source == tier {
                &key
            } else {
                &key_for(source)?
            };
            let Some(image) = self.restored_preview(source_key)? else {
                continue;
            };
            // A matching validator alone cannot establish that a cache-only
            // representation exists. A cold wildcard request must still miss.
            if etag_header_matches(if_none_match, &etag) {
                return Ok(PreviewProtocolResponse::NotModified { etag });
            }
            let image = if source == tier {
                image
            } else {
                // A previously rendered standard JPEG is the only decode input.
                // Do not publish a new disk entry from this read-only operation.
                let Ok(smaller) = neb_core::downsample_preview(&image, tier) else {
                    continue;
                };
                Arc::new(smaller)
            };
            return Ok(PreviewProtocolResponse::Image { etag, image });
        }
        bail!("E_CACHE_MISS: No rendered remote thumbnail is available")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::{params, Connection};
    use std::fs;

    #[test]
    fn unc_aliases_preserve_components_and_reject_other_devices() {
        assert_eq!(
            share_path(r"\\?\UNC\server\photos\2026\a.jpg"),
            share_path("//server/photos/2026/a.jpg")
        );
        for path in [
            r"C:\photos\a.jpg",
            r"\\?\C:\photos\a.jpg",
            r"\\.\photos\a.jpg",
            r"\\?\Volume{not-unc}\a.jpg",
            r"\\server\photos\..\private\a.jpg",
            r"\\server",
            "/local/a.jpg",
        ] {
            assert_eq!(share_path(path), None, "{path}");
        }
    }

    #[test]
    fn unc_grid_restores_only_the_bound_render_and_never_uses_a_local_or_stale_key() {
        let data = tempfile::tempdir().unwrap();
        let photos = tempfile::tempdir().unwrap();
        let source = photos.path().join("photo.ppm");
        fs::write(&source, b"P6\n2 1\n255\n\xff\x00\x00\x00\xff\x00").unwrap();
        let service = Service::open(data.path()).unwrap();
        let asset = service.core.open_file(&source).unwrap();
        let id = asset.id.as_str();
        let tier = PreviewTier::T512;
        let fp = service.core.preview_fingerprint(id, false).unwrap();
        assert_eq!(
            service.core.indexed_preview_fingerprint(&asset).unwrap(),
            fp
        );
        let image = service.core.preview_image(id, tier, false).unwrap();
        let old_key = Service::format_local_preview_key(&asset, &fp, tier, false);
        service.previews.put(old_key.clone(), image.clone());
        let miss = || {
            let result = service.cached_remote_preview_response(id, tier, Some("*"));
            assert_eq!(result.err().expect("expected miss").code, "E_CACHE_MISS");
        };
        miss(); // Ordinary disk file, even with a warm preview.
        fs::remove_file(&source).unwrap();

        // Synthetic catalog rows only. Never mount, stat, open or enumerate a share.
        let db = Connection::open(data.path().join("catalog/catalog.sqlite3")).unwrap();
        let bind = |root: &str, path: &str, key: &str| {
            db.execute(
                "UPDATE libraries SET root=?1,source_prefix='album' WHERE id=?2",
                params![root, asset.library_id],
            )
            .unwrap();
            db.execute(
                "UPDATE assets SET path=?1,key=?2 WHERE id=?3",
                params![path, key, id],
            )
            .unwrap();
        };
        let root = r"\\mock.invalid\photos\album";
        let path = r"\\?\UNC\mock.invalid\photos\album\photo.ppm";
        let key = "album/photo.ppm";
        bind(root, path, key);
        miss(); // Old entries without a share identity must not cross over.
        let indexed = service.core.asset(id).unwrap();
        let bound = Service::format_local_preview_key(&indexed, &fp, tier, false);
        assert_ne!(bound, old_key);
        assert!(!bound.contains("mock.invalid"));
        service
            .cache
            .preview_put(&bound, &image.to_envelope())
            .unwrap();
        let restored = service
            .cached_remote_preview_response(id, tier, None)
            .unwrap();
        let PreviewProtocolResponse::Image { image: hit, etag } = restored else {
            panic!("expected a disk hit");
        };
        assert_eq!(hit.jpeg, image.jpeg);
        assert_eq!(etag, Service::etag_for_key(&bound));
        assert!(matches!(
            service
                .cached_remote_preview_response(id, tier, Some(&etag))
                .unwrap(),
            PreviewProtocolResponse::NotModified { .. }
        ));
        bind(root, path, "album/another.ppm");
        miss();
        bind(r"\\mock.invalid\photos\alb", path, key);
        miss();
        bind(r"\\other.invalid\photos\album", path, key);
        miss();
        bind(
            r"\\mock.invalid\other\album",
            r"\\mock.invalid\other\album\photo.ppm",
            key,
        );
        miss(); // Relocation preserved the id, size, timestamp and relative key.
        bind(root, path, key);
        db.execute("UPDATE assets SET modified_stamp='' WHERE id=?1", [id])
            .unwrap();
        miss();
    }
}
