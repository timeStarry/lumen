//! Receipts and progress have the same meaning for local and remote jobs.
use super::{
    ExecuteOptions, ImportItem, ImportPlan, ImportProgress, ImportResult, ItemResult, StagedFile,
};
use chrono::Utc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use uuid::Uuid;

impl ImportResult {
    pub(super) fn begin(plan: &ImportPlan, skipped_unselected: usize) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            plan_id: plan.id.clone(),
            source: plan.source.clone(),
            destination: plan.destination.clone(),
            status: "running".into(),
            started_at: Utc::now().to_rfc3339(),
            finished_at: None,
            total: plan.items.len(),
            copied: 0,
            duplicates: 0,
            failed: 0,
            items: Vec::with_capacity(plan.items.len()),
            local_versions: Vec::new(),
            originals_retained: true,
            rules: Some(plan.rules.clone()),
            skipped_unselected,
            backup_destination: plan.backup_destination.clone(),
            backup_copied: 0,
            backup_failed: 0,
            backup_errors: Vec::new(),
            journal_error: None,
        }
    }

    pub(super) fn finish(&mut self, cancelled: bool) {
        self.status = if cancelled && self.journal_error.is_none() {
            "cancelled"
        } else if self.failed == 0 && self.backup_failed == 0 && self.journal_error.is_none() {
            "completed"
        } else if self.copied + self.duplicates == 0 {
            "failed"
        } else {
            "partial"
        }
        .into();
        self.finished_at = Some(Utc::now().to_rfc3339());
    }

    pub(super) fn record_backup(&mut self, source: &str, outcome: anyhow::Result<bool>) {
        match outcome {
            Ok(true) => self.backup_copied += 1,
            Ok(false) => {}
            Err(error) => {
                self.backup_failed += 1;
                self.backup_errors.push(format!("{source}: {error:#}"));
            }
        }
    }
}

#[derive(Default)]
pub(super) struct TransferProgress {
    total: u64,
    processed: u64,
    copied: u64,
}

impl TransferProgress {
    pub fn new(plan: &ImportPlan) -> Self {
        Self {
            total: plan
                .items
                .iter()
                .fold(0u64, |sum, item| sum.saturating_add(item.size)),
            ..Default::default()
        }
    }

    pub fn record(&mut self, receipt: &ItemResult) {
        self.processed = self.processed.saturating_add(receipt.size);
        if receipt.status == "copied" {
            self.copied = self.copied.saturating_add(receipt.size);
        }
    }

    pub fn emit(&self, options: &ExecuteOptions<'_>, result: &ImportResult, current: Option<&str>) {
        self.report(options, result, current, None);
    }

    /// Bound ongoing notifications by time, not the number of copy buffers.
    /// A large video should advance even when no entire item has finished yet.
    pub fn observe_local<'a>(
        &'a self,
        options: &'a ExecuteOptions<'a>,
        result: &'a ImportResult,
        item: &'a ImportItem,
    ) -> impl FnMut(u64) + 'a {
        let mut last = Instant::now();
        let mut started = false;
        move |bytes| {
            if options.progress.is_none() {
                return;
            }
            let large = item.size >= 1024 * 1024;
            let boundary = large && (!started || bytes == item.size);
            if !boundary && last.elapsed() < Duration::from_millis(150) {
                return;
            }
            self.report(
                options,
                result,
                Some(&item.source_relative_path),
                Some(StagedFile {
                    written_bytes: bytes,
                    total_bytes: item.size,
                }),
            );
            started = true;
            last = Instant::now();
        }
    }

    fn report(
        &self,
        options: &ExecuteOptions<'_>,
        result: &ImportResult,
        current: Option<&str>,
        staged: Option<StagedFile>,
    ) {
        if let Some(callback) = options.progress {
            callback(ImportProgress {
                plan_id: result.plan_id.clone(),
                status: result.status.clone(),
                total_items: result.total,
                done_items: result.items.len(),
                total_bytes: self.total,
                processed_bytes: self.processed,
                copied_bytes: self.copied,
                staged,
                current_file: current.map(str::to_owned),
                backup_copied: result.backup_copied,
                cancelling: result.status == "cancelled"
                    || (result.status == "running"
                        && options
                            .cancel
                            .is_some_and(|flag| flag.load(Ordering::Acquire))),
            });
        }
    }
}
