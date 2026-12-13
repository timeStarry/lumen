//! Serialize ownership changes and cancellation under one lock. Polling and
//! cancelling never wait for the long-running ingest service lock.
use anyhow::{anyhow, ensure, Result};
use neb_ingest::ImportProgress;
use serde_json::{json, Value};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex,
};

#[derive(Default)]
struct Session {
    plan_id: Option<String>,
    progress: Option<ImportProgress>,
    indexing: Option<(usize, usize)>,
}

#[derive(Default)]
pub(super) struct ImportProgressTracker {
    pub cancel: AtomicBool,
    session: Mutex<Session>,
}

pub(super) struct ActiveImportGuard<'a>(&'a ImportProgressTracker);

impl ImportProgressTracker {
    pub fn acquire(&self, plan_id: &str) -> Result<ActiveImportGuard<'_>> {
        let mut session = self
            .session
            .lock()
            .map_err(|_| anyhow!("Import progress state unavailable"))?;
        ensure!(
            session.plan_id.is_none(),
            "E_IN_USE: Another import is already running"
        );
        self.cancel.store(false, Ordering::Release);
        session.plan_id = Some(plan_id.into());
        session.progress = None;
        session.indexing = None;
        Ok(ActiveImportGuard(self))
    }

    pub fn report(&self, mut progress: ImportProgress) {
        let mut session = self
            .session
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if session.plan_id.as_deref() != Some(&progress.plan_id) {
            return;
        }
        if session
            .progress
            .as_ref()
            .is_some_and(|prior| prior.done_items > progress.done_items)
        {
            // Parallel workers can finish emitting out of order.
            return;
        }
        progress.cancelling |= self.cancel.load(Ordering::Acquire);
        session.progress = Some(progress);
    }

    pub fn indexing(&self, plan_id: &str, done: usize, total: usize) {
        let mut session = self.session.lock().unwrap_or_else(|e| e.into_inner());
        if session.plan_id.as_deref() == Some(plan_id) && total > 0 {
            session.indexing = Some((done, total));
        }
    }

    pub fn status(&self) -> Result<Value> {
        let session = self
            .session
            .lock()
            .map_err(|_| anyhow!("Import progress state unavailable"))?;
        Ok(json!({
            "active": session.plan_id.is_some(),
            "plan_id": session.plan_id,
            "cancelling": self.cancel.load(Ordering::Acquire),
            "progress": session.progress,
            "indexing": session.indexing.map(|(done, total)| json!({"done": done, "total": total})),
        }))
    }

    pub fn request_cancel(&self, requested: Option<&str>) -> Result<Value> {
        let mut session = self
            .session
            .lock()
            .map_err(|_| anyhow!("Import progress state unavailable"))?;
        let active = session.plan_id.is_some();
        let accepted = active
            && session.indexing.is_none()
            && requested.is_none_or(|id| session.plan_id.as_deref() == Some(id))
            && session
                .progress
                .as_ref()
                .is_none_or(|p| p.status == "running");
        if accepted {
            self.cancel.store(true, Ordering::Release);
            if let Some(progress) = &mut session.progress {
                progress.cancelling = true;
            }
        }
        Ok(json!({ "active": active, "cancelling": accepted }))
    }
}

impl Drop for ActiveImportGuard<'_> {
    fn drop(&mut self) {
        let mut session = self
            .0
            .session
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        session.plan_id = None;
        session.indexing = None;
        self.0.cancel.store(false, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn progress(plan_id: &str, done_items: usize) -> ImportProgress {
        ImportProgress {
            plan_id: plan_id.into(),
            status: "running".into(),
            total_items: 5,
            done_items,
            total_bytes: 5,
            processed_bytes: done_items as u64,
            copied_bytes: done_items as u64,
            staged: None,
            backup_copied: 0,
            current_file: None,
            cancelling: false,
        }
    }

    #[test]
    fn indexing_is_scoped_to_the_running_transfer_and_not_cancellable() {
        let tracker = ImportProgressTracker::default();
        let guard = tracker.acquire("active").unwrap();
        tracker.indexing("old", 1, 1);
        tracker.indexing("active", 0, 0);
        assert!(tracker.status().unwrap()["indexing"].is_null());
        tracker.indexing("active", 2, 4);
        assert_eq!(
            tracker.status().unwrap()["indexing"],
            json!({"done":2,"total":4})
        );
        assert_eq!(
            tracker.request_cancel(Some("active")).unwrap()["cancelling"],
            false
        );
        drop(guard);
        assert!(tracker.status().unwrap()["indexing"].is_null());
    }

    #[test]
    fn delayed_cancel_never_targets_a_new_job_even_before_first_progress() {
        let tracker = ImportProgressTracker::default();
        let first = tracker.acquire("first").unwrap();
        assert!(tracker.acquire("second").is_err());
        assert_eq!(tracker.request_cancel(None).unwrap()["cancelling"], true);
        drop(first);
        assert_eq!(
            tracker.request_cancel(Some("first")).unwrap()["active"],
            false
        );
        let _second = tracker.acquire("second").unwrap();
        assert_eq!(tracker.status().unwrap()["plan_id"], "second");
        assert_eq!(
            tracker.request_cancel(Some("first")).unwrap(),
            json!({"active":true, "cancelling":false})
        );
        assert!(!tracker.cancel.load(Ordering::Acquire));
        tracker.report(progress("second", 3));
        tracker.report(progress("second", 1));
        tracker.report(progress("first", 4));
        assert_eq!(tracker.status().unwrap()["progress"]["done_items"], 3);
        assert_eq!(
            tracker.request_cancel(Some("second")).unwrap()["cancelling"],
            true
        );
        tracker.report(progress("second", 4));
        assert_eq!(tracker.status().unwrap()["progress"]["cancelling"], true);
    }
}
