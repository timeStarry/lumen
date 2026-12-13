//! Enumeration is deliberately metadata-only. In particular, Windows already
//! returns size, attributes and dates with directory entries. Per-source
//! descriptor checks are performed together with the optional header probe.
use super::{
    capture_group, extension_role, identity, is_video_path, matching::Candidates, modified_nanos,
    supported, supported_with_options, Planning,
};
use anyhow::{bail, Result};
use chrono::DateTime;
use neb_storage::validate_key;
use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
};

#[cfg(test)]
mod tests;

pub(super) struct DiscoveredFile {
    pub key: String,
    pub source_identity: Option<identity::FileId>,
    pub size: u64,
    pub modified_nanos: u128,
    pub modified_day: Option<String>,
    pub header: super::capture::Header,
}

pub(super) struct DiscoveredFiles {
    pub files: Vec<DiscoveredFile>,
    pub unavailable: Vec<String>,
}

#[derive(Default, PartialEq)]
enum Peers {
    #[default]
    Unknown,
    VideoOnly,
    Photo,
}

/// Destination XMP comparisons always require the exact reviewed key. Track
/// only those stems, even when another loose image requires visiting a large
/// archive. A differently sized photo still counts as a peer of its sidecar.
#[derive(Default)]
pub(super) struct TargetSidecars(HashMap<PathBuf, HashMap<OsString, Peers>>);

impl TargetSidecars {
    pub fn track(&mut self, target: &str) {
        let group = capture_group(target);
        let path = Path::new(&group);
        if let (Some(folder), Some(stem)) = (path.parent(), path.file_name()) {
            self.0
                .entry(folder.to_owned())
                .or_default()
                .entry(stem.to_owned())
                .or_default();
        }
    }

    fn observe(&mut self, parent: &Path, file: &Path, video: bool) {
        let Some(group) = self
            .0
            .get_mut(parent)
            .and_then(|peers| peers.get_mut(file.file_stem()?))
        else {
            return;
        };
        if !video {
            *group = Peers::Photo;
        } else if *group == Peers::Unknown {
            *group = Peers::VideoOnly;
        }
    }

    fn filter(&self, files: &mut Vec<DiscoveredFile>) {
        if self.0.is_empty() {
            return;
        }
        files.retain(|entry| {
            let file = Path::new(&entry.key);
            !is_xmp(file)
                || self
                    .0
                    .get(file.parent().unwrap_or(Path::new("")))
                    .and_then(|peers| peers.get(file.file_stem()?))
                    != Some(&Peers::VideoOnly)
        });
    }
}

fn is_xmp(file: &Path) -> bool {
    file.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("xmp"))
}

fn is_reparse_point(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        let _ = metadata;
        false
    }
}

pub(super) fn discover(
    root: &Path,
    mut target: Option<&mut Candidates>,
    include_videos: bool,
    need_modified_day: bool,
    warnings: &mut Vec<String>,
    progress: &Planning<'_>,
) -> Result<DiscoveredFiles> {
    let source = target.is_none();
    progress.begin(if source { "source" } else { "destination" }, None)?;
    let mut pending = vec![(PathBuf::new(), 0usize)];
    let mut files = Vec::new();
    let mut unavailable = Vec::new();
    let mut skipped_video_groups = HashSet::new();
    let mut kept_photo_groups = HashSet::new();
    let mut seen = 0;
    while let Some((relative, depth)) = pending.pop() {
        progress.check()?;
        if depth > 64 {
            warnings.push(format!(
                "Folder depth limit reached: {}",
                relative.display()
            ));
            continue;
        }
        let folder = root.join(&relative);
        // Entries can be stale between enumeration and descent, particularly
        // on a removable drive. Recheck the directory before following it.
        if depth > 0
            && !fs::symlink_metadata(&folder)
                .is_ok_and(|m| m.is_dir() && !m.is_symlink() && !is_reparse_point(&m))
        {
            warnings.push(format!(
                "Skipped {}: Folder changed or is a link",
                relative.display()
            ));
            continue;
        }
        let entries = match fs::read_dir(folder) {
            Ok(entries) => entries,
            Err(error) => {
                warnings.push(format!("Cannot scan {}: {error}", relative.display()));
                continue;
            }
        };
        for entry in entries {
            progress.check()?;
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    warnings.push(error.to_string());
                    continue;
                }
            };
            let raw_name = entry.file_name();
            let name = raw_name.to_string_lossy();
            if name.starts_with('.') {
                continue;
            }
            // On Windows a directory entry already has its metadata. Keep the
            // common nonmatching archive entry free of full-path allocations.
            let leaf = Path::new(&raw_name);
            let make_key = || relative.join(leaf).to_string_lossy().replace('\\', "/");
            if let Err(error) = validate_key(&name, false) {
                let key = make_key();
                warnings.push(format!("Skipped {key}: {error}"));
                if source && supported_with_options(leaf, include_videos) {
                    unavailable.push(key);
                }
                continue;
            }
            let media = supported(leaf);
            // Unix can often identify plain files from d_type alone. Never
            // take this shortcut for directories, links or unknown types.
            if cfg!(unix) && !source && !media && entry.file_type().is_ok_and(|ty| ty.is_file()) {
                continue;
            }
            let metadata = match entry.metadata() {
                Ok(metadata) => metadata,
                Err(error) => {
                    let key = make_key();
                    warnings.push(format!("Skipped {key}: {error}"));
                    if source && supported_with_options(leaf, include_videos) {
                        unavailable.push(key);
                    }
                    continue;
                }
            };
            if metadata.file_type().is_symlink() || is_reparse_point(&metadata) {
                let key = make_key();
                warnings.push(format!(
                    "Skipped {key}: Links and reparse points are not followed"
                ));
                if source && supported_with_options(leaf, include_videos) {
                    unavailable.push(key);
                }
                continue;
            }
            if metadata.is_dir() {
                if target
                    .as_ref()
                    .is_none_or(|index| index.visit_folder(&make_key()))
                {
                    pending.push((relative.join(leaf), depth + 1));
                }
                continue;
            }
            if !metadata.is_file() || !media {
                continue;
            }
            if !include_videos {
                let video = is_video_path(leaf);
                if let Some(index) = target.as_deref_mut() {
                    if !is_xmp(leaf) {
                        index.sidecars.observe(&relative, leaf, video);
                    }
                } else if video {
                    skipped_video_groups.insert(capture_group(&make_key()));
                }
                if video {
                    continue;
                }
            }
            seen += 1;
            if seen > 1_000_000 {
                bail!("Import file limit exceeded");
            }
            let size = metadata.len();
            progress.advance(&name, source.then_some(size));
            if target.as_ref().is_some_and(|index| !index.has_size(size)) {
                continue;
            }
            let key = make_key();
            if source && !include_videos && !is_xmp(leaf) {
                kept_photo_groups.insert(capture_group(&key));
            }
            if let Some(index) = target.as_deref_mut() {
                if !index.consider(&key, size) {
                    continue;
                }
            }
            let stamp = if source {
                match modified_nanos(&metadata) {
                    Ok(value) => value,
                    Err(error) => {
                        warnings.push(format!("Skipped {key}: {error}"));
                        unavailable.push(key);
                        continue;
                    }
                }
            } else {
                0
            };
            let modified_day = if need_modified_day {
                metadata.modified().ok().map(|mtime| {
                    let local: DateTime<chrono::Local> = mtime.into();
                    local.format("%Y-%m-%d").to_string()
                })
            } else {
                None
            };
            files.push(DiscoveredFile {
                key,
                size,
                source_identity: identity::listed(&metadata),
                modified_nanos: stamp,
                modified_day,
                header: super::capture::Header::default(),
            });
        }
    }
    if let Some(index) = target {
        index.sidecars.filter(&mut files);
    } else if !skipped_video_groups.is_empty() {
        files.retain(|f| {
            if extension_role(&f.key) != "xmp" {
                return true;
            }
            let group = capture_group(&f.key);
            !skipped_video_groups.contains(&group) || kept_photo_groups.contains(&group)
        });
    }
    files.sort_unstable_by(|a, b| a.key.cmp(&b.key));
    progress.end()?;
    Ok(DiscoveredFiles { files, unavailable })
}
