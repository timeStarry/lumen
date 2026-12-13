//! Read-only planning uses a different cancellation token from copying. Nothing
//! observed here is executable until the complete review has been frozen.
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    io::{self, Read},
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
    time::{Duration, Instant},
};

#[derive(Default, Clone, Copy)]
pub struct PlanOptions<'a> {
    pub progress: Option<&'a (dyn Fn(PlanProgress) + Send + Sync)>,
    pub cancel: Option<&'a AtomicBool>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct FormatTotals {
    pub count: usize,
    pub bytes: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PlanProgress {
    /// source / dates / destination / compare / verify / confirm. Counters reset per stage.
    pub stage: String,
    pub source_files: usize,
    pub source_bytes: u64,
    /// Only supported source extensions. No directory or destination names.
    #[serde(default)]
    pub formats: BTreeMap<String, FormatTotals>,
    pub done: usize,
    /// Unknown until a bounded queue has been built. Never guess a percentage.
    pub total: Option<usize>,
    /// Verification counts source files. Library candidates are a separate
    /// measure: one photo can have zero, one or many candidates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub targets_done: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub targets_total: Option<usize>,
    pub current_file: Option<String>,
    /// First six names only. Never IPC the accumulating list of source paths.
    pub sample_files: Vec<String>,
}

pub(super) struct Planning<'a> {
    options: PlanOptions<'a>,
    state: Mutex<ProgressState>,
}

struct ProgressState {
    value: PlanProgress,
    sent: Instant,
    last_count: usize,
}

const SAMPLE_LIMIT: usize = 6;
const REPORT_INTERVAL: Duration = Duration::from_millis(100);
const MAX_WORKERS: usize = 6;

impl<'a> Planning<'a> {
    pub fn new(options: PlanOptions<'a>) -> Self {
        Self {
            options,
            state: Mutex::new(ProgressState {
                value: PlanProgress::default(),
                sent: Instant::now(),
                last_count: 0,
            }),
        }
    }

    pub fn cancelled(&self) -> bool {
        self.options
            .cancel
            .is_some_and(|f| f.load(Ordering::Relaxed))
    }

    pub fn check(&self) -> Result<()> {
        ensure!(!self.cancelled(), "E_CANCELLED: Import planning cancelled");
        Ok(())
    }

    pub fn begin(&self, stage: &str, total: Option<usize>) -> Result<()> {
        self.begin_stage(stage, total, None)
    }

    pub fn begin_verify(&self, sources: usize, targets: usize) -> Result<()> {
        self.begin_stage("verify", Some(sources), (targets > 0).then_some(targets))
    }

    fn begin_stage(&self, stage: &str, total: Option<usize>, targets: Option<usize>) -> Result<()> {
        self.check()?;
        if let Some(report) = self.options.progress {
            let mut state = self.state.lock().expect("planning progress");
            let value = &mut state.value;
            value.stage = stage.to_string();
            value.total = total;
            value.done = 0;
            value.targets_total = targets;
            value.targets_done = targets.map(|_| 0);
            value.current_file = None;
            state.emit(report);
        }
        self.check()
    }

    /// The progress callback is serialized even when metadata is being probed by
    /// multiple workers. Do not retain references to worker data outside it.
    pub fn advance(&self, path: &str, source_bytes: Option<u64>) {
        self.file_done(Some(path), source_bytes, false);
    }

    pub fn pair_done(&self, path: &str) {
        self.file_done(Some(path), None, true);
    }

    /// Multiple library matches can take time. Report this activity without
    /// incrementing the source numerator or presenting an unrelated filename.
    pub fn target_done(&self) {
        self.file_done(None, None, true);
    }

    fn file_done(&self, path: Option<&str>, source_bytes: Option<u64>, target: bool) {
        let Some(report) = self.options.progress else {
            return;
        };
        if self.cancelled() {
            return;
        }
        let name = path.and_then(|path| path.rsplit('/').next());
        let mut state = self.state.lock().expect("planning progress");
        let timed = state.sent.elapsed() >= REPORT_INTERVAL;
        let value = &mut state.value;
        let first = match name {
            Some(_) => value.done == 0,
            None => value.targets_done == Some(0),
        };
        value.done += usize::from(name.is_some());
        if target {
            *value.targets_done.as_mut().expect("target queue") += 1;
        }
        if let (Some(size), Some(name)) = (source_bytes, name) {
            value.source_bytes = value.source_bytes.saturating_add(size);
            value.source_files += 1;
            let group = value
                .formats
                .entry(super::extension_role(name))
                .or_default();
            group.count += 1;
            group.bytes = group.bytes.saturating_add(size);
            if value.sample_files.len() < SAMPLE_LIMIT {
                value.sample_files.push(name.to_owned());
            }
        }
        if first || timed {
            value.current_file = name.map(str::to_owned);
            state.emit(report);
        }
    }

    pub fn end(&self) -> Result<()> {
        self.check()?;
        if let Some(report) = self.options.progress {
            let mut state = self.state.lock().expect("planning progress");
            if state.count() != state.last_count {
                state.value.current_file = None;
                state.emit(report);
            }
        }
        self.check()
    }

    /// Fixed worker count, ordered output, and no mutex around filesystem I/O.
    pub fn map<T: Sync, U: Send>(
        &self,
        stage: &str,
        jobs: &[T],
        run: impl Fn(&T) -> U + Sync,
    ) -> Result<Vec<U>> {
        self.check()?;
        if jobs.is_empty() {
            return Ok(Vec::new());
        }
        self.begin(stage, Some(jobs.len()))?;
        let results = self.batch(jobs, run)?;
        self.end()?;
        Ok(results)
    }

    /// A sub-batch shares its enclosing phase's total and cancellation token.
    pub fn batch<T: Sync, U: Send>(
        &self,
        jobs: &[T],
        run: impl Fn(&T) -> U + Sync,
    ) -> Result<Vec<U>> {
        self.check()?;
        if jobs.len() < MAX_WORKERS {
            let mut results = Vec::with_capacity(jobs.len());
            for job in jobs {
                self.check()?;
                results.push(run(job));
            }
            self.check()?;
            return Ok(results);
        }
        let results = std::thread::scope(|scope| {
            let mut workers = Vec::new();
            for part in jobs.chunks(jobs.len().div_ceil(MAX_WORKERS)) {
                let run = &run;
                workers.push(scope.spawn(move || {
                    part.iter()
                        .take_while(|_| !self.cancelled())
                        .map(run)
                        .collect::<Vec<_>>()
                }));
            }
            let mut output = Vec::with_capacity(jobs.len());
            for worker in workers {
                output.extend(worker.join().expect("planning worker"));
            }
            output
        });
        self.check()?;
        ensure!(
            results.len() == jobs.len(),
            "E_CANCELLED: Import planning cancelled"
        );
        Ok(results)
    }

    /// Stop between read blocks, not at the end of a multi-gigabyte movie.
    pub fn digest(&self, input: &mut impl Read) -> Result<(u64, String)> {
        struct Interruptible<'a, R> {
            source: &'a mut R,
            cancel: Option<&'a AtomicBool>,
        }
        impl<R: Read> Read for Interruptible<'_, R> {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                if self.cancel.is_some_and(|v| v.load(Ordering::Relaxed)) {
                    return Err(io::Error::other("E_CANCELLED: Import planning cancelled"));
                }
                self.source.read(buffer)
            }
        }
        neb_storage::hash_reader(&mut Interruptible {
            source: input,
            cancel: self.options.cancel,
        })
    }
}

impl ProgressState {
    fn count(&self) -> usize {
        self.value.done + self.value.targets_done.unwrap_or_default()
    }

    fn emit(&mut self, report: &dyn Fn(PlanProgress)) {
        report(self.value.clone());
        self.last_count = self.count();
        self.sent = Instant::now();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn hashing_checks_the_cancel_token_between_blocks() {
        struct LongVideo<'a> {
            reads: AtomicUsize,
            token: &'a AtomicBool,
        }
        impl Read for LongVideo<'_> {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                assert_eq!(self.reads.fetch_add(1, Ordering::Relaxed), 0);
                self.token.store(true, Ordering::Relaxed);
                Ok(buffer.len())
            }
        }
        let token = AtomicBool::new(false);
        let planning = Planning::new(PlanOptions {
            progress: None,
            cancel: Some(&token),
        });
        let mut video = LongVideo {
            reads: AtomicUsize::new(0),
            token: &token,
        };
        let error = planning.digest(&mut video).unwrap_err();
        assert!(error.to_string().starts_with("E_CANCELLED"));
        assert_eq!(video.reads.into_inner(), 1);
    }
}
