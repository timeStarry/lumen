//! Size alone cannot identify possible duplicates. Consult the same role and
//! XMP path policy used by final SHA-256 comparison before touching photo data.
use super::{
    dedup::{confirm_duplicates, direct, planned_source_sha, DestinationIndex, RemoteCatalog},
    dedup_identity,
    discovery::{discover, TargetSidecars},
    extension_role, join_key, modified_nanos, ImportItem, Inventory, KnownAsset, Planning,
    VerifiedSourceReader,
};
use anyhow::{ensure, Result};
use neb_storage::{quick_fingerprint_reader, ScopedSource};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

// Distinct prefix hashes prove that equal-length files differ. Equal hashes
// never prove equality. When a header is missing or a target exists, compare
// the whole group using the established fingerprint and SHA-256 checks.
enum CandidatesForKey {
    Single(Option<u64>),
    Prefixes(HashMap<u64, bool>),
    Compare,
}

impl CandidatesForKey {
    fn add(&mut self, prefix: Option<u64>) {
        if let Self::Single(Some(first)) = self {
            *self = Self::Prefixes(HashMap::from([(*first, false)]));
        }
        if let (Self::Prefixes(seen), Some(value)) = (&mut *self, prefix) {
            seen.entry(value)
                .and_modify(|repeated| *repeated = true)
                .or_insert(false);
        } else {
            *self = Self::Compare;
        }
    }

    fn needs_sample(&self, prefix: Option<u64>) -> bool {
        match self {
            Self::Single(_) => false,
            Self::Prefixes(seen) => prefix.and_then(|p| seen.get(&p)).copied().unwrap_or(true),
            Self::Compare => true,
        }
    }
}

pub(super) struct Candidates {
    sizes: HashSet<u64>,
    matches: HashMap<(u64, String), CandidatesForKey>,
    // Only exact-path groups can safely rule out unrelated directories.
    folders: Option<HashSet<String>>,
    pub(super) sidecars: TargetSidecars,
}

impl Candidates {
    fn new(inventory: &Inventory, progress: &Planning<'_>, exclude_videos: bool) -> Result<Self> {
        let mut sizes = HashSet::new();
        let mut matches = HashMap::new();
        let mut folders = Some(HashSet::new());
        let mut sidecars = TargetSidecars::default();
        for (item, &prefix) in inventory.items.iter().zip(&inventory.prefixes) {
            progress.check()?;
            let preserve = inventory
                .preserve_names
                .contains(&item.source_relative_path);
            let target = &item.relative_path;
            sizes.insert(item.size);
            matches
                .entry((item.size, dedup_identity(target, "", preserve)))
                .and_modify(|group: &mut CandidatesForKey| group.add(prefix))
                .or_insert(CandidatesForKey::Single(prefix));
            let xmp = extension_role(target) == "xmp";
            if exclude_videos && xmp {
                sidecars.track(target);
            }
            if !preserve && !xmp {
                folders = None;
            } else if let Some(set) = folders.as_mut() {
                let mut path = target.as_str();
                while let Some((parent, _)) = path.rsplit_once('/') {
                    if !set.insert(parent.to_owned()) {
                        break;
                    }
                    path = parent;
                }
            }
        }
        Ok(Self {
            sizes,
            matches,
            folders,
            sidecars,
        })
    }

    pub fn visit_folder(&self, path: &str) -> bool {
        self.folders
            .as_ref()
            .is_none_or(|folders| folders.contains(path))
    }

    pub fn has_size(&self, size: u64) -> bool {
        self.sizes.contains(&size)
    }

    pub fn consider(&mut self, path: &str, size: u64) -> bool {
        let mut matched = false;
        // Both strict and loose sources can refer to the same destination.
        for preserve in [false, true] {
            if let Some(group) = self
                .matches
                .get_mut(&(size, dedup_identity(path, "", preserve)))
            {
                *group = CandidatesForKey::Compare;
                matched = true;
            }
        }
        matched
    }

    fn needs_sample(&self, item: &ImportItem, preserve: bool, prefix: Option<u64>) -> bool {
        self.matches[&(item.size, dedup_identity(&item.relative_path, "", preserve))]
            .needs_sample(prefix)
    }
}

impl Inventory {
    pub fn compare_local(
        &mut self,
        source: &ScopedSource,
        destination: &Path,
        include_videos: bool,
        progress: &Planning<'_>,
    ) -> Result<()> {
        progress.check()?;
        let scan_destination = !self.items.is_empty() && destination.is_dir();
        let mut index = Candidates::new(self, progress, scan_destination && !include_videos)?;
        let mut paths = DestinationIndex::new();
        if scan_destination {
            let candidates = discover(
                destination,
                Some(&mut index),
                include_videos,
                false,
                &mut self.warnings,
                progress,
            )?;
            for entry in candidates.files {
                progress.check()?;
                paths
                    .entry((entry.size, extension_role(&entry.key)))
                    .or_default()
                    .paths
                    .push(entry.key);
            }
            for (item, prefix) in self.items.iter().zip(&self.prefixes) {
                progress.check()?;
                if let Some(group) =
                    paths.get_mut(&(item.size, extension_role(&item.relative_path)))
                {
                    group.add_source(*prefix);
                }
            }
        }
        let destination = if paths.is_empty() {
            None
        } else {
            Some(ScopedSource::open(destination)?)
        };
        self.sample_sources(source, index, Some(&paths), |_, _| false, progress)?;
        confirm_duplicates(
            source,
            &mut self.items,
            &self.preserve_names,
            destination.as_ref().map(|scope| (scope, &paths)),
            "",
            &mut self.warnings,
            progress,
        )
    }

    pub fn compare_remote(
        &mut self,
        source: &ScopedSource,
        known: &[KnownAsset],
        prefix: &str,
        progress: &Planning<'_>,
    ) -> Result<HashSet<String>> {
        let index = Candidates::new(self, progress, false)?;
        let catalog = RemoteCatalog::new(known, progress)?;
        self.sample_sources(
            source,
            index,
            None,
            |item, preserve| {
                catalog.needs_hash(&join_key(prefix, &item.relative_path), item.size, preserve)
            },
            progress,
        )?;
        let mut catalog_matches = HashSet::new();
        for item in &mut self.items {
            progress.check()?;
            let key = &item.source_relative_path;
            if !item.sha256.is_empty() {
                let target = join_key(prefix, &item.relative_path);
                if let Some(asset) = catalog.exact(
                    &target,
                    item.size,
                    self.preserve_names.contains(key),
                    &item.sha256,
                ) {
                    item.status = "duplicate".into();
                    catalog_matches.insert(key.clone());
                    item.duplicate_path = Some(asset.key.clone());
                    continue;
                }
            }
            if let Some((Some(day), _)) = self.dates.get(key) {
                let filename = key.rsplit('/').next().unwrap_or_default().to_lowercase();
                if let Some(asset) = catalog.likely(filename, item.size, day.clone()) {
                    item.status = "likely_duplicate".into();
                    item.duplicate_path = Some(asset.key.clone());
                }
            }
        }
        confirm_duplicates(
            source,
            &mut self.items,
            &self.preserve_names,
            None,
            prefix,
            &mut self.warnings,
            progress,
        )?;
        Ok(catalog_matches)
    }

    fn sample_sources(
        &mut self,
        source: &ScopedSource,
        index: Candidates,
        local: Option<&DestinationIndex>,
        needs_hash: impl Fn(&ImportItem, bool) -> bool,
        progress: &Planning<'_>,
    ) -> Result<()> {
        let mut jobs = Vec::new();
        for (idx, item) in self.items.iter().enumerate() {
            progress.check()?;
            let preserve = self.preserve_names.contains(&item.source_relative_path);
            let full = needs_hash(item, preserve);
            if full || index.needs_sample(item, preserve, self.prefixes[idx]) {
                if local.is_some_and(|paths| direct::candidate(paths, item).is_some()) {
                    continue;
                }
                jobs.push((idx, full));
            }
        }
        drop(index);
        self.prefixes.clear();
        let results = progress.map("compare", &jobs, |&(idx, full)| {
            let item = &self.items[idx];
            let result = if full {
                // A known remote digest already requires every source byte.
                // A separate first/last sample cannot narrow this comparison.
                planned_source_sha(source, item, progress)
            } else {
                sample(source, item)
            };
            progress.advance(&item.source_relative_path, None);
            result
        })?;
        for ((idx, full), result) in jobs.into_iter().zip(results) {
            let item = &mut self.items[idx];
            match result {
                Ok(hash) if full => item.sha256 = hash,
                Ok(hash) => item.quick_fingerprint = hash,
                Err(error) => {
                    self.warnings
                        .push(format!("Skipped {}: {error}", item.source_relative_path));
                    item.source_identity = None;
                }
            }
        }
        self.items.retain(|item| item.source_identity.is_some());
        progress.check()
    }
}

fn sample(source: &ScopedSource, item: &ImportItem) -> Result<String> {
    let mut reader = VerifiedSourceReader::open(source, item)?;
    let quick = quick_fingerprint_reader(&mut reader.file, item.size)?;
    let after = reader.file.metadata()?;
    ensure!(
        after.len() == item.size && modified_nanos(&after)? == item.modified_nanos,
        "Source changed during planning"
    );
    Ok(quick)
}
