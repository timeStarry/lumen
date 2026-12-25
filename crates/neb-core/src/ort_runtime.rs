//! Shared crash-safe dynamic binding to ONNX Runtime C API (v17+) and tiled NCHW image runner.
//!
//! Shared across all real-wired local ONNX capabilities (`sr-2x`, `sr-4x`, `nafnet-denoise`):
//! - Loaded dynamically via `libloading` (`onnxruntime.dll` / `libonnxruntime.dylib` /
//!   `libonnxruntime.so`) so the main Lumen installer stays zero-bloat.
//! - Uses canonical ORT v1.17+ `OrtApi` vtable slot indices (`extern "system"` / `ORT_API_CALL`),
//!   with null-pointer checks on every vtable entry and returned C pointer.
//! - Caches `Arc<OrtRuntime>` and `Arc<OrtImageSession>` (LRU cap 2) keyed by
//!   `(canonical_path, len, mtime_nanos)` so repeated status probes & tile runs never thrash
//!   `LoadLibrary`/`FreeLibrary` or recompile DirectML GPU shaders.
//! - Hardware EP (DirectML / CoreML) automatically retries CPU-only `SessionOptions` if
//!   `CreateSession` fails on driver/operator incompatibility.
//! - Supports `align_multiple` reflect-padding (e.g. `16` for 4-level U-Net models like NAFNet)
//!   and shared row-strip raised-cosine tiled feathering (`scale = 1 | 2 | 4`).

use anyhow::{anyhow, bail, ensure, Result};
use image::RgbImage;
use libloading::Library;
use std::collections::{HashMap, VecDeque};
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::fs;
use std::path::Path;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::UNIX_EPOCH;

pub const ORT_API_VERSION: u32 = 17;

// ONNXTensorElementDataType values from onnxruntime_c_api.h
const ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT: i32 = 1;
const ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT16: i32 = 10;

// OrtLoggingLevel
const ORT_LOGGING_LEVEL_WARNING: i32 = 2;
// ExecutionMode
#[cfg(target_os = "windows")]
const ORT_SEQUENTIAL: i32 = 0;
// OrtAllocatorType / OrtMemType
const ORT_ARENA_ALLOCATOR: i32 = 1;
const ORT_MEM_TYPE_DEFAULT: i32 = 0;

#[repr(C)]
struct OrtApiBase {
    get_api: Option<unsafe extern "system" fn(version: u32) -> *const c_void>,
    get_version_string: Option<unsafe extern "system" fn() -> *const c_char>,
}

// Opaque ORT C handles
#[repr(C)]
struct OrtStatus {
    _private: [u8; 0],
}
#[repr(C)]
struct OrtEnv {
    _private: [u8; 0],
}
#[repr(C)]
struct OrtSessionOptions {
    _private: [u8; 0],
}
#[repr(C)]
struct OrtSession {
    _private: [u8; 0],
}
#[repr(C)]
struct OrtRunOptions {
    _private: [u8; 0],
}
#[repr(C)]
struct OrtMemoryInfo {
    _private: [u8; 0],
}
#[repr(C)]
struct OrtValue {
    _private: [u8; 0],
}
#[repr(C)]
struct OrtAllocator {
    _private: [u8; 0],
}
#[repr(C)]
struct OrtTypeInfo {
    _private: [u8; 0],
}
#[repr(C)]
struct OrtTensorTypeAndShapeInfo {
    _private: [u8; 0],
}

#[cfg(windows)]
type OrtPathChar = u16;
#[cfg(not(windows))]
type OrtPathChar = c_char;

/// Exact 0-based function-pointer table indices in canonical ORT v1.17+ `struct OrtApi`
/// (verified against `onnxruntime_c_api.h` / `ort-sys` v2 api-17; ORT strictly appends
/// new entries to the tail of `OrtApi` and never reorders existing slots).
mod api_slot {
    pub const GET_ERROR_MESSAGE: usize = 2;
    pub const CREATE_ENV: usize = 3;
    pub const CREATE_SESSION: usize = 7;
    pub const RUN: usize = 9;
    pub const CREATE_SESSION_OPTIONS: usize = 10;
    #[cfg(target_os = "windows")]
    pub const SET_SESSION_EXECUTION_MODE: usize = 13;
    #[cfg(target_os = "windows")]
    pub const DISABLE_MEM_PATTERN: usize = 17;
    pub const SET_INTRA_OP_NUM_THREADS: usize = 24;
    pub const SESSION_GET_INPUT_COUNT: usize = 30;
    pub const SESSION_GET_OUTPUT_COUNT: usize = 31;
    pub const SESSION_GET_INPUT_TYPE_INFO: usize = 33;
    pub const SESSION_GET_OUTPUT_TYPE_INFO: usize = 34;
    pub const SESSION_GET_INPUT_NAME: usize = 36;
    pub const SESSION_GET_OUTPUT_NAME: usize = 37;
    pub const CREATE_TENSOR_WITH_DATA_AS_ORT_VALUE: usize = 49;
    pub const GET_TENSOR_MUTABLE_DATA: usize = 51;
    pub const CAST_TYPE_INFO_TO_TENSOR_INFO: usize = 55;
    pub const GET_TENSOR_ELEMENT_TYPE: usize = 60;
    pub const GET_DIMENSIONS_COUNT: usize = 61;
    pub const GET_DIMENSIONS: usize = 62;
    pub const GET_TENSOR_TYPE_AND_SHAPE: usize = 65;
    pub const CREATE_CPU_MEMORY_INFO: usize = 69;
    pub const ALLOCATOR_FREE: usize = 76;
    pub const GET_ALLOCATOR_WITH_DEFAULT_OPTIONS: usize = 78;
    pub const RELEASE_ENV: usize = 92;
    pub const RELEASE_STATUS: usize = 93;
    pub const RELEASE_MEMORY_INFO: usize = 94;
    pub const RELEASE_SESSION: usize = 95;
    pub const RELEASE_VALUE: usize = 96;
    pub const RELEASE_TYPE_INFO: usize = 98;
    pub const RELEASE_TENSOR_TYPE_AND_SHAPE_INFO: usize = 99;
    pub const RELEASE_SESSION_OPTIONS: usize = 100;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RuntimeLoadMode {
    /// Managed/trusted directory (allows sibling DirectML.dll resolution).
    ManagedDir,
    /// Windows System32 / OS directory (strictly searches System32 + default dirs, never CWD).
    SystemDir,
    /// Staging probe before commit (strictly default dirs only).
    UntrustedStaging,
}

#[derive(Clone, Copy)]
struct OrtApiTable {
    ptrs: *const *const c_void,
}

unsafe impl Send for OrtApiTable {}
unsafe impl Sync for OrtApiTable {}

impl OrtApiTable {
    #[inline]
    unsafe fn slot<T: Copy>(&self, index: usize) -> Result<T> {
        let p = *self.ptrs.add(index);
        ensure!(!p.is_null(), "E_ONNX: OrtApi vtable slot {index} is null");
        Ok(std::mem::transmute_copy(&p))
    }

    #[inline]
    unsafe fn slot_unchecked<T: Copy>(&self, index: usize) -> Option<T> {
        let p = *self.ptrs.add(index);
        if p.is_null() {
            None
        } else {
            Some(std::mem::transmute_copy(&p))
        }
    }

    unsafe fn check(&self, status: *mut OrtStatus) -> Result<()> {
        if status.is_null() {
            return Ok(());
        }
        let msg =
            if let Some(get_msg) = self
                .slot_unchecked::<unsafe extern "system" fn(*const OrtStatus) -> *const c_char>(
                    api_slot::GET_ERROR_MESSAGE,
                )
            {
                let msg_ptr = get_msg(status);
                if msg_ptr.is_null() {
                    "Unknown ONNX Runtime error".to_owned()
                } else {
                    CStr::from_ptr(msg_ptr).to_string_lossy().into_owned()
                }
            } else {
                "Unknown ONNX Runtime error".to_owned()
            };
        if let Some(release) = self
            .slot_unchecked::<unsafe extern "system" fn(*mut OrtStatus)>(api_slot::RELEASE_STATUS)
        {
            release(status);
        }
        Err(anyhow!("E_ONNX: {msg}"))
    }
}

#[derive(Debug, Clone)]
pub struct RuntimeProbe {
    pub available: bool,
    pub path: Option<String>,
    pub version: Option<String>,
    pub provider: String,
}

type FileCacheKey = (String, u64, u128);

fn file_cache_key(path: &Path) -> Result<FileCacheKey> {
    let meta = fs::metadata(path)
        .map_err(|e| anyhow!("E_NOT_FOUND: 无法读取文件 ({}): {e}", path.display()))?;
    let canon = fs::canonicalize(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .into_owned();
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    Ok((canon, meta.len(), mtime))
}

fn load_ort_library(path: &Path, mode: RuntimeLoadMode) -> Result<Library> {
    let resolved = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    #[cfg(windows)]
    {
        // LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR (0x0100)
        // LOAD_LIBRARY_SEARCH_SYSTEM32     (0x0800)
        // LOAD_LIBRARY_SEARCH_DEFAULT_DIRS (0x1000)
        let flags: u32 = match mode {
            RuntimeLoadMode::ManagedDir => 0x0000_0100 | 0x0000_1000,
            RuntimeLoadMode::SystemDir => 0x0000_0800,
            RuntimeLoadMode::UntrustedStaging => 0x0000_1000,
        };
        unsafe {
            libloading::os::windows::Library::load_with_flags(&resolved, flags)
                .map(Library::from)
                .map_err(|e| {
                    anyhow!(
                        "E_ONNX: 无法加载 ONNX Runtime ({}): {e}",
                        resolved.display()
                    )
                })
        }
    }
    #[cfg(not(windows))]
    {
        let _ = mode;
        unsafe {
            Library::new(&resolved).map_err(|e| {
                anyhow!(
                    "E_ONNX: 无法加载 ONNX Runtime ({}): {e}",
                    resolved.display()
                )
            })
        }
    }
}

fn resolve_api_table(lib: &Library) -> Result<(OrtApiTable, String)> {
    unsafe {
        let get_api_base: libloading::Symbol<unsafe extern "system" fn() -> *const OrtApiBase> =
            lib.get(b"OrtGetApiBase\0").map_err(|e| {
                anyhow!("E_ONNX: 缺少 OrtGetApiBase 符号（非有效 ONNX Runtime）: {e}")
            })?;
        let base = get_api_base();
        ensure!(!base.is_null(), "E_ONNX: OrtGetApiBase 返回空指针");
        let version = (*base)
            .get_version_string
            .map(|f| {
                let ptr = f();
                if ptr.is_null() {
                    "unknown".to_owned()
                } else {
                    CStr::from_ptr(ptr).to_string_lossy().into_owned()
                }
            })
            .unwrap_or_else(|| "unknown".to_owned());

        let get_api = (*base)
            .get_api
            .ok_or_else(|| anyhow!("E_ONNX: OrtApiBase.GetApi 指针为空"))?;
        let api_ptr = get_api(ORT_API_VERSION);
        ensure!(
            !api_ptr.is_null(),
            "E_ONNX: ONNX Runtime 版本过低（当前 {version}），需要 v1.17+（API {ORT_API_VERSION}）"
        );
        Ok((
            OrtApiTable {
                ptrs: api_ptr as *const *const c_void,
            },
            version,
        ))
    }
}

fn detect_default_provider(lib: &Library) -> String {
    let _ = lib;
    #[cfg(target_os = "windows")]
    {
        if unsafe {
            lib.get::<*const c_void>(b"OrtSessionOptionsAppendExecutionProvider_DML\0")
                .is_ok()
        } {
            return "DirectML".to_owned();
        }
    }
    #[cfg(target_os = "macos")]
    {
        if unsafe {
            lib.get::<*const c_void>(b"OrtSessionOptionsAppendExecutionProvider_CoreML\0")
                .is_ok()
        } {
            return "CoreML".to_owned();
        }
    }
    "CPU".to_owned()
}

/// Process-cached ONNX Runtime instance holding a single shared `OrtEnv*` and `Library`.
///
/// Field drop order invariant: `Drop::drop` releases `env` FIRST, then Rust drops `_lib`.
struct OrtRuntime {
    api: OrtApiTable,
    env: *mut OrtEnv,
    version: String,
    default_provider: String,
    _lib: Library,
}

unsafe impl Send for OrtRuntime {}
unsafe impl Sync for OrtRuntime {}

impl Drop for OrtRuntime {
    fn drop(&mut self) {
        unsafe {
            if !self.env.is_null() {
                if let Some(rel) = self
                    .api
                    .slot_unchecked::<unsafe extern "system" fn(*mut OrtEnv)>(api_slot::RELEASE_ENV)
                {
                    rel(self.env);
                }
            }
        }
    }
}

impl OrtRuntime {
    fn load(path: &Path, mode: RuntimeLoadMode) -> Result<Self> {
        let lib = load_ort_library(path, mode)?;
        let (api, version) = resolve_api_table(&lib)?;
        let default_provider = detect_default_provider(&lib);
        unsafe {
            let create_env: unsafe extern "system" fn(
                c_int,
                *const c_char,
                *mut *mut OrtEnv,
            ) -> *mut OrtStatus = api.slot(api_slot::CREATE_ENV)?;
            let log_id = CString::new("lumen-ai")?;
            let mut env: *mut OrtEnv = ptr::null_mut();
            api.check(create_env(
                ORT_LOGGING_LEVEL_WARNING,
                log_id.as_ptr(),
                &mut env,
            ))?;
            ensure!(!env.is_null(), "E_ONNX: CreateEnv returned null");
            Ok(Self {
                api,
                env,
                version,
                default_provider,
                _lib: lib,
            })
        }
    }
}

type ProbeCacheMap =
    HashMap<(FileCacheKey, RuntimeLoadMode), std::result::Result<RuntimeProbe, String>>;
static PROBE_CACHE: OnceLock<Mutex<ProbeCacheMap>> = OnceLock::new();

static RUNTIME_INIT_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static RUNTIME_CACHE: OnceLock<Mutex<HashMap<FileCacheKey, Arc<OrtRuntime>>>> = OnceLock::new();

struct SessionLruEntry {
    key: (FileCacheKey, FileCacheKey),
    session: Arc<OrtImageSession>,
}

static SESSION_CACHE: OnceLock<Mutex<VecDeque<SessionLruEntry>>> = OnceLock::new();
const SESSION_CACHE_CAP: usize = 2;

struct MaskSessionLruEntry {
    key: (FileCacheKey, FileCacheKey),
    session: Arc<OrtMaskSession>,
}

static MASK_SESSION_CACHE: OnceLock<Mutex<VecDeque<MaskSessionLruEntry>>> = OnceLock::new();
const MASK_SESSION_CACHE_CAP: usize = 2;

fn get_or_load_runtime(path: &Path, mode: RuntimeLoadMode) -> Result<Arc<OrtRuntime>> {
    let key = file_cache_key(path)?;
    let cache = RUNTIME_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = cache.lock() {
        if let Some(rt) = guard.get(&key) {
            return Ok(Arc::clone(rt));
        }
    }
    // Serialize cold OrtRuntime initialization so concurrent callers never construct dual OrtEnv.
    let init_lock = RUNTIME_INIT_LOCK.get_or_init(|| Mutex::new(()));
    let _init_guard = init_lock
        .lock()
        .map_err(|_| anyhow!("E_ONNX: 运行时初始化锁已中毒"))?;
    if let Ok(guard) = cache.lock() {
        if let Some(rt) = guard.get(&key) {
            return Ok(Arc::clone(rt));
        }
    }
    let loaded = Arc::new(OrtRuntime::load(path, mode)?);
    if let Ok(mut guard) = cache.lock() {
        guard.insert(key, Arc::clone(&loaded));
    }
    Ok(loaded)
}

/// Evicts cached sessions and runtimes whose library lives inside `dir` (so Windows can delete/replace DLLs).
pub fn evict_runtime_under(dir: &Path) {
    clear_session_cache();
    if let Some(cache) = PROBE_CACHE.get() {
        if let Ok(mut guard) = cache.lock() {
            guard.clear();
        }
    }
    let prefix = fs::canonicalize(dir)
        .unwrap_or_else(|_| dir.to_path_buf())
        .to_string_lossy()
        .to_ascii_lowercase();
    if let Some(cache) = RUNTIME_CACHE.get() {
        if let Ok(mut guard) = cache.lock() {
            guard.retain(|(canon, _, _), _| !canon.to_ascii_lowercase().starts_with(&prefix));
        }
    }
}

/// Clears cached probe results and compiled model sessions (call after runtime/pack install/remove).
pub fn clear_runtime_caches() {
    if let Some(cache) = PROBE_CACHE.get() {
        if let Ok(mut guard) = cache.lock() {
            guard.clear();
        }
    }
    clear_session_cache();
}

/// Clears cached compiled ONNX image and semantic-mask sessions (call after model pack install/remove).
pub fn clear_session_cache() {
    if let Some(cache) = SESSION_CACHE.get() {
        if let Ok(mut guard) = cache.lock() {
            guard.clear();
        }
    }
    if let Some(cache) = MASK_SESSION_CACHE.get() {
        if let Ok(mut guard) = cache.lock() {
            guard.clear();
        }
    }
}

/// Probes an isolated staging copy (strictly default DLL search dirs, uncached) before committing.
pub fn probe_runtime_lib(path: &Path) -> Result<RuntimeProbe> {
    probe_runtime_lib_with_mode(path, RuntimeLoadMode::UntrustedStaging)
}

fn probe_runtime_lib_with_mode(path: &Path, mode: RuntimeLoadMode) -> Result<RuntimeProbe> {
    if mode == RuntimeLoadMode::UntrustedStaging {
        let lib = load_ort_library(path, mode)?;
        let (_api, version) = resolve_api_table(&lib)?;
        let provider = detect_default_provider(&lib);
        return Ok(RuntimeProbe {
            available: true,
            path: Some(path.to_string_lossy().into_owned()),
            version: Some(version),
            provider,
        });
    }
    let rt = get_or_load_runtime(path, mode)?;
    Ok(RuntimeProbe {
        available: true,
        path: Some(path.to_string_lossy().into_owned()),
        version: Some(rt.version.clone()),
        provider: rt.default_provider.clone(),
    })
}

/// Process-cached runtime probe keyed by `(canonical_path, len, mtime_nanos, mode)`.
pub fn probe_runtime_cached(path: &Path, mode: RuntimeLoadMode) -> Result<RuntimeProbe> {
    let fkey = file_cache_key(path)?;
    let key = (fkey, mode);
    let cache = PROBE_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = cache.lock() {
        if let Some(entry) = guard.get(&key) {
            return match entry {
                Ok(p) => Ok(p.clone()),
                Err(msg) => Err(anyhow!("{msg}")),
            };
        }
    }
    let res = probe_runtime_lib_with_mode(path, mode);
    if let Ok(mut guard) = cache.lock() {
        guard.insert(
            key,
            match &res {
                Ok(p) => Ok(p.clone()),
                Err(e) => Err(e.to_string()),
            },
        );
    }
    res
}

struct SessionOptionsGuard {
    api: OrtApiTable,
    ptr: *mut OrtSessionOptions,
}
impl Drop for SessionOptionsGuard {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe {
                if let Some(rel) = self
                    .api
                    .slot_unchecked::<unsafe extern "system" fn(*mut OrtSessionOptions)>(
                        api_slot::RELEASE_SESSION_OPTIONS,
                    )
                {
                    rel(self.ptr);
                }
            }
        }
    }
}

struct ValueGuard {
    api: OrtApiTable,
    ptr: *mut OrtValue,
}
impl Drop for ValueGuard {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe {
                if let Some(rel) = self
                    .api
                    .slot_unchecked::<unsafe extern "system" fn(*mut OrtValue)>(
                        api_slot::RELEASE_VALUE,
                    )
                {
                    rel(self.ptr);
                }
            }
        }
    }
}

struct TypeInfoGuard {
    api: OrtApiTable,
    ptr: *mut OrtTypeInfo,
}
impl Drop for TypeInfoGuard {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe {
                if let Some(rel) = self
                    .api
                    .slot_unchecked::<unsafe extern "system" fn(*mut OrtTypeInfo)>(
                        api_slot::RELEASE_TYPE_INFO,
                    )
                {
                    rel(self.ptr);
                }
            }
        }
    }
}

struct TensorShapeGuard {
    api: OrtApiTable,
    ptr: *mut OrtTensorTypeAndShapeInfo,
}
impl Drop for TensorShapeGuard {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe {
                if let Some(rel) = self
                    .api
                    .slot_unchecked::<unsafe extern "system" fn(*mut OrtTensorTypeAndShapeInfo)>(
                        api_slot::RELEASE_TENSOR_TYPE_AND_SHAPE_INFO,
                    )
                {
                    rel(self.ptr);
                }
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct ModelSignatureInfo {
    pub is_fp16: bool,
    pub fixed_in_hw: Option<(u32, u32)>,
    pub fixed_out_hw: Option<(u32, u32)>,
    pub provider: String,
    pub runtime_version: String,
}

/// Generic 4D NCHW `[1, 3, H, W]` image-to-image ONNX session (supports super-res & denoise).
///
/// Field drop order invariant: `Drop` releases `session` & `mem_info` FIRST while `runtime`
/// (`Arc<OrtRuntime>`, holding `OrtEnv` and `Library`) is still alive; Rust drops `runtime` last.
pub struct OrtImageSession {
    api: OrtApiTable,
    session: *mut OrtSession,
    mem_info: *mut OrtMemoryInfo,
    run_lock: Mutex<()>,
    input_name: CString,
    output_name: CString,
    is_fp16: bool,
    fixed_hw: Option<(u32, u32)>,
    fixed_out_hw: Option<(u32, u32)>,
    provider: String,
    runtime_version: String,
    _runtime: Arc<OrtRuntime>,
}

unsafe impl Send for OrtImageSession {}
unsafe impl Sync for OrtImageSession {}

impl Drop for OrtImageSession {
    fn drop(&mut self) {
        unsafe {
            if !self.session.is_null() {
                if let Some(rel) = self
                    .api
                    .slot_unchecked::<unsafe extern "system" fn(*mut OrtSession)>(
                        api_slot::RELEASE_SESSION,
                    )
                {
                    rel(self.session);
                }
            }
            if !self.mem_info.is_null() {
                if let Some(rel) = self
                    .api
                    .slot_unchecked::<unsafe extern "system" fn(*mut OrtMemoryInfo)>(
                        api_slot::RELEASE_MEMORY_INFO,
                    )
                {
                    rel(self.mem_info);
                }
            }
        }
    }
}

impl OrtImageSession {
    /// Returns a cached `Arc<OrtImageSession>` (LRU cap 2) for `(runtime_path, model_path)`.
    pub fn open_cached(
        runtime_path: &Path,
        mode: RuntimeLoadMode,
        model_path: &Path,
    ) -> Result<Arc<Self>> {
        let rt_key = file_cache_key(runtime_path)?;
        let model_key = file_cache_key(model_path)?;
        let cache_key = (rt_key, model_key);
        let cache = SESSION_CACHE.get_or_init(|| Mutex::new(VecDeque::new()));
        if let Ok(mut guard) = cache.lock() {
            if let Some(pos) = guard.iter().position(|e| e.key == cache_key) {
                let entry = guard.remove(pos).unwrap();
                let sess = Arc::clone(&entry.session);
                guard.push_back(entry);
                return Ok(sess);
            }
        }
        let opened = Arc::new(Self::open(runtime_path, mode, model_path)?);
        if let Ok(mut guard) = cache.lock() {
            if let Some(pos) = guard.iter().position(|e| e.key == cache_key) {
                guard.remove(pos);
            }
            while guard.len() >= SESSION_CACHE_CAP {
                guard.pop_front();
            }
            guard.push_back(SessionLruEntry {
                key: cache_key,
                session: Arc::clone(&opened),
            });
        }
        Ok(opened)
    }

    pub fn open(runtime_path: &Path, mode: RuntimeLoadMode, model_path: &Path) -> Result<Self> {
        let runtime = get_or_load_runtime(runtime_path, mode)?;
        let api = runtime.api;
        let runtime_version = runtime.version.clone();

        unsafe {
            let (session, provider) = create_session_with_ep_fallback(&runtime, model_path)?;

            let create_mem_info: unsafe extern "system" fn(
                c_int,
                c_int,
                *mut *mut OrtMemoryInfo,
            ) -> *mut OrtStatus = api.slot(api_slot::CREATE_CPU_MEMORY_INFO)?;
            let mut mem_info: *mut OrtMemoryInfo = ptr::null_mut();
            let mem_res = api.check(create_mem_info(
                ORT_ARENA_ALLOCATOR,
                ORT_MEM_TYPE_DEFAULT,
                &mut mem_info,
            ));
            if mem_res.is_err() || mem_info.is_null() {
                if let Some(rel) = api.slot_unchecked::<unsafe extern "system" fn(*mut OrtSession)>(
                    api_slot::RELEASE_SESSION,
                ) {
                    rel(session);
                }
                mem_res?;
                bail!("E_ONNX: CreateCpuMemoryInfo returned null");
            }

            let mut this = Self {
                api,
                session,
                mem_info,
                run_lock: Mutex::new(()),
                input_name: CString::new("input")?,
                output_name: CString::new("output")?,
                is_fp16: false,
                fixed_hw: None,
                fixed_out_hw: None,
                provider,
                runtime_version,
                _runtime: runtime,
            };
            this.inspect_and_validate_io()?;
            Ok(this)
        }
    }

    pub fn provider(&self) -> &str {
        &self.provider
    }

    pub fn runtime_version(&self) -> &str {
        &self.runtime_version
    }

    pub fn fixed_tile_hw(&self) -> Option<(u32, u32)> {
        self.fixed_hw
    }

    pub fn signature_info(&self) -> ModelSignatureInfo {
        ModelSignatureInfo {
            is_fp16: self.is_fp16,
            fixed_in_hw: self.fixed_hw,
            fixed_out_hw: self.fixed_out_hw,
            provider: self.provider.clone(),
            runtime_version: self.runtime_version.clone(),
        }
    }

    unsafe fn inspect_and_validate_io(&mut self) -> Result<()> {
        let get_in_count: unsafe extern "system" fn(
            *const OrtSession,
            *mut usize,
        ) -> *mut OrtStatus = self.api.slot(api_slot::SESSION_GET_INPUT_COUNT)?;
        let get_out_count: unsafe extern "system" fn(
            *const OrtSession,
            *mut usize,
        ) -> *mut OrtStatus = self.api.slot(api_slot::SESSION_GET_OUTPUT_COUNT)?;
        let mut in_count = 0usize;
        let mut out_count = 0usize;
        self.api.check(get_in_count(self.session, &mut in_count))?;
        self.api
            .check(get_out_count(self.session, &mut out_count))?;
        ensure!(
            in_count >= 1 && out_count >= 1,
            "E_INVALID: ONNX 模型至少需要 1 个输入和 1 个输出张量"
        );

        let get_alloc: unsafe extern "system" fn(*mut *mut OrtAllocator) -> *mut OrtStatus = self
            .api
            .slot(api_slot::GET_ALLOCATOR_WITH_DEFAULT_OPTIONS)?;
        let mut alloc: *mut OrtAllocator = ptr::null_mut();
        self.api.check(get_alloc(&mut alloc))?;
        ensure!(!alloc.is_null(), "E_ONNX: Default allocator is null");

        let alloc_free: unsafe extern "system" fn(
            *mut OrtAllocator,
            *mut c_void,
        ) -> *mut OrtStatus = self.api.slot(api_slot::ALLOCATOR_FREE)?;

        let get_in_name: unsafe extern "system" fn(
            *const OrtSession,
            usize,
            *mut OrtAllocator,
            *mut *mut c_char,
        ) -> *mut OrtStatus = self.api.slot(api_slot::SESSION_GET_INPUT_NAME)?;
        let mut raw_in_name: *mut c_char = ptr::null_mut();
        self.api
            .check(get_in_name(self.session, 0, alloc, &mut raw_in_name))?;
        ensure!(!raw_in_name.is_null(), "E_ONNX: Input tensor name is null");
        let in_str = CStr::from_ptr(raw_in_name).to_string_lossy().into_owned();
        let _ = self
            .api
            .check(alloc_free(alloc, raw_in_name as *mut c_void));
        self.input_name = CString::new(in_str)?;

        let get_out_name: unsafe extern "system" fn(
            *const OrtSession,
            usize,
            *mut OrtAllocator,
            *mut *mut c_char,
        ) -> *mut OrtStatus = self.api.slot(api_slot::SESSION_GET_OUTPUT_NAME)?;
        let mut raw_out_name: *mut c_char = ptr::null_mut();
        self.api
            .check(get_out_name(self.session, 0, alloc, &mut raw_out_name))?;
        ensure!(
            !raw_out_name.is_null(),
            "E_ONNX: Output tensor name is null"
        );
        let out_str = CStr::from_ptr(raw_out_name).to_string_lossy().into_owned();
        let _ = self
            .api
            .check(alloc_free(alloc, raw_out_name as *mut c_void));
        self.output_name = CString::new(out_str)?;

        // Inspect input tensor type & shape: require 4D NCHW with C == 3, FLOAT or FLOAT16
        let (in_elem, in_dims) =
            self.inspect_tensor_slot(api_slot::SESSION_GET_INPUT_TYPE_INFO, "输入")?;
        self.is_fp16 = match in_elem {
            ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT => false,
            ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT16 => true,
            other => bail!("E_INVALID: 不支持的 ONNX 输入数据类型 ({other})，仅支持 FP32 / FP16"),
        };
        if in_dims[2] > 0 && in_dims[3] > 0 {
            ensure!(
                (32..=1024).contains(&in_dims[2]) && (32..=1024).contains(&in_dims[3]),
                "E_INVALID: 静态尺寸 ONNX 模型分块边长需在 32..=1024 px 之间（实际 {}×{}）",
                in_dims[3],
                in_dims[2]
            );
            self.fixed_hw = Some((in_dims[2] as u32, in_dims[3] as u32));
        }

        // Also validate output tensor metadata (require 4D NCHW C=3, FP32/FP16)
        let (out_elem, out_dims) =
            self.inspect_tensor_slot(api_slot::SESSION_GET_OUTPUT_TYPE_INFO, "输出")?;
        ensure!(
            out_elem == ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT
                || out_elem == ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT16,
            "E_INVALID: 不支持的 ONNX 输出数据类型 ({out_elem})，仅支持 FP32 / FP16"
        );
        if out_dims[2] > 0 && out_dims[3] > 0 {
            self.fixed_out_hw = Some((out_dims[2] as u32, out_dims[3] as u32));
        }
        Ok(())
    }

    unsafe fn inspect_tensor_slot(&self, slot_idx: usize, label: &str) -> Result<(i32, [i64; 4])> {
        let get_type: unsafe extern "system" fn(
            *const OrtSession,
            usize,
            *mut *mut OrtTypeInfo,
        ) -> *mut OrtStatus = self.api.slot(slot_idx)?;
        let mut type_info_ptr: *mut OrtTypeInfo = ptr::null_mut();
        self.api
            .check(get_type(self.session, 0, &mut type_info_ptr))?;
        ensure!(
            !type_info_ptr.is_null(),
            "E_ONNX: {label} type info is null"
        );
        let type_info = TypeInfoGuard {
            api: self.api,
            ptr: type_info_ptr,
        };

        let cast_tensor: unsafe extern "system" fn(
            *const OrtTypeInfo,
            *mut *const OrtTensorTypeAndShapeInfo,
        ) -> *mut OrtStatus = self.api.slot(api_slot::CAST_TYPE_INFO_TO_TENSOR_INFO)?;
        let mut tensor_info: *const OrtTensorTypeAndShapeInfo = ptr::null();
        self.api
            .check(cast_tensor(type_info.ptr, &mut tensor_info))?;
        ensure!(
            !tensor_info.is_null(),
            "E_INVALID: ONNX 模型{label}不是张量类型"
        );

        let get_elem_type: unsafe extern "system" fn(
            *const OrtTensorTypeAndShapeInfo,
            *mut i32,
        ) -> *mut OrtStatus = self.api.slot(api_slot::GET_TENSOR_ELEMENT_TYPE)?;
        let mut elem_type: i32 = 0;
        self.api.check(get_elem_type(tensor_info, &mut elem_type))?;

        let get_dim_count: unsafe extern "system" fn(
            *const OrtTensorTypeAndShapeInfo,
            *mut usize,
        ) -> *mut OrtStatus = self.api.slot(api_slot::GET_DIMENSIONS_COUNT)?;
        let mut rank = 0usize;
        self.api.check(get_dim_count(tensor_info, &mut rank))?;
        ensure!(
            rank == 4,
            "E_INVALID: ONNX 模型{label}维度应为 4D NCHW（实际为 {rank}D）"
        );

        let get_dims: unsafe extern "system" fn(
            *const OrtTensorTypeAndShapeInfo,
            *mut i64,
            usize,
        ) -> *mut OrtStatus = self.api.slot(api_slot::GET_DIMENSIONS)?;
        let mut dims = [0i64; 4];
        self.api
            .check(get_dims(tensor_info, dims.as_mut_ptr(), 4))?;
        ensure!(
            dims[0] == -1 || dims[0] == 1,
            "E_INVALID: ONNX 模型{label} batch 维度必须为 1 或动态（实际为 {}）",
            dims[0]
        );
        ensure!(
            dims[1] == 3 || dims[1] == -1,
            "E_INVALID: ONNX 模型{label}通道数必须为 3 RGB NCHW（实际为 {}）",
            dims[1]
        );
        Ok((elem_type, dims))
    }

    /// Runs ONNX inference on one sRGB `u8` RGB tile (`tile_w x tile_h`) and returns
    /// an sRGB `u8` RGB buffer of size `(tile_w * expected_scale) x (tile_h * expected_scale)`.
    ///
    /// When `align_multiple > 1` on dynamic models (e.g. `16` for 4-level U-Net NAFNet),
    /// tiles are reflect-padded up to the next multiple of `align_multiple` and cropped back.
    pub fn infer_tile(
        &self,
        tile_rgb: &[u8],
        tile_w: u32,
        tile_h: u32,
        expected_scale: u32,
        align_multiple: u32,
    ) -> Result<Vec<u8>> {
        ensure!(
            tile_w > 0 && tile_h > 0 && expected_scale > 0,
            "E_INVALID: ONNX 分块尺寸与倍率必须大于 0"
        );
        let expected_in_bytes = (tile_w as usize)
            .checked_mul(tile_h as usize)
            .and_then(|px| px.checked_mul(3))
            .ok_or_else(|| anyhow!("E_LIMIT: 分块字节数溢出"))?;
        ensure!(
            tile_rgb.len() >= expected_in_bytes,
            "E_INVALID: 输入分块缓冲长度不足（期望 {expected_in_bytes}，实际 {}）",
            tile_rgb.len()
        );
        let align = align_multiple.max(1);
        let (in_h, in_w, padded_rgb) = if let Some((fh, fw)) = self.fixed_hw {
            ensure!(
                tile_h <= fh && tile_w <= fw,
                "E_INVALID: 分块尺寸 ({tile_w}×{tile_h}) 超过静态模型输入上限 ({fw}×{fh})"
            );
            if tile_h != fh || tile_w != fw {
                (fh, fw, reflect_pad_rgb(tile_rgb, tile_w, tile_h, fw, fh))
            } else {
                (tile_h, tile_w, tile_rgb.to_vec())
            }
        } else {
            let pad_w = tile_w.div_ceil(align) * align;
            let pad_h = tile_h.div_ceil(align) * align;
            if pad_w != tile_w || pad_h != tile_h {
                (
                    pad_h,
                    pad_w,
                    reflect_pad_rgb(tile_rgb, tile_w, tile_h, pad_w, pad_h),
                )
            } else {
                (tile_h, tile_w, tile_rgb.to_vec())
            }
        };

        let hw = (in_w as usize) * (in_h as usize);
        let shape = [1i64, 3i64, in_h as i64, in_w as i64];

        let mut f32_buf: Vec<f32> = Vec::new();
        let mut f16_buf: Vec<u16> = Vec::new();
        if self.is_fp16 {
            f16_buf.resize(3 * hw, 0);
            for i in 0..hw {
                let p = i * 3;
                f16_buf[i] = f32_to_f16(padded_rgb[p] as f32 / 255.0);
                f16_buf[hw + i] = f32_to_f16(padded_rgb[p + 1] as f32 / 255.0);
                f16_buf[2 * hw + i] = f32_to_f16(padded_rgb[p + 2] as f32 / 255.0);
            }
        } else {
            f32_buf.resize(3 * hw, 0.0);
            for i in 0..hw {
                let p = i * 3;
                f32_buf[i] = padded_rgb[p] as f32 / 255.0;
                f32_buf[hw + i] = padded_rgb[p + 1] as f32 / 255.0;
                f32_buf[2 * hw + i] = padded_rgb[p + 2] as f32 / 255.0;
            }
        }

        // Serialize `Session::Run` on this session to prevent DirectML GPU queue races.
        let _guard = self
            .run_lock
            .lock()
            .map_err(|_| anyhow!("E_ONNX: 会话推理锁已中毒"))?;

        unsafe {
            let create_tensor: unsafe extern "system" fn(
                *const OrtMemoryInfo,
                *mut c_void,
                usize,
                *const i64,
                usize,
                i32,
                *mut *mut OrtValue,
            ) -> *mut OrtStatus = self
                .api
                .slot(api_slot::CREATE_TENSOR_WITH_DATA_AS_ORT_VALUE)?;

            let (data_ptr, byte_len, elem_type) = if self.is_fp16 {
                (
                    f16_buf.as_mut_ptr() as *mut c_void,
                    f16_buf.len() * std::mem::size_of::<u16>(),
                    ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT16,
                )
            } else {
                (
                    f32_buf.as_mut_ptr() as *mut c_void,
                    f32_buf.len() * std::mem::size_of::<f32>(),
                    ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT,
                )
            };

            let mut input_val_ptr: *mut OrtValue = ptr::null_mut();
            self.api.check(create_tensor(
                self.mem_info,
                data_ptr,
                byte_len,
                shape.as_ptr(),
                shape.len(),
                elem_type,
                &mut input_val_ptr,
            ))?;
            ensure!(!input_val_ptr.is_null(), "E_ONNX: Input OrtValue is null");
            let _input_val = ValueGuard {
                api: self.api,
                ptr: input_val_ptr,
            };

            let run_fn: unsafe extern "system" fn(
                *mut OrtSession,
                *const OrtRunOptions,
                *const *const c_char,
                *const *const OrtValue,
                usize,
                *const *const c_char,
                usize,
                *mut *mut OrtValue,
            ) -> *mut OrtStatus = self.api.slot(api_slot::RUN)?;

            let in_names = [self.input_name.as_ptr()];
            let in_vals = [input_val_ptr as *const OrtValue];
            let out_names = [self.output_name.as_ptr()];
            let mut out_val_ptr: *mut OrtValue = ptr::null_mut();
            self.api.check(run_fn(
                self.session,
                ptr::null(),
                in_names.as_ptr(),
                in_vals.as_ptr(),
                1,
                out_names.as_ptr(),
                1,
                &mut out_val_ptr,
            ))?;
            ensure!(!out_val_ptr.is_null(), "E_ONNX: Output OrtValue is null");
            let out_val = ValueGuard {
                api: self.api,
                ptr: out_val_ptr,
            };

            let get_shape_fn: unsafe extern "system" fn(
                *const OrtValue,
                *mut *mut OrtTensorTypeAndShapeInfo,
            ) -> *mut OrtStatus = self.api.slot(api_slot::GET_TENSOR_TYPE_AND_SHAPE)?;
            let mut out_shape_ptr: *mut OrtTensorTypeAndShapeInfo = ptr::null_mut();
            self.api
                .check(get_shape_fn(out_val.ptr, &mut out_shape_ptr))?;
            ensure!(
                !out_shape_ptr.is_null(),
                "E_ONNX: Output shape info is null"
            );
            let out_shape = TensorShapeGuard {
                api: self.api,
                ptr: out_shape_ptr,
            };

            let get_elem_type: unsafe extern "system" fn(
                *const OrtTensorTypeAndShapeInfo,
                *mut i32,
            ) -> *mut OrtStatus = self.api.slot(api_slot::GET_TENSOR_ELEMENT_TYPE)?;
            let mut out_elem = 0i32;
            self.api
                .check(get_elem_type(out_shape.ptr, &mut out_elem))?;

            let get_rank: unsafe extern "system" fn(
                *const OrtTensorTypeAndShapeInfo,
                *mut usize,
            ) -> *mut OrtStatus = self.api.slot(api_slot::GET_DIMENSIONS_COUNT)?;
            let mut out_rank = 0usize;
            self.api.check(get_rank(out_shape.ptr, &mut out_rank))?;
            ensure!(
                out_rank == 4,
                "E_INVALID: ONNX 模型输出维度必须为 4D NCHW（实际 {out_rank}D）"
            );

            let get_dims: unsafe extern "system" fn(
                *const OrtTensorTypeAndShapeInfo,
                *mut i64,
                usize,
            ) -> *mut OrtStatus = self.api.slot(api_slot::GET_DIMENSIONS)?;
            let mut out_dims = [0i64; 4];
            self.api
                .check(get_dims(out_shape.ptr, out_dims.as_mut_ptr(), 4))?;
            let exp_h = (in_h * expected_scale) as i64;
            let exp_w = (in_w * expected_scale) as i64;
            ensure!(
                out_dims[0] == 1
                    && out_dims[1] == 3
                    && out_dims[2] == exp_h
                    && out_dims[3] == exp_w,
                "E_INVALID: 模型输出尺寸与当前所选 {}× 不匹配（期望 1×3×{}×{}，实际 {}×{}×{}×{}）",
                expected_scale,
                exp_h,
                exp_w,
                out_dims[0],
                out_dims[1],
                out_dims[2],
                out_dims[3]
            );

            let get_data: unsafe extern "system" fn(
                *mut OrtValue,
                *mut *mut c_void,
            ) -> *mut OrtStatus = self.api.slot(api_slot::GET_TENSOR_MUTABLE_DATA)?;
            let mut out_data_ptr: *mut c_void = ptr::null_mut();
            self.api.check(get_data(out_val.ptr, &mut out_data_ptr))?;
            ensure!(
                !out_data_ptr.is_null(),
                "E_ONNX: Output tensor buffer is null"
            );

            let full_out_w = (in_w * expected_scale) as usize;
            let full_out_h = (in_h * expected_scale) as usize;
            let crop_out_w = (tile_w * expected_scale) as usize;
            let crop_out_h = (tile_h * expected_scale) as usize;
            let full_hw = full_out_w * full_out_h;

            let mut out_rgb = vec![0u8; crop_out_w * crop_out_h * 3];
            match out_elem {
                ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT => {
                    let slice = std::slice::from_raw_parts(out_data_ptr as *const f32, 3 * full_hw);
                    for y in 0..crop_out_h {
                        for x in 0..crop_out_w {
                            let idx = y * full_out_w + x;
                            let dst = (y * crop_out_w + x) * 3;
                            out_rgb[dst] = float01_to_u8(slice[idx]);
                            out_rgb[dst + 1] = float01_to_u8(slice[full_hw + idx]);
                            out_rgb[dst + 2] = float01_to_u8(slice[2 * full_hw + idx]);
                        }
                    }
                }
                ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT16 => {
                    let slice = std::slice::from_raw_parts(out_data_ptr as *const u16, 3 * full_hw);
                    for y in 0..crop_out_h {
                        for x in 0..crop_out_w {
                            let idx = y * full_out_w + x;
                            let dst = (y * crop_out_w + x) * 3;
                            out_rgb[dst] = float01_to_u8(f16_to_f32(slice[idx]));
                            out_rgb[dst + 1] = float01_to_u8(f16_to_f32(slice[full_hw + idx]));
                            out_rgb[dst + 2] = float01_to_u8(f16_to_f32(slice[2 * full_hw + idx]));
                        }
                    }
                }
                other => bail!("E_INVALID: 不支持的 ONNX 输出张量类型 ({other})"),
            }
            Ok(out_rgb)
        }
    }
}

/// Validates an ONNX model's 4D NCHW `C == 3` signature (and static scale when statically known).
pub fn validate_image_model(
    runtime_path: &Path,
    mode: RuntimeLoadMode,
    model_path: &Path,
    expected_scale: Option<u32>,
) -> Result<ModelSignatureInfo> {
    let sess = OrtImageSession::open(runtime_path, mode, model_path)?;
    let info = sess.signature_info();
    if let (Some(scale), Some((ih, iw)), Some((oh, ow))) =
        (expected_scale, info.fixed_in_hw, info.fixed_out_hw)
    {
        ensure!(
            oh == ih * scale && ow == iw * scale,
            "E_INVALID: 模型输出尺寸 ({ow}×{oh}) 与当前槽位倍率 {scale}× 不匹配（输入 {iw}×{ih}）"
        );
    }
    Ok(info)
}

#[derive(Debug, Clone)]
pub struct MaskModelSignatureInfo {
    pub is_fp16: bool,
    pub fixed_in_hw: Option<(u32, u32)>,
    pub out_channels: Option<usize>,
    pub provider: String,
    pub runtime_version: String,
}

#[derive(Debug, Clone)]
pub struct MaskTensorOutput {
    pub channels: usize,
    pub height: usize,
    pub width: usize,
    /// Planar CHW `f32` buffer of length `channels * height * width`.
    pub data: Vec<f32>,
}

/// Generic 4D NCHW `[1, 3, H, W] -> [1, C, OH, OW]` semantic/saliency segmentation ONNX session.
pub struct OrtMaskSession {
    api: OrtApiTable,
    session: *mut OrtSession,
    mem_info: *mut OrtMemoryInfo,
    run_lock: Mutex<()>,
    input_name: CString,
    output_name: CString,
    is_fp16: bool,
    fixed_hw: Option<(u32, u32)>,
    out_channels: Option<usize>,
    provider: String,
    runtime_version: String,
    _runtime: Arc<OrtRuntime>,
}

unsafe impl Send for OrtMaskSession {}
unsafe impl Sync for OrtMaskSession {}

impl Drop for OrtMaskSession {
    fn drop(&mut self) {
        unsafe {
            if !self.session.is_null() {
                if let Some(rel) = self
                    .api
                    .slot_unchecked::<unsafe extern "system" fn(*mut OrtSession)>(
                        api_slot::RELEASE_SESSION,
                    )
                {
                    rel(self.session);
                }
            }
            if !self.mem_info.is_null() {
                if let Some(rel) = self
                    .api
                    .slot_unchecked::<unsafe extern "system" fn(*mut OrtMemoryInfo)>(
                        api_slot::RELEASE_MEMORY_INFO,
                    )
                {
                    rel(self.mem_info);
                }
            }
        }
    }
}

impl OrtMaskSession {
    /// Returns a cached `Arc<OrtMaskSession>` (LRU cap 2) for `(runtime_path, model_path)`.
    pub fn open_cached(
        runtime_path: &Path,
        mode: RuntimeLoadMode,
        model_path: &Path,
    ) -> Result<Arc<Self>> {
        let rt_key = file_cache_key(runtime_path)?;
        let model_key = file_cache_key(model_path)?;
        let cache_key = (rt_key, model_key);
        let cache = MASK_SESSION_CACHE.get_or_init(|| Mutex::new(VecDeque::new()));
        if let Ok(mut guard) = cache.lock() {
            if let Some(pos) = guard.iter().position(|e| e.key == cache_key) {
                let entry = guard.remove(pos).unwrap();
                let sess = Arc::clone(&entry.session);
                guard.push_back(entry);
                return Ok(sess);
            }
        }
        let opened = Arc::new(Self::open(runtime_path, mode, model_path)?);
        if let Ok(mut guard) = cache.lock() {
            if let Some(pos) = guard.iter().position(|e| e.key == cache_key) {
                guard.remove(pos);
            }
            while guard.len() >= MASK_SESSION_CACHE_CAP {
                guard.pop_front();
            }
            guard.push_back(MaskSessionLruEntry {
                key: cache_key,
                session: Arc::clone(&opened),
            });
        }
        Ok(opened)
    }

    pub fn open(runtime_path: &Path, mode: RuntimeLoadMode, model_path: &Path) -> Result<Self> {
        let runtime = get_or_load_runtime(runtime_path, mode)?;
        let api = runtime.api;
        let runtime_version = runtime.version.clone();

        unsafe {
            let (session, provider) = create_session_with_ep_fallback(&runtime, model_path)?;

            let create_mem_info: unsafe extern "system" fn(
                c_int,
                c_int,
                *mut *mut OrtMemoryInfo,
            ) -> *mut OrtStatus = api.slot(api_slot::CREATE_CPU_MEMORY_INFO)?;
            let mut mem_info: *mut OrtMemoryInfo = ptr::null_mut();
            let mem_res = api.check(create_mem_info(
                ORT_ARENA_ALLOCATOR,
                ORT_MEM_TYPE_DEFAULT,
                &mut mem_info,
            ));
            if mem_res.is_err() || mem_info.is_null() {
                if let Some(rel) = api.slot_unchecked::<unsafe extern "system" fn(*mut OrtSession)>(
                    api_slot::RELEASE_SESSION,
                ) {
                    rel(session);
                }
                mem_res?;
                bail!("E_ONNX: CreateCpuMemoryInfo returned null");
            }

            let mut this = Self {
                api,
                session,
                mem_info,
                run_lock: Mutex::new(()),
                input_name: CString::new("input")?,
                output_name: CString::new("output")?,
                is_fp16: false,
                fixed_hw: None,
                out_channels: None,
                provider,
                runtime_version,
                _runtime: runtime,
            };
            this.inspect_and_validate_io()?;
            Ok(this)
        }
    }

    pub fn provider(&self) -> &str {
        &self.provider
    }

    pub fn fixed_in_hw(&self) -> Option<(u32, u32)> {
        self.fixed_hw
    }

    pub fn signature_info(&self) -> MaskModelSignatureInfo {
        MaskModelSignatureInfo {
            is_fp16: self.is_fp16,
            fixed_in_hw: self.fixed_hw,
            out_channels: self.out_channels,
            provider: self.provider.clone(),
            runtime_version: self.runtime_version.clone(),
        }
    }

    unsafe fn inspect_and_validate_io(&mut self) -> Result<()> {
        let get_in_count: unsafe extern "system" fn(
            *const OrtSession,
            *mut usize,
        ) -> *mut OrtStatus = self.api.slot(api_slot::SESSION_GET_INPUT_COUNT)?;
        let get_out_count: unsafe extern "system" fn(
            *const OrtSession,
            *mut usize,
        ) -> *mut OrtStatus = self.api.slot(api_slot::SESSION_GET_OUTPUT_COUNT)?;
        let mut in_count = 0usize;
        let mut out_count = 0usize;
        self.api.check(get_in_count(self.session, &mut in_count))?;
        self.api
            .check(get_out_count(self.session, &mut out_count))?;
        ensure!(
            in_count >= 1 && out_count >= 1,
            "E_INVALID: ONNX 分割模型至少需要 1 个输入和 1 个输出张量"
        );

        let get_alloc: unsafe extern "system" fn(*mut *mut OrtAllocator) -> *mut OrtStatus = self
            .api
            .slot(api_slot::GET_ALLOCATOR_WITH_DEFAULT_OPTIONS)?;
        let mut alloc: *mut OrtAllocator = ptr::null_mut();
        self.api.check(get_alloc(&mut alloc))?;
        ensure!(!alloc.is_null(), "E_ONNX: Default allocator is null");
        let alloc_free: unsafe extern "system" fn(
            *mut OrtAllocator,
            *mut c_void,
        ) -> *mut OrtStatus = self.api.slot(api_slot::ALLOCATOR_FREE)?;

        let get_in_name: unsafe extern "system" fn(
            *const OrtSession,
            usize,
            *mut OrtAllocator,
            *mut *mut c_char,
        ) -> *mut OrtStatus = self.api.slot(api_slot::SESSION_GET_INPUT_NAME)?;
        let mut raw_in_name: *mut c_char = ptr::null_mut();
        self.api
            .check(get_in_name(self.session, 0, alloc, &mut raw_in_name))?;
        ensure!(!raw_in_name.is_null(), "E_ONNX: Input tensor name is null");
        let in_str = CStr::from_ptr(raw_in_name).to_string_lossy().into_owned();
        let _ = self
            .api
            .check(alloc_free(alloc, raw_in_name as *mut c_void));
        self.input_name = CString::new(in_str)?;

        let get_out_name: unsafe extern "system" fn(
            *const OrtSession,
            usize,
            *mut OrtAllocator,
            *mut *mut c_char,
        ) -> *mut OrtStatus = self.api.slot(api_slot::SESSION_GET_OUTPUT_NAME)?;
        let mut raw_out_name: *mut c_char = ptr::null_mut();
        self.api
            .check(get_out_name(self.session, 0, alloc, &mut raw_out_name))?;
        ensure!(
            !raw_out_name.is_null(),
            "E_ONNX: Output tensor name is null"
        );
        let out_str = CStr::from_ptr(raw_out_name).to_string_lossy().into_owned();
        let _ = self
            .api
            .check(alloc_free(alloc, raw_out_name as *mut c_void));
        self.output_name = CString::new(out_str)?;

        let (in_elem, in_dims) =
            self.inspect_tensor_slot(api_slot::SESSION_GET_INPUT_TYPE_INFO, "输入", true)?;
        self.is_fp16 = match in_elem {
            ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT => false,
            ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT16 => true,
            other => bail!("E_INVALID: 不支持的 ONNX 输入数据类型 ({other})，仅支持 FP32 / FP16"),
        };
        if in_dims[2] > 0 && in_dims[3] > 0 {
            ensure!(
                (32..=1536).contains(&in_dims[2]) && (32..=1536).contains(&in_dims[3]),
                "E_INVALID: 静态分割模型输入边长需在 32..=1536 px 之间（实际 {}×{}）",
                in_dims[3],
                in_dims[2]
            );
            self.fixed_hw = Some((in_dims[2] as u32, in_dims[3] as u32));
        }

        let (out_elem, out_dims) =
            self.inspect_tensor_slot(api_slot::SESSION_GET_OUTPUT_TYPE_INFO, "输出", false)?;
        ensure!(
            out_elem == ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT
                || out_elem == ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT16,
            "E_INVALID: 不支持的 ONNX 输出数据类型 ({out_elem})，仅支持 FP32 / FP16"
        );
        if out_dims[1] > 0 {
            self.out_channels = Some(out_dims[1] as usize);
        }
        Ok(())
    }

    unsafe fn inspect_tensor_slot(
        &self,
        slot_idx: usize,
        label: &str,
        require_rgb: bool,
    ) -> Result<(i32, [i64; 4])> {
        let get_type: unsafe extern "system" fn(
            *const OrtSession,
            usize,
            *mut *mut OrtTypeInfo,
        ) -> *mut OrtStatus = self.api.slot(slot_idx)?;
        let mut type_info_ptr: *mut OrtTypeInfo = ptr::null_mut();
        self.api
            .check(get_type(self.session, 0, &mut type_info_ptr))?;
        ensure!(
            !type_info_ptr.is_null(),
            "E_ONNX: {label} type info is null"
        );
        let type_info = TypeInfoGuard {
            api: self.api,
            ptr: type_info_ptr,
        };

        let cast_tensor: unsafe extern "system" fn(
            *const OrtTypeInfo,
            *mut *const OrtTensorTypeAndShapeInfo,
        ) -> *mut OrtStatus = self.api.slot(api_slot::CAST_TYPE_INFO_TO_TENSOR_INFO)?;
        let mut tensor_info: *const OrtTensorTypeAndShapeInfo = ptr::null();
        self.api
            .check(cast_tensor(type_info.ptr, &mut tensor_info))?;
        ensure!(
            !tensor_info.is_null(),
            "E_INVALID: ONNX 分割模型{label}不是张量类型"
        );

        let get_elem_type: unsafe extern "system" fn(
            *const OrtTensorTypeAndShapeInfo,
            *mut i32,
        ) -> *mut OrtStatus = self.api.slot(api_slot::GET_TENSOR_ELEMENT_TYPE)?;
        let mut elem_type: i32 = 0;
        self.api.check(get_elem_type(tensor_info, &mut elem_type))?;

        let get_dim_count: unsafe extern "system" fn(
            *const OrtTensorTypeAndShapeInfo,
            *mut usize,
        ) -> *mut OrtStatus = self.api.slot(api_slot::GET_DIMENSIONS_COUNT)?;
        let mut rank = 0usize;
        self.api.check(get_dim_count(tensor_info, &mut rank))?;
        ensure!(
            rank == 4,
            "E_INVALID: ONNX 分割模型{label}维度应为 4D NCHW（实际为 {rank}D）"
        );

        let get_dims: unsafe extern "system" fn(
            *const OrtTensorTypeAndShapeInfo,
            *mut i64,
            usize,
        ) -> *mut OrtStatus = self.api.slot(api_slot::GET_DIMENSIONS)?;
        let mut dims = [0i64; 4];
        self.api
            .check(get_dims(tensor_info, dims.as_mut_ptr(), 4))?;
        ensure!(
            dims[0] == -1 || dims[0] == 1,
            "E_INVALID: ONNX 分割模型{label} batch 维度必须为 1 或动态（实际为 {}）",
            dims[0]
        );
        if require_rgb {
            ensure!(
                dims[1] == 3 || dims[1] == -1,
                "E_INVALID: ONNX 分割模型输入通道数必须为 3 RGB NCHW（实际为 {}）",
                dims[1]
            );
        } else {
            ensure!(
                dims[1] == -1 || dims[1] >= 1,
                "E_INVALID: ONNX 分割模型输出通道数无效（{}）",
                dims[1]
            );
        }
        Ok((elem_type, dims))
    }

    /// Executes `[1, 3, in_h, in_w]` normalized NCHW `f32` input and returns `[C, OH, OW]` `f32` output.
    pub fn infer_nchw_f32(
        &self,
        input_nchw: &[f32],
        in_h: usize,
        in_w: usize,
    ) -> Result<MaskTensorOutput> {
        ensure!(
            in_h > 0 && in_w > 0 && input_nchw.len() == 3 * in_h * in_w,
            "E_INVALID: 分割输入张量尺寸不匹配（期望 3×{in_h}×{in_w}）"
        );
        let shape = [1i64, 3i64, in_h as i64, in_w as i64];
        let mut f32_buf: Vec<f32> = Vec::new();
        let mut f16_buf: Vec<u16> = Vec::new();
        if self.is_fp16 {
            f16_buf = input_nchw.iter().map(|&v| f32_to_f16(v)).collect();
        } else {
            f32_buf = input_nchw.to_vec();
        }

        let _guard = self
            .run_lock
            .lock()
            .map_err(|_| anyhow!("E_ONNX: 分割会话推理锁已中毒"))?;

        unsafe {
            let create_tensor: unsafe extern "system" fn(
                *const OrtMemoryInfo,
                *mut c_void,
                usize,
                *const i64,
                usize,
                i32,
                *mut *mut OrtValue,
            ) -> *mut OrtStatus = self
                .api
                .slot(api_slot::CREATE_TENSOR_WITH_DATA_AS_ORT_VALUE)?;
            let (data_ptr, byte_len, elem_type) = if self.is_fp16 {
                (
                    f16_buf.as_mut_ptr() as *mut c_void,
                    f16_buf.len() * std::mem::size_of::<u16>(),
                    ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT16,
                )
            } else {
                (
                    f32_buf.as_mut_ptr() as *mut c_void,
                    f32_buf.len() * std::mem::size_of::<f32>(),
                    ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT,
                )
            };

            let mut input_val_ptr: *mut OrtValue = ptr::null_mut();
            self.api.check(create_tensor(
                self.mem_info,
                data_ptr,
                byte_len,
                shape.as_ptr(),
                shape.len(),
                elem_type,
                &mut input_val_ptr,
            ))?;
            ensure!(!input_val_ptr.is_null(), "E_ONNX: Input OrtValue is null");
            let _input_val = ValueGuard {
                api: self.api,
                ptr: input_val_ptr,
            };

            let run_fn: unsafe extern "system" fn(
                *mut OrtSession,
                *const OrtRunOptions,
                *const *const c_char,
                *const *const OrtValue,
                usize,
                *const *const c_char,
                usize,
                *mut *mut OrtValue,
            ) -> *mut OrtStatus = self.api.slot(api_slot::RUN)?;
            let in_names = [self.input_name.as_ptr()];
            let in_vals = [input_val_ptr as *const OrtValue];
            let out_names = [self.output_name.as_ptr()];
            let mut out_val_ptr: *mut OrtValue = ptr::null_mut();
            self.api.check(run_fn(
                self.session,
                ptr::null(),
                in_names.as_ptr(),
                in_vals.as_ptr(),
                1,
                out_names.as_ptr(),
                1,
                &mut out_val_ptr,
            ))?;
            ensure!(!out_val_ptr.is_null(), "E_ONNX: Output OrtValue is null");
            let out_val = ValueGuard {
                api: self.api,
                ptr: out_val_ptr,
            };

            let get_shape_fn: unsafe extern "system" fn(
                *const OrtValue,
                *mut *mut OrtTensorTypeAndShapeInfo,
            ) -> *mut OrtStatus = self.api.slot(api_slot::GET_TENSOR_TYPE_AND_SHAPE)?;
            let mut out_shape_ptr: *mut OrtTensorTypeAndShapeInfo = ptr::null_mut();
            self.api
                .check(get_shape_fn(out_val.ptr, &mut out_shape_ptr))?;
            ensure!(
                !out_shape_ptr.is_null(),
                "E_ONNX: Output shape info is null"
            );
            let out_shape = TensorShapeGuard {
                api: self.api,
                ptr: out_shape_ptr,
            };

            let get_elem_type: unsafe extern "system" fn(
                *const OrtTensorTypeAndShapeInfo,
                *mut i32,
            ) -> *mut OrtStatus = self.api.slot(api_slot::GET_TENSOR_ELEMENT_TYPE)?;
            let mut out_elem = 0i32;
            self.api
                .check(get_elem_type(out_shape.ptr, &mut out_elem))?;

            let get_rank: unsafe extern "system" fn(
                *const OrtTensorTypeAndShapeInfo,
                *mut usize,
            ) -> *mut OrtStatus = self.api.slot(api_slot::GET_DIMENSIONS_COUNT)?;
            let mut out_rank = 0usize;
            self.api.check(get_rank(out_shape.ptr, &mut out_rank))?;
            ensure!(
                out_rank == 4,
                "E_INVALID: ONNX 分割模型输出维度必须为 4D NCHW（实际 {out_rank}D）"
            );

            let get_dims: unsafe extern "system" fn(
                *const OrtTensorTypeAndShapeInfo,
                *mut i64,
                usize,
            ) -> *mut OrtStatus = self.api.slot(api_slot::GET_DIMENSIONS)?;
            let mut out_dims = [0i64; 4];
            self.api
                .check(get_dims(out_shape.ptr, out_dims.as_mut_ptr(), 4))?;
            ensure!(
                out_dims[0] == 1 && out_dims[1] >= 1 && out_dims[2] >= 1 && out_dims[3] >= 1,
                "E_INVALID: 分割模型输出张量维度非法 ({:?})",
                out_dims
            );

            let channels = out_dims[1] as usize;
            let height = out_dims[2] as usize;
            let width = out_dims[3] as usize;
            let total = channels
                .checked_mul(height)
                .and_then(|v| v.checked_mul(width))
                .ok_or_else(|| anyhow!("E_LIMIT: 分割输出张量元素数量溢出"))?;

            let get_data: unsafe extern "system" fn(
                *mut OrtValue,
                *mut *mut c_void,
            ) -> *mut OrtStatus = self.api.slot(api_slot::GET_TENSOR_MUTABLE_DATA)?;
            let mut out_data_ptr: *mut c_void = ptr::null_mut();
            self.api.check(get_data(out_val.ptr, &mut out_data_ptr))?;
            ensure!(
                !out_data_ptr.is_null(),
                "E_ONNX: Output tensor buffer is null"
            );

            let data: Vec<f32> = match out_elem {
                ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT => {
                    std::slice::from_raw_parts(out_data_ptr as *const f32, total).to_vec()
                }
                ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT16 => {
                    std::slice::from_raw_parts(out_data_ptr as *const u16, total)
                        .iter()
                        .map(|&h| f16_to_f32(h))
                        .collect()
                }
                other => bail!("E_INVALID: 不支持的 ONNX 分割输出张量类型 ({other})"),
            };

            Ok(MaskTensorOutput {
                channels,
                height,
                width,
                data,
            })
        }
    }
}

/// Validates an ONNX segmentation model's `[1, 3, H, W] -> [1, C, OH, OW]` signature.
pub fn validate_mask_model(
    runtime_path: &Path,
    mode: RuntimeLoadMode,
    model_path: &Path,
    min_channels: usize,
) -> Result<MaskModelSignatureInfo> {
    let sess = OrtMaskSession::open(runtime_path, mode, model_path)?;
    let info = sess.signature_info();
    if let Some(c) = info.out_channels {
        ensure!(
            c >= min_channels,
            "E_INVALID: 分割模型输出通道数 ({c}) 低于当前槽位最低要求 ({min_channels})"
        );
    }
    Ok(info)
}

unsafe fn create_session_with_ep_fallback(
    runtime: &OrtRuntime,
    model_path: &Path,
) -> Result<(*mut OrtSession, String)> {
    let api = runtime.api;
    let try_create = |use_hw_ep: bool| -> Result<(*mut OrtSession, String)> {
        let create_opts: unsafe extern "system" fn(*mut *mut OrtSessionOptions) -> *mut OrtStatus =
            api.slot(api_slot::CREATE_SESSION_OPTIONS)?;
        let mut opts_ptr: *mut OrtSessionOptions = ptr::null_mut();
        api.check(create_opts(&mut opts_ptr))?;
        let opts = SessionOptionsGuard { api, ptr: opts_ptr };

        let threads = std::thread::available_parallelism()
            .map(|n| n.get().clamp(1, 8) as c_int)
            .unwrap_or(4);
        let set_threads: unsafe extern "system" fn(
            *mut OrtSessionOptions,
            c_int,
        ) -> *mut OrtStatus = api.slot(api_slot::SET_INTRA_OP_NUM_THREADS)?;
        let _ = api.check(set_threads(opts.ptr, threads));

        #[allow(unused_mut)]
        let mut provider = "CPU".to_owned();
        if use_hw_ep {
            #[cfg(target_os = "windows")]
            {
                if let Ok(append_dml) = runtime._lib.get::<unsafe extern "system" fn(
                    *mut OrtSessionOptions,
                    c_int,
                )
                    -> *mut OrtStatus>(
                    b"OrtSessionOptionsAppendExecutionProvider_DML\0",
                ) {
                    let disable_mem: unsafe extern "system" fn(
                        *mut OrtSessionOptions,
                    )
                        -> *mut OrtStatus = api.slot(api_slot::DISABLE_MEM_PATTERN)?;
                    let set_mode: unsafe extern "system" fn(
                        *mut OrtSessionOptions,
                        c_int,
                    ) -> *mut OrtStatus = api.slot(api_slot::SET_SESSION_EXECUTION_MODE)?;
                    let _ = api.check(disable_mem(opts.ptr));
                    let _ = api.check(set_mode(opts.ptr, ORT_SEQUENTIAL));
                    if api.check(append_dml(opts.ptr, 0)).is_ok() {
                        provider = "DirectML".to_owned();
                    }
                }
            }
            #[cfg(target_os = "macos")]
            {
                if let Ok(append_coreml) = runtime._lib.get::<unsafe extern "system" fn(
                    *mut OrtSessionOptions,
                    u32,
                )
                    -> *mut OrtStatus>(
                    b"OrtSessionOptionsAppendExecutionProvider_CoreML\0",
                ) {
                    if api.check(append_coreml(opts.ptr, 0)).is_ok() {
                        provider = "CoreML".to_owned();
                    }
                }
            }
        }

        let create_session: unsafe extern "system" fn(
            *const OrtEnv,
            *const OrtPathChar,
            *const OrtSessionOptions,
            *mut *mut OrtSession,
        ) -> *mut OrtStatus = api.slot(api_slot::CREATE_SESSION)?;
        let mut session: *mut OrtSession = ptr::null_mut();

        #[cfg(windows)]
        let session_res = {
            use std::os::windows::ffi::OsStrExt;
            let wide: Vec<u16> = model_path
                .as_os_str()
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            api.check(create_session(
                runtime.env,
                wide.as_ptr(),
                opts.ptr,
                &mut session,
            ))
        };
        #[cfg(not(windows))]
        let session_res = {
            use std::os::unix::ffi::OsStrExt;
            let cpath = CString::new(model_path.as_os_str().as_bytes())?;
            api.check(create_session(
                runtime.env,
                cpath.as_ptr(),
                opts.ptr,
                &mut session,
            ))
        };
        drop(opts);
        session_res?;
        ensure!(!session.is_null(), "E_ONNX: CreateSession returned null");
        Ok((session, provider))
    };

    match try_create(true) {
        Ok(ok) => Ok(ok),
        Err(hw_err) if runtime.default_provider != "CPU" => {
            // Hardware EP (DirectML/CoreML) failed to compile graph; retry cleanly on ORT CPU.
            try_create(false)
                .map_err(|cpu_err| anyhow!("{hw_err}（CPU 回退重试同样失败：{cpu_err}）"))
        }
        Err(err) => Err(err),
    }
}

/// Shared row-strip raised-cosine tiled runner supporting `scale = 1 | 2 | 4`.
///
/// Only holds two adjacent output tile strips in `f32` memory at any time to keep peak RAM bounded.
pub fn run_tiled_rgb<F, P>(
    src: &RgbImage,
    scale: u32,
    tile_size: u32,
    overlap: u32,
    cancel: &AtomicBool,
    mut run_tile: F,
    mut on_tile_done: P,
) -> Result<RgbImage>
where
    F: FnMut(&[u8], u32, u32) -> Result<Vec<u8>>,
    P: FnMut(u32, u32),
{
    let src_w = src.width();
    let src_h = src.height();
    ensure!(
        src_w > 0 && src_h > 0 && scale > 0 && tile_size > 0,
        "E_INVALID: 分块参数无效"
    );
    let dst_w = src_w
        .checked_mul(scale)
        .ok_or_else(|| anyhow!("E_LIMIT: 输出宽度溢出"))?;
    let dst_h = src_h
        .checked_mul(scale)
        .ok_or_else(|| anyhow!("E_LIMIT: 输出高度溢出"))?;
    let safe_overlap = overlap.min(tile_size.saturating_sub(1));

    let xs = tile_spans(src_w, tile_size, safe_overlap);
    let ys = tile_spans(src_h, tile_size, safe_overlap);
    let total_tiles = (xs.len() * ys.len()) as u32;
    let mut completed = 0u32;

    let mut dst = RgbImage::new(dst_w, dst_h);
    let dst_raw = dst.as_mut();
    let src_raw = src.as_raw();
    let out_ov = (safe_overlap * scale) as usize;

    let mut prev_strip_y0 = 0usize;
    let mut prev_strip_h = 0usize;
    let mut prev_accum: Vec<f32> = Vec::new();
    let mut prev_weight: Vec<f32> = Vec::new();

    for (yi, &(y0, y1)) in ys.iter().enumerate() {
        let th = y1 - y0;
        let out_y0 = (y0 * scale) as usize;
        let out_th = (th * scale) as usize;
        let has_top = yi > 0;
        let has_bottom = yi + 1 < ys.len();
        let top_feather = if has_top { out_ov.min(out_th) } else { 0 };
        let bottom_feather = if has_bottom { out_ov.min(out_th) } else { 0 };

        let mut strip_accum = vec![0.0_f32; (dst_w as usize) * out_th * 3];
        let mut strip_weight = vec![0.0_f32; (dst_w as usize) * out_th];

        // Copy overlapping tail from previous strip
        if prev_strip_h > 0 && out_y0 < prev_strip_y0 + prev_strip_h {
            let ov_start_in_prev = out_y0 - prev_strip_y0;
            let ov_rows = (prev_strip_y0 + prev_strip_h - out_y0).min(out_th);
            for dy in 0..ov_rows {
                let src_row_idx = (ov_start_in_prev + dy) * (dst_w as usize);
                let dst_row_idx = dy * (dst_w as usize);
                strip_accum[dst_row_idx * 3..(dst_row_idx + dst_w as usize) * 3].copy_from_slice(
                    &prev_accum[src_row_idx * 3..(src_row_idx + dst_w as usize) * 3],
                );
                strip_weight[dst_row_idx..dst_row_idx + dst_w as usize]
                    .copy_from_slice(&prev_weight[src_row_idx..src_row_idx + dst_w as usize]);
            }
        }

        for (xi, &(x0, x1)) in xs.iter().enumerate() {
            if cancel.load(Ordering::Acquire) {
                bail!("E_CANCELLED: 操作已取消");
            }
            let tw = x1 - x0;
            let out_x0 = (x0 * scale) as usize;
            let out_tw = (tw * scale) as usize;
            let has_left = xi > 0;
            let has_right = xi + 1 < xs.len();
            let left_feather = if has_left { out_ov.min(out_tw) } else { 0 };
            let right_feather = if has_right { out_ov.min(out_tw) } else { 0 };

            let mut tile_in = vec![0u8; (tw as usize) * (th as usize) * 3];
            for ty in 0..th as usize {
                let sy = (y0 as usize) + ty;
                let s_off = (sy * (src_w as usize) + (x0 as usize)) * 3;
                let d_off = ty * (tw as usize) * 3;
                tile_in[d_off..d_off + (tw as usize) * 3]
                    .copy_from_slice(&src_raw[s_off..s_off + (tw as usize) * 3]);
            }

            let tile_out = run_tile(&tile_in, tw, th)?;
            let expected_out_bytes = out_tw * out_th * 3;
            ensure!(
                tile_out.len() == expected_out_bytes,
                "E_INVALID: 分块输出缓冲长度不匹配（期望 {expected_out_bytes}，实际 {}）",
                tile_out.len()
            );

            let wx: Vec<f32> = (0..out_tw)
                .map(|x| feather_weight(x, out_tw, left_feather, right_feather))
                .collect();
            let wy: Vec<f32> = (0..out_th)
                .map(|y| feather_weight(y, out_th, top_feather, bottom_feather))
                .collect();

            for (ty, &wy_v) in wy.iter().enumerate().take(out_th) {
                let strip_row = ty * (dst_w as usize);
                let tile_row = ty * out_tw;
                for (tx, &wx_v) in wx.iter().enumerate().take(out_tw) {
                    let w = wy_v * wx_v;
                    let t_idx = (tile_row + tx) * 3;
                    let s_idx = strip_row + out_x0 + tx;
                    let sa = s_idx * 3;
                    strip_accum[sa] += (tile_out[t_idx] as f32) * w;
                    strip_accum[sa + 1] += (tile_out[t_idx + 1] as f32) * w;
                    strip_accum[sa + 2] += (tile_out[t_idx + 2] as f32) * w;
                    strip_weight[s_idx] += w;
                }
            }

            completed += 1;
            on_tile_done(completed, total_tiles);
        }

        let keep_bottom = if has_bottom {
            let next_out_y0 = (ys[yi + 1].0 * scale) as usize;
            (out_y0 + out_th).saturating_sub(next_out_y0)
        } else {
            0
        };
        let commit_rows = out_th.saturating_sub(keep_bottom);
        for dy in 0..commit_rows {
            let gy = out_y0 + dy;
            let dst_row_off = gy * (dst_w as usize) * 3;
            let strip_row_idx = dy * (dst_w as usize);
            for x in 0..dst_w as usize {
                let s_idx = strip_row_idx + x;
                let w = strip_weight[s_idx].max(1e-6);
                let sa = s_idx * 3;
                let da = dst_row_off + x * 3;
                dst_raw[da] = (strip_accum[sa] / w).round().clamp(0.0, 255.0) as u8;
                dst_raw[da + 1] = (strip_accum[sa + 1] / w).round().clamp(0.0, 255.0) as u8;
                dst_raw[da + 2] = (strip_accum[sa + 2] / w).round().clamp(0.0, 255.0) as u8;
            }
        }

        if keep_bottom > 0 {
            let tail_start = commit_rows * (dst_w as usize);
            prev_strip_y0 = out_y0 + commit_rows;
            prev_strip_h = keep_bottom;
            prev_accum = strip_accum[tail_start * 3..].to_vec();
            prev_weight = strip_weight[tail_start..].to_vec();
        } else {
            prev_strip_h = 0;
            prev_accum.clear();
            prev_weight.clear();
        }
    }

    Ok(dst)
}

pub fn tile_spans(total: u32, tile: u32, overlap: u32) -> Vec<(u32, u32)> {
    if total <= tile {
        return vec![(0, total)];
    }
    let step = tile.saturating_sub(overlap).max(1);
    let mut spans: Vec<(u32, u32)> = Vec::new();
    let mut start = 0u32;
    while start < total {
        let end = (start + tile).min(total);
        if end == total && end.saturating_sub(start) < overlap + 1 {
            let adjusted = total.saturating_sub(tile.min(total));
            if let Some(last) = spans.last() {
                if last.0 == adjusted && last.1 == total {
                    break;
                }
            }
            spans.push((adjusted, total));
            break;
        }
        spans.push((start, end));
        if end == total {
            break;
        }
        start = start.saturating_add(step);
    }
    spans
}

#[inline]
fn raised_cosine(pos: usize, width: usize) -> f32 {
    if width == 0 {
        return 1.0;
    }
    let t = (pos as f32 + 0.5) / (width as f32);
    0.5 - 0.5 * (std::f32::consts::PI * t.clamp(0.0, 1.0)).cos()
}

#[inline]
fn feather_weight(pos: usize, len: usize, left_ov: usize, right_ov: usize) -> f32 {
    let mut w = 1.0_f32;
    if left_ov > 0 && pos < left_ov {
        w = w.min(raised_cosine(pos, left_ov));
    }
    if right_ov > 0 && pos >= len.saturating_sub(right_ov) {
        let from_end = len - 1 - pos;
        w = w.min(raised_cosine(from_end, right_ov));
    }
    w.max(1e-4)
}

#[inline]
fn float01_to_u8(v: f32) -> u8 {
    if !v.is_finite() {
        return 0;
    }
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// Reflect-pads an RGB tile `(w x h)` up to `(target_w x target_h)`.
pub fn reflect_pad_rgb(src: &[u8], w: u32, h: u32, target_w: u32, target_h: u32) -> Vec<u8> {
    let tw = target_w as usize;
    let th = target_h as usize;
    let sw = w as usize;
    let sh = h as usize;
    let mut out = vec![0u8; tw * th * 3];
    for y in 0..th {
        let sy = reflect_index(y, sh);
        for x in 0..tw {
            let sx = reflect_index(x, sw);
            let s = (sy * sw + sx) * 3;
            let d = (y * tw + x) * 3;
            out[d] = src[s];
            out[d + 1] = src[s + 1];
            out[d + 2] = src[s + 2];
        }
    }
    out
}

#[inline]
fn reflect_index(i: usize, len: usize) -> usize {
    if len <= 1 {
        return 0;
    }
    if i < len {
        return i;
    }
    let period = 2 * (len - 1);
    let m = i % period;
    if m < len {
        m
    } else {
        period - m
    }
}

/// IEEE 754 binary32 -> binary16 conversion (round-to-nearest).
pub fn f32_to_f16(v: f32) -> u16 {
    let bits = v.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exp = ((bits >> 23) & 0xff) as i32;
    let mant = bits & 0x007f_ffff;

    if exp == 0xff {
        return sign | 0x7c00 | if mant != 0 { 0x0200 } else { 0 };
    }
    let new_exp = exp - 127 + 15;
    if new_exp >= 31 {
        return sign | 0x7c00;
    }
    if new_exp <= 0 {
        if new_exp < -10 {
            return sign;
        }
        let m = (mant | 0x0080_0000) >> (1 - new_exp);
        return sign | ((m + 0x1000) >> 13) as u16;
    }
    let rounded = ((new_exp as u32) << 10) + ((mant + 0x1000) >> 13);
    if rounded >= 0x7c00 {
        return sign | 0x7c00;
    }
    sign | (rounded as u16)
}

/// IEEE 754 binary16 -> binary32 conversion.
pub fn f16_to_f32(h: u16) -> f32 {
    let sign = ((h & 0x8000) as u32) << 16;
    let exp = ((h >> 10) & 0x1f) as u32;
    let mant = (h & 0x03ff) as u32;

    let bits = if exp == 0 {
        if mant == 0 {
            sign
        } else {
            let mut m = mant;
            let mut e: i32 = -14;
            while (m & 0x0400) == 0 {
                m <<= 1;
                e -= 1;
            }
            m &= 0x03ff;
            sign | (((e + 127) as u32) << 23) | (m << 13)
        }
    } else if exp == 31 {
        sign | 0x7f80_0000 | (mant << 13)
    } else {
        sign | ((exp + 112) << 23) | (mant << 13)
    };
    f32::from_bits(bits)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f16_roundtrip_preserves_unit_interval_and_mantissa_carry_boundaries() {
        for &v in &[
            0.0_f32, 0.001, 0.25, 0.4999, 0.5, 0.75, 0.9999, 1.0, 1.9999, 65504.0,
        ] {
            let back = f16_to_f32(f32_to_f16(v));
            let tol = (v * 0.002).max(0.002);
            assert!(
                (back - v).abs() <= tol,
                "f16 roundtrip drift for {v}: got {back}"
            );
        }
        assert!(f16_to_f32(f32_to_f16(100_000.0)).is_infinite());
    }

    #[test]
    fn reflect_pad_produces_exact_target_dimensions() {
        let src = vec![10, 20, 30, 40, 50, 60, 70, 80, 90, 100, 110, 120]; // 2x2
        let padded = reflect_pad_rgb(&src, 2, 2, 5, 4);
        assert_eq!(padded.len(), 5 * 4 * 3);
        assert_eq!(&padded[0..3], &[10, 20, 30]);
    }
}
