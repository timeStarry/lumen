//! An open handle can survive a replacement at the same pathname. Delay the
//! decision to skip until the byte comparisons have finished, then reopen
//! only matching names through the original directory capabilities.
use super::{identity, FileVersion, ImportItem, Planning, VerifiedSourceReader};
use anyhow::Result;
use neb_storage::ScopedSource;
use std::collections::{HashMap, HashSet};

pub(super) fn confirm(
    source: &ScopedSource,
    destination: &ScopedSource,
    items: &mut [ImportItem],
    preserve_names: &HashSet<String>,
    matches: &HashMap<String, (String, FileVersion)>,
    warnings: &mut Vec<String>,
    progress: &Planning<'_>,
) -> Result<()> {
    if matches.is_empty() {
        return Ok(());
    }

    // Flatten all formats into one queue. A library path may match thousands
    // of source files, but needs just one metadata-only reopen, on its first
    // job. Planning::batch returns results in input order even across workers.
    let mut jobs = Vec::new();
    let mut seen = HashSet::new();
    for (index, item) in items.iter().enumerate() {
        progress.check()?;
        if item.status != "pending" || item.source_identity.is_none() || item.sha256.is_empty() {
            continue;
        }
        if let Some((path, version)) = matches.get(&identity(item, &item.sha256, preserve_names)) {
            let path = path.as_str();
            jobs.push((index, path, seen.insert(path).then_some(*version)));
        }
    }

    if jobs.is_empty() {
        return Ok(());
    }
    progress.end()?;
    progress.begin("confirm", Some(jobs.len()))?;
    let mut checked = HashMap::new();
    for batch in jobs.chunks(1024) {
        let results = progress.batch(batch, |&(index, path, version)| {
            let card = VerifiedSourceReader::open(source, &items[index]).map(drop);
            let target = version.map(|v| {
                progress.check()?;
                v.still_named(destination, path)
            });
            progress.advance(&items[index].source_relative_path, None);
            (card, target)
        })?;
        for (&(index, path, _), (card, target)) in batch.iter().zip(results) {
            progress.check()?;
            match target {
                Some(Ok(stable)) => {
                    checked.insert(path, stable);
                }
                Some(Err(error)) => {
                    warnings.push(format!("Cannot verify destination {path}: {error}"));
                }
                None => {}
            }
            let item = &mut items[index];
            if let Err(error) = card {
                item.source_identity = None;
                warnings.push(format!("Skipped {}: {error}", item.source_relative_path));
                continue;
            }
            if let Some(&stable) = checked.get(path) {
                // With no reliable ID, keep the candidate (including a renamed
                // target) for existing_match's full recheck at execution. Never
                // report "nothing to import" on length and timestamp alone.
                item.duplicate_path = Some(path.to_owned());
                if stable && item.source_identity.is_some_and(|id| id.1 != 0) {
                    item.status = "duplicate".into();
                }
            }
        }
    }
    Ok(())
}
