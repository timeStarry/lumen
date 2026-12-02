//! Minimal, crash-safe dynamic binding to the ONNX Runtime C API (v17+).
//!
//! Design invariants:
//! - Loaded dynamically at runtime via `libloading` (`onnxruntime.dll` / `libonnxruntime.dylib` /
//!   `libonnxruntime.so`) so the main Lumen installer stays zero-bloat and offline builds never fail.
//! - Uses canonical ORT v1.17+ `OrtApi` vtable slot indices (`extern "system"` / `ORT_API_CALL`),
//!   with null-pointer checks on every vtable entry and returned C pointer.
//! - Uses strict RAII wrappers for every `OrtStatus*`, `OrtEnv*`, `OrtSession*`, `OrtValue*`,
//!   `OrtTypeInfo*`, and `OrtAllocator` allocation, ensuring `SessionOptions` is dropped BEFORE
//!   the library handle is moved or unloaded.
//! - Caches `probe_runtime_cached` per `(canonical_path, len, mtime_nanos)` so repeated status
//!   queries never repeatedly `LoadLibrary`/`FreeLibrary` C++ `onnxruntime.dll`.
//! - Probes hardware execution providers gracefully (Windows DirectML, macOS CoreML) and falls back
//!   to CPU execution if unavailable or if EP initialization returns a non-null `OrtStatus*`.

use anyhow::{anyhow, bail, ensure, Result};
use libloading::Library;
use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::fs;
use std::path::Path;
use std::ptr;
use std::sync::{Mutex, OnceLock};
use std::time::UNIX_EPOCH;

pub const ORT_API_VERSION: u32 = 17;

// ONNXTensorElementDataType values from onnxruntime_c_api.h
const ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT: i32 = 1;
const ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT16: i32 = 10;

// OrtLoggingLevel
const ORT_LOGGING_LEVEL_WARNING: i32 = 2;
// ExecutionMode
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
    pub const SET_SESSION_EXECUTION_MODE: usize = 13;
    pub const DISABLE_MEM_PATTERN: usize = 17;
    pub const SET_INTRA_OP_NUM_THREADS: usize = 24;
    pub const SESSION_GET_INPUT_COUNT: usize = 30;
    pub const SESSION_GET_OUTPUT_COUNT: usize = 31;
    pub const SESSION_GET_INPUT_TYPE_INFO: usize = 33;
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
        let msg = if let Some(get_msg) =
            self.slot_unchecked::<unsafe extern "system" fn(*const OrtStatus) -> *const c_char>(
                api_slot::GET_ERROR_MESSAGE,
            ) {
            let msg_ptr = get_msg(status);
            if msg_ptr.is_null() {
                "Unknown ONNX Runtime error".to_owned()
            } else {
                CStr::from_ptr(msg_ptr).to_string_lossy().into_owned()
            }
        } else {
            "Unknown ONNX Runtime error".to_owned()
        };
        if let Some(release) =
            self.slot_unchecked::<unsafe extern "system" fn(*mut OrtStatus)>(api_slot::RELEASE_STATUS)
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

type ProbeCacheKey = (String, u64, u128);
static PROBE_CACHE: OnceLock<Mutex<HashMap<ProbeCacheKey, std::result::Result<RuntimeProbe, String>>>> =
    OnceLock::new();

fn load_ort_library(path: &Path, search_sibling_dir: bool) -> Result<Library> {
    #[cfg(windows)]
    {
        // LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR (0x0100) | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS (0x1000)
        // is used ONLY for trusted/managed directories so sibling DirectML.dll resolves cleanly.
        let flags: u32 = if search_sibling_dir {
            0x0000_0100 | 0x0000_1000
        } else {
            0x0000_1000
        };
        unsafe {
            libloading::os::windows::Library::load_with_flags(path, flags)
                .map(Library::from)
                .or_else(|err| {
                    if search_sibling_dir {
                        Library::new(path)
                    } else {
                        Err(err)
                    }
                })
                .map_err(|e| anyhow!("E_ONNX: 无法加载 ONNX Runtime ({}): {e}", path.display()))
        }
    }
    #[cfg(not(windows))]
    {
        let _ = search_sibling_dir;
        unsafe {
            Library::new(path)
                .map_err(|e| anyhow!("E_ONNX: 无法加载 ONNX Runtime ({}): {e}", path.display()))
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
                    String::new()
                } else {
                    CStr::from_ptr(ptr).to_string_lossy().into_owned()
                }
            })
            .unwrap_or_default();
        let get_api = (*base)
            .get_api
            .ok_or_else(|| anyhow!("E_ONNX: OrtApiBase.GetApi 缺失"))?;
        let api_ptr = get_api(ORT_API_VERSION);
        ensure!(
            !api_ptr.is_null(),
            "E_ONNX: 当前 ONNX Runtime 版本过旧（{version}），需要 >= 1.17"
        );
        Ok((
            OrtApiTable {
                ptrs: api_ptr as *const *const c_void,
            },
            version,
        ))
    }
}

/// Probes an ONNX Runtime shared library candidate without running inference.
/// Verifies `OrtGetApiBase`, API v17+ compatibility, version string, and available hardware EP.
pub fn probe_runtime_lib(path: &Path) -> Result<RuntimeProbe> {
    let lib = load_ort_library(path, true)?;
    let (_api, version) = resolve_api_table(&lib)?;
    let provider = detect_available_provider(&lib);
    Ok(RuntimeProbe {
        available: true,
        path: Some(path.to_string_lossy().into_owned()),
        version: (!version.is_empty()).then_some(version),
        provider,
    })
}

/// Process-cached runtime probe keyed by `(canonical_path, file_len, mtime_nanos)` so repeated
/// `ai.packs.list` calls never repeatedly `LoadLibrary` / `FreeLibrary` C++ `onnxruntime.dll`.
pub fn probe_runtime_cached(path: &Path) -> Result<RuntimeProbe> {
    let meta = fs::metadata(path)
        .map_err(|e| anyhow!("E_NOT_FOUND: 无法读取 ONNX Runtime ({}): {e}", path.display()))?;
    let canon = dunce::canonicalize(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .into_owned();
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let key: ProbeCacheKey = (canon, meta.len(), mtime);
    let cache = PROBE_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = cache.lock() {
        if let Some(cached) = guard.get(&key) {
            return match cached {
                Ok(probe) => Ok(probe.clone()),
                Err(msg) => Err(anyhow!("{msg}")),
            };
        }
    }
    let result = probe_runtime_lib(path);
    if let Ok(mut guard) = cache.lock() {
        match &result {
            Ok(probe) => {
                guard.insert(key, Ok(probe.clone()));
            }
            Err(err) => {
                guard.insert(key, Err(format!("{err:#}")));
            }
        }
    }
    result
}

fn detect_available_provider(lib: &Library) -> String {
    #[cfg(target_os = "windows")]
    unsafe {
        if lib
            .get::<unsafe extern "system" fn(*mut OrtSessionOptions, c_int) -> *mut OrtStatus>(
                b"OrtSessionOptionsAppendExecutionProvider_DML\0",
            )
            .is_ok()
        {
            return "DirectML".to_owned();
        }
    }
    #[cfg(target_os = "macos")]
    unsafe {
        if lib
            .get::<unsafe extern "system" fn(*mut OrtSessionOptions, u32) -> *mut OrtStatus>(
                b"OrtSessionOptionsAppendExecutionProvider_CoreML\0",
            )
            .is_ok()
        {
            return "CoreML".to_owned();
        }
    }
    let _ = lib;
    "CPU".to_owned()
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

pub struct OrtSuperResSession {
    // Field drop order: Drop::drop runs FIRST releasing session/mem_info/env while `_lib` is alive,
    // and Rust drops `_lib` LAST so DLL code is never unloaded before ORT release calls finish.
    api: OrtApiTable,
    env: *mut OrtEnv,
    session: *mut OrtSession,
    mem_info: *mut OrtMemoryInfo,
    input_name: CString,
    output_name: CString,
    is_fp16: bool,
    fixed_hw: Option<(u32, u32)>,
    provider: String,
    runtime_version: String,
    _lib: Library,
}

impl Drop for OrtSuperResSession {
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
                self.session = ptr::null_mut();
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
                self.mem_info = ptr::null_mut();
            }
            if !self.env.is_null() {
                if let Some(rel) = self
                    .api
                    .slot_unchecked::<unsafe extern "system" fn(*mut OrtEnv)>(
                        api_slot::RELEASE_ENV,
                    )
                {
                    rel(self.env);
                }
                self.env = ptr::null_mut();
            }
        }
    }
}

impl OrtSuperResSession {
    pub fn open(runtime_lib_path: &Path, model_path: &Path) -> Result<Self> {
        let lib = load_ort_library(runtime_lib_path, true)?;
        let (api, runtime_version) = resolve_api_table(&lib)?;

        unsafe {
            // 1. Create OrtEnv
            let create_env: unsafe extern "system" fn(
                c_int,
                *const c_char,
                *mut *mut OrtEnv,
            ) -> *mut OrtStatus = api.slot(api_slot::CREATE_ENV)?;
            let log_id = CString::new("lumen-sr")?;
            let mut env: *mut OrtEnv = ptr::null_mut();
            api.check(create_env(ORT_LOGGING_LEVEL_WARNING, log_id.as_ptr(), &mut env))?;
            ensure!(!env.is_null(), "E_ONNX: CreateEnv returned null");

            struct EnvCleanup(OrtApiTable, *mut OrtEnv);
            impl Drop for EnvCleanup {
                fn drop(&mut self) {
                    if !self.1.is_null() {
                        unsafe {
                            if let Some(rel) = self
                                .0
                                .slot_unchecked::<unsafe extern "system" fn(*mut OrtEnv)>(
                                    api_slot::RELEASE_ENV,
                                )
                            {
                                rel(self.1);
                            }
                        }
                    }
                }
            }
            let mut env_cleanup = EnvCleanup(api, env);

            // 2. Create SessionOptions & try hardware EP (DirectML / CoreML), fallback to CPU
            let (session, provider) = {
                let create_opts: unsafe extern "system" fn(
                    *mut *mut OrtSessionOptions,
                ) -> *mut OrtStatus = api.slot(api_slot::CREATE_SESSION_OPTIONS)?;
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

                let mut provider = "CPU".to_owned();
                #[cfg(target_os = "windows")]
                {
                    if let Ok(append_dml) = lib.get::<unsafe extern "system" fn(
                        *mut OrtSessionOptions,
                        c_int,
                    ) -> *mut OrtStatus>(
                        b"OrtSessionOptionsAppendExecutionProvider_DML\0",
                    ) {
                        let disable_mem: unsafe extern "system" fn(
                            *mut OrtSessionOptions,
                        ) -> *mut OrtStatus = api.slot(api_slot::DISABLE_MEM_PATTERN)?;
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
                    if let Ok(append_coreml) = lib.get::<unsafe extern "system" fn(
                        *mut OrtSessionOptions,
                        u32,
                    ) -> *mut OrtStatus>(
                        b"OrtSessionOptionsAppendExecutionProvider_CoreML\0",
                    ) {
                        if api.check(append_coreml(opts.ptr, 0)).is_ok() {
                            provider = "CoreML".to_owned();
                        }
                    }
                }

                // 3. Create Session from model path (UTF-16 on Windows, raw OsStr bytes on Unix)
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
                    api.check(create_session(env, wide.as_ptr(), opts.ptr, &mut session))
                };
                #[cfg(not(windows))]
                let session_res = {
                    use std::os::unix::ffi::OsStrExt;
                    let cpath = CString::new(model_path.as_os_str().as_bytes())?;
                    api.check(create_session(env, cpath.as_ptr(), opts.ptr, &mut session))
                };
                // Explicitly drop `opts` BEFORE `lib` is ever moved into `Self` (prevents DLL-unload UAF)
                drop(opts);
                session_res?;
                ensure!(!session.is_null(), "E_ONNX: CreateSession returned null");
                (session, provider)
            };

            // Create CPU memory info
            let create_mem_info: unsafe extern "system" fn(
                c_int,
                c_int,
                *mut *mut OrtMemoryInfo,
            ) -> *mut OrtStatus = api.slot(api_slot::CREATE_CPU_MEMORY_INFO)?;
            let mut mem_info: *mut OrtMemoryInfo = ptr::null_mut();
            if let Err(e) = api.check(create_mem_info(
                ORT_ARENA_ALLOCATOR,
                ORT_MEM_TYPE_DEFAULT,
                &mut mem_info,
            )) {
                if let Some(rel) = api
                    .slot_unchecked::<unsafe extern "system" fn(*mut OrtSession)>(
                        api_slot::RELEASE_SESSION,
                    )
                {
                    rel(session);
                }
                return Err(e);
            }
            ensure!(!mem_info.is_null(), "E_ONNX: CreateCpuMemoryInfo returned null");

            // Ownership transferred to Self; disable early-error env cleanup
            env_cleanup.1 = ptr::null_mut();
            let mut this = Self {
                api,
                env,
                session,
                mem_info,
                input_name: CString::new("input")?,
                output_name: CString::new("output")?,
                is_fp16: false,
                fixed_hw: None,
                provider,
                runtime_version,
                _lib: lib,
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
            "E_INVALID: ONNX 超分模型至少需要 1 个输入和 1 个输出张量"
        );

        let get_alloc: unsafe extern "system" fn(*mut *mut OrtAllocator) -> *mut OrtStatus =
            self.api.slot(api_slot::GET_ALLOCATOR_WITH_DEFAULT_OPTIONS)?;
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
        let _ = self.api.check(alloc_free(alloc, raw_in_name as *mut c_void));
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
        ensure!(!raw_out_name.is_null(), "E_ONNX: Output tensor name is null");
        let out_str = CStr::from_ptr(raw_out_name).to_string_lossy().into_owned();
        let _ = self
            .api
            .check(alloc_free(alloc, raw_out_name as *mut c_void));
        self.output_name = CString::new(out_str)?;

        // Inspect input tensor type & shape: require 4D NCHW with C == 3, FLOAT or FLOAT16
        let get_in_type: unsafe extern "system" fn(
            *const OrtSession,
            usize,
            *mut *mut OrtTypeInfo,
        ) -> *mut OrtStatus = self.api.slot(api_slot::SESSION_GET_INPUT_TYPE_INFO)?;
        let mut type_info_ptr: *mut OrtTypeInfo = ptr::null_mut();
        self.api
            .check(get_in_type(self.session, 0, &mut type_info_ptr))?;
        ensure!(!type_info_ptr.is_null(), "E_ONNX: Input type info is null");
        let type_info = TypeInfoGuard {
            api: self.api,
            ptr: type_info_ptr,
        };

        let cast_tensor: unsafe extern "system" fn(
            *const OrtTypeInfo,
            *mut *const OrtTensorTypeAndShapeInfo,
        ) -> *mut OrtStatus = self.api.slot(api_slot::CAST_TYPE_INFO_TO_TENSOR_INFO)?;
        let mut tensor_info: *const OrtTensorTypeAndShapeInfo = ptr::null();
        self.api.check(cast_tensor(type_info.ptr, &mut tensor_info))?;
        ensure!(
            !tensor_info.is_null(),
            "E_INVALID: ONNX 超分模型输入不是张量类型"
        );

        let get_elem_type: unsafe extern "system" fn(
            *const OrtTensorTypeAndShapeInfo,
            *mut i32,
        ) -> *mut OrtStatus = self.api.slot(api_slot::GET_TENSOR_ELEMENT_TYPE)?;
        let mut elem_type: i32 = 0;
        self.api.check(get_elem_type(tensor_info, &mut elem_type))?;
        self.is_fp16 = match elem_type {
            ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT => false,
            ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT16 => true,
            other => bail!("E_INVALID: 不支持的 ONNX 输入数据类型 ({other})，仅支持 FP32 / FP16"),
        };

        let get_dim_count: unsafe extern "system" fn(
            *const OrtTensorTypeAndShapeInfo,
            *mut usize,
        ) -> *mut OrtStatus = self.api.slot(api_slot::GET_DIMENSIONS_COUNT)?;
        let mut rank = 0usize;
        self.api.check(get_dim_count(tensor_info, &mut rank))?;
        ensure!(
            rank == 4,
            "E_INVALID: ONNX 超分模型输入维度应为 4D NCHW（实际为 {rank}D）"
        );

        let get_dims: unsafe extern "system" fn(
            *const OrtTensorTypeAndShapeInfo,
            *mut i64,
            usize,
        ) -> *mut OrtStatus = self.api.slot(api_slot::GET_DIMENSIONS)?;
        let mut dims = [0i64; 4];
        self.api.check(get_dims(tensor_info, dims.as_mut_ptr(), 4))?;
        ensure!(
            dims[0] == -1 || dims[0] == 1,
            "E_INVALID: ONNX 模型 batch 维度必须为 1 或动态（实际为 {}）",
            dims[0]
        );
        ensure!(
            dims[1] == 3 || dims[1] == -1,
            "E_INVALID: ONNX 超分模型通道数必须为 3 RGB NCHW（实际为 {}）",
            dims[1]
        );
        if dims[2] > 0 && dims[3] > 0 {
            ensure!(
                (32..=1024).contains(&dims[2]) && (32..=1024).contains(&dims[3]),
                "E_INVALID: 静态尺寸 ONNX 模型分块边长需在 32..=1024 px 之间（实际 {}×{}）",
                dims[3],
                dims[2]
            );
            self.fixed_hw = Some((dims[2] as u32, dims[3] as u32));
        }
        Ok(())
    }

    /// Runs ONNX inference on one sRGB `u8` RGB tile (`tile_w x tile_h`) and returns
    /// an sRGB `u8` RGB buffer of size `(tile_w * expected_scale) x (tile_h * expected_scale)`.
    pub fn infer_tile(
        &self,
        tile_rgb: &[u8],
        tile_w: u32,
        tile_h: u32,
        expected_scale: u32,
    ) -> Result<Vec<u8>> {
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
            (tile_h, tile_w, tile_rgb.to_vec())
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

            // Validate output tensor shape & type
            let get_shape_fn: unsafe extern "system" fn(
                *const OrtValue,
                *mut *mut OrtTensorTypeAndShapeInfo,
            ) -> *mut OrtStatus = self.api.slot(api_slot::GET_TENSOR_TYPE_AND_SHAPE)?;
            let mut out_shape_ptr: *mut OrtTensorTypeAndShapeInfo = ptr::null_mut();
            self.api
                .check(get_shape_fn(out_val.ptr, &mut out_shape_ptr))?;
            ensure!(!out_shape_ptr.is_null(), "E_ONNX: Output shape info is null");
            let out_shape = TensorShapeGuard {
                api: self.api,
                ptr: out_shape_ptr,
            };

            let get_elem_type: unsafe extern "system" fn(
                *const OrtTensorTypeAndShapeInfo,
                *mut i32,
            ) -> *mut OrtStatus = self.api.slot(api_slot::GET_TENSOR_ELEMENT_TYPE)?;
            let mut out_elem = 0i32;
            self.api.check(get_elem_type(out_shape.ptr, &mut out_elem))?;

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
                out_dims[0] == 1 && out_dims[1] == 3 && out_dims[2] == exp_h && out_dims[3] == exp_w,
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
            ensure!(!out_data_ptr.is_null(), "E_ONNX: Output tensor buffer is null");

            let out_w = (in_w * expected_scale) as usize;
            let out_h = (in_h * expected_scale) as usize;
            let out_hw = out_w * out_h;
            let crop_w = (tile_w * expected_scale) as usize;
            let crop_h = (tile_h * expected_scale) as usize;
            let mut result = vec![0u8; crop_w * crop_h * 3];

            match out_elem {
                ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT => {
                    let slice = std::slice::from_raw_parts(out_data_ptr as *const f32, 3 * out_hw);
                    for y in 0..crop_h {
                        for x in 0..crop_w {
                            let si = y * out_w + x;
                            let di = (y * crop_w + x) * 3;
                            result[di] = (slice[si].clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                            result[di + 1] =
                                (slice[out_hw + si].clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                            result[di + 2] =
                                (slice[2 * out_hw + si].clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                        }
                    }
                }
                ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT16 => {
                    let slice = std::slice::from_raw_parts(out_data_ptr as *const u16, 3 * out_hw);
                    for y in 0..crop_h {
                        for x in 0..crop_w {
                            let si = y * out_w + x;
                            let di = (y * crop_w + x) * 3;
                            result[di] = (f16_to_f32(slice[si]).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                            result[di + 1] =
                                (f16_to_f32(slice[out_hw + si]).clamp(0.0, 1.0) * 255.0 + 0.5)
                                    as u8;
                            result[di + 2] =
                                (f16_to_f32(slice[2 * out_hw + si]).clamp(0.0, 1.0) * 255.0 + 0.5)
                                    as u8;
                        }
                    }
                }
                other => bail!("E_INVALID: 不支持的 ONNX 输出数据类型 ({other})"),
            }
            Ok(result)
        }
    }
}

fn reflect_pad_rgb(src: &[u8], w: u32, h: u32, dst_w: u32, dst_h: u32) -> Vec<u8> {
    let mut out = vec![0u8; (dst_w as usize) * (dst_h as usize) * 3];
    let wi = w.max(1) as isize;
    let hi = h.max(1) as isize;
    let reflect = |mut idx: isize, len: isize| -> usize {
        if len <= 1 {
            return 0;
        }
        while idx < 0 || idx >= len {
            if idx < 0 {
                idx = -idx;
            }
            if idx >= len {
                idx = 2 * len - 2 - idx;
            }
        }
        idx as usize
    };
    for y in 0..dst_h as usize {
        let sy = reflect(y as isize, hi);
        for x in 0..dst_w as usize {
            let sx = reflect(x as isize, wi);
            let si = (sy * w as usize + sx) * 3;
            let di = (y * dst_w as usize + x) * 3;
            out[di..di + 3].copy_from_slice(&src[si..si + 3]);
        }
    }
    out
}

/// Compact IEEE-754 binary32 -> binary16 conversion with proper mantissa carry into exponent.
#[inline]
fn f32_to_f16(value: f32) -> u16 {
    let bits = value.to_bits();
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
        return sign | ((m + 0x0000_1000) >> 13) as u16;
    }
    // Use `+` (NOT `|`) so mantissa rounding overflow (0x400) carries cleanly into `new_exp`.
    let rounded_mant = ((mant + 0x0000_1000) >> 13) as u16;
    sign | (((new_exp as u16) << 10) + rounded_mant)
}

/// Compact IEEE-754 binary16 -> binary32 conversion.
#[inline]
fn f16_to_f32(h: u16) -> f32 {
    let sign = ((h as u32) & 0x8000) << 16;
    let exp = ((h >> 10) & 0x1f) as u32;
    let mant = (h & 0x03ff) as u32;
    let bits = if exp == 0 {
        if mant == 0 {
            sign
        } else {
            let mut m = mant;
            let mut e = 127 - 14;
            while (m & 0x0400) == 0 {
                m <<= 1;
                e -= 1;
            }
            m &= 0x03ff;
            sign | (e << 23) | (m << 13)
        }
    } else if exp == 31 {
        sign | 0x7f80_0000 | (mant << 13)
    } else {
        sign | ((exp + (127 - 15)) << 23) | (mant << 13)
    };
    f32::from_bits(bits)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f16_roundtrip_preserves_unit_interval_and_mantissa_carry_boundaries() {
        for i in 0..=255u8 {
            let v = i as f32 / 255.0;
            let h = f32_to_f16(v);
            let back = f16_to_f32(h);
            assert!(
                (v - back).abs() < 1e-3,
                "f16 roundtrip drift at {v}: got {back}"
            );
        }
        // Regression test for mantissa-overflow carry across odd exponents (0.4999, 0.9999, 1.9999)
        for &(val, expected) in &[
            (0.4999f32, 0.5f32),
            (0.9999f32, 1.0f32),
            (1.9999f32, 2.0f32),
            (65504.0f32, 65504.0f32),
        ] {
            let got = f16_to_f32(f32_to_f16(val));
            assert!(
                (got - expected).abs() < 1e-2,
                "f16 carry regression for {val}: expected ~{expected}, got {got}"
            );
        }
    }

    #[test]
    fn reflect_pad_produces_exact_target_dimensions() {
        let src = vec![10u8, 20, 30, 40, 50, 60, 70, 80, 90, 100, 110, 120];
        let padded = reflect_pad_rgb(&src, 2, 2, 4, 4);
        assert_eq!(padded.len(), 4 * 4 * 3);
        assert_eq!(&padded[0..3], &[10, 20, 30]);
    }
}
