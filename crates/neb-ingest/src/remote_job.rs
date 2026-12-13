//! Remote work is concurrent across groups and sequential inside one group.
//! No source hashing or network/file transfer runs under the result lock.
use super::{
    capture_group, conflicting_companion_groups, dedup_identity, join_key, remote::RemoteTarget,
    BackupGroup, ExecuteOptions, ImportItem, ImportPlan, ImportResult, ItemResult,
    JournalCheckpoint, TransferProgress, REMOTE_UPLOAD_CONCURRENCY,
};
use neb_storage::ScopedDestination;
use std::{
    collections::{HashMap, HashSet},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Mutex,
    },
};

pub(super) struct RemoteBatch<'a> {
    pub target: RemoteTarget<'a>,
    pub plan: &'a ImportPlan,
    pub preserve_names: &'a HashSet<String>,
    pub backup: Option<&'a ScopedDestination>,
    pub options: &'a ExecuteOptions<'a>,
}

struct JobState {
    result: ImportResult,
    // A slot stores an index into the journal's completion-order receipts.
    // This avoids duplicating all paths, hashes and errors for large imports.
    slots: Vec<Option<usize>>,
    progress: TransferProgress,
    journal: JournalCheckpoint,
    cancelled: bool,
}

impl JobState {
    fn should_stop(&mut self, options: &ExecuteOptions<'_>) -> bool {
        self.cancelled |= options
            .cancel
            .is_some_and(|flag| flag.load(Ordering::Acquire));
        self.cancelled || self.result.journal_error.is_some()
    }

    fn record(&mut self, index: usize, receipt: ItemResult) {
        match receipt.status.as_str() {
            "copied" => self.result.copied += 1,
            "failed" => self.result.failed += 1,
            _ => self.result.duplicates += 1,
        }
        self.progress.record(&receipt);
        self.slots[index] = Some(self.result.items.len());
        self.result.items.push(receipt);
        self.journal.record_item(&mut self.result);
    }

    fn finish(mut self, options: &ExecuteOptions<'_>) -> ImportResult {
        let mut completed: Vec<_> = self.result.items.into_iter().map(Some).collect();
        self.result.items = self
            .slots
            .into_iter()
            .flatten()
            .map(|position| {
                completed[position]
                    .take()
                    .expect("one receipt per selected item")
            })
            .collect();
        self.journal.complete(&mut self.result, self.cancelled);
        self.progress.emit(options, &self.result, None);
        self.result
    }
}

impl RemoteBatch<'_> {
    pub fn run(&self, result: ImportResult, journal: JournalCheckpoint) -> ImportResult {
        let mut groups: HashMap<String, Vec<&ImportItem>> = HashMap::new();
        for item in &self.plan.items {
            if self.preserve_names.contains(&item.source_relative_path) {
                groups
                    .entry(capture_group(&item.source_relative_path))
                    .or_default()
                    .push(item);
            }
        }
        let conflicts = conflicting_companion_groups(&self.plan.items, &groups);
        let units = self.work_units();
        let progress = TransferProgress::new(self.plan);
        progress.emit(self.options, &result, None);
        let state = Mutex::new(JobState {
            result,
            slots: vec![None; self.plan.items.len()],
            progress,
            journal,
            cancelled: false,
        });
        let next = AtomicUsize::new(0);
        std::thread::scope(|scope| {
            for _ in 0..units.len().min(REMOTE_UPLOAD_CONCURRENCY) {
                scope.spawn(|| {
                    while let Some(unit) = units.get(next.fetch_add(1, Ordering::Relaxed)) {
                        if state
                            .lock()
                            .expect("remote state lock")
                            .should_stop(self.options)
                        {
                            break;
                        }
                        self.copy_unit(unit, &groups, &conflicts, &state);
                    }
                });
            }
        });
        state
            .into_inner()
            .expect("remote state lock")
            .finish(self.options)
    }

    /// An in-batch copy can only reuse the receipt of a successful upload
    /// in its own exact SHA-256 + media role group.
    fn work_units(&self) -> Vec<Vec<usize>> {
        let mut units: Vec<Vec<usize>> = Vec::new();
        let mut groups = HashMap::new();
        for (index, item) in self.plan.items.iter().enumerate() {
            let group = if self.preserve_names.contains(&item.source_relative_path) {
                Some(capture_group(&item.source_relative_path))
            } else if self.plan.deduplicate {
                // dedup_identity contains a NUL separator, illegal in a path.
                item.batch_token()
                    .map(|hash| dedup_identity(&item.relative_path, hash, false))
            } else {
                None
            };
            let unit = group.map_or(units.len(), |key| *groups.entry(key).or_insert(units.len()));
            if unit == units.len() {
                units.push(vec![index]);
            } else {
                units[unit].push(index);
            }
        }
        units
    }

    fn copy_unit(
        &self,
        unit: &[usize],
        groups: &HashMap<String, Vec<&ImportItem>>,
        conflicts: &HashMap<String, String>,
        shared: &Mutex<JobState>,
    ) {
        let first = &self.plan.items[unit[0]];
        let group = self
            .preserve_names
            .contains(&first.source_relative_path)
            .then(|| capture_group(&first.source_relative_path));
        let companions = group.as_ref().map(|key| groups[key].as_slice());
        let mut group_error = group.as_ref().and_then(|key| conflicts.get(key)).cloned();
        let mut sidecars = HashMap::new();
        if let Some(members) = companions {
            if group_error.is_none() {
                match super::identity::check_group(self.target.source, members)
                    .and_then(|()| self.target.preflight(members, self.plan.deduplicate))
                {
                    Ok(verified) => sidecars = verified,
                    Err(error) => group_error = Some(format!("{error:#}")),
                }
            }
        }
        let mut published = None;
        let mut backup_group = BackupGroup::default();
        for &index in unit {
            let item = &self.plan.items[index];
            let current = Some(item.source_relative_path.as_str());
            {
                let mut state = shared.lock().expect("remote state lock");
                if companions.is_none() && state.should_stop(self.options) {
                    break;
                }
                state.progress.emit(self.options, &state.result, current);
            }
            let outcome = match &group_error {
                Some(error) => Err(anyhow::anyhow!("{error}")),
                None => self.target.execute(
                    item,
                    companions.is_some(),
                    published.as_deref(),
                    sidecars.get(&item.source_relative_path).map(String::as_str),
                ),
            };
            let backup = match (&outcome, self.backup) {
                (Ok(receipt), Some(backup)) if receipt.status != "likely_duplicate" => {
                    Some(backup_group.copy(
                        self.target.source,
                        backup,
                        item,
                        companions,
                        receipt.sha256.as_deref(),
                        None,
                    ))
                }
                _ => None,
            };
            let receipt = match outcome {
                Ok(receipt) => {
                    if companions.is_none() && receipt.status == "copied" {
                        published = Some(receipt.destination.clone());
                    }
                    receipt
                }
                Err(error) => {
                    if companions.is_some() && group_error.is_none() {
                        group_error = Some(format!(
                            "XMP companion group stopped after {} failed: {error:#}. Already published files are retained; no remaining member will be published",
                            item.source_relative_path
                        ));
                    }
                    ItemResult {
                        source: item.source.clone(),
                        destination: join_key(self.target.prefix, &item.relative_path),
                        status: "failed".into(),
                        size: item.size,
                        sha256: None,
                        error: Some(format!("{error:#}")),
                    }
                }
            };
            let mut state = shared.lock().expect("remote state lock");
            if let Some(backup) = backup {
                state
                    .result
                    .record_backup(&item.source_relative_path, backup);
            }
            state.record(index, receipt);
            state.progress.emit(self.options, &state.result, current);
        }
    }
}
