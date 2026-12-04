//! Background Tauri command bridge for non-destructive Super-Resolution base preparation
//! with live progress events (`super-res-progress`) and clean mid-tile cancellation.

use neb_service::{CommandError, Service};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, State};

#[derive(Default)]
pub struct SuperResJobs {
    current: Mutex<Option<(String, Arc<AtomicBool>)>>,
}

impl SuperResJobs {
    fn try_start(&self, job_id: String, cancel: Arc<AtomicBool>) -> Result<(), CommandError> {
        let mut guard = self.current.lock().map_err(|_| CommandError {
            code: "E_OPERATION",
            message: "超分辨率任务队列状态异常".into(),
        })?;
        if guard.is_some() {
            return Err(CommandError {
                code: "E_IN_USE",
                message: "E_IN_USE: 已有超分辨率任务正在运行，请等待完成或先取消当前任务".into(),
            });
        }
        *guard = Some((job_id, cancel));
        Ok(())
    }

    fn finish(&self, job_id: &str) {
        if let Ok(mut guard) = self.current.lock() {
            if guard.as_ref().is_some_and(|(id, _)| id == job_id) {
                *guard = None;
            }
        }
    }

    pub fn cancel(&self, job_id: Option<&str>) -> bool {
        if let Ok(guard) = self.current.lock() {
            if let Some((active_id, flag)) = guard.as_ref() {
                if job_id.is_none() || job_id == Some(active_id.as_str()) {
                    flag.store(true, Ordering::Release);
                    return true;
                }
            }
        }
        false
    }
}

struct FinishJobGuard<'a> {
    jobs: &'a SuperResJobs,
    job_id: String,
}

impl Drop for FinishJobGuard<'_> {
    fn drop(&mut self) {
        self.jobs.finish(&self.job_id);
    }
}

#[derive(Debug, Deserialize)]
pub struct PrepareSuperResBaseRequest {
    pub job_id: String,
    pub id: String,
    #[serde(default = "default_scale")]
    pub scale: u8,
    #[serde(default)]
    pub check_only: bool,
}

fn default_scale() -> u8 {
    2
}

#[derive(Clone, Serialize)]
pub struct SuperResProgressEvent {
    pub job_id: String,
    pub asset_id: String,
    pub phase: String,
    pub completed_tiles: usize,
    pub total_tiles: usize,
    pub percent: u8,
    pub engine: String,
    pub execution_provider: String,
}

#[tauri::command]
pub async fn prepare_super_res_base(
    app: AppHandle,
    service: State<'_, Arc<Service>>,
    jobs: State<'_, SuperResJobs>,
    request: PrepareSuperResBaseRequest,
) -> Result<Value, CommandError> {
    if request.check_only {
        let service = Arc::clone(service.inner());
        let asset_id = request.id;
        let scale = request.scale;
        return tauri::async_runtime::spawn_blocking(move || {
            service.prepare_super_res_base_with_progress(&asset_id, scale, true, None, |_| {})
        })
        .await
        .map_err(|_| CommandError {
            code: "E_WORKER",
            message: "超分辨率缓存检测意外中断".into(),
        })?;
    }

    let job_id = request.job_id.clone();
    let asset_id = request.id.clone();
    let scale = request.scale;
    let cancel = Arc::new(AtomicBool::new(false));
    jobs.try_start(job_id.clone(), Arc::clone(&cancel))?;
    let _finish_guard = FinishJobGuard {
        jobs: jobs.inner(),
        job_id: job_id.clone(),
    };

    let service = Arc::clone(service.inner());
    let app_for_progress = app.clone();
    let job_for_progress = job_id.clone();
    let asset_for_progress = asset_id.clone();

    tauri::async_runtime::spawn_blocking(move || {
        service.prepare_super_res_base_with_progress(
            &asset_id,
            scale,
            false,
            Some(&cancel),
            |progress| {
                let _ = app_for_progress.emit(
                    "super-res-progress",
                    SuperResProgressEvent {
                        job_id: job_for_progress.clone(),
                        asset_id: asset_for_progress.clone(),
                        phase: progress.phase,
                        completed_tiles: progress.completed_tiles,
                        total_tiles: progress.total_tiles,
                        percent: progress.percent,
                        engine: progress.engine,
                        execution_provider: progress.execution_provider,
                    },
                );
            },
        )
    })
    .await
    .map_err(|_| CommandError {
        code: "E_WORKER",
        message: "超分辨率后台任务意外中断".into(),
    })?
}

#[tauri::command]
pub fn cancel_super_res(jobs: State<'_, SuperResJobs>, job_id: Option<String>) -> bool {
    jobs.cancel(job_id.as_deref())
}
