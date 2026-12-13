//! Samples only shortlist candidates. Skipping a photo always requires a
//! complete content match, both during review and when publishing a plan.
use super::{
    dedup_identity, exclude_incomplete_groups, extension_role, join_key,
    publication::{FileVersion, VerifiedDuplicate},
    ImportItem, KnownAsset, Planning, VerifiedSourceReader,
};
use anyhow::{ensure, Result};
use neb_storage::{hash_reader, ScopedDestination, ScopedSource};
use std::collections::{BTreeSet, HashMap, HashSet};

pub(super) mod direct;
mod recheck;
mod targets;
pub(super) type DestinationIndex = HashMap<(u64, String), targets::Group>;

/// Index known remote hashes once. Fixed-size camera files must not turn a
/// review into a scan of the whole remote catalog for every source file.
#[derive(Default)]
pub(super) struct RemoteCatalog<'a> {
    sizes: HashSet<(u64, String)>,
    hashes: HashMap<(u64, String), &'a KnownAsset>,
    paths: HashMap<&'a str, &'a KnownAsset>,
    likely: HashMap<(String, u64, String), &'a KnownAsset>,
}

impl<'a> RemoteCatalog<'a> {
    pub fn new(known: &'a [KnownAsset], progress: &Planning<'_>) -> Result<Self> {
        let mut index = Self::default();
        for asset in known {
            progress.check()?;
            if let Some(sha) = &asset.sha256 {
                index.sizes.insert((asset.size, extension_role(&asset.key)));
                index.paths.entry(&asset.key).or_insert(asset);
                let identity = dedup_identity(&asset.key, sha, false);
                index.hashes.entry((asset.size, identity)).or_insert(asset);
            } else if let Some(day) = asset.captured_at.get(..10) {
                index
                    .likely
                    .entry((asset.filename.to_lowercase(), asset.size, day.to_owned()))
                    .or_insert(asset);
            }
        }
        Ok(index)
    }

    pub fn needs_hash(&self, path: &str, size: u64, preserve_name: bool) -> bool {
        let role = extension_role(path);
        if preserve_name || role == "xmp" {
            self.paths.get(path).is_some_and(|asset| asset.size == size)
        } else {
            self.sizes.contains(&(size, role))
        }
    }

    pub fn exact(
        &self,
        path: &str,
        size: u64,
        preserve_name: bool,
        sha: &str,
    ) -> Option<&KnownAsset> {
        if preserve_name || extension_role(path) == "xmp" {
            self.paths
                .get(path)
                .copied()
                .filter(|asset| asset.size == size && asset.sha256.as_deref() == Some(sha))
        } else {
            self.hashes
                .get(&(size, dedup_identity(path, sha, false)))
                .copied()
        }
    }

    pub fn likely(&self, filename: String, size: u64, day: String) -> Option<&KnownAsset> {
        self.likely.get(&(filename, size, day)).copied()
    }
}

/// Compare unambiguous pairs directly, and hash only matching samples for
/// groups. The indexes prevent quadratic scans of fixed-size camera files.
pub(super) fn confirm_duplicates(
    source: &ScopedSource,
    items: &mut Vec<ImportItem>,
    preserve_names: &HashSet<String>,
    local: Option<(&ScopedSource, &DestinationIndex)>,
    remote_prefix: &str,
    warnings: &mut Vec<String>,
    progress: &Planning<'_>,
) -> Result<()> {
    let mut pairs = Vec::new();
    let mut sampled = Vec::new();
    let mut samples = HashSet::new();
    let mut verify = HashSet::new();
    let mut roles = BTreeSet::new();
    for (index, item) in items.iter().enumerate() {
        progress.check()?;
        if item.quick_fingerprint.is_empty() {
            if let Some(path) = local.and_then(|(_, paths)| direct::candidate(paths, item)) {
                pairs.push((index, path));
            }
            continue;
        }
        sampled.push(index);
        let key = identity(item, &item.quick_fingerprint, preserve_names);
        if !samples.insert(key.clone()) {
            verify.insert(key);
        }
        roles.insert((item.size, extension_role(&item.relative_path)));
    }

    let count = pairs.len() + sampled.len();
    if count > 0 {
        let targets = local.map_or(0, |(_, paths)| {
            roles
                .iter()
                .filter_map(|role| paths.get(role))
                .map(|group| group.paths.len())
                .sum()
        });
        progress.begin_verify(count, pairs.len() + targets)?;
    }
    let mut matches = HashMap::new();
    if let Some((destination, candidates)) = local {
        direct::verify(
            source,
            destination,
            items,
            &pairs,
            warnings,
            progress,
            |item, path, version| {
                matches.insert(
                    identity(item, &item.sha256, preserve_names),
                    (path.to_owned(), version),
                );
            },
        )?;
        let groups = roles
            .into_iter()
            .filter_map(|role| candidates.get(&role).map(|group| (role.0, group)));
        targets::confirm(
            groups,
            destination,
            &samples,
            progress,
            warnings,
            |path, quick, sha, version| {
                for preserve in [false, true] {
                    let sample = dedup_identity(path, quick, preserve);
                    if samples.contains(&sample) {
                        verify.insert(sample);
                        matches
                            .entry(dedup_identity(path, sha, preserve))
                            .or_insert_with(|| (path.to_owned(), version));
                    }
                }
            },
        )?;
    }

    for batch in sampled.chunks(1024) {
        let results = progress.batch(batch, |&index| {
            let item = &items[index];
            let matched = item.sha256.is_empty()
                && verify.contains(&identity(item, &item.quick_fingerprint, preserve_names));
            let result = matched.then(|| planned_source_sha(source, item, progress));
            progress.advance(&item.source_relative_path, None);
            result
        })?;
        for (&index, result) in batch.iter().zip(results) {
            let item = &mut items[index];
            match result {
                Some(Ok(sha)) => item.sha256 = sha,
                Some(Err(error)) => {
                    item.source_identity = None;
                    warnings.push(format!("Skipped {}: {error}", item.source_relative_path));
                }
                None => {}
            }
        }
    }
    if let Some((destination, _)) = local {
        recheck::confirm(
            source,
            destination,
            items,
            preserve_names,
            &matches,
            warnings,
            progress,
        )?;
    }
    items.retain(|item| item.source_identity.is_some());
    if count > 0 {
        progress.end()?;
    }
    progress.check()?;
    exclude_incomplete_groups(items, preserve_names, warnings);
    // Never reserve the name of a skipped or incomplete source. In particular,
    // a likely remote match cannot prove another photo has already been copied.
    let mut confirmed = HashMap::<String, String>::new();
    for item in items {
        progress.check()?;
        if item.status != "pending" || item.sha256.is_empty() {
            continue;
        }
        let key = identity(item, &item.sha256, preserve_names);
        if let Some(existing) = confirmed.get(&key) {
            item.status = "duplicate".into();
            item.duplicate_path = Some(existing.clone());
        } else {
            confirmed.insert(key, join_key(remote_prefix, &item.relative_path));
        }
    }
    Ok(())
}

fn identity(item: &ImportItem, hash: &str, preserve_names: &HashSet<String>) -> String {
    dedup_identity(
        &item.relative_path,
        hash,
        preserve_names.contains(&item.source_relative_path),
    )
}

pub(super) fn verified_source_sha(scope: &ScopedSource, item: &ImportItem) -> Result<String> {
    source_sha(scope, item, hash_reader)
}

pub(super) fn planned_source_sha(
    scope: &ScopedSource,
    item: &ImportItem,
    progress: &Planning<'_>,
) -> Result<String> {
    source_sha(scope, item, |reader| progress.digest(reader))
}

fn source_sha(
    scope: &ScopedSource,
    item: &ImportItem,
    digest: impl FnOnce(&mut VerifiedSourceReader) -> Result<(u64, String)>,
) -> Result<String> {
    let mut reader = VerifiedSourceReader::open(scope, item)?;
    let (size, sha) = digest(&mut reader)?;
    ensure!(
        size == item.size && (item.sha256.is_empty() || item.sha256 == sha),
        "Source content changed after planning; create a fresh plan"
    );
    Ok(sha)
}

/// A preflight sample or an older receipt never proves the current file.
pub(super) fn existing_match(
    source: &ScopedSource,
    destination: &ScopedDestination,
    key: &str,
    item: &ImportItem,
    verified_sha: Option<&str>,
) -> Result<Option<VerifiedDuplicate>> {
    let Ok(mut file) = destination.reader(key) else {
        return Ok(None);
    };
    let before = FileVersion::read(&file)?;
    if before.size != item.size {
        return Ok(None);
    }
    let (size, sha) = hash_reader(&mut file)?;
    ensure!(
        size == item.size,
        "E_CONFLICT: Destination changed during duplicate verification"
    );
    let matches = match verified_sha {
        Some(expected) => sha == expected,
        None => sha == verified_source_sha(source, item)?,
    };
    if !matches {
        return Ok(None);
    }
    before.recheck(&file, destination, key, &sha)?;
    Ok(Some(VerifiedDuplicate {
        sha,
        file,
        version: before,
    }))
}
