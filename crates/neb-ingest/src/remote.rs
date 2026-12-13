use super::{
    extension_role, join_key, upload_remote_item, verified_source_sha, ImportItem, ItemResult,
    VerifiedSourceReader,
};
use anyhow::{ensure, Context, Result};
use neb_storage::{hash_reader, RemoteWriter, ScopedSource};
use std::collections::{HashMap, HashSet};

const MAX_REMOTE_XMP_BYTES: u64 = 2 * 1024 * 1024;

pub(super) struct RemoteTarget<'a> {
    pub source: &'a ScopedSource,
    pub writer: &'a RemoteWriter,
    pub prefix: &'a str,
    pub catalog_matches: &'a HashSet<String>,
    pub include_likely: bool,
}

impl RemoteTarget<'_> {
    fn skip_likely(&self, item: &ImportItem) -> bool {
        item.status == "likely_duplicate" && !self.include_likely
    }

    /// Reject occupied sidecar targets before publishing a single member.
    /// Conditional publication is still required in case the remote changes
    /// between HEAD and MOVE/PUT.
    pub fn preflight(
        &self,
        members: &[&ImportItem],
        deduplicate: bool,
    ) -> Result<HashMap<String, String>> {
        let mut sidecars = HashMap::new();
        // A stale catalog match must block the whole group before an XMP is sent.
        for item in members {
            if self.catalog_matches.contains(&item.source_relative_path) {
                self.check_match(item)?;
            }
        }
        let mut pending = members
            .iter()
            .filter(|item| {
                !self.catalog_matches.contains(&item.source_relative_path)
                    && !self.skip_likely(item)
            })
            .peekable();
        ensure!(
            pending.peek().is_none() || !members.iter().any(|item| self.skip_likely(item)),
            "Cannot attach XMP companions to an unverified remote match. Review the group and include likely duplicates or choose a new destination"
        );
        for item in pending {
            let key = join_key(self.prefix, &item.relative_path);
            if !self.writer.exists(&key)? {
                continue;
            }
            // The catalog stores photo digests, not standalone XMP entries.
            // On a retry, bounded reads of identical existing sidecars allow
            // backup repair without downloading or replacing originals.
            ensure!(
                deduplicate && extension_role(&key) == "xmp" && item.size <= MAX_REMOTE_XMP_BYTES,
                "Filename conflict at {key} blocks the entire XMP companion group before publication"
            );
            let sidecar = self
                .writer
                .read_sidecar(&key, MAX_REMOTE_XMP_BYTES)?
                .context("Remote XMP disappeared during preflight; review a fresh plan")?;
            let (size, sha) = hash_reader(&mut sidecar.bytes.as_slice())?;
            ensure!(
                size == item.size && sha == verified_source_sha(self.source, item)?,
                "XMP conflict at {key} blocks the entire companion group before publication"
            );
            sidecars.insert(item.source_relative_path.clone(), sha);
        }
        Ok(sidecars)
    }

    fn check_match(&self, item: &ImportItem) -> Result<()> {
        let key = item
            .duplicate_path
            .as_deref()
            .context("Missing reviewed duplicate path")?;
        self.writer.check_catalog_size(key, item.size)
    }

    /// A same-batch plan match only becomes a duplicate after a selected
    /// member was published. If the first copy failed or was deselected, this
    /// member is responsible for uploading its bytes.
    pub fn execute(
        &self,
        item: &ImportItem,
        preserve_name: bool,
        published: Option<&str>,
        sidecar_sha: Option<&str>,
    ) -> Result<ItemResult> {
        if let Some(sha) = sidecar_sha {
            ensure!(
                sha == verified_source_sha(self.source, item)?,
                "Source XMP changed after preflight; review a fresh plan"
            );
            return Ok(ItemResult {
                source: item.source.clone(),
                destination: join_key(self.prefix, &item.relative_path),
                status: "duplicate".into(),
                size: item.size,
                sha256: Some(sha.to_owned()),
                error: None,
            });
        }
        let skip_likely = self.skip_likely(item);
        let matched = self.catalog_matches.contains(&item.source_relative_path);
        if matched && !preserve_name {
            // Companion groups were checked together at the publication boundary.
            self.check_match(item)?;
        }
        let destination = if matched || skip_likely {
            Some(
                item.duplicate_path
                    .as_deref()
                    .context("Missing reviewed duplicate path")?,
            )
        } else {
            published
        };
        if let Some(destination) = destination {
            let sha256 = if skip_likely {
                VerifiedSourceReader::open(self.source, item)?;
                None
            } else {
                ensure!(!item.sha256.is_empty(), "Missing reviewed content hash");
                Some(verified_source_sha(self.source, item)?)
            };
            return Ok(ItemResult {
                source: item.source.clone(),
                destination: destination.to_owned(),
                status: if skip_likely {
                    "likely_duplicate"
                } else {
                    "duplicate"
                }
                .into(),
                size: item.size,
                sha256,
                error: None,
            });
        }
        upload_remote_item(self.source, self.writer, self.prefix, item, preserve_name)
    }
}
