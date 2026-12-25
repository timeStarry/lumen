//! Shared application commands for the native desktop and headless CLI.
use anyhow::{anyhow, ensure, Context, Result};
use neb_core::{CacheManager, Core, Library, PreviewImage, PreviewMemory, PreviewTier};
use neb_ingest::IngestService;
use neb_storage::{StorageConfig, StorageRegistry};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs::{self, File, OpenOptions},
    io::Read,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Condvar, Mutex, RwLock,
    },
};

mod cached_preview;
mod capture_index;
#[cfg(test)]
mod network_path_tests;
mod pregenerate;
pub use pregenerate::PregenerateReport;
mod cards;
mod fingerprint;
mod import_history;
mod import_local;
mod import_plan;
mod import_progress;
mod import_sidecar;
mod library_job;
use import_progress::ImportProgressTracker;
mod remote_cache;
pub use remote_cache::{ByteRangeSpec, MediaChunk, MediaStream};
mod remote_xmp;
mod storage_commands;
mod update_gate;
pub use update_gate::UpdatePreparation;

const PREVIEW_MEMORY_ENTRIES: usize = 1024;
const PREVIEW_MEMORY_BYTES: usize = 192 * 1024 * 1024;

type AssetOperations = Arc<Mutex<HashMap<String, Arc<Mutex<()>>>>>;

/// Catalog queries take shared snapshot locks. They have no single asset ID
/// and must bypass the original/preview refresh and remote dispatch paths.
fn asset_catalog_query(command: &str) -> bool {
    matches!(
        command,
        "asset.list" | "asset.ids" | "asset.cull_marks" | "asset.facets" | "asset.stats"
    )
}

// Independent handles are intentional: duplicated handles can share a lock's
// ownership on some platforms. Entry points acquire library, catalog, asset/cache
// in that order, so waiting for a busy library never holds the whole catalog.
struct ProcessCatalogGuard(File);
impl Drop for ProcessCatalogGuard {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}
fn process_catalog_lock(data_dir: &Path, exclusive: bool) -> Result<ProcessCatalogGuard> {
    fs::create_dir_all(data_dir.join("catalog"))?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(data_dir.join("catalog/service.lock"))?;
    if exclusive {
        file.lock()?;
    } else {
        file.lock_shared()?;
    }
    Ok(ProcessCatalogGuard(file))
}

fn process_library_lock(data_dir: &Path, id: &str, exclusive: bool) -> Result<ProcessCatalogGuard> {
    process_scoped_lock(data_dir, "library-locks", id, exclusive)
}

fn process_scoped_lock(
    data_dir: &Path,
    scope: &str,
    id: &str,
    exclusive: bool,
) -> Result<ProcessCatalogGuard> {
    let file = scoped_lock_file(data_dir, scope, id)?;
    if exclusive {
        file.lock()?;
    } else {
        file.lock_shared()?;
    }
    Ok(ProcessCatalogGuard(file))
}

fn scoped_lock_file(data_dir: &Path, scope: &str, id: &str) -> Result<File> {
    let directory = data_dir.join("catalog").join(scope);
    fs::create_dir_all(&directory)?;
    let path = directory.join(format!(
        "{}.lock",
        hex::encode(Sha256::digest(id.as_bytes()))
    ));
    Ok(OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?)
}

// library.add only learns the existing ID after matching a directory, while
// already holding the catalog lease. Never wait here in reverse lock order.
fn try_attach_local_library(data_dir: &Path, id: &str) -> Result<ProcessCatalogGuard> {
    let file = scoped_lock_file(data_dir, "library-locks", id)?;
    match file.try_lock() {
        Ok(()) => Ok(ProcessCatalogGuard(file)),
        Err(std::fs::TryLockError::WouldBlock) => Err(anyhow!(
            "E_IN_USE: Library is busy. Retry attaching storage after its active operation finishes"
        )),
        Err(std::fs::TryLockError::Error(error)) => Err(error.into()),
    }
}

#[derive(Default)]
struct SingleScanTracker {
    active: AtomicBool,
    cancel: AtomicBool,
    state: Mutex<Option<neb_core::ScanProgress>>,
}

#[derive(Default)]
struct ScanProgressTracker {
    by_library: Mutex<HashMap<String, Arc<SingleScanTracker>>>,
}

impl ScanProgressTracker {
    fn entry(&self, library_id: &str) -> Arc<SingleScanTracker> {
        let mut map = self.by_library.lock().unwrap_or_else(|e| e.into_inner());
        Arc::clone(
            map.entry(library_id.to_owned())
                .or_insert_with(|| Arc::new(SingleScanTracker::default())),
        )
    }

    fn status(&self, library_id: &str) -> Value {
        let tracker = {
            let map = self.by_library.lock().unwrap_or_else(|e| e.into_inner());
            map.get(library_id).cloned()
        };
        match tracker {
            Some(entry) => {
                let active = entry.active.load(Ordering::Acquire);
                let cancelling = entry.cancel.load(Ordering::Acquire);
                let progress = entry.state.lock().ok().and_then(|g| g.clone());
                json!({
                    "library_id": library_id,
                    "active": active,
                    "cancelling": cancelling,
                    "progress": progress,
                })
            }
            None => json!({
                "library_id": library_id,
                "active": false,
                "cancelling": false,
                "progress": Value::Null,
            }),
        }
    }

    fn cancel(&self, library_id: &str) -> Value {
        let tracker = {
            let map = self.by_library.lock().unwrap_or_else(|e| e.into_inner());
            map.get(library_id).cloned()
        };
        let active = tracker
            .as_ref()
            .is_some_and(|entry| entry.active.load(Ordering::Acquire));
        if let Some(entry) = tracker {
            if active {
                entry.cancel.store(true, Ordering::Release);
            }
        }
        json!({
            "library_id": library_id,
            "active": active,
            "cancelling": active,
        })
    }
}

struct ActiveScanGuard {
    tracker: Arc<SingleScanTracker>,
}

impl ActiveScanGuard {
    fn begin(tracker: Arc<SingleScanTracker>) -> Self {
        tracker.cancel.store(false, Ordering::Release);
        if let Ok(mut state) = tracker.state.lock() {
            *state = None;
        }
        tracker.active.store(true, Ordering::Release);
        Self { tracker }
    }

    fn update(&self, progress: neb_core::ScanProgress) {
        if let Ok(mut state) = self.tracker.state.lock() {
            *state = Some(progress);
        }
    }

    fn is_cancelled(&self) -> bool {
        self.tracker.cancel.load(Ordering::Acquire)
    }
}

impl Drop for ActiveScanGuard {
    fn drop(&mut self) {
        self.tracker.cancel.store(false, Ordering::Release);
        self.tracker.active.store(false, Ordering::Release);
    }
}

pub struct Service {
    core: Arc<Core>,
    storage: Arc<Mutex<StorageRegistry>>,
    ingest: Mutex<IngestService>,
    plan_scans: import_plan::Tracker,
    import_progress: ImportProgressTracker,
    scan_progress: ScanProgressTracker,
    cache_root: PathBuf,
    cache: Arc<CacheManager>,
    asset_operations: AssetOperations,
    downloads: remote_cache::DownloadScheduler,
    preview_writes: Arc<AtomicUsize>,
    // Rendered tiers keyed by their `preview-v3:` cache key, local and remote.
    previews: PreviewMemory,
    // Histograms by preview cache key; small values, recent photos only.
    histograms: HistogramMemory,
    data_dir: PathBuf,
    catalog_operations: RwLock<()>,
    update_gate: update_gate::UpdateGate,
    capture_index: capture_index::CaptureIndexController,
    fingerprints: fingerprint::FingerprintController,
    remote_xmp: remote_xmp::RemoteXmpSyncer,
    ai_packs: neb_core::AiPackManager,
}

/// Bounded memory of computed histograms, oldest dropped first.
#[derive(Default)]
struct HistogramMemory(Mutex<VecDeque<(String, Value)>>);

impl HistogramMemory {
    const ENTRIES: usize = 512;
    fn get(&self, key: &str) -> Option<Value> {
        let memory = self.0.lock().ok()?;
        memory
            .iter()
            .find(|(stored, _)| stored == key)
            .map(|(_, value)| value.clone())
    }
    fn put(&self, key: String, value: Value) {
        if let Ok(mut memory) = self.0.lock() {
            memory.retain(|(stored, _)| *stored != key);
            memory.push_back((key, value));
            while memory.len() > Self::ENTRIES {
                memory.pop_front();
            }
        }
    }
}

#[derive(Debug, Serialize)]
pub struct CommandError {
    pub code: &'static str,
    pub message: String,
}

impl From<anyhow::Error> for CommandError {
    fn from(error: anyhow::Error) -> Self {
        let message = format!("{error:#}");
        let code = [
            "E_INVALID",
            "E_OFFLINE",
            "E_LIMIT",
            "E_CANCELLED",
            "E_ONNX",
            "E_CHECKSUM",
            "E_EXISTS_OR_IO",
            "E_EXISTS",
            "E_DOWNLOAD_REQUIRED",
            "E_CACHE_MISS",
            "E_CACHE_BUSY",
            "E_RANGE_UNSATISFIABLE",
            "E_UNSUPPORTED_CODEC",
            "E_UNSUPPORTED",
            "E_NOT_FOUND",
            "E_TRASH",
            "E_RECOVERY",
            "E_REMOTE",
            "E_SCHEMA",
            "E_PATH",
            "E_CONFLICT",
            "E_CONFIRM_ACCOUNT",
            "E_IN_USE",
            "E_WRITE_UNVERIFIED",
            "E_VERIFY",
            "E_IO",
        ]
        .into_iter()
        .find(|code| {
            message
                .strip_prefix(code)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with(':'))
        })
        .unwrap_or("E_OPERATION");
        Self { code, message }
    }
}

/// Result of stopping background work before an update installs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct QuiesceReport {
    pub cancelled_jobs: usize,
    pub pending_writes: usize,
    pub timed_out: bool,
}

pub enum PreviewProtocolResponse {
    NotModified {
        etag: String,
    },
    Image {
        etag: String,
        image: Arc<PreviewImage>,
    },
}

fn etag_header_matches(if_none_match: Option<&str>, etag: &str) -> bool {
    if_none_match.is_some_and(|value| {
        value
            .split(',')
            .map(str::trim)
            .any(|candidate| candidate == etag || candidate == "*")
    })
}

impl Service {
    /// Requests cancellation of both catalog indexers, then waits up to
    /// `timeout` for them and pending preview / remote XMP writes.
    pub fn quiesce(&self, timeout: std::time::Duration) -> Result<QuiesceReport, CommandError> {
        let deadline = std::time::Instant::now() + timeout;
        let cancelled_jobs = self.cancel_all_capture_index()? + self.fingerprints.request_stop()?;
        loop {
            let pending_writes = self.pending_preview_writes() + self.remote_xmp.pending_count();
            let jobs_active = self.capture_index_active()? || self.fingerprints.active()?;
            if pending_writes == 0 && !jobs_active {
                return Ok(QuiesceReport {
                    cancelled_jobs,
                    pending_writes,
                    timed_out: false,
                });
            }
            let now = std::time::Instant::now();
            if now >= deadline {
                return Ok(QuiesceReport {
                    cancelled_jobs,
                    pending_writes,
                    timed_out: true,
                });
            }
            std::thread::sleep((deadline - now).min(std::time::Duration::from_millis(50)));
        }
    }
}

fn string<'a>(params: &'a Value, name: &str) -> Result<&'a str> {
    params
        .get(name)
        .and_then(Value::as_str)
        .filter(|v| !v.trim().is_empty())
        .ok_or_else(|| anyhow!("Missing or invalid parameter: {name}"))
}

impl Service {
    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn open(data_dir: impl AsRef<Path>) -> Result<Self> {
        let data_dir = data_dir.as_ref();
        std::fs::create_dir_all(data_dir).context("Create application data directory")?;
        let _process_catalog = process_catalog_lock(data_dir, true)?;
        let ai_packs = neb_core::AiPackManager::open(data_dir);
        let service = Self {
            core: Arc::new(Core::open_with_ai_packs(
                data_dir.join("catalog"),
                ai_packs.clone(),
            )?),
            storage: Arc::new(Mutex::new(StorageRegistry::open(data_dir.join("storage"))?)),
            ingest: Mutex::new(IngestService::open(data_dir.join("ingest"))?),
            plan_scans: import_plan::Tracker::default(),
            import_progress: ImportProgressTracker::default(),
            scan_progress: ScanProgressTracker::default(),
            cache_root: data_dir.join("remote-cache"),
            cache: Arc::new(CacheManager::open(
                data_dir.join("catalog/catalog.sqlite3"),
                data_dir.join("remote-cache"),
            )?),
            asset_operations: Arc::new(Mutex::new(HashMap::new())),
            downloads: remote_cache::DownloadScheduler::default(),
            preview_writes: Arc::new(AtomicUsize::new(0)),
            previews: PreviewMemory::new(PREVIEW_MEMORY_ENTRIES, PREVIEW_MEMORY_BYTES),
            histograms: HistogramMemory::default(),
            data_dir: data_dir.to_path_buf(),
            catalog_operations: RwLock::new(()),
            update_gate: update_gate::UpdateGate::default(),
            capture_index: capture_index::CaptureIndexController::default(),
            fingerprints: fingerprint::FingerprintController::default(),
            remote_xmp: remote_xmp::RemoteXmpSyncer::new(),
            ai_packs,
        };
        service.sync_locations()?;
        if !service.cache.has_other_sessions().unwrap_or(true) {
            if let Ok(entries) = fs::read_dir(data_dir.join("catalog/asset-locks")) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.extension().and_then(|ext| ext.to_str()) == Some("lock") {
                        let _ = fs::remove_file(path);
                    }
                }
            }
        }
        service.adopt_legacy_cache()?;
        if let Err(error) = service.cache.maintain() {
            // Metadata/settings remain available when a removable cache is
            // offline or protected/unmanaged content already fills the budget.
            if ![
                "E_CACHE_OFFLINE:",
                "E_CACHE_BUDGET:",
                "E_CACHE_BUSY:",
                "E_CACHE_SPACE:",
            ]
            .iter()
            .any(|code| error.to_string().starts_with(code))
            {
                return Err(error);
            }
        }
        Ok(service)
    }

    pub fn execute(&self, command: &str, params: Value) -> Result<Value, CommandError> {
        if !params.is_object() {
            return Err(CommandError {
                code: "E_INVALID_PARAMS",
                message: "params must be a JSON object".into(),
            });
        }
        // Status polling must still report the terminal state while the
        // installer waits. All work-starting commands participate in the gate.
        let _operation = if matches!(
            command,
            "system.info"
                | "library.capture_index.status"
                | "library.fingerprint.status"
                | "import.status"
                | "import.plan.status"
                | "import.plan.cancel"
                | "library.scan.status"
                | "cache.migration.get"
        ) {
            None
        } else {
            Some(self.update_gate.enter()?)
        };
        let structural_write =
            matches!(
                command,
                "library.add" | "library.update" | "library.relocate" | "library.remove"
            ) || matches!(command, "storage.add" | "storage.remove" | "file.open")
                || matches!(
                    command,
                    "card.register"
                        | "card.bind"
                        | "card.remove"
                        | "preset.remove"
                        | "xmp.policy.set"
                        | "collection.create"
                        | "collection.update"
                        | "collection.delete"
                        | "workflow.create"
                        | "workflow.update"
                );
        // Long operations hold only their own library lease. A slow remote file
        // or scan cannot monopolize the catalog for unrelated local libraries.
        let _process_library = if matches!(
            command,
            "library.update" | "library.relocate" | "library.remove"
        ) {
            Some(
                process_library_lock(
                    &self.data_dir,
                    string(&params, "id").map_err(CommandError::from)?,
                    true,
                )
                .map_err(CommandError::from)?,
            )
        } else if matches!(
            command,
            "asset.mark_batch" | "asset.keywords.set" | "asset.trash" | "asset.restore"
        ) {
            // Every id must belong to one library so a single lease covers the batch.
            let ids: Vec<String> = params
                .get("ids")
                .filter(|ids| {
                    ids.as_array()
                        .is_some_and(|ids| (1..=1000).contains(&ids.len()))
                })
                .and_then(|ids| serde_json::from_value(ids.clone()).ok())
                .ok_or_else(|| CommandError {
                    code: "E_INVALID",
                    message: "A batch must contain 1 to 1000 assets".into(),
                })?;
            let library = self
                .core
                .mark_batch_library(&ids)
                .map_err(CommandError::from)?;
            Some(
                process_library_lock(&self.data_dir, &library, false)
                    .map_err(CommandError::from)?,
            )
        } else if matches!(command, "asset.xmp.write" | "asset.xmp.read") {
            if let Some(library_id) = params
                .get("library_id")
                .and_then(Value::as_str)
                .filter(|v| !v.trim().is_empty())
            {
                Some(
                    process_library_lock(&self.data_dir, library_id, false)
                        .map_err(CommandError::from)?,
                )
            } else if let Some(ids) = params
                .get("ids")
                .and_then(|ids| serde_json::from_value::<Vec<String>>(ids.clone()).ok())
            {
                if let Ok(library) = self.core.mark_batch_library(&ids) {
                    Some(
                        process_library_lock(&self.data_dir, &library, false)
                            .map_err(CommandError::from)?,
                    )
                } else {
                    None
                }
            } else {
                None
            }
        } else if (command.starts_with("asset.") && !asset_catalog_query(command))
            || matches!(
                command,
                "edit.get" | "edit.set" | "edit.reset" | "edit.analyze" | "edit.auto"
            )
        {
            let asset = self
                .core
                .asset(string(&params, "id").map_err(CommandError::from)?);
            match asset {
                Ok(asset) => Some(
                    process_library_lock(&self.data_dir, &asset.library_id, false)
                        .map_err(CommandError::from)?,
                ),
                Err(_) if command == "asset.offline.set" && params["pinned"] == false => None,
                Err(error) => return Err(error.into()),
            }
        } else {
            None
        };
        let _process_catalog = if structural_write
            || asset_catalog_query(command)
            || matches!(
                command,
                "collection.list"
                    | "collection.get"
                    | "workflow.list"
                    | "workflow.get"
                    | "collection.add_assets"
                    | "collection.remove_assets"
                    | "library.keywords"
            ) {
            Some(
                process_catalog_lock(&self.data_dir, structural_write)
                    .map_err(CommandError::from)?,
            )
        } else {
            None
        };
        // Entry-point lock only: private helpers may call each other without
        // recursively acquiring it. Always acquire catalog before storage/cache.
        let _catalog_write = if structural_write {
            Some(self.catalog_operations.write().map_err(|_| CommandError {
                code: "E_OPERATION",
                message: "Catalog operation state is unavailable".into(),
            })?)
        } else {
            None
        };
        // Lists need a coherent catalog snapshot. Long asset I/O uses the
        // per-library lease above without occupying this global lock.
        let _catalog_read = if asset_catalog_query(command)
            || matches!(
                command,
                "collection.list"
                    | "collection.get"
                    | "library.keywords"
                    | "workflow.list"
                    | "workflow.get"
            ) {
            Some(self.catalog_operations.read().map_err(|_| CommandError {
                code: "E_OPERATION",
                message: "Catalog operation state is unavailable".into(),
            })?)
        } else {
            None
        };
        // The desktop and a long-running CLI can both outlive edits by the
        // other process. Read only local metadata before constructing a
        // snapshot. Publication and probes take their own registry lock.
        if matches!(
            command,
            "storage.list"
                | "location.list"
                | "library.list"
                | "library.add"
                | "library.update"
                | "library.scan"
                | "library.scan_quick"
                | "import.execute"
        ) {
            self.storage
                .lock()
                .map_err(|_| anyhow!("Storage state unavailable"))?
                .refresh()?;
        }
        self.dispatch(command, params).map_err(Into::into)
    }

    /// JPEG bytes of one preview tier, through the same locks and cache path
    /// as `asset.preview`.
    pub fn preview_image(
        &self,
        id: &str,
        tier: PreviewTier,
        uncropped: bool,
    ) -> Result<Arc<PreviewImage>, CommandError> {
        self.preview_image_with_mode(id, tier, uncropped, false)
    }

    pub fn preview_image_with_mode(
        &self,
        id: &str,
        tier: PreviewTier,
        uncropped: bool,
        prefer_raw: bool,
    ) -> Result<Arc<PreviewImage>, CommandError> {
        self.preview_entry(id, || {
            self.render_preview_with_mode(&self.preview_asset(id)?, tier, uncropped, prefer_raw)
        })
    }

    /// Renders a token-efficient sRGB color-managed proxy for multimodal AI Agents,
    /// supporting sandbox `--recipe`, Before/After comparison sprites, and `ai-detail` 1:1 crops.
    pub fn render_ai_proxy(
        &self,
        id: &str,
        profile: neb_core::AiProxyProfile,
        source_mode: neb_core::AiProxySource,
        sandbox_recipe: Option<&neb_core::EditRecipe>,
        compare_before: bool,
    ) -> Result<neb_core::AiProxyRender, CommandError> {
        self.render_ai_proxy_ext(
            id,
            profile,
            source_mode,
            sandbox_recipe,
            compare_before,
            false,
            None,
            false,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_ai_proxy_ext(
        &self,
        id: &str,
        profile: neb_core::AiProxyProfile,
        source_mode: neb_core::AiProxySource,
        sandbox_recipe: Option<&neb_core::EditRecipe>,
        compare_before: bool,
        compare_original: bool,
        show_mask: Option<&str>,
        clip_overlay: bool,
    ) -> Result<neb_core::AiProxyRender, CommandError> {
        (|| -> Result<neb_core::AiProxyRender> {
            let asset = self.core.asset(id)?;
            ensure!(
                asset.kind != "video",
                "E_UNSUPPORTED: 视频暂不支持 AI 调色代理渲染"
            );
            let base_edit = asset.effective_edit();
            let focus_center = if profile == neb_core::AiProxyProfile::AiDetail {
                self.asset_focus_center(&asset)
            } else {
                None
            };
            let sem_ctx = neb_core::AiSemanticMaskContext {
                ai_packs: &self.ai_packs,
                source_fingerprint: format!(
                    "{}:{}:{}",
                    asset.id,
                    asset.size,
                    asset.modified_at
                ),
                decode_source: if asset.source_key.is_none() {
                    "local"
                } else {
                    "remote"
                },
                allow_compute: true,
            };
            if asset.source_key.is_none() {
                let path = self.core.local_original_path(id)?;
                neb_core::render_ai_proxy_with_semantic(
                    &path,
                    base_edit.as_ref(),
                    sandbox_recipe,
                    profile,
                    source_mode,
                    compare_before,
                    compare_original,
                    show_mask,
                    clip_overlay,
                    &asset.metadata,
                    focus_center,
                    Some(&sem_ctx),
                )
            } else {
                let want_raw = !source_mode.prefers_embedded(profile) && asset.kind == "raw";
                let tier = if profile == neb_core::AiProxyProfile::AiDetail {
                    PreviewTier::Full
                } else {
                    PreviewTier::P2560
                };
                let base_img = if want_raw {
                    match self.render_preview_with_mode(&asset, tier, true, true) {
                        Ok(img) => img,
                        Err(_) => self.render_preview_with_mode(&asset, tier, true, false)?,
                    }
                } else {
                    self.render_preview_with_mode(&asset, tier, true, false)?
                };
                let source_kind = base_img.source.clone();
                neb_core::render_ai_proxy_from_jpeg_with_semantic(
                    &base_img.jpeg,
                    source_kind,
                    base_edit.as_ref(),
                    sandbox_recipe,
                    profile,
                    compare_before,
                    compare_original,
                    show_mask,
                    clip_overlay,
                    &asset.metadata,
                    focus_center,
                    Some(&sem_ctx),
                )
            }
        })()
        .map_err(Into::into)
    }

    /// Resolves a candidate sandbox recipe from either a full recipe, merge patch, or numeric delta
    /// against the asset's currently saved `EditRecipe`. Returns `(resolved_recipe, clamped_fields, current_edit_hash)`.
    pub fn resolve_sandbox_recipe(
        &self,
        id: &str,
        recipe: Option<&neb_core::EditRecipe>,
        patch: Option<&Value>,
        delta: Option<&Value>,
    ) -> Result<(Option<neb_core::EditRecipe>, Vec<String>, Option<String>), CommandError> {
        (|| -> Result<(Option<neb_core::EditRecipe>, Vec<String>, Option<String>)> {
            let asset = self.core.asset(id)?;
            let current = asset.effective_edit();
            let current_hash = current.as_ref().map(neb_core::EditRecipe::stable_hash);
            if let Some(full) = recipe {
                return Ok((Some(full.clone()), Vec::new(), current_hash));
            }
            if let Some(p) = patch {
                let mut next = current.unwrap_or_default();
                next.merge_patch(p)?;
                return Ok((Some(next), Vec::new(), current_hash));
            }
            if let Some(d) = delta {
                let mut next = current.unwrap_or_default();
                let clamped = next.apply_delta(d)?;
                return Ok((Some(next), clamped, current_hash));
            }
            Ok((None, Vec::new(), current_hash))
        })()
        .map_err(Into::into)
    }

    /// Inspects 1..=4 normalized regions at native 1:1 resolution with Before/After OKLab & EV gap metrics.
    pub fn inspect_regions(
        &self,
        id: &str,
        source_mode: neb_core::AiProxySource,
        sandbox_recipe: Option<&neb_core::EditRecipe>,
        specs: &[neb_core::InspectRegionSpec],
        build_sheet: bool,
    ) -> Result<neb_core::InspectRegionsRender, CommandError> {
        (|| -> Result<neb_core::InspectRegionsRender> {
            let asset = self.core.asset(id)?;
            ensure!(
                asset.kind != "video",
                "E_UNSUPPORTED: 视频暂不支持局部 1:1 检视"
            );
            let base_edit = asset.effective_edit();
            if asset.source_key.is_none() {
                let path = self.core.local_original_path(id)?;
                neb_core::render_inspect_regions(
                    &path,
                    base_edit.as_ref(),
                    sandbox_recipe,
                    source_mode,
                    specs,
                    build_sheet,
                )
            } else {
                let want_raw = source_mode != neb_core::AiProxySource::Embedded && asset.kind == "raw";
                let base_img = if want_raw {
                    match self.render_preview_with_mode(&asset, PreviewTier::Full, true, true) {
                        Ok(img) => img,
                        Err(_) => {
                            self.render_preview_with_mode(&asset, PreviewTier::Full, true, false)?
                        }
                    }
                } else {
                    self.render_preview_with_mode(&asset, PreviewTier::Full, true, false)?
                };
                let source_kind = base_img.source.clone();
                neb_core::render_inspect_regions_from_jpeg(
                    &base_img.jpeg,
                    source_kind,
                    base_edit.as_ref(),
                    sandbox_recipe,
                    specs,
                    build_sheet,
                )
            }
        })()
        .map_err(Into::into)
    }

    /// Returns all canonical local library root directories plus the asset's original path (if local)
    /// so CLI `--overwrite` can guarantee it never modifies any catalog original or library folder.
    pub fn protected_roots_for_asset(&self, id: &str) -> Vec<PathBuf> {
        let mut out = Vec::new();
        if let Ok(path) = self.core.local_original_path(id) {
            if let Ok(canon) = std::fs::canonicalize(&path) {
                out.push(canon);
            } else {
                out.push(path);
            }
        }
        if let Ok(libs) = self.core.dispatch("library.list", json!({})) {
            if let Some(arr) = libs.as_array() {
                for lib in arr {
                    if let Some(root) = lib.get("root").and_then(Value::as_str) {
                        let p = PathBuf::from(root);
                        if let Ok(canon) = std::fs::canonicalize(&p) {
                            out.push(canon);
                        } else if !root.is_empty() {
                            out.push(p);
                        }
                    }
                }
            }
        }
        out
    }

    /// Samples a normalized `(px, py)` point with optional sandbox edit and returns exact OKLab + mask suggestions.
    pub fn sample_point(
        &self,
        id: &str,
        source_mode: neb_core::AiProxySource,
        sandbox_recipe: Option<&neb_core::EditRecipe>,
        px: f64,
        py: f64,
        radius: f64,
    ) -> Result<(neb_core::PointSampleResult, String), CommandError> {
        (|| -> Result<(neb_core::PointSampleResult, String)> {
            let asset = self.core.asset(id)?;
            ensure!(asset.kind != "video", "E_UNSUPPORTED: 视频暂不支持点吸管采样");
            let base_edit = asset.effective_edit();
            let effective = sandbox_recipe.or(base_edit.as_ref());
            if asset.source_key.is_none() {
                let path = self.core.local_original_path(id)?;
                neb_core::render_point_sample(&path, effective, source_mode, px, py, radius)
            } else {
                let base_img = self.render_preview_with_mode(&asset, PreviewTier::P2560, true, false)?;
                neb_core::render_point_sample_from_jpeg(
                    &base_img.jpeg,
                    base_img.source.clone(),
                    effective,
                    px,
                    py,
                    radius,
                )
            }
        })()
        .map_err(Into::into)
    }

    /// Renders Original (`0`) + `1..=3` candidate recipes into a 2x2 badged comparison grid with Critic metrics.
    pub fn render_variants_grid(
        &self,
        id: &str,
        source_mode: neb_core::AiProxySource,
        candidates: &[(String, neb_core::EditRecipe)],
        tile_max: u32,
    ) -> Result<neb_core::VariantsGridRender, CommandError> {
        (|| -> Result<neb_core::VariantsGridRender> {
            let asset = self.core.asset(id)?;
            ensure!(
                asset.kind != "video",
                "E_UNSUPPORTED: 视频暂不支持多方案对比网格"
            );
            if asset.source_key.is_none() {
                let path = self.core.local_original_path(id)?;
                neb_core::render_variants_grid_file(
                    &path,
                    candidates,
                    source_mode,
                    tile_max,
                    &asset.metadata,
                )
            } else {
                let base_img = self.render_preview_with_mode(&asset, PreviewTier::P2560, true, false)?;
                neb_core::render_variants_grid_from_jpeg(
                    &base_img.jpeg,
                    base_img.source.clone(),
                    candidates,
                    tile_max,
                    &asset.metadata,
                )
            }
        })()
        .map_err(Into::into)
    }

    fn asset_focus_center(&self, asset: &neb_core::Asset) -> Option<(f64, f64)> {
        if asset.source_key.is_some() {
            return None;
        }
        let path = self.core.local_original_path(&asset.id).ok()?;
        let focus = self
            .core
            .dispatch("asset.focus", json!({"id": asset.id}))
            .ok()?;
        let _ = path;
        let areas = focus.get("areas")?.as_array()?;
        let first = areas.first()?;
        let x = first.get("x")?.as_f64()?;
        let y = first.get("y")?.as_f64()?;
        let w = first.get("width")?.as_f64().unwrap_or(0.0);
        let h = first.get("height")?.as_f64().unwrap_or(0.0);
        Some((x + w * 0.5, y + h * 0.5))
    }

    /// Renders a numbered sRGB contact sheet (up to 16 photos) for multimodal AI triage.
    pub fn render_contact_sheet(
        &self,
        ids: &[String],
        tile_size: u32,
    ) -> Result<(Vec<u8>, u32, u32, Vec<Value>), CommandError> {
        (|| -> Result<(Vec<u8>, u32, u32, Vec<Value>)> {
            ensure!(
                (1..=16).contains(&ids.len()),
                "E_INVALID: Contact sheet requires 1 to 16 asset ids"
            );
            let mut tiles = Vec::with_capacity(ids.len());
            let mut manifest = Vec::with_capacity(ids.len());
            for (idx, asset_id) in ids.iter().enumerate() {
                let asset = self.core.asset(asset_id)?;
                let preview =
                    self.render_preview_with_mode(&asset, PreviewTier::T512, false, false)?;
                let num = idx + 1;
                tiles.push((num, preview.jpeg.clone()));
                manifest.push(json!({
                    "index": num,
                    "id": asset.id,
                    "filename": asset.filename,
                    "kind": asset.kind,
                    "rating": asset.rating,
                    "flag": asset.flag,
                    "has_edits": asset.has_edits,
                }));
            }
            let (jpeg, width, height) =
                neb_core::render_contact_sheet_from_jpegs(&tiles, tile_size)?;
            Ok((jpeg, width, height, manifest))
        })()
        .map_err(Into::into)
    }

    /// Quoted lowercase hex SHA-256 of the `preview-v3:` cache key. Never
    /// decodes pixels or contacts remote storage.
    pub fn preview_etag(
        &self,
        id: &str,
        tier: PreviewTier,
        uncropped: bool,
    ) -> Result<String, CommandError> {
        self.preview_etag_with_mode(id, tier, uncropped, false)
    }

    pub fn preview_etag_with_mode(
        &self,
        id: &str,
        tier: PreviewTier,
        uncropped: bool,
        prefer_raw: bool,
    ) -> Result<String, CommandError> {
        // Pure read-only SQLite + local stat + SHA-256: no per-asset file lock needed.
        (|| {
            let asset = self.core.asset(id)?;
            self.preview_etag_for(&asset, tier, uncropped, prefer_raw)
        })()
        .map_err(Into::into)
    }

    /// Single-pass preview protocol helper: computes the live cache key / ETag once,
    /// honors `If-None-Match` (304), serves an already-warm memory hit directly
    /// without re-acquiring file locks or repeating SMB stat/canonicalize calls,
    /// and falls back to full locked rendering only on cache miss.
    pub fn preview_response_with_mode(
        &self,
        id: &str,
        tier: PreviewTier,
        uncropped: bool,
        prefer_raw: bool,
        if_none_match: Option<&str>,
    ) -> Result<PreviewProtocolResponse, CommandError> {
        self.preview_response_with_options(id, tier, uncropped, prefer_raw, 1, None, if_none_match)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn preview_response_with_options(
        &self,
        id: &str,
        tier: PreviewTier,
        uncropped: bool,
        prefer_raw: bool,
        super_res_scale: u8,
        max_edge: Option<u32>,
        if_none_match: Option<&str>,
    ) -> Result<PreviewProtocolResponse, CommandError> {
        if uncropped && super_res_scale > 1 {
            let (key, etag) = (|| -> Result<(String, String)> {
                let asset = self.core.asset(id)?;
                let key =
                    self.super_res_base_preview_key(&asset, tier, super_res_scale, max_edge)?;
                let etag = Self::etag_for_key(&key);
                Ok((key, etag))
            })()
            .map_err(CommandError::from)?;
            if etag_header_matches(if_none_match, &etag) {
                return Ok(PreviewProtocolResponse::NotModified { etag });
            }
            if let Some(image) = self.previews.get(&key) {
                return Ok(PreviewProtocolResponse::Image { etag, image });
            }
            let image = self.preview_entry(id, || {
                let asset = self.preview_asset(id)?;
                self.render_super_res_base_preview(&asset, tier, super_res_scale, max_edge)
            })?;
            return Ok(PreviewProtocolResponse::Image { etag, image });
        }
        let (key, etag) = (|| -> Result<(String, String)> {
            let asset = self.core.asset(id)?;
            let key = self.preview_key_with_mode(&asset, tier, uncropped, prefer_raw)?;
            let etag = Self::etag_for_key(&key);
            Ok((key, etag))
        })()
        .map_err(CommandError::from)?;
        if etag_header_matches(if_none_match, &etag) {
            return Ok(PreviewProtocolResponse::NotModified { etag });
        }
        // `key` already encodes the live file mtime + size + crop (for local) or
        // catalog/snapshot fingerprint (for remote), so an in-memory hit is guaranteed fresh.
        if let Some(image) = self.previews.get(&key) {
            return Ok(PreviewProtocolResponse::Image { etag, image });
        }
        let image = self.preview_image_with_mode(id, tier, uncropped, prefer_raw)?;
        Ok(PreviewProtocolResponse::Image { etag, image })
    }

    pub fn prepare_external(
        &self,
        id: &str,
        requested: &Path,
        external_editor: bool,
    ) -> Result<(), CommandError> {
        self.preview_entry(id, || {
            self.core.prepare_external(id, requested, external_editor)
        })
    }

    fn preview_entry<T>(
        &self,
        id: &str,
        operation: impl FnOnce() -> Result<T>,
    ) -> Result<T, CommandError> {
        let _operation = self.update_gate.enter()?;
        (|| {
            let asset = self.core.asset(id)?;
            let _library = process_library_lock(&self.data_dir, &asset.library_id, false)?;
            self.with_asset_operation(id, operation)
        })()
        .map_err(Into::into)
    }

    /// Mirror every saved source into the catalog's location table, preserving ids so
    /// libraries and credential scopes keep pointing at the same thing.
    fn sync_locations(&self) -> Result<()> {
        let sources = self
            .storage
            .lock()
            .map_err(|_| anyhow!("Storage state unavailable"))?
            .list();
        for source in &sources {
            self.core.sync_location(&location_of(source))?;
        }
        Ok(())
    }

    /// Locations with runtime availability; implicit folder locations are included
    /// so the UI can show where every library lives.
    fn location_list(&self) -> Result<Value> {
        let sources = self
            .storage
            .lock()
            .map_err(|_| anyhow!("Storage state unavailable"))?
            .list();
        let libraries = self.core.libraries()?;
        self.core
            .locations()?
            .into_iter()
            .map(|location| {
                let mut value = serde_json::to_value(&location)?;
                let availability = match sources.iter().find(|s| s.id == location.id) {
                    Some(source) if source.kind != "local" => source.availability.clone(),
                    _ if neb_core::is_network_path(&location.endpoint) => {
                        value["network_path"] = json!(true);
                        "unchecked".to_owned()
                    }
                    _ => if Path::new(&location.endpoint).is_dir() {
                        "online"
                    } else {
                        "offline"
                    }
                    .to_owned(),
                };
                value["availability"] = json!(availability);
                value["library_ids"] = json!(libraries
                    .iter()
                    .filter(|library| library.location_id.as_deref() == Some(&location.id))
                    .map(|library| library.id.as_str())
                    .collect::<Vec<_>>());
                Ok(value)
            })
            .collect::<Result<Vec<_>>>()
            .map(Value::from)
    }

    /// `library_id` naming a WebDAV/S3 library selects the remote import path.
    fn remote_import_target(&self, params: &Value) -> Result<Option<(Library, StorageConfig)>> {
        let expected = storage_commands::expected(params, "expected_storage_id")?;
        let Some(id) = import_library_id(params)? else {
            ensure!(
                expected.is_none(),
                "E_INVALID: expected_storage_id requires library_id"
            );
            return Ok(None);
        };
        let library = self.core.library(id)?;
        ensure!(
            expected.is_none_or(|source| library.storage_id.as_deref() == Some(source)),
            "E_CONFLICT: Storage location changed; review the import plan again"
        );
        let Some(source) = library
            .storage_id
            .as_deref()
            .map(|id| self.source(id))
            .transpose()?
        else {
            return Ok(None);
        };
        Ok((source.kind != "local").then_some((library, source)))
    }

    fn execute_remote_import(
        &self,
        library: &Library,
        source: &StorageConfig,
        params: &Value,
    ) -> Result<Value> {
        let plan_id = import_plan_id(params)?;
        let progress_cb = |progress| self.import_progress.report(progress);
        let options = neb_ingest::ExecuteOptions {
            selected_sources: parse_selected_sources(params)?,
            backup_destination: parse_backup_destination(params)?,
            include_likely_duplicates: import_flag(params, "include_likely_duplicates", false)?,
            progress: Some(&progress_cb),
            cancel: Some(&self.import_progress.cancel),
        };
        // The capability probe itself writes a temporary object. Reject a
        // stale target or invalid subset before even opening its writer.
        let mut ingest = self
            .ingest
            .lock()
            .map_err(|_| anyhow!("Import state unavailable"))?;
        let matches = ingest.reviewed_remote_matches(
            plan_id,
            &source.id,
            &library.source_prefix,
            &options,
        )?;
        let revision = ingest.reviewed_connection(plan_id, &library.id)?;
        // A later import can republish the same key at exactly the old size.
        // Recheck the catalog under the scan lease before any remote access.
        self.core.validate_import_matches(&library.id, &matches)?;
        let writer = self
            .storage
            .lock()
            .map_err(|_| anyhow!("Storage state unavailable"))?
            .open_reviewed_writer(&source.id, revision)?;
        let capability = writer.capability_at(&library.source_prefix);
        match capability {
            neb_storage::WriteCapability::Verified => {}
            neb_storage::WriteCapability::Unsupported => {
                anyhow::bail!(
                    "E_UNSUPPORTED: {} does not support safe non-overwriting writes",
                    source.name
                );
            }
            neb_storage::WriteCapability::Unverified => {
                // Verify safe non-overwriting write support automatically in-place
                // inside the target library prefix before uploading any asset.
                let check = writer.probe_at(&library.source_prefix);
                if check.write_capability != "verified" {
                    anyhow::bail!(
                        "{}",
                        check.error.unwrap_or_else(|| format!(
                            "E_WRITE_UNVERIFIED: Cannot safely write to {}",
                            source.name
                        ))
                    );
                }
            }
        }
        let (outcome, source_scope) = ingest.execute_remote_scoped(plan_id, &writer, options)?;
        drop(ingest);
        let mut result = serde_json::to_value(&outcome)?;
        result["library_id"] = json!(library.id);
        // Register published files directly from known keys and sizes; no rescan.
        let mut registered = 0;
        let mut errors = Vec::new();
        let mut copied_xmp = HashMap::new();
        let mut sidecars = import_sidecar::SidecarIndex::default();
        let mut new_assets: Vec<(String, String)> = Vec::new();
        for item in outcome
            .items
            .iter()
            .filter(|item| matches!(item.status.as_str(), "copied" | "duplicate"))
        {
            let extension = Path::new(&item.destination)
                .extension()
                .and_then(|v| v.to_str())
                .unwrap_or_default()
                .to_ascii_lowercase();
            if extension == "xmp" {
                sidecars.insert(item.destination.clone());
                copied_xmp.insert(item.destination.as_str(), item);
                continue;
            }
            if item.status != "copied" || neb_core::image_kind(&extension).is_none() {
                continue;
            }
            match self.register_uploaded_asset(library, item, &extension) {
                Ok((asset, is_new)) => {
                    registered += 1;
                    if is_new {
                        new_assets.push((asset.id, item.destination.clone()));
                    }
                }
                Err(error) => {
                    errors.push(json!({"path":item.destination,"message":format!("{error:#}")}))
                }
            }
        }
        if !new_assets.is_empty() && !copied_xmp.is_empty() {
            let mut parsed_cache: HashMap<String, Option<neb_core::xmp::SidecarData>> =
                HashMap::new();
            for (asset_id, dest_key) in new_assets {
                let item = match sidecars.resolve(&dest_key) {
                    Ok(Some(key)) => copied_xmp[key],
                    Ok(None) => continue,
                    Err(error) => {
                        errors.push(json!({"path":dest_key,"message":format!("{error:#}")}));
                        continue;
                    }
                };
                let parsed = parsed_cache
                    .entry(item.destination.clone())
                    .or_insert_with(|| {
                        import_sidecar::read_published(
                            &source_scope,
                            Path::new(&outcome.source),
                            item,
                            || {
                                Ok(writer
                                    .read_sidecar(&item.destination, neb_core::xmp::MAX_XMP_BYTES)?
                                    .map(|sidecar| sidecar.bytes))
                            },
                        )
                        .map_err(|error| {
                            errors.push(
                                json!({"path":item.destination,"message":format!("{error:#}")}),
                            )
                        })
                        .ok()
                    });
                if let Some(sidecar) = parsed {
                    if let Err(error) = self.core.apply_initial_remote_sidecar(
                        &asset_id,
                        &library.id,
                        sidecar.clone(),
                    ) {
                        errors
                            .push(json!({"path":item.destination,"message":format!("{error:#}")}));
                    }
                }
            }
        }
        result["indexing"] = json!({"indexed":registered,"skipped":0,"errors":errors});
        match self.record_batch(library, &result, params.get("card_id")) {
            Ok(batch) => result["batch"] = serde_json::to_value(batch)?,
            Err(error) => result["batch_error"] = json!(format!("{error:#}")),
        }
        Ok(result)
    }

    fn register_uploaded_asset(
        &self,
        library: &Library,
        item: &neb_ingest::ItemResult,
        extension: &str,
    ) -> Result<(neb_core::Asset, bool)> {
        let digest = item
            .sha256
            .as_deref()
            .context("E_CHECKSUM: Upload receipt has no SHA-256")?;
        let cache_name = format!(
            "{}.{extension}",
            hex::encode(Sha256::digest(format!("{}:{digest}", item.destination)))
        );
        let register = || {
            self.core.register_remote_publication(
                &library.id,
                &item.destination,
                &cache_name,
                item.size,
                digest,
            )
        };
        // The scan lease already excludes concurrent registrations. Serialize
        // a replacement with downloads and refreshes of the existing asset.
        if let Some(id) = self
            .core
            .remote_id_for_key(&library.id, &item.destination)?
        {
            self.with_asset_operation(&id, register)
        } else {
            register()
        }
    }

    fn record_batch(
        &self,
        library: &Library,
        result: &Value,
        card: Option<&Value>,
    ) -> Result<neb_core::ImportBatch> {
        let batch = self.batch_metadata(library, result, card)?;
        // Remote receipts use location keys. Local rows are tagged by the
        // exact id and stamp accepted by the import indexer.
        let copied: Vec<(String, String)> = result
            .get("items")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|item| item.get("status").and_then(Value::as_str) == Some("copied"))
            .filter_map(|item| {
                Some((
                    item.get("destination")?.as_str()?.to_owned(),
                    item.get("sha256")?.as_str()?.to_owned(),
                ))
            })
            .collect();
        self.core.record_import_batch(&batch, &copied)
    }

    fn batch_metadata(
        &self,
        library: &Library,
        result: &Value,
        card: Option<&Value>,
    ) -> Result<neb_core::ImportBatch> {
        let card_id = match card.and_then(Value::as_str) {
            Some(id) => Some(self.core.card(id)?.id),
            None => None,
        };
        let count = |key: &str| result.get(key).and_then(Value::as_u64).unwrap_or(0);
        let text = |key: &str| {
            result
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        Ok(neb_core::ImportBatch {
            id: text("id"),
            library_id: library.id.clone(),
            card_id,
            source: text("source"),
            rules: result.get("rules").cloned().unwrap_or_else(|| json!({})),
            started_at: text("started_at"),
            finished_at: result
                .get("finished_at")
                .and_then(Value::as_str)
                .map(str::to_owned),
            status: text("status"),
            copied: count("copied"),
            duplicates: count("duplicates"),
            failed: count("failed"),
            asset_count: 0,
        })
    }

    fn source(&self, id: &str) -> Result<StorageConfig> {
        self.storage
            .lock()
            .map_err(|_| anyhow!("Storage state unavailable"))?
            .list()
            .into_iter()
            .find(|source| source.id == id)
            .context("E_NOT_FOUND: Storage source does not exist")
    }

    fn library_value(&self, library: &Library) -> Result<Value> {
        let mut value = serde_json::to_value(library)?;
        let source = library
            .storage_id
            .as_deref()
            .map(|id| self.source(id))
            .transpose()?;
        value["source_kind"] = json!(source.as_ref().map(|s| s.kind.as_str()).unwrap_or("local"));
        value["source_name"] = json!(source
            .as_ref()
            .map(|s| s.name.as_str())
            .unwrap_or("本地目录"));
        value["source_endpoint"] = json!(source
            .as_ref()
            .map(|s| s.endpoint.as_str())
            .unwrap_or(&library.root));
        // A folder source can be a share. Do not use existence, volume or
        // relocation probes to determine a network library's status.
        let network_folder = source.as_ref().is_none_or(|s| s.kind == "local")
            && neb_core::is_network_path(&library.root);
        let availability = match source.as_ref() {
            Some(s) if s.kind != "local" => s.availability.clone(),
            _ if network_folder => {
                value["network_path"] = json!(true);
                "unchecked".to_owned()
            }
            _ if Path::new(&library.root).is_dir() => "online".to_owned(),
            _ => "offline".to_owned(),
        };
        value["connected"] = json!(availability == "online");
        value["availability"] = json!(availability);
        if let Some(s) = source.as_ref().filter(|s| s.kind != "local") {
            value["source_revision"] = json!(s.revision);
            if let Ok(storage) = self.storage.lock() {
                value["write_capability"] = json!(storage
                    .write_capability_at(&s.id, &library.source_prefix)
                    .as_str());
            }
        }
        if !network_folder && source.as_ref().is_none_or(|s| s.kind == "local") {
            let (removable, volume_label, relocatable_path) =
                detect_removable_library_mount(&library.root, availability == "online");
            value["removable"] = json!(removable);
            if let Some(label) = volume_label {
                value["volume_label"] = json!(label);
            }
            if let Some(candidate) = relocatable_path {
                value["relocatable_path"] = json!(candidate);
            }
        }
        Ok(value)
    }

    fn library_list(&self) -> Result<Value> {
        let summaries = self.core.library_summaries()?;
        let empty = json!({"asset_count": 0, "latest_capture": null, "cover_asset_ids": []});
        self.core
            .libraries()?
            .iter()
            .map(|library| {
                let mut value = self.library_value(library)?;
                let summary = summaries.get(&library.id).unwrap_or(&empty);
                for key in ["asset_count", "latest_capture", "cover_asset_ids"] {
                    value[key] = summary[key].clone();
                }
                Ok(value)
            })
            .collect::<Result<Vec<_>>>()
            .map(|libraries| json!(libraries))
    }

    fn add_library(&self, params: &Value) -> Result<Value> {
        let name = string(params, "name")?;
        let pair = params
            .get("pair_raw_jpeg")
            .map(|value| {
                value
                    .as_bool()
                    .context("E_INVALID: pair_raw_jpeg must be boolean")
            })
            .transpose()?
            .unwrap_or(false);
        if params.get("storage_id").and_then(Value::as_str).is_none() {
            let root = string(params, "root")?;
            return self.library_value(&self.core.add_library_with_options(
                name,
                Path::new(root),
                pair,
            )?);
        }
        let source = self.source(string(params, "storage_id")?)?;
        let prefix = params
            .get("prefix")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim_end_matches('/');
        neb_storage::validate_key(prefix, true)?;
        if let Some(library) = self.core.libraries()?.into_iter().find(|library| {
            library.storage_id.as_deref() == Some(&source.id) && library.source_prefix == prefix
        }) {
            return self.library_value(&library);
        }
        let root = self.source_library_root(&source, prefix)?;
        let library = self.core.add_library_with_options(name, &root, pair)?;
        let library = {
            let _attach = (source.kind == "local" && library.storage_id.is_none())
                .then(|| try_attach_local_library(&self.data_dir, &library.id))
                .transpose()?;
            self.core.bind_storage(&library.id, &source.id, prefix)?
        };
        self.library_value(&library)
    }

    fn source_library_root(&self, source: &StorageConfig, prefix: &str) -> Result<PathBuf> {
        if source.kind == "local" {
            self.storage
                .lock()
                .map_err(|_| anyhow!("Storage state unavailable"))?
                .local_root(&source.id, prefix)
        } else {
            let root = self
                .cache_root
                .join(&source.id)
                .join(hex::encode(Sha256::digest(prefix.as_bytes())));
            fs::create_dir_all(&root).context("E_IO: Cannot create remote library cache")?;
            Ok(root)
        }
    }

    fn update_library(&self, params: Value) -> Result<Value> {
        #[derive(Deserialize)]
        struct Update {
            id: String,
            name: Option<String>,
            pair_raw_jpeg: Option<bool>,
            storage_id: Option<String>,
            source_prefix: Option<String>,
            root: Option<String>,
        }
        let update: Update =
            serde_json::from_value(params).context("E_INVALID: Invalid library update")?;
        let previous = self.core.library(&update.id)?;
        if let Some(root) = update.root {
            ensure!(
                update.storage_id.is_none(),
                "E_INVALID: Choose a local directory or a remote storage source"
            );
            return self.library_value(&self.core.update_local_library(
                &update.id,
                update.name.as_deref(),
                update.pair_raw_jpeg,
                Path::new(&root),
            )?);
        }
        let source_id = update
            .storage_id
            .as_deref()
            .or(previous.storage_id.as_deref());
        let prefix = update
            .source_prefix
            .as_deref()
            .unwrap_or(&previous.source_prefix)
            .trim_end_matches('/');
        neb_storage::validate_key(prefix, true)?;
        let changed =
            source_id != previous.storage_id.as_deref() || prefix != previous.source_prefix;
        let resolved = if changed {
            let source_id = source_id
                .context("E_INVALID: Select a storage source before changing its directory")?;
            let source = self.source(source_id)?;
            Some((self.source_library_root(&source, prefix)?, source_id))
        } else {
            None
        };
        let binding = resolved
            .as_ref()
            .map(|(root, source)| (root.as_path(), *source, prefix));
        let library = self.core.update_library(
            &update.id,
            update.name.as_deref(),
            update.pair_raw_jpeg,
            binding,
        )?;
        self.library_value(&library)
    }

    fn check_scan_binding(&self, expected: &Library) -> Result<()> {
        let current = self.core.library(&expected.id)?;
        ensure!(
            current.root == expected.root
                && current.storage_id == expected.storage_id
                && current.source_prefix == expected.source_prefix,
            "E_CONFLICT: Library location changed during scanning; retry the scan"
        );
        Ok(())
    }

    fn scan_library(&self, id: &str, quick: bool) -> Result<Value> {
        // Two paginated scans must not mark each other missing. This lease is
        // separate from asset/rebind leases, which are free during network I/O.
        let _scan = process_scoped_lock(&self.data_dir, "scan-locks", id, true)?;
        let library = self.core.library(id)?;
        let source = library
            .storage_id
            .as_deref()
            .map(|id| self.source(id))
            .transpose()?;
        let tracker = self.scan_progress.entry(id);
        let guard = ActiveScanGuard::begin(Arc::clone(&tracker));
        guard.update(neb_core::ScanProgress {
            library_id: id.to_owned(),
            phase: "discovering".to_owned(),
            discovered: 0,
            processed: 0,
            indexed: 0,
            skipped: 0,
            total: 0,
            current_folder: String::new(),
        });
        if source.as_ref().is_none_or(|source| source.kind == "local") {
            // Shared library lock blocks structural rebind/remove while letting
            // asset previews and browsing continue live during large scans.
            let _library = process_library_lock(&self.data_dir, id, false)?;
            self.check_scan_binding(&library)?;
            let report = if quick {
                self.core
                    .scan_changed_dirs(id, Some(&tracker.cancel), |progress| {
                        guard.update(progress);
                    })?
            } else {
                self.core
                    .scan_with_progress(id, Some(&tracker.cancel), |progress| {
                        guard.update(progress);
                    })?
            };
            return Ok(serde_json::to_value(report)?);
        }
        let source = source.expect("remote source checked above");
        let browser = self
            .storage
            .lock()
            .map_err(|_| anyhow!("Storage state unavailable"))?
            .open_browser(&source.id)?;
        let mut pending = VecDeque::from([library.source_prefix.clone()]);
        let mut seen = HashSet::new();
        let mut keys = Vec::new();
        let mut xmp_keys = import_sidecar::SidecarIndex::default();
        let mut new_remote_assets: Vec<(String, String)> = Vec::new();
        let (mut indexed, mut skipped, mut entries_seen, mut pages_seen) =
            (0usize, 0usize, 0usize, 0usize);
        let mut errors = Vec::new();
        while let Some(prefix) = pending.pop_front() {
            if guard.is_cancelled() {
                let _ = self.flush_remote_scan_sidecars(
                    &library,
                    id,
                    &browser,
                    &xmp_keys,
                    &mut new_remote_assets,
                    &mut errors,
                );
                return Ok(
                    json!({"indexed":indexed,"skipped":skipped,"errors":errors,"partial":true,"cancelled":true,"source_kind":source.kind,"cached_on_demand":true}),
                );
            }
            if !seen.insert(prefix.clone()) {
                continue;
            }
            ensure!(
                seen.len() <= 2048,
                "E_LIMIT: Remote scan exceeds 2048 directories; choose a smaller library folder"
            );
            let folder_label = prefix
                .strip_prefix(&library.source_prefix)
                .unwrap_or(&prefix)
                .trim_start_matches('/')
                .to_owned();
            guard.update(neb_core::ScanProgress {
                library_id: id.to_owned(),
                phase: "indexing".to_owned(),
                discovered: entries_seen,
                processed: indexed + skipped,
                indexed,
                skipped,
                total: 0,
                current_folder: folder_label.clone(),
            });
            let mut cursor = None;
            let mut cursors = HashSet::new();
            loop {
                if guard.is_cancelled() {
                    let _ = self.flush_remote_scan_sidecars(
                        &library,
                        id,
                        &browser,
                        &xmp_keys,
                        &mut new_remote_assets,
                        &mut errors,
                    );
                    return Ok(
                        json!({"indexed":indexed,"skipped":skipped,"errors":errors,"partial":true,"cancelled":true,"source_kind":source.kind,"cached_on_demand":true}),
                    );
                }
                pages_seen += 1;
                ensure!(pages_seen<=4096,"E_LIMIT: Remote scan exceeds 4096 pages; partial index retained, missing state unchanged");
                // Network enumeration owns a snapshot, never the storage registry
                // or catalog/library locks needed by unrelated local browsing.
                let page = match browser.browse(&prefix, 1000, cursor.as_deref()) {
                    Ok(page) => page,
                    Err(error) if indexed > 0 => {
                        let _ = self.flush_remote_scan_sidecars(
                            &library,
                            id,
                            &browser,
                            &xmp_keys,
                            &mut new_remote_assets,
                            &mut errors,
                        );
                        errors.push(json!({"path":prefix,"message":format!("{error:#}")}));
                        return Ok(
                            json!({"indexed":indexed,"skipped":skipped,"errors":errors,"partial":true,"source_kind":source.kind,"cached_on_demand":true}),
                        );
                    }
                    Err(error) => return Err(error),
                };
                {
                    let _library = process_library_lock(&self.data_dir, id, true)?;
                    self.check_scan_binding(&library)?;
                    for entry in page.entries {
                        entries_seen += 1;
                        ensure!(entries_seen<=50_000,"E_LIMIT: Remote scan exceeds 50000 entries; choose a smaller library folder");
                        neb_storage::validate_key(&entry.key, false)?;
                        ensure!(
                            library.source_prefix.is_empty()
                                || entry
                                    .key
                                    .starts_with(&format!("{}/", library.source_prefix)),
                            "E_PATH: Remote entry escaped the library folder"
                        );
                        if entry.is_dir {
                            pending.push_back(entry.key);
                            continue;
                        }
                        let extension = Path::new(&entry.key)
                            .extension()
                            .and_then(|v| v.to_str())
                            .unwrap_or_default()
                            .to_ascii_lowercase();
                        if extension == "xmp" {
                            xmp_keys.insert(entry.key);
                            skipped += 1;
                            continue;
                        }
                        if neb_core::image_kind(&extension).is_none() {
                            skipped += 1;
                            continue;
                        }
                        let cache_name = format!(
                            "{}.{}",
                            hex::encode(Sha256::digest(
                                format!("{}:{}", entry.key, entry.size).as_bytes()
                            )),
                            extension
                        );
                        match self
                            .core
                            .register_remote_asset_status(id, &entry.key, &cache_name, entry.size)
                            .and_then(|(asset, is_new)| {
                                self.core.set_remote_created_at(
                                    &asset.id,
                                    entry.created_at.as_deref(),
                                )?;
                                Ok((asset, is_new))
                            }) {
                            Ok((asset, is_new)) => {
                                indexed += 1;
                                if is_new {
                                    new_remote_assets.push((asset.id, entry.key.clone()));
                                }
                                keys.push(entry.key);
                            }
                            Err(error) => errors
                                .push(json!({"path":entry.key,"message":format!("{error:#}")})),
                        }
                    }
                }
                guard.update(neb_core::ScanProgress {
                    library_id: id.to_owned(),
                    phase: "indexing".to_owned(),
                    discovered: entries_seen,
                    processed: indexed + skipped,
                    indexed,
                    skipped,
                    total: 0,
                    current_folder: folder_label.clone(),
                });
                let Some(next) = page.next_cursor else {
                    break;
                };
                ensure!(
                    cursors.insert(next.clone()),
                    "E_PROTOCOL: Remote server repeated a pagination cursor"
                );
                cursor = Some(next);
            }
            self.flush_remote_scan_sidecars(
                &library,
                id,
                &browser,
                &xmp_keys,
                &mut new_remote_assets,
                &mut errors,
            )?;
            xmp_keys.clear();
        }
        guard.update(neb_core::ScanProgress {
            library_id: id.to_owned(),
            phase: "finalizing".to_owned(),
            discovered: entries_seen,
            processed: indexed + skipped,
            indexed,
            skipped,
            total: indexed + skipped,
            current_folder: String::new(),
        });
        if errors.is_empty() {
            let _library = process_library_lock(&self.data_dir, id, true)?;
            self.check_scan_binding(&library)?;
            self.core.finish_remote_scan(id, &keys)?;
        }
        Ok(
            json!({"indexed":indexed,"skipped":skipped,"errors":errors,"source_kind":source.kind,"cached_on_demand":true}),
        )
    }

    fn flush_remote_scan_sidecars(
        &self,
        library: &Library,
        id: &str,
        browser: &neb_storage::StorageBrowser,
        xmp_keys: &import_sidecar::SidecarIndex,
        new_remote_assets: &mut Vec<(String, String)>,
        errors: &mut Vec<Value>,
    ) -> Result<()> {
        if new_remote_assets.is_empty() {
            return Ok(());
        }
        let batch = std::mem::take(new_remote_assets);
        if xmp_keys.is_empty() {
            return Ok(());
        }
        let mut parsed_cache: HashMap<String, Option<neb_core::xmp::SidecarData>> = HashMap::new();
        for (asset_id, source_key) in batch {
            let sidecar_key = match xmp_keys.resolve(&source_key) {
                Ok(Some(key)) => key.to_owned(),
                Ok(None) => continue,
                Err(error) => {
                    errors.push(json!({"path":source_key,"message":format!("{error:#}")}));
                    continue;
                }
            };
            let parsed = parsed_cache
                .entry(sidecar_key.clone())
                .or_insert_with(|| {
                    let bytes = (0..2).find_map(|_| {
                        browser
                            .read_sidecar(&sidecar_key, neb_core::xmp::MAX_XMP_BYTES)
                            .ok()
                            .flatten()
                    })?;
                    neb_core::xmp::parse_xmp_bytes(&bytes).ok()
                })
                .clone();
            if let Some(sidecar) = parsed {
                let _library = process_library_lock(&self.data_dir, id, true)?;
                self.check_scan_binding(library)?;
                let _ = self
                    .core
                    .apply_initial_remote_sidecar(&asset_id, id, sidecar);
            }
        }
        Ok(())
    }

    fn dispatch(&self, command: &str, params: Value) -> Result<Value> {
        if command == "asset.xmp.write" {
            return self.write_xmp_sidecars(params);
        }
        if command == "asset.xmp.read" {
            return self.read_xmp_sidecars(params);
        }
        if command == "asset.mark_batch" {
            let (result, changed) = self.core.mark_batch_with_effects(params)?;
            self.enqueue_remote_xmp_if_enabled(&changed, false);
            return Ok(result);
        }
        if command == "asset.keywords.set" {
            let (value, changed) = self.core.set_keywords_with_effects(params)?;
            self.enqueue_remote_xmp_if_enabled(&changed, true);
            return Ok(value);
        }
        if command == "edit.analyze" {
            let asset_id = string(&params, "id")?.to_owned();
            let asset = self.core.asset(&asset_id)?;
            ensure!(
                asset.kind != "video",
                "E_UNSUPPORTED: 视频暂不支持图像诊断分析"
            );
            if asset.source_key.is_none() {
                return self.core.dispatch(command, params);
            }
            let base_img =
                self.render_preview_with_mode(&asset, PreviewTier::T1024, true, false)?;
            let optical = neb_core::analyze_optical_jpeg(
                &base_img.jpeg,
                &asset.metadata,
                &asset.kind,
                &asset.extension,
            )?;
            let proxy = neb_core::render_ai_proxy_from_jpeg(
                &base_img.jpeg,
                base_img.source.clone(),
                asset.effective_edit().as_ref(),
                None,
                neb_core::AiProxyProfile::AiTriage,
                false,
                &asset.metadata,
                None,
            )?;
            return Ok(json!({
                "id": asset.id,
                "analysis": proxy.analysis,
                "optical": optical,
            }));
        }
        if command == "edit.auto" {
            let asset_id = string(&params, "id")?.to_owned();
            let asset = self.core.asset(&asset_id)?;
            ensure!(
                asset.kind != "video",
                "E_UNSUPPORTED: 视频暂不支持一键智能编辑"
            );
            let should_apply = params.get("apply").and_then(Value::as_bool).unwrap_or(true);
            let mut result = if asset.source_key.is_none() {
                self.core.dispatch(command, params)?
            } else {
                let actions: Vec<String> = params
                    .get("actions")
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .unwrap_or_default();
                let options = neb_core::AutoEditOptions {
                    actions,
                    style: neb_core::AutoStyle::parse(params.get("style").and_then(Value::as_str)),
                    strength: params
                        .get("strength")
                        .and_then(Value::as_f64)
                        .unwrap_or(80.0)
                        .clamp(0.0, 100.0),
                    target_param: params
                        .get("target_param")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    force_optics_on_jpeg: params
                        .get("force_optics_on_jpeg")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                };
                let base_img =
                    self.render_preview_with_mode(&asset, PreviewTier::T1024, true, false)?;
                let optical = neb_core::analyze_optical_jpeg(
                    &base_img.jpeg,
                    &asset.metadata,
                    &asset.kind,
                    &asset.extension,
                )?;
                let base_recipe = asset.effective_edit().unwrap_or_default();
                let aspect = match (asset.width, asset.height) {
                    (Some(w), Some(h)) if w > 0 && h > 0 => (w as f64) / (h as f64),
                    _ => (optical.analyzed_width as f64) / (optical.analyzed_height.max(1) as f64),
                };
                let report = neb_core::run_auto_edit(
                    &base_recipe,
                    &optical,
                    &asset.metadata,
                    aspect,
                    &options,
                );
                if should_apply {
                    self.core
                        .dispatch("edit.set", json!({"id": asset_id, "recipe": report.recipe}))?;
                }
                json!({
                    "id": asset_id,
                    "applied": should_apply,
                    "recipe": report.recipe,
                    "applied_actions": report.applied_actions,
                    "skipped": report.skipped,
                    "optical": report.analysis,
                })
            };
            if should_apply {
                self.previews
                    .remove_prefix(&format!("preview-v3:{asset_id}:"));
                self.enqueue_remote_xmp_if_enabled(std::slice::from_ref(&asset_id), false);
            }
            if let Some(obj) = result.as_object_mut() {
                obj.insert(
                    "asset".to_owned(),
                    self.asset_value(&self.core.asset(&asset_id)?)?,
                );
                obj.insert(
                    "engines".to_owned(),
                    json!({
                        "level": self.ai_packs.active_engine_for(neb_core::AiPackCategory::Level),
                        "tone": self.ai_packs.active_engine_for(neb_core::AiPackCategory::Tone),
                        "denoise": self.ai_packs.active_engine_for(neb_core::AiPackCategory::Denoise),
                    }),
                );
            }
            return Ok(result);
        }
        if command == "edit.semantic_masks" {
            let id = string(&params, "id")?;
            let source_mode = params
                .get("source")
                .and_then(Value::as_str)
                .and_then(neb_core::AiProxySource::parse)
                .unwrap_or(neb_core::AiProxySource::Auto);
            let asset = self.core.asset(id)?;
            ensure!(
                asset.kind != "video",
                "E_UNSUPPORTED: 视频暂不支持语义分割蒙版"
            );
            let sem_ctx = neb_core::AiSemanticMaskContext {
                ai_packs: &self.ai_packs,
                source_fingerprint: format!(
                    "{}:{}:{}",
                    asset.id, asset.size, asset.modified_at
                ),
                decode_source: if asset.source_key.is_none() {
                    "local"
                } else {
                    "remote"
                },
                allow_compute: true,
            };
            let (report, source_kind) = if asset.source_key.is_none() {
                let path = self.core.local_original_path(id)?;
                neb_core::detect_semantic_masks_file(&path, source_mode, &sem_ctx)?
            } else {
                let base_img =
                    self.render_preview_with_mode(&asset, PreviewTier::P2560, true, false)?;
                neb_core::detect_semantic_masks_from_jpeg(
                    &base_img.jpeg,
                    base_img.source.clone(),
                    &sem_ctx,
                )?
            };
            return Ok(json!({
                "id": id,
                "source_kind": source_kind,
                "semantic_masks": report,
            }));
        }
        if command == "ai.packs.list" {
            let verify = params
                .get("verify")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let implemented_only = params
                .get("implemented_only")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            return Ok(serde_json::to_value(
                self.ai_packs.snapshot_filtered(verify, implemented_only)?,
            )?);
        }
        if command == "ai.packs.verify" {
            let implemented_only = params
                .get("implemented_only")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            return Ok(serde_json::to_value(
                self.ai_packs.snapshot_filtered(true, implemented_only)?,
            )?);
        }
        if command == "ai.packs.install" {
            let pack_id = string(&params, "id")?;
            let path = PathBuf::from(string(&params, "path")?);
            let expected_sha256 = params.get("expected_sha256").and_then(Value::as_str);
            let implemented_only = params
                .get("implemented_only")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let pack = self
                .ai_packs
                .install_from_file(pack_id, &path, expected_sha256)?;
            self.core.clear_preview_memory();
            self.previews.clear();
            let snapshot = self.ai_packs.snapshot_filtered(false, implemented_only)?;
            return Ok(json!({
                "pack": pack,
                "snapshot": snapshot,
            }));
        }
        if command == "ai.packs.remove" {
            let pack_id = string(&params, "id")?;
            let implemented_only = params
                .get("implemented_only")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let pack = self.ai_packs.remove(pack_id)?;
            self.core.clear_preview_memory();
            self.previews.clear();
            let snapshot = self.ai_packs.snapshot_filtered(false, implemented_only)?;
            return Ok(json!({
                "pack": pack,
                "snapshot": snapshot,
            }));
        }
        if command == "ai.runtime.install" {
            let path = PathBuf::from(string(&params, "path")?);
            let runtime = self.ai_packs.install_runtime_from_file(&path)?;
            self.core.clear_preview_memory();
            self.previews.clear();
            let snapshot = self.ai_packs.snapshot_filtered(false, true)?;
            return Ok(json!({
                "runtime": runtime,
                "snapshot": snapshot,
            }));
        }
        if command == "ai.runtime.remove" {
            let runtime = self.ai_packs.remove_runtime()?;
            self.core.clear_preview_memory();
            self.previews.clear();
            let snapshot = self.ai_packs.snapshot_filtered(false, true)?;
            return Ok(json!({
                "runtime": runtime,
                "snapshot": snapshot,
            }));
        }
        if command == "asset.super_res" {
            let id = string(&params, "id")?;
            let options = parse_super_res_options(&params)?;
            return self.super_res_with_progress_inner(id, options, None, |_| {});
        }
        if command == "edit.batch_auto" {
            let ids: Vec<String> = params
                .get("ids")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default();
            ensure!(
                (1..=1000).contains(&ids.len()),
                "E_INVALID: A batch must contain 1 to 1000 assets"
            );
            let mut unique_ids = Vec::with_capacity(ids.len());
            for raw_id in &ids {
                if !unique_ids.contains(raw_id) {
                    unique_ids.push(raw_id.clone());
                }
            }
            let actions: Vec<String> = params
                .get("actions")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default();
            let options = neb_core::AutoEditOptions {
                actions,
                style: neb_core::AutoStyle::parse(params.get("style").and_then(Value::as_str)),
                strength: params
                    .get("strength")
                    .and_then(Value::as_f64)
                    .unwrap_or(80.0)
                    .clamp(0.0, 100.0),
                target_param: None,
                force_optics_on_jpeg: params
                    .get("force_optics_on_jpeg")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            };
            let label = params
                .get("label")
                .and_then(Value::as_str)
                .unwrap_or("批量一键优化");
            let source = params
                .get("source")
                .and_then(Value::as_str)
                .unwrap_or("auto");

            let mut computed = Vec::new();
            let mut skipped = Vec::new();
            for asset_id in &unique_ids {
                let asset = self.core.asset(asset_id)?;
                if asset.kind == "video" {
                    skipped.push(asset_id.clone());
                    continue;
                }
                let optical = if asset.source_key.is_none() {
                    let path = self.core.local_original_path(asset_id)?;
                    neb_core::analyze_optical_file(
                        &path,
                        &asset.metadata,
                        &asset.kind,
                        &asset.extension,
                    )?
                } else {
                    let base_img =
                        self.render_preview_with_mode(&asset, PreviewTier::T1024, true, false)?;
                    neb_core::analyze_optical_jpeg(
                        &base_img.jpeg,
                        &asset.metadata,
                        &asset.kind,
                        &asset.extension,
                    )?
                };
                let base_recipe = asset.effective_edit().unwrap_or_default();
                let aspect = match (asset.width, asset.height) {
                    (Some(w), Some(h)) if w > 0 && h > 0 => (w as f64) / (h as f64),
                    _ => (optical.analyzed_width as f64) / (optical.analyzed_height.max(1) as f64),
                };
                let report = neb_core::run_auto_edit(
                    &base_recipe,
                    &optical,
                    &asset.metadata,
                    aspect,
                    &options,
                );
                computed.push((asset_id.clone(), Some(report.recipe)));
            }
            let value = self
                .core
                .commit_edit_batch_recipes(&computed, &skipped, label, source)?;
            for (asset_id, _) in &computed {
                self.previews
                    .remove_prefix(&format!("preview-v3:{asset_id}:"));
            }
            let updated_ids: Vec<String> = computed.into_iter().map(|(id, _)| id).collect();
            self.enqueue_remote_xmp_if_enabled(&updated_ids, false);
            return Ok(value);
        }
        if matches!(command, "edit.set" | "edit.reset") {
            let asset_id = string(&params, "id")?.to_owned();
            let dispatched = self.core.dispatch(command, params)?;
            self.previews
                .remove_prefix(&format!("preview-v3:{asset_id}:"));
            self.enqueue_remote_xmp_if_enabled(std::slice::from_ref(&asset_id), false);
            let mut out = self.asset_value(&self.core.asset(&asset_id)?)?;
            if let (Some(src), Some(dst)) = (dispatched.as_object(), out.as_object_mut()) {
                for key in ["edit_hash", "clamped_fields", "blocked_locked_fields"] {
                    if let Some(val) = src.get(key) {
                        dst.insert(key.to_owned(), val.clone());
                    }
                }
            }
            return Ok(out);
        }
        if command == "edit.batch_apply" {
            let value = self.core.dispatch(command, params)?;
            let ids: Vec<String> = value
                .get("updated_ids")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default();
            for asset_id in &ids {
                self.previews
                    .remove_prefix(&format!("preview-v3:{asset_id}:"));
            }
            if !ids.is_empty() {
                self.enqueue_remote_xmp_if_enabled(&ids, false);
            }
            return Ok(value);
        }
        if command == "edit.batch_undo" {
            let mut value = self.core.dispatch(command, params)?;
            if let Some(ids) = value
                .get("restored_ids")
                .and_then(|v| serde_json::from_value::<Vec<String>>(v.clone()).ok())
            {
                for asset_id in &ids {
                    self.previews
                        .remove_prefix(&format!("preview-v3:{asset_id}:"));
                }
                if !ids.is_empty() {
                    self.enqueue_remote_xmp_if_enabled(&ids, false);
                }
            }
            if let Some(obj) = value.as_object_mut() {
                obj.remove("restored_ids");
            }
            return Ok(value);
        }
        if command == "edit.snapshot.restore" {
            let value = self.core.dispatch(command, params)?;
            if let Some(asset_id) = value.get("id").and_then(Value::as_str) {
                self.previews
                    .remove_prefix(&format!("preview-v3:{asset_id}:"));
                self.enqueue_remote_xmp_if_enabled(&[asset_id.to_owned()], false);
                return self.asset_value(&self.core.asset(asset_id)?);
            }
            return Ok(value);
        }
        if command.starts_with("edit.")
            || matches!(
                command,
                "workflow.list" | "workflow.get" | "workflow.create" | "workflow.update"
            )
        {
            return self.core.dispatch(command, params);
        }
        if matches!(
            command,
            "asset.trash"
                | "asset.restore"
                | "xmp.policy.get"
                | "xmp.policy.set"
                | "collection.list"
                | "collection.get"
                | "collection.create"
                | "collection.update"
                | "collection.delete"
                | "collection.add_assets"
                | "collection.remove_assets"
                | "library.keywords"
        ) {
            let mut value = self.core.dispatch(command, params)?;
            if let Some(obj) = value.as_object_mut() {
                obj.remove("crop_changed_ids");
            }
            return Ok(value);
        }
        if asset_catalog_query(command) || matches!(command, "file.open" | "file.siblings") {
            return self.core.dispatch(command, params);
        }
        if command.starts_with("asset.") {
            return self.asset_dispatch(command, params);
        }
        if command.starts_with("cache.") {
            return self.cache_dispatch(command, params);
        }
        match command {
            "library.list" => self.library_list(),
            "library.add" => self.add_library(&params),
            "library.update" => self.update_library(params),
            "library.relocate" => {
                let id = string(&params, "id")?;
                let root = string(&params, "root")?;
                let relocated = self.core.relocate_local_library(id, Path::new(root))?;
                self.library_value(&relocated)
            }
            "library.remove" => {
                let id = string(&params, "id")?;
                Ok(json!({"id":id,"removed_assets":self.core.remove_library(id)?}))
            }
            "library.scan" => self.scan_library(string(&params, "library_id")?, false),
            "library.scan_quick" => self.scan_library(string(&params, "library_id")?, true),
            "library.scan.status" => Ok(self.scan_progress.status(string(&params, "library_id")?)),
            "library.scan.cancel" => Ok(self.scan_progress.cancel(string(&params, "library_id")?)),
            "library.folders" => self.core.dispatch(command, params),
            "library.capture_index.status" => {
                self.capture_index_status(string(&params, "library_id")?)
            }
            "library.capture_index.start" => {
                self.start_capture_index(string(&params, "library_id")?)
            }
            "library.fingerprint.status" => self.fingerprint_status(string(&params, "library_id")?),
            "library.fingerprint.start" => self.start_fingerprints(string(&params, "library_id")?),
            "library.fingerprint.cancel" => {
                self.cancel_fingerprints(string(&params, "library_id")?, string(&params, "job_id")?)
            }
            "library.capture_index.cancel" => self
                .cancel_capture_index(string(&params, "library_id")?, string(&params, "job_id")?),
            "system.info" => Ok(json!({
                "name": "Lumen", "version": env!("CARGO_PKG_VERSION"), "api_version": 1,
                "platform": std::env::consts::OS,
                "storage": ["local", "webdav", "s3"],
                "storage_transport": {"lan_http": true, "tls": ["public_ca", "lan_certificate_sha256"]},
                "originals_read_only": true,
                "credentials": "system_keyring_or_explicit_session",
                "imaging": neb_core::capabilities(),
                "limits": ["Remote libraries index metadata and cache originals on demand; 50k entries / 2048 directories per scan", "Managed remote cache with shared disk quota, protected offline originals and version-locked bounded previews", "No source deletion", "Basic RAW rendering; not a color-managed developing suite"]
            })),
            cmd if cmd.starts_with("storage.") => self.storage_command(command, params),
            "location.list" => self.location_list(),
            "card.list" => Ok(serde_json::to_value(self.core.cards()?)?),
            "card.identify" => cards::identify(&self.core, &params),
            "card.register" => cards::register(&self.core, &params),
            "card.bind" => cards::bind(&self.core, &params),
            "card.update" => cards::update(&self.core, &params),
            "card.remove" => {
                self.core.remove_card(string(&params, "id")?)?;
                Ok(json!({"id":string(&params, "id")?}))
            }
            "preset.list" => Ok(serde_json::to_value(self.core.import_presets()?)?),
            "preset.save" => cards::save_preset(&self.core, &params),
            "preset.remove" => {
                self.core.remove_import_preset(string(&params, "id")?)?;
                Ok(json!({"id":string(&params, "id")?}))
            }
            "import.batches" => Ok(serde_json::to_value(
                self.core.import_batches(string(&params, "library_id")?)?,
            )?),
            "import.plan" => self.plan_import(&params),
            "import.plan.status" => self.plan_scans.query(&params, false),
            "import.plan.cancel" => self.plan_scans.query(&params, true),
            "import.execute" => self.execute_import(&params),
            "import.status" => self.import_progress.status(),
            "import.cancel" => {
                let requested = params
                    .get("plan_id")
                    .map(|_| import_plan_id(&params))
                    .transpose()?;
                self.import_progress.request_cancel(requested)
            }
            "import.history" => self.import_history(&params),
            _ => Err(anyhow!("Unknown command: {command}")),
        }
    }
}

struct BoundedImageReader {
    inner: Box<dyn Read>,
    remaining: u64,
}
impl Read for BoundedImageReader {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        if self.remaining == 0 {
            let mut extra = [0u8; 1];
            return if self.inner.read(&mut extra)? == 0 {
                Ok(0)
            } else {
                Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "E_LIMIT: Remote media exceeds the download limit",
                ))
            };
        }
        let limit = u64::try_from(buffer.len())
            .unwrap_or(u64::MAX)
            .min(self.remaining) as usize;
        let read = self.inner.read(&mut buffer[..limit])?;
        self.remaining -= read as u64;
        Ok(read)
    }
}

fn import_plan_id(params: &Value) -> Result<&str> {
    string(params, "plan_id").context("E_INVALID: plan_id must be a non-empty string")
}

fn import_library_id(params: &Value) -> Result<Option<&str>> {
    params
        .get("library_id")
        .filter(|v| !v.is_null())
        .map(|_| {
            string(params, "library_id").context("E_INVALID: library_id must be a non-empty string")
        })
        .transpose()
}

fn parse_selected_sources(params: &Value) -> Result<Option<HashSet<String>>> {
    let Some(raw) = params.get("selected_sources").filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let list: Vec<String> = serde_json::from_value(raw.clone())
        .context("E_INVALID: selected_sources must be an array of source paths")?;
    ensure!(
        list.len() <= 100_000,
        "E_LIMIT: selected_sources exceeds 100000 items"
    );
    Ok(Some(list.into_iter().collect()))
}

fn parse_backup_destination(params: &Value) -> Result<Option<PathBuf>> {
    let Some(value) = params.get("backup_destination").filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let path = value
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .context("E_INVALID: backup_destination must be a non-empty path")?;
    Ok(Some(PathBuf::from(path)))
}

fn import_flag(params: &Value, key: &str, default: bool) -> Result<bool> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(value) => value
            .as_bool()
            .with_context(|| format!("E_INVALID: {key} must be a boolean")),
    }
}

fn detect_removable_library_mount(
    root: &str,
    online: bool,
) -> (bool, Option<String>, Option<String>) {
    let path = Path::new(root);
    let components: Vec<String> = path
        .components()
        .filter_map(|c| match c {
            std::path::Component::Normal(s) => s.to_str().map(str::to_owned),
            _ => None,
        })
        .collect();
    if components.len() >= 2 && matches!(components[0].as_str(), "Volumes" | "media" | "mnt") {
        let mount_base = Path::new("/").join(&components[0]);
        let volume_label = components[1].clone();
        let relative: PathBuf = components[2..].iter().collect();
        let relocatable = if !online && !relative.as_os_str().is_empty() && mount_base.is_dir() {
            fs::read_dir(&mount_base)
                .ok()
                .into_iter()
                .flatten()
                .flatten()
                .take(64)
                .filter_map(|entry| {
                    let candidate = entry.path().join(&relative);
                    candidate
                        .is_dir()
                        .then(|| candidate.to_string_lossy().into_owned())
                })
                .next()
        } else {
            None
        };
        return (true, Some(volume_label), relocatable);
    }
    (false, None, None)
}

fn location_of(source: &StorageConfig) -> neb_core::Location {
    neb_core::Location {
        id: source.id.clone(),
        kind: source.kind.clone(),
        name: source.name.clone(),
        endpoint: source.endpoint.clone(),
        root: source.root.clone(),
        bucket: source.bucket.clone(),
        region: source.region.clone(),
        tls_certificate_sha256: source.tls_certificate_sha256.clone(),
        implicit: false,
        created_at: String::new(),
    }
}

fn parse_super_res_options(params: &Value) -> Result<neb_core::SuperResOptions> {
    let scale = params.get("scale").and_then(Value::as_u64).unwrap_or(2) as u32;
    let format = neb_core::SuperResFormat::parse(params.get("format").and_then(Value::as_str))?;
    let quality = params
        .get("quality")
        .and_then(Value::as_u64)
        .unwrap_or(95)
        .clamp(30, 100) as u8;
    let color_space =
        neb_core::ExportColorSpace::parse(params.get("color_space").and_then(Value::as_str))
            .ok_or_else(|| anyhow!("E_INVALID: 不支持的色彩空间"))?;
    let apply_edits = params
        .get("apply_edits")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let output_mode =
        neb_core::SuperResOutputMode::parse(params.get("output_mode").and_then(Value::as_str))?;
    let subfolder_name = params
        .get("subfolder_name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("SuperRes")
        .to_owned();
    let output_dir = params
        .get("output_dir")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    Ok(neb_core::SuperResOptions {
        scale,
        format,
        quality,
        color_space,
        apply_edits,
        output_mode,
        subfolder_name,
        output_dir,
    })
}

impl Service {
    /// Prepares (or probes) the non-destructive managed-cache Super-Resolution base image
    /// for an asset without mutating the source photo or writing anything into the photo folder.
    pub fn prepare_super_res_base_with_progress(
        &self,
        asset_id: &str,
        scale: u8,
        check_only: bool,
        cancel: Option<&AtomicBool>,
        on_progress: impl FnMut(neb_core::SuperResProgress),
    ) -> std::result::Result<Value, CommandError> {
        let _operation = self.update_gate.enter()?;
        let asset = self.core.asset(asset_id).map_err(CommandError::from)?;
        let _library_guard = process_library_lock(&self.data_dir, &asset.library_id, false)
            .map_err(CommandError::from)?;
        (|| -> Result<Value> {
            ensure!(
                matches!(scale, 2 | 4),
                "E_INVALID: 超分辨率倍率仅支持 2 或 4"
            );
            ensure!(
                asset.kind != "video",
                "E_INVALID: 视频文件暂不支持超分辨率放大"
            );
            ensure!(
                asset.availability != "missing",
                "E_OFFLINE: 原片当前不可用或已离线，无法执行超分辨率放大"
            );
            ensure!(
                asset.source_key.is_none(),
                "E_UNSUPPORTED: 远端图库照片暂不支持原地超分辨率，请先下载至本地图库"
            );
            let source_path = self.core.local_original_path(&asset.id)?;
            ensure!(
                source_path.is_file(),
                "E_OFFLINE: 原片文件不存在或未就绪：{}",
                source_path.display()
            );
            let prepared = neb_core::prepare_super_res_base_for_path(
                &source_path,
                scale,
                check_only,
                &self.ai_packs,
                cancel,
                on_progress,
            )?;
            Ok(serde_json::to_value(prepared)?)
        })()
        .map_err(CommandError::from)
    }

    /// Runs tiled AI Super-Resolution with progress reporting and cancellation, acquiring only a
    /// shared per-library lock so gallery browsing & viewing stay responsive during inference.
    pub fn super_res_with_progress(
        &self,
        asset_id: &str,
        options: neb_core::SuperResOptions,
        cancel: Option<&AtomicBool>,
        on_progress: impl FnMut(neb_core::SuperResProgress),
    ) -> std::result::Result<Value, CommandError> {
        let _operation = self.update_gate.enter()?;
        let asset = self.core.asset(asset_id).map_err(CommandError::from)?;
        let _library_guard = process_library_lock(&self.data_dir, &asset.library_id, false)
            .map_err(CommandError::from)?;
        self.super_res_with_progress_inner(asset_id, options, cancel, on_progress)
            .map_err(CommandError::from)
    }

    fn super_res_with_progress_inner(
        &self,
        asset_id: &str,
        options: neb_core::SuperResOptions,
        cancel: Option<&AtomicBool>,
        on_progress: impl FnMut(neb_core::SuperResProgress),
    ) -> Result<Value> {
        let asset = self.core.asset(asset_id)?;
        ensure!(
            asset.kind != "video",
            "E_INVALID: 视频文件暂不支持超分辨率放大"
        );
        ensure!(
            asset.availability != "missing",
            "E_OFFLINE: 原片当前不可用或已离线，无法执行超分辨率放大"
        );

        let source_path = if asset.source_key.is_some() {
            ensure!(
                options.output_mode == neb_core::SuperResOutputMode::Custom
                    && options.output_dir.is_some(),
                "E_INVALID: 远端图库照片执行超分时需指定本地输出目录"
            );
            PathBuf::from(&asset.path)
        } else {
            self.core.local_original_path(&asset.id)?
        };
        ensure!(
            source_path.is_file(),
            "E_OFFLINE: 原片文件不存在或未下载至本地缓存：{}",
            source_path.display()
        );

        let effective_edit = asset
            .edit
            .clone()
            .or_else(|| asset.crop.map(neb_core::EditRecipe::from_crop));
        let render = neb_core::super_res_file(
            &source_path,
            effective_edit.as_ref(),
            &options,
            Some(&self.ai_packs),
            cancel,
            on_progress,
        )?;

        // Immediately register the derived file in the catalog when it resides inside the local library root.
        let (indexed_asset, index_warning) = if asset.source_key.is_none()
            && !asset.library_id.is_empty()
            && options.output_mode != neb_core::SuperResOutputMode::Custom
        {
            match self.core.index_single_file(
                &asset.library_id,
                Path::new(&render.path),
                Some(&asset.id),
            ) {
                Ok(a) => (Some(a), None),
                Err(err) => (None, Some(format!("{err:#}"))),
            }
        } else {
            (None, None)
        };

        Ok(json!({
            "result": render,
            "asset": indexed_asset,
            "index_warning": index_warning,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn desktop_and_cli_observe_new_and_removed_sources_and_reject_stale_removal() {
        let data = tempfile::tempdir().unwrap();
        let photos = tempfile::tempdir().unwrap();
        let cli = Service::open(data.path()).unwrap();
        let desktop = Service::open(data.path()).unwrap();
        let source = cli
            .execute(
                "storage.add",
                json!({"name":"Local","kind":"local","endpoint":photos.path()}),
            )
            .unwrap();
        let listed = desktop.execute("storage.list", json!({})).unwrap();
        assert_eq!(listed[0]["revision"], source["revision"]);
        let renamed = cli
            .execute(
                "storage.add",
                json!({"name":"Renamed","kind":"local","endpoint":photos.path(),
                "expected_id":source["id"],"expected_revision":source["revision"]}),
            )
            .unwrap();
        for (revision, code) in [
            (source["revision"].clone(), "E_CONFLICT"),
            (json!(true), "E_INVALID"),
        ] {
            assert_eq!(
                desktop
                    .execute(
                        "storage.remove",
                        json!({"id":source["id"],"expected_revision":revision})
                    )
                    .unwrap_err()
                    .code,
                code
            );
        }
        assert_eq!(
            desktop.execute("storage.list", json!({})).unwrap()[0]["name"],
            "Renamed"
        );
        desktop
            .execute(
                "storage.remove",
                json!({"id":source["id"],"expected_revision":renamed["revision"]}),
            )
            .unwrap();
        assert_eq!(cli.execute("storage.list", json!({})).unwrap(), json!([]));
        assert!(photos.path().is_dir());
    }

    #[test]
    fn hidden_library_references_also_prevent_storage_removal() {
        let data = tempfile::tempdir().unwrap();
        let photos = tempfile::tempdir().unwrap();
        let photo = photos.path().join("photo.ppm");
        fs::write(&photo, b"P6\n1 1\n255\n\xff\x00\x00").unwrap();
        let svc = Service::open(data.path()).unwrap();
        let source = svc
            .execute(
                "storage.add",
                json!({"name":"Local","kind":"local","endpoint":photos.path()}),
            )
            .unwrap();
        let asset = svc.execute("file.open", json!({"path":photo})).unwrap();
        let library_id = asset["library_id"].as_str().unwrap();
        svc.core
            .bind_storage(library_id, source["id"].as_str().unwrap(), "")
            .unwrap();
        assert!(svc.core.libraries().unwrap().is_empty());
        assert_eq!(
            svc.execute("storage.remove", json!({"id":source["id"]}))
                .unwrap_err()
                .code,
            "E_IN_USE"
        );
        svc.execute("library.remove", json!({"id":library_id}))
            .unwrap();
        svc.execute("storage.remove", json!({"id":source["id"]}))
            .unwrap();
        assert!(photo.is_file());
    }

    #[test]
    fn local_materialization_holds_binding_until_rebind_can_clear_old_assets() {
        use std::{
            sync::Arc,
            time::{Duration, Instant},
        };
        let temp = tempfile::tempdir().unwrap();
        let old = temp.path().join("old");
        let new = temp.path().join("new");
        fs::create_dir(&old).unwrap();
        fs::create_dir(&new).unwrap();
        let photo = old.join("photo.ppm");
        let bytes = b"P6\n1 1\n255\n\xff\x00\x00";
        fs::write(&photo, bytes).unwrap();
        let svc = Arc::new(Service::open(temp.path().join("data")).unwrap());
        let library = svc
            .execute("library.add", json!({"name":"Old","root":old}))
            .unwrap();
        let source = svc
            .execute(
                "storage.add",
                json!({"name":"New","kind":"local","endpoint":new}),
            )
            .unwrap();
        svc.execute("library.scan", json!({"library_id":library["id"]}))
            .unwrap();
        let asset = svc
            .execute("asset.list", json!({"library_id":library["id"]}))
            .unwrap()["items"][0]
            .clone();
        // Stall refresh inside materialize, after execute has captured its read
        // lease. A binding change must wait for this complete operation.
        let asset_lock = Arc::new(Mutex::new(()));
        svc.asset_operations.lock().unwrap().insert(
            asset["id"].as_str().unwrap().to_owned(),
            Arc::clone(&asset_lock),
        );
        let cache = asset_lock.lock().unwrap();
        let refreshing = {
            let svc = Arc::clone(&svc);
            let id = asset["id"].clone();
            std::thread::spawn(move || svc.execute("asset.refresh", json!({"id":id})))
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        let probe = OpenOptions::new()
            .read(true)
            .write(true)
            .open(svc.data_dir.join("catalog/library-locks").join(format!(
                "{}.lock",
                hex::encode(Sha256::digest(library["id"].as_str().unwrap().as_bytes()))
            )))
            .unwrap();
        loop {
            if probe.try_lock().is_err() {
                break;
            }
            probe.unlock().unwrap();
            assert!(
                Instant::now() < deadline,
                "Refresh did not acquire its library lease"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let rebinding = {
            let svc = Arc::clone(&svc);
            let id = library["id"].clone();
            std::thread::spawn(move || {
                let result = svc.execute(
                    "library.update",
                    json!({"id":id,"storage_id":source["id"],"source_prefix":""}),
                );
                done_tx.send(()).unwrap();
                result
            })
        };
        assert!(done_rx.recv_timeout(Duration::from_millis(30)).is_err());
        drop(cache);
        refreshing.join().unwrap().unwrap();
        rebinding.join().unwrap().unwrap();
        assert_eq!(
            svc.execute("asset.list", json!({"library_id":library["id"]}))
                .unwrap()["total"],
            0
        );
        assert!(svc.core.asset(asset["id"].as_str().unwrap()).is_err());
        assert_eq!(fs::read(photo).unwrap(), bytes);
    }

    #[test]
    fn bounded_download_accepts_exact_size_and_rejects_overflow_without_truncation_success() {
        let mut exact = BoundedImageReader {
            inner: Box::new(std::io::Cursor::new(vec![1, 2, 3])),
            remaining: 3,
        };
        let mut output = Vec::new();
        exact.read_to_end(&mut output).unwrap();
        assert_eq!(output, vec![1, 2, 3]);
        let mut oversized = BoundedImageReader {
            inner: Box::new(std::io::Cursor::new(vec![1, 2, 3, 4])),
            remaining: 3,
        };
        let error = oversized.read_to_end(&mut Vec::new()).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
        assert!(error.to_string().contains("E_LIMIT"));
    }
    #[test]
    fn shared_service_rejects_invalid_and_unknown_commands() {
        let dir = tempfile::tempdir().unwrap();
        let svc = Service::open(dir.path()).unwrap();
        assert_eq!(
            svc.execute("system.info", json!([])).unwrap_err().code,
            "E_INVALID_PARAMS"
        );
        assert!(svc.execute("secret.delete_everything", json!({})).is_err());
        assert!(svc.execute("import.plan", json!({"source": ""})).is_err());
        assert!(svc
            .execute("storage.inspect_tls", json!({"endpoint": ""}))
            .is_err());
        assert!(svc
            .execute(
                "storage.inspect_tls",
                json!({"endpoint": "http://127.0.0.1"})
            )
            .is_err());
        assert_eq!(
            svc.execute("system.info", json!({})).unwrap()["api_version"],
            1
        );
    }
    #[test]
    fn library_survives_shared_service_restart() {
        let dir = tempfile::tempdir().unwrap();
        let source = tempfile::tempdir().unwrap();
        let id;
        {
            let svc = Service::open(dir.path()).unwrap();
            id = svc
                .execute(
                    "library.add",
                    json!({"name":"测试图库", "root":source.path()}),
                )
                .unwrap()["id"]
                .clone();
        }
        let svc = Service::open(dir.path()).unwrap();
        let libraries = svc.execute("library.list", json!({})).unwrap();
        assert_eq!(libraries[0]["id"], id);
    }

    #[test]
    fn quick_scan_skips_unchanged_dirs_and_detects_new_photos() {
        let dir = tempfile::tempdir().unwrap();
        let source = tempfile::tempdir().unwrap();
        let sub = source.path().join("day1");
        fs::create_dir(&sub).unwrap();
        fs::write(sub.join("a.ppm"), b"P6\n1 1\n255\n\xff\x00\x00").unwrap();

        let svc = Service::open(dir.path()).unwrap();
        let lib = svc
            .execute(
                "library.add",
                json!({"name":"快扫库", "root":source.path()}),
            )
            .unwrap();
        let lib_id = lib["id"].as_str().unwrap();

        let initial = svc
            .execute("library.scan", json!({"library_id": lib_id}))
            .unwrap();
        assert_eq!(initial["indexed"], 1);

        let idle_status = svc
            .execute("library.scan.status", json!({"library_id": lib_id}))
            .unwrap();
        assert_eq!(idle_status["active"], false);

        // Unchanged directories are skipped via directory mtime watermarks.
        let noop = svc
            .execute("library.scan_quick", json!({"library_id": lib_id}))
            .unwrap();
        assert_eq!(noop["indexed"], 0);

        // Adding a new folder/photo changes directory mtime and is picked up by scan_quick.
        let sub2 = source.path().join("day2");
        fs::create_dir(&sub2).unwrap();
        fs::write(sub2.join("b.ppm"), b"P6\n1 1\n255\n\x00\xff\x00").unwrap();
        let added = svc
            .execute("library.scan_quick", json!({"library_id": lib_id}))
            .unwrap();
        assert_eq!(added["indexed"], 1);
    }

    #[test]
    fn super_res_creates_derived_file_and_indexes_immediately() {
        let dir = tempfile::tempdir().unwrap();
        let source = tempfile::tempdir().unwrap();
        let mut ppm = b"P6\n32 24\n255\n".to_vec();
        ppm.resize(ppm.len() + 32 * 24 * 3, 120);
        fs::write(source.path().join("DSC_1001.ppm"), &ppm).unwrap();

        let svc = Service::open(dir.path()).unwrap();
        let lib = svc
            .execute(
                "library.add",
                json!({"name":"超分库", "root":source.path()}),
            )
            .unwrap();
        let lib_id = lib["id"].as_str().unwrap();
        svc.execute("library.scan", json!({"library_id": lib_id}))
            .unwrap();
        let list = svc
            .execute("asset.list", json!({"library_id": lib_id}))
            .unwrap();
        let id = list["items"][0]["id"].as_str().unwrap();

        let sr = svc
            .execute(
                "asset.super_res",
                json!({
                    "id": id,
                    "scale": 2,
                    "format": "jpg",
                    "output_mode": "alongside"
                }),
            )
            .unwrap();
        assert_eq!(sr["result"]["width"], 64);
        assert_eq!(sr["result"]["height"], 48);
        assert_eq!(sr["result"]["engine"], "builtin:lanczos_detail");
        assert!(sr["asset"]["id"].as_str().is_some());
        assert_eq!(sr["asset"]["width"], 64);
        assert_eq!(sr["asset"]["height"], 48);

        // Catalog immediately contains both original and derived photo; quick scan is a 0-item no-op
        let list_after = svc
            .execute("asset.list", json!({"library_id": lib_id}))
            .unwrap();
        assert_eq!(list_after["total"], 2);
        let quick = svc
            .execute("library.scan_quick", json!({"library_id": lib_id}))
            .unwrap();
        assert_eq!(quick["indexed"], 0);
    }
}
