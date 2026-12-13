//! One decoder at a time. Progress notifications are best-effort; the command
//! also resolves with the terminal report even if the window missed every event.
use crate::viewer;
use neb_core::PreviewTier;
use neb_service::{CommandError, PregenerateReport, Service};
use serde::Serialize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, State};
use uuid::Uuid;

const PROGRESS_INTERVAL: Duration = Duration::from_millis(200);

#[derive(Clone, Serialize)]
pub struct PregenerateProgressEvent {
    job_id: String,
    library_id: String,
    processed: usize,
    total: usize,
    status: &'static str,
    #[serde(flatten)]
    report: PregenerateReport,
    error: Option<String>,
}

impl PregenerateProgressEvent {
    fn new(job: &Job) -> Self {
        Self {
            job_id: job.id.clone(),
            library_id: job.library_id.clone(),
            processed: 0,
            total: 0,
            status: "running",
            report: PregenerateReport::default(),
            error: None,
        }
    }

    fn update(&mut self, report: PregenerateReport, total: usize) {
        self.report = report;
        self.processed = report.processed();
        self.total = total;
    }

    fn finish(mut self, result: Result<PregenerateReport, CommandError>) -> Self {
        self.status = match result {
            Ok(report) => {
                self.update(report, self.total);
                if report.cancelled {
                    "cancelled"
                } else if report.failed > 0 {
                    "failed"
                } else if report.skip_reason.is_some() || report.skipped == self.total {
                    "skipped"
                } else {
                    "completed"
                }
            }
            Err(error) => {
                self.error = Some(error.message);
                "failed"
            }
        };
        self
    }
}

struct Job {
    id: String,
    library_id: String,
    cancel: AtomicBool,
}

#[derive(Default)]
pub struct Pregeneration {
    current: Mutex<Option<Arc<Job>>>,
    worker: Arc<Mutex<()>>,
}

impl Pregeneration {
    fn current(&self) -> MutexGuard<'_, Option<Arc<Job>>> {
        self.current.lock().unwrap_or_else(|err| err.into_inner())
    }

    fn start(&self, library_id: String, job_id: Option<String>) -> Result<Arc<Job>, CommandError> {
        let id = job_id.unwrap_or_else(|| Uuid::new_v4().to_string());
        if library_id.trim().is_empty() || Uuid::parse_str(&id).is_err() {
            return Err(viewer::error(
                "E_INVALID",
                "Expected a library ID and job UUID",
            ));
        }
        let mut current = self.current();
        if current.as_ref().is_some_and(|job| job.id == id) {
            return Err(viewer::error("E_CONFLICT", "Job ID already in use"));
        }
        let job = Arc::new(Job {
            id,
            library_id,
            cancel: AtomicBool::new(false),
        });
        if let Some(previous) = current.replace(Arc::clone(&job)) {
            previous.cancel.store(true, Ordering::Release);
        }
        Ok(job)
    }

    fn finish(&self, job: &Arc<Job>) {
        let mut current = self.current();
        if current
            .as_ref()
            .is_some_and(|active| Arc::ptr_eq(job, active))
        {
            *current = None;
        }
    }

    fn cancel_matching(&self, id: Option<&str>) -> bool {
        if let Some(job) = self
            .current()
            .as_ref()
            .filter(|job| id.is_none_or(|id| id == job.id))
        {
            job.cancel.store(true, Ordering::Release);
            return true;
        }
        false
    }

    pub fn cancel(&self) {
        self.cancel_matching(None);
    }
}

#[tauri::command]
pub fn cancel_pregeneration(state: State<'_, Pregeneration>, job_id: String) -> bool {
    state.cancel_matching(Some(&job_id))
}

fn should_emit(previous: &mut Option<Instant>, now: Instant) -> bool {
    if previous.is_some_and(|at| now.duration_since(at) < PROGRESS_INTERVAL) {
        return false;
    }
    *previous = Some(now);
    true
}

fn render(
    service: &Service,
    job: &Job,
    tier: PreviewTier,
    mut emit: impl FnMut(&PregenerateProgressEvent),
) -> PregenerateProgressEvent {
    let mut event = PregenerateProgressEvent::new(job);
    let mut last_emit = None;
    let result = service.pregenerate_previews_with_report(
        &job.library_id,
        tier,
        &job.cancel,
        |report, total| {
            event.update(report, total);
            if event.processed < total && should_emit(&mut last_emit, Instant::now()) {
                emit(&event);
            }
        },
    );
    event.finish(result)
}

#[tauri::command]
pub async fn pregenerate_previews(
    app: AppHandle,
    service: State<'_, Arc<Service>>,
    state: State<'_, Pregeneration>,
    library_id: String,
    tier: String,
    job_id: Option<String>,
) -> Result<PregenerateProgressEvent, CommandError> {
    let tier = PreviewTier::parse(&tier)
        .filter(|tier| tier.is_grid())
        .ok_or_else(|| viewer::error("E_INVALID", "Pregeneration renders grid tiers only"))?;
    let job = state.start(library_id, job_id)?;
    let running = Arc::clone(&job);
    let worker = Arc::clone(&state.worker);
    let service = Arc::clone(service.inner());
    let emitter = app.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let _guard = worker.lock().unwrap_or_else(|err| err.into_inner());
        render(&service, &running, tier, |event| {
            let _ = emitter.emit("pregenerate-progress", event);
        })
    })
    .await;
    state.finish(&job);
    let terminal = result.unwrap_or_else(|_| {
        PregenerateProgressEvent::new(&job).finish(Err(viewer::error(
            "E_WORKER",
            "Preview worker stopped unexpectedly",
        )))
    });
    let _ = app.emit("pregenerate-progress", &terminal);
    Ok(terminal)
}

#[cfg(test)]
mod tests;
