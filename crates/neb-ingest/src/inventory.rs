//! Build the same inventory and naming decisions for local and remote reviews.
use super::{
    capture_group, companion_names, discovery::discover, extension_role, identity, is_pairable,
    is_video_key, organize::UnknownDate, DiscoveredFile, ImportItem, Layout, OrganizeRules,
    Planning,
};
use anyhow::Result;
use neb_storage::ScopedSource;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::Path,
};

pub(super) struct Inventory {
    pub items: Vec<ImportItem>,
    pub prefixes: Vec<Option<u64>>,
    pub preserve_names: HashSet<String>,
    pub dates: HashMap<String, (Option<String>, String)>,
    pub warnings: Vec<String>,
}

impl Inventory {
    pub fn read(
        source: &Path,
        scope: &ScopedSource,
        rules: &OrganizeRules,
        import_day: &str,
        progress: &Planning<'_>,
    ) -> Result<Self> {
        let mut warnings = Vec::new();
        let need_dates = rules.needs_capture_dates();
        let discovery = discover(
            source,
            None,
            rules.include_videos,
            need_dates && rules.unknown_date == UnknownDate::ModifiedTime,
            &mut warnings,
            progress,
        )?;
        let mut files = discovery.files;
        let preserve_names = companion_names(&files, &discovery.unavailable);
        // Snapshot the descriptor we actually probed, including on Windows,
        // rather than opening every photo once for ID and again for EXIF.
        let stage = if need_dates { "dates" } else { "source" };
        let probes = progress.map(stage, &files, |entry| {
            let read_date = need_dates && extension_role(&entry.key) != "xmp";
            let result =
                identity::probe(scope, entry, read_date, preserve_names.contains(&entry.key));
            progress.advance(&entry.key, None);
            result
        })?;
        let mut probes = probes.into_iter();
        files.retain_mut(|entry| match probes.next().expect("one probe per source") {
            Ok((id, header)) => {
                entry.source_identity = Some(id);
                entry.header = header;
                true
            }
            Err(error) => {
                warnings.push(format!("Skipped {}: {error}", entry.key));
                false
            }
        });
        progress.check()?;
        let layout = Layout::new(rules, &files, &preserve_names, &mut warnings);
        let dates = if need_dates {
            resolve_dates(&files, &layout, &mut warnings)
        } else {
            HashMap::new()
        };
        let mut items = Vec::with_capacity(files.len());
        let mut prefixes = Vec::with_capacity(files.len());
        for entry in &files {
            progress.check()?;
            let (relative_path, date_source) = match layout.target(rules, entry, &dates, import_day)
            {
                Ok(target) => target,
                Err(error) => {
                    warnings.push(format!("Skipped {}: {error}", entry.key));
                    continue;
                }
            };
            prefixes.push(entry.header.prefix);
            items.push(ImportItem {
                source: source.join(&entry.key).to_string_lossy().into_owned(),
                relative_path,
                size: entry.size,
                status: "pending".into(),
                sha256: String::new(),
                date_source,
                duplicate_path: None,
                source_relative_path: entry.key.clone(),
                modified_nanos: entry.modified_nanos,
                source_identity: entry.source_identity,
                quick_fingerprint: String::new(),
            });
        }
        Ok(Self {
            items,
            prefixes,
            preserve_names,
            dates,
            warnings,
        })
    }
}

fn resolve_dates(
    files: &[DiscoveredFile],
    layout: &Layout<'_>,
    warnings: &mut Vec<String>,
) -> HashMap<String, (Option<String>, String)> {
    let mut groups: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for entry in files {
        if extension_role(&entry.key) == "xmp"
            || (is_video_key(&entry.key) && !layout.video_anchor(&entry.key))
        {
            continue;
        }
        if let Some(date) = &entry.header.day {
            groups
                .entry(capture_group(&entry.key))
                .or_default()
                .insert(date.clone());
        }
    }
    for (group, dates) in &groups {
        if dates.len() > 1 {
            warnings.push(format!(
                "Conflicting EXIF capture dates for {group}: {}. Images retain their own dates; companions without an unambiguous date remain in unknown-date.",
                dates.iter().cloned().collect::<Vec<_>>().join(", ")
            ));
        }
    }
    files
        .iter()
        .map(|entry| {
            let key = &entry.key;
            let resolved = if let Some(date) = &entry.header.day {
                (Some(date.clone()), "exif".to_string())
            } else if is_pairable(key) {
                match groups.get(&capture_group(key)) {
                    Some(dates) if dates.len() == 1 => {
                        (dates.first().cloned(), "paired_exif".to_string())
                    }
                    _ => (None, "unknown".to_string()),
                }
            } else {
                (None, "unknown".to_string())
            };
            (key.clone(), resolved)
        })
        .collect()
}
