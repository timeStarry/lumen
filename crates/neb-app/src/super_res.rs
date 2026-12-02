//! Background Tauri command bridge for tiled AI Super-Resolution with live progress
//! events (`super-res-progress`) and clean mid-tile cancellation.

use neb_core::{ExportColorSpace, SuperResFormat, SuperResOptions, SuperResOutputMode};
use neb_service::{CommandError, Service};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;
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
pub struct SuperResRequest {
    pub job_id: String,
    pub id: String,
    #[serde(default = "default_scale")]
    pub scale: u32,
    #[serde(default)]
    pub format: Option<String>,
    #[serde(default)]
    pub quality: Option<u8>,
    #[serde(default)]
    pub color_space: Option<String>,
    #[serde(default = "default_true")]
    pub apply_edits: bool,
    #[serde(default)]
    pub output_mode: Option<String>,
    #[serde(default)]
    pub subfolder_name: Option<String>,
    #[serde(default)]
    pub output_dir: Option<String>,
}

fn default_scale() -> u32 {
    2
}
fn default_true() -> bool {
    true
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
pub async fn super_res_asset(
    app: AppHandle,
    service: State<'_, Arc<Service>>,
    jobs: State<'_, SuperResJobs>,
    request: SuperResRequest,
) -> Result<Value, CommandError> {
    let format = SuperResFormat::parse(request.format.as_deref()).map_err(|e| CommandError {
        code: "E_INVALID",
        message: e.to_string(),
    })?;
    let output_mode =
        SuperResOutputMode::parse(request.output_mode.as_deref()).map_err(|e| CommandError {
            code: "E_INVALID",
            message: e.to_string(),
        })?;
    let color_space = ExportColorSpace::parse(request.color_space.as_deref()).ok_or_else(|| {
        CommandError {
            code: "E_INVALID",
            message: "E_INVALID: 不支持的色彩空间".into(),
        }
    })?;
    let options = SuperResOptions {
        scale: request.scale,
        format,
        quality: request.quality.unwrap_or(95),
        color_space,
        apply_edits: request.apply_edits,
        output_mode,
        subfolder_name: request
            .subfolder_name
            .unwrap_or_else(|| "SuperRes".to_owned()),
        output_dir: request.output_dir.map(PathBuf::from),
    };

    let job_id = request.job_id.clone();
    let asset_id = request.id.clone();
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

    let res = tauri::async_runtime::spawn_blocking(move || {
        service.super_res_with_progress(&asset_id, options, Some(&cancel), |progress| {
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
        })
    })
    .await
    .map_err(|_| CommandError {
        code: "E_WORKER",
        message: "超分辨率后台任务意外中断".into(),
    })?;

    if let Ok(ref payload) = res {
        if let Some(lib_id) = payload
            .get("asset")
            .and_then(|a| a.get("library_id"))
            .and_then(Value::as_str)
        {
            let _ = app.emit("library-changed", serde_json::json!({ "library_id": lib_id }));
        }
    }
    res
}

#[tauri::command]
pub fn cancel_super_res(jobs: State<'_, SuperResJobs>, job_id: Option<String>) -> bool {
    jobs.cancel(job_id.as_deref())
}
