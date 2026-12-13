//! A plan lives in IngestService, but requests to inspect or cancel its scan
//! must not queue behind filesystem I/O. Nothing here survives the process.
use anyhow::{anyhow, bail, ensure, Result};
use neb_ingest::PlanProgress;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, MutexGuard, TryLockError,
    },
    time::{Duration, Instant},
};

const RETENTION: Duration = Duration::from_secs(120);
const MAX_PENDING: usize = 16;
const MAX_RECENT: usize = 128;
const MAX_EARLY: usize = 128;

#[cfg(test)]
mod tests;

fn scan_id(params: &Value) -> Result<&str> {
    params["scan_id"]
        .as_str()
        .filter(|s| {
            (1..=128).contains(&s.len())
                && s.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        })
        .ok_or_else(|| anyhow!("E_INVALID: Invalid import scan_id"))
}

struct Scan {
    status: &'static str,
    progress: Option<PlanProgress>,
    cancel: Arc<AtomicBool>,
    finished: Option<Instant>,
}

#[derive(Default)]
struct State {
    scans: HashMap<String, Scan>,
    // IPC cancellation can arrive before the blocking worker starts. Keep
    // these separate so unrelated cancellations cannot evict a live scan.
    early: HashMap<String, Instant>,
}

impl State {
    fn expire(&mut self, now: Instant) {
        self.scans.retain(|_, s| {
            s.finished
                .is_none_or(|t| now.saturating_duration_since(t) < RETENTION)
        });
        self.early
            .retain(|_, t| now.saturating_duration_since(*t) < RETENTION);
    }
}

#[derive(Default)]
pub(crate) struct Tracker(Mutex<State>);

pub(super) struct Attempt<'a> {
    tracker: &'a Tracker,
    tracked: Option<(&'a str, Arc<AtomicBool>)>,
}

impl Tracker {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn recent(&self) -> MutexGuard<'_, State> {
        let mut state = self.state();
        state.expire(Instant::now());
        state
    }

    pub(super) fn begin<'a>(&'a self, params: &'a Value) -> Result<Attempt<'a>> {
        let mut attempt = Attempt {
            tracker: self,
            tracked: None,
        };
        if params.get("scan_id").is_none() {
            return Ok(attempt);
        }
        let id = scan_id(params)?;
        let mut state = self.recent();
        ensure!(
            !state.early.contains_key(id),
            "E_CANCELLED: Import planning cancelled"
        );
        if let Some(previous) = state.scans.get(id) {
            ensure!(
                previous.finished.is_some(),
                "E_IN_USE: Duplicate import scan_id"
            );
            bail!("E_CONFLICT: Import scan_id has already been used");
        }
        ensure!(
            state
                .scans
                .values()
                .filter(|s| s.finished.is_none())
                .count()
                < MAX_PENDING,
            "E_IN_USE: Too many pending import scans"
        );
        let cancel = Arc::new(AtomicBool::new(false));
        state.scans.insert(
            id.to_owned(),
            Scan {
                status: "queued",
                progress: None,
                cancel: cancel.clone(),
                finished: None,
            },
        );
        attempt.tracked = Some((id, cancel));
        Ok(attempt)
    }

    pub(crate) fn query(&self, params: &Value, cancel: bool) -> Result<Value> {
        let id = scan_id(params)?;
        let mut state = self.recent();
        if let Some(scan) = state.scans.get_mut(id) {
            if cancel && scan.finished.is_none() {
                scan.cancel.store(true, Ordering::Release);
                scan.status = "stopping";
            }
            return Ok(json!({"scan_id":id, "status":scan.status, "progress":scan.progress}));
        }
        if cancel && !state.early.contains_key(id) {
            ensure!(
                state.early.len() < MAX_EARLY,
                "E_LIMIT: Too many early cancellations"
            );
            state.early.insert(id.to_owned(), Instant::now());
        }
        let status = if state.early.contains_key(id) {
            "cancelled"
        } else {
            "idle"
        };
        Ok(json!({"scan_id":id, "status":status, "progress":null}))
    }
}

impl Attempt<'_> {
    pub(super) fn token(&self) -> Option<&AtomicBool> {
        self.tracked.as_ref().map(|(_, flag)| flag.as_ref())
    }

    pub(super) fn check(&self) -> Result<()> {
        ensure!(
            !self
                .token()
                .is_some_and(|flag| flag.load(Ordering::Acquire)),
            "E_CANCELLED: Import planning cancelled"
        );
        Ok(())
    }

    /// A cancelled, queued replan need not wait for a transfer to finish.
    pub(super) fn lock<'m, T>(&self, lock: &'m Mutex<T>, name: &str) -> Result<MutexGuard<'m, T>> {
        if self.tracked.is_none() {
            return lock.lock().map_err(|_| anyhow!("{name} state unavailable"));
        }
        loop {
            self.check()?;
            match lock.try_lock() {
                Ok(guard) => return Ok(guard),
                Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(20)),
                Err(TryLockError::Poisoned(_)) => bail!("{name} state unavailable"),
            }
        }
    }

    pub(super) fn update(&self, progress: Option<PlanProgress>) {
        let Some((id, _)) = &self.tracked else { return };
        let mut state = self.tracker.state();
        let Some(scan) = state.scans.get_mut(*id) else {
            return;
        };
        if scan.cancel.load(Ordering::Acquire) {
            return;
        }
        if let (Some(old), Some(new)) = (&scan.progress, &progress) {
            let order = |p: &PlanProgress| {
                let stages = [
                    "source",
                    "dates",
                    "destination",
                    "compare",
                    "verify",
                    "confirm",
                ];
                // Discovery may be followed by a second, bounded "source"
                // pass to freeze identities when no date probing is needed.
                (
                    stages.iter().position(|v| *v == p.stage),
                    p.total.is_some(),
                    p.done,
                    p.targets_done,
                )
            };
            if order(new) < order(old) {
                return;
            }
        }
        scan.status = "running";
        scan.progress = progress;
    }

    /// Linearize completion with cancellation. Once this returns, a late
    /// cancellation can never revoke a plan already handed to its caller.
    fn close(&mut self, succeeded: bool) -> bool {
        let Some((id, flag)) = self.tracked.take() else {
            return false;
        };
        let mut state = self.tracker.state();
        let cancelled = flag.load(Ordering::Acquire);
        if let Some(scan) = state.scans.get_mut(id) {
            scan.status = if cancelled {
                "cancelled"
            } else if succeeded {
                "completed"
            } else {
                "failed"
            };
            scan.finished = Some(Instant::now());
            if let Some(last) = &mut scan.progress {
                last.current_file = None;
                last.sample_files.clear();
            }
        }
        if state.scans.len() > MAX_RECENT {
            if let Some(oldest) = state
                .scans
                .iter()
                .filter_map(|(k, s)| Some((s.finished?, k.clone())))
                .min()
            {
                state.scans.remove(&oldest.1);
            }
        }
        cancelled
    }

    pub(super) fn finish<T>(mut self, result: Result<T>) -> Result<T> {
        ensure!(
            !self.close(result.is_ok()),
            "E_CANCELLED: Import planning cancelled"
        );
        result
    }
}

impl Drop for Attempt<'_> {
    fn drop(&mut self) {
        self.close(false);
    }
}
