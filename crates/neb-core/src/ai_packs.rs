//! Optional on-demand local AI Enhancement Pack registry, SHA-256 verifier,
//! and managed cache lifecycle (`<data_dir>/ai-packs/`).
//!
//! Design invariants:
//! - Main installer stays zero-bloat (`< 1 MB` delta): neural weights are never bundled.
//! - Installed packs and any AI denoise intermediate cache live exclusively under Lumen's
//!   managed data/cache directories; user photo directories are strictly untouched.
//! - Every install computes SHA-256 and commits atomically (`.tmp` -> rename).
//! - When an optional pack or local ONNX Runtime library is absent, Lumen transparently
//!   falls back to its built-in pure-Rust engine (`LSD` / `FFCC` / `OKLab` / `HH1 MAD`).

use anyhow::{bail, ensure, Context, Result};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// Hard safety cap per imported ONNX model pack (256 MiB).
pub const MAX_AI_PACK_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AiPackCategory {
    Level,
    Tone,
    Denoise,
    SuperRes,
    Segmentation,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AiPackStatus {
    NotInstalled,
    Installed,
    Corrupted,
}

#[derive(Debug, Clone, Serialize)]
pub struct AiPackSpec {
    pub id: &'static str,
    pub display_name: &'static str,
    pub category: AiPackCategory,
    pub version: &'static str,
    pub filename: &'static str,
    pub estimated_bytes: u64,
    pub fallback_engine: &'static str,
    pub implemented: bool,
    pub description: &'static str,
}

pub const AI_PACK_CATALOG: &[AiPackSpec] = &[
    AiPackSpec {
        id: "sr-2x",
        display_name: "超分辨率 2× 模型（Real-ESRGAN x2）",
        category: AiPackCategory::SuperRes,
        version: "1.0.0",
        filename: "realesrgan_x2.onnx",
        estimated_bytes: 17_200_000,
        fallback_engine: "builtin:lanczos_detail",
        implemented: true,
        description: "将照片长宽各放大 2 倍（像素量 4 倍），支持 512×512 羽化分块与 DirectML/CoreML 加速，适合人像、风光大幅输出与裁切补救。",
    },
    AiPackSpec {
        id: "sr-4x",
        display_name: "超分辨率 4× 模型（Real-ESRGAN x4）",
        category: AiPackCategory::SuperRes,
        version: "1.0.0",
        filename: "realesrgan_x4.onnx",
        estimated_bytes: 67_000_000,
        fallback_engine: "builtin:lanczos_detail",
        implemented: true,
        description: "将小尺寸或大幅裁切照片长宽各放大 4 倍（像素量 16 倍），适合低像素老照片、网络图或长焦重裁画面精细重构。",
    },
    AiPackSpec {
        id: "geocalib-level",
        display_name: "GeoCalib 重力场调平",
        category: AiPackCategory::Level,
        version: "1.0.0",
        filename: "geocalib_level_v1.onnx",
        estimated_bytes: 18_400_000,
        fallback_engine: "builtin:lsd",
        implemented: false,
        description: "基于重力场深度学习估计，补充无明显直线或自然风光场景的自动水平与透视调平。",
    },
    AiPackSpec {
        id: "fivek-tone",
        display_name: "FiveK 白盒色调模型",
        category: AiPackCategory::Tone,
        version: "1.0.0",
        filename: "fivek_tone_v1.onnx",
        estimated_bytes: 12_600_000,
        fallback_engine: "builtin:oklab",
        implemented: false,
        description: "学习专业摄影师调色偏好，直接输出可微调的白盒曝光/高光/阴影/对比度滑块参数。",
    },
    AiPackSpec {
        id: "nafnet-denoise",
        display_name: "NAFNet 深度高感降噪",
        category: AiPackCategory::Denoise,
        version: "1.0.0",
        filename: "nafnet_denoise_v1.onnx",
        estimated_bytes: 28_500_000,
        fallback_engine: "builtin:haar_mad",
        implemented: true,
        description: "针对 ISO 3200+ 暗光与 RAW 暗部提亮的神经网络降噪（支持 DirectML/CoreML 加速），中间底图仅存受管缓存，绝不污染照片目录。",
    },
    AiPackSpec {
        id: "mask-subject",
        display_name: "主体与背景分割（Silueta）",
        category: AiPackCategory::Segmentation,
        version: "1.0.0",
        filename: "subject_silueta.onnx",
        estimated_bytes: 44_200_000,
        fallback_engine: "builtin:unavailable",
        implemented: true,
        description: "本地高精度前景主体与背景软蒙版分割（320×320 + 亮度引导滤波贴边），解锁局部蒙版的 subject / background 语义选区。",
    },
    AiPackSpec {
        id: "mask-scene",
        display_name: "语义场景分割（PP-MobileSeg ADE20K）",
        category: AiPackCategory::Segmentation,
        version: "1.0.0",
        filename: "scene_pp_mobileseg_ade20k.onnx",
        estimated_bytes: 13_800_000,
        fallback_engine: "builtin:unavailable",
        implemented: true,
        description: "本地 150 类场景语义分割（512×512 + 引导滤波），解锁 sky / person / foliage / water / building 语义蒙版及精确人像肤色质检。",
    },
];

pub fn find_pack_spec(pack_id: &str) -> Option<&'static AiPackSpec> {
    AI_PACK_CATALOG.iter().find(|spec| spec.id == pack_id)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AiPackInstallRecord {
    pub id: String,
    pub version: String,
    pub filename: String,
    pub sha256: String,
    pub size_bytes: u64,
    pub installed_at: String,
    pub source_label: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct RegistryFile {
    #[serde(default = "registry_v1")]
    version: u32,
    #[serde(default)]
    packs: BTreeMap<String, AiPackInstallRecord>,
}

fn registry_v1() -> u32 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AiRuntimeStatus {
    pub runtime_available: bool,
    #[serde(default)]
    pub runtime_managed: bool,
    /// Where the active runtime came from: `"env" | "managed" | "bundled" | "system" | "none"`.
    #[serde(default)]
    pub runtime_source: String,
    /// True when an OS-provided runtime (e.g. Windows System32) is available as fallback.
    #[serde(default)]
    pub has_system_runtime: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runtime_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runtime_version: Option<String>,
    pub provider: String,
    pub packs_dir: String,
    pub cache_dir: String,
    pub total_installed_bytes: u64,
    pub installed_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AiPackView {
    pub id: String,
    pub display_name: String,
    pub category: AiPackCategory,
    pub version: String,
    pub filename: String,
    pub estimated_bytes: u64,
    pub description: String,
    pub fallback_engine: String,
    pub active_engine: String,
    pub implemented: bool,
    pub status: AiPackStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub installed_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub installed_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub issue: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AiPacksSnapshot {
    pub runtime: AiRuntimeStatus,
    pub packs: Vec<AiPackView>,
}

struct RuntimeCandidateResolution {
    available: bool,
    path: Option<String>,
    version: Option<String>,
    provider: String,
    managed: bool,
    source: String,
    has_system_runtime: bool,
    load_mode: crate::ort_runtime::RuntimeLoadMode,
}

#[derive(Debug, Clone)]
pub struct AiPackManager {
    packs_dir: PathBuf,
    cache_dir: PathBuf,
    sr_cache_dir: PathBuf,
    masks_cache_dir: PathBuf,
}

impl AiPackManager {
    pub fn open(data_dir: &Path) -> Self {
        let packs_dir = data_dir.join("ai-packs");
        // Best-effort sweep of Windows DLL tombstone dirs left behind by previous runtime removals.
        if let Ok(entries) = fs::read_dir(&packs_dir) {
            for entry in entries.flatten() {
                if let Some(name) = entry.file_name().to_str() {
                    if name.starts_with("runtime.removed.") {
                        let _ = fs::remove_dir_all(entry.path());
                    }
                }
            }
        }
        Self {
            packs_dir,
            cache_dir: data_dir.join("cache").join("ai-denoise"),
            sr_cache_dir: data_dir.join("cache").join("ai-super-res"),
            masks_cache_dir: data_dir.join("cache").join("ai-masks"),
        }
    }

    pub fn packs_dir(&self) -> &Path {
        &self.packs_dir
    }

    pub fn cache_dir(&self) -> &Path {
        &self.cache_dir
    }

    pub fn sr_cache_dir(&self) -> &Path {
        &self.sr_cache_dir
    }

    pub fn masks_cache_dir(&self) -> &Path {
        &self.masks_cache_dir
    }

    fn registry_path(&self) -> PathBuf {
        self.packs_dir.join("registry.json")
    }

    fn load_registry(&self) -> Result<RegistryFile> {
        let path = self.registry_path();
        if !path.is_file() {
            return Ok(RegistryFile::default());
        }
        let raw = fs::read_to_string(&path)
            .with_context(|| format!("E_IO: Cannot read {}", path.display()))?;
        serde_json::from_str(&raw).context("E_CORRUPT: AI pack registry JSON is invalid")
    }

    fn save_registry(&self, registry: &RegistryFile) -> Result<()> {
        fs::create_dir_all(&self.packs_dir)?;
        let target = self.registry_path();
        let tmp = self
            .packs_dir
            .join(format!("registry.{}.tmp", uuid::Uuid::new_v4()));
        let bytes = serde_json::to_vec_pretty(registry)?;
        {
            let mut file = File::create(&tmp)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
        }
        replace_file_atomically(&tmp, &target)?;
        Ok(())
    }

    /// Detects the first valid ONNX Runtime shared library candidate on this machine
    /// (`LUMEN_ORT_LIB`/`ORT_DYLIB_PATH` -> managed `<data_dir>/ai-packs/runtime/`
    /// -> sibling of binary -> Windows `%SystemRoot%\System32\onnxruntime.dll`),
    /// using process-cached probing so a broken candidate never shadows a valid fallback.
    pub fn detect_runtime(&self) -> (bool, Option<String>) {
        let probe = self.probe_runtime_candidates();
        (probe.available, probe.path)
    }

    /// Resolves the active ONNX Runtime path, load mode, and execution provider if available.
    pub fn resolved_runtime(
        &self,
    ) -> Option<(PathBuf, crate::ort_runtime::RuntimeLoadMode, String)> {
        let probe = self.probe_runtime_candidates();
        if probe.available {
            Some((PathBuf::from(probe.path?), probe.load_mode, probe.provider))
        } else {
            None
        }
    }

    /// Resolves `(runtime_path, load_mode, model_path, model_sha256)` when both runtime and `pack_id` are ready.
    pub fn resolved_runtime_and_model(
        &self,
        pack_id: &str,
    ) -> Option<(
        PathBuf,
        crate::ort_runtime::RuntimeLoadMode,
        PathBuf,
        String,
    )> {
        let (rt_path, load_mode, _) = self.resolved_runtime()?;
        let (model_path, sha256) = self.resolve_installed_pack_with_hash(pack_id)?;
        Some((rt_path, load_mode, model_path, sha256))
    }

    /// Compact fingerprint tag for preview/cache/ETag invalidation when `denoise_mode == "ai"`.
    pub fn ai_denoise_fingerprint_tag(&self) -> String {
        match self.resolved_runtime_and_model("nafnet-denoise") {
            Some((_, _, _, sha)) => {
                let prefix = &sha[..sha.len().min(12)];
                format!(":aidn={prefix}")
            }
            None => ":aidn=fallback".to_owned(),
        }
    }

    /// Compact fingerprint tag for preview/cache/ETag invalidation when `super_res.scale > 1`.
    pub fn ai_super_res_fingerprint_tag(&self, scale: u8) -> String {
        let pack_id = match scale {
            2 => "sr-2x",
            4 => "sr-4x",
            _ => return String::new(),
        };
        match self.resolved_runtime_and_model(pack_id) {
            Some((_, _, _, sha)) => {
                let prefix = &sha[..sha.len().min(12)];
                format!(":aisr{scale}={prefix}")
            }
            None => format!(":aisr{scale}=builtin"),
        }
    }

    /// Compact fingerprint tag for preview/cache invalidation when a recipe uses ONNX semantic masks.
    pub fn ai_semantic_mask_fingerprint_tag(
        &self,
        targets: &[crate::semantic_mask::SemanticMaskTarget],
    ) -> String {
        if targets.is_empty() {
            return String::new();
        }
        let mut need_subj = false;
        let mut need_scene = false;
        for t in targets {
            match t.pack_id() {
                crate::semantic_mask::PACK_MASK_SUBJECT => need_subj = true,
                crate::semantic_mask::PACK_MASK_SCENE => need_scene = true,
                _ => {}
            }
        }
        let mut tag = String::new();
        if need_subj {
            match self.resolved_runtime_and_model(crate::semantic_mask::PACK_MASK_SUBJECT) {
                Some((_, _, _, sha)) => {
                    tag.push_str(&format!(":ams={}", &sha[..sha.len().min(12)]))
                }
                None => tag.push_str(":ams=none"),
            }
        }
        if need_scene {
            match self.resolved_runtime_and_model(crate::semantic_mask::PACK_MASK_SCENE) {
                Some((_, _, _, sha)) => {
                    tag.push_str(&format!(":amc={}", &sha[..sha.len().min(12)]))
                }
                None => tag.push_str(":amc=none"),
            }
        }
        tag
    }

    fn system_runtime_candidate() -> Option<PathBuf> {
        #[cfg(target_os = "windows")]
        {
            let root = std::env::var_os("SystemRoot").or_else(|| std::env::var_os("WINDIR"))?;
            let path = PathBuf::from(root).join("System32").join("onnxruntime.dll");
            if path.is_file() {
                return Some(path);
            }
        }
        None
    }

    fn probe_runtime_candidates(&self) -> RuntimeCandidateResolution {
        use crate::ort_runtime::RuntimeLoadMode;

        let lib_name = if cfg!(target_os = "windows") {
            "onnxruntime.dll"
        } else if cfg!(target_os = "macos") {
            "libonnxruntime.dylib"
        } else {
            "libonnxruntime.so"
        };

        let managed_path = self.packs_dir.join("runtime").join(lib_name);
        let system_path = Self::system_runtime_candidate();
        // Check System32 presence via filesystem stat ONLY — never eagerly LoadLibrary/CreateEnv
        // on System32 when a higher-priority env/managed/bundled runtime is active (prevents
        // dual onnxruntime.dll / DirectML.dll conflicts inside the same process).
        let has_system_runtime = system_path.is_some();

        let mut candidates: Vec<(PathBuf, &'static str, RuntimeLoadMode, bool)> = Vec::new();
        for env_key in ["LUMEN_ORT_LIB", "ORT_DYLIB_PATH"] {
            if let Some(raw) = std::env::var_os(env_key) {
                let candidate = PathBuf::from(raw);
                if candidate.is_file() {
                    candidates.push((candidate, "env", RuntimeLoadMode::ManagedDir, false));
                }
            }
        }
        if managed_path.is_file() {
            candidates.push((managed_path, "managed", RuntimeLoadMode::ManagedDir, true));
        }
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                let sibling = dir.join(lib_name);
                if sibling.is_file() {
                    candidates.push((sibling, "bundled", RuntimeLoadMode::ManagedDir, false));
                }
            }
        }
        if let Some(sys) = system_path {
            candidates.push((sys, "system", RuntimeLoadMode::SystemDir, false));
        }

        for (candidate, source, load_mode, is_managed) in candidates {
            if let Ok(probe) = crate::ort_runtime::probe_runtime_cached(&candidate, load_mode) {
                return RuntimeCandidateResolution {
                    available: true,
                    path: probe.path,
                    version: probe.version,
                    provider: probe.provider,
                    managed: is_managed,
                    source: source.to_owned(),
                    has_system_runtime,
                    load_mode,
                };
            }
        }
        RuntimeCandidateResolution {
            available: false,
            path: None,
            version: None,
            provider: "builtin".to_owned(),
            managed: false,
            source: "none".to_owned(),
            has_system_runtime: false,
            load_mode: RuntimeLoadMode::ManagedDir,
        }
    }

    fn inspect_pack(
        &self,
        spec: &AiPackSpec,
        record: Option<&AiPackInstallRecord>,
        runtime_available: bool,
        verify_hash: bool,
    ) -> AiPackView {
        let (status, issue, installed_bytes, sha256, installed_at, source_label) = match record {
            None => (AiPackStatus::NotInstalled, None, None, None, None, None),
            Some(rec) => {
                let safe_name = Path::new(&rec.filename)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .filter(|n| !n.is_empty() && *n == rec.filename)
                    .unwrap_or(spec.filename);
                let model_path = self.packs_dir.join(spec.id).join(safe_name);
                match fs::metadata(&model_path) {
                    Err(_) => (
                        AiPackStatus::Corrupted,
                        Some("模型文件缺失，请重新导入或移除该扩展包".to_owned()),
                        Some(rec.size_bytes),
                        Some(rec.sha256.clone()),
                        Some(rec.installed_at.clone()),
                        Some(rec.source_label.clone()),
                    ),
                    Ok(meta) => {
                        let size_ok = meta.len() == rec.size_bytes && meta.len() > 0;
                        if !size_ok {
                            (
                                AiPackStatus::Corrupted,
                                Some("模型文件体积与校验记录不符".to_owned()),
                                Some(meta.len()),
                                Some(rec.sha256.clone()),
                                Some(rec.installed_at.clone()),
                                Some(rec.source_label.clone()),
                            )
                        } else if verify_hash {
                            match sha256_file(&model_path) {
                                Ok(actual) if actual == rec.sha256 => (
                                    AiPackStatus::Installed,
                                    None,
                                    Some(rec.size_bytes),
                                    Some(rec.sha256.clone()),
                                    Some(rec.installed_at.clone()),
                                    Some(rec.source_label.clone()),
                                ),
                                Ok(_) => (
                                    AiPackStatus::Corrupted,
                                    Some("SHA-256 校验失败，模型文件可能已损坏".to_owned()),
                                    Some(meta.len()),
                                    Some(rec.sha256.clone()),
                                    Some(rec.installed_at.clone()),
                                    Some(rec.source_label.clone()),
                                ),
                                Err(err) => (
                                    AiPackStatus::Corrupted,
                                    Some(format!("无法读取模型文件：{err}")),
                                    Some(meta.len()),
                                    Some(rec.sha256.clone()),
                                    Some(rec.installed_at.clone()),
                                    Some(rec.source_label.clone()),
                                ),
                            }
                        } else {
                            (
                                AiPackStatus::Installed,
                                None,
                                Some(rec.size_bytes),
                                Some(rec.sha256.clone()),
                                Some(rec.installed_at.clone()),
                                Some(rec.source_label.clone()),
                            )
                        }
                    }
                }
            }
        };

        // Honest runtime reporting: report `onnx:<id>` ONLY when the pack's inference kernel
        // is actually implemented, the model is installed & intact, AND ONNX Runtime is ready.
        let active_engine =
            if spec.implemented && status == AiPackStatus::Installed && runtime_available {
                format!("onnx:{}", spec.id)
            } else {
                spec.fallback_engine.to_owned()
            };

        AiPackView {
            id: spec.id.to_owned(),
            display_name: spec.display_name.to_owned(),
            category: spec.category,
            version: spec.version.to_owned(),
            filename: spec.filename.to_owned(),
            estimated_bytes: spec.estimated_bytes,
            description: spec.description.to_owned(),
            fallback_engine: spec.fallback_engine.to_owned(),
            active_engine,
            implemented: spec.implemented,
            status,
            installed_bytes,
            sha256,
            installed_at,
            source_label,
            issue,
        }
    }

    pub fn snapshot(&self, verify_hashes: bool) -> Result<AiPacksSnapshot> {
        self.snapshot_filtered(verify_hashes, false)
    }

    pub fn snapshot_filtered(
        &self,
        verify_hashes: bool,
        implemented_only: bool,
    ) -> Result<AiPacksSnapshot> {
        let registry = self.load_registry()?;
        let rt = self.probe_runtime_candidates();

        let mut packs = Vec::with_capacity(AI_PACK_CATALOG.len());
        let mut total_installed_bytes = 0u64;
        let mut installed_count = 0usize;
        for spec in AI_PACK_CATALOG {
            if implemented_only && !spec.implemented {
                continue;
            }
            let view = self.inspect_pack(
                spec,
                registry.packs.get(spec.id),
                rt.available,
                verify_hashes,
            );
            if view.status == AiPackStatus::Installed {
                installed_count += 1;
                total_installed_bytes =
                    total_installed_bytes.saturating_add(view.installed_bytes.unwrap_or(0));
            }
            packs.push(view);
        }
        Ok(AiPacksSnapshot {
            runtime: AiRuntimeStatus {
                runtime_available: rt.available,
                runtime_managed: rt.managed,
                runtime_source: rt.source,
                has_system_runtime: rt.has_system_runtime,
                runtime_path: rt.path,
                runtime_version: rt.version,
                provider: rt.provider,
                packs_dir: self.packs_dir.to_string_lossy().into_owned(),
                cache_dir: self.cache_dir.to_string_lossy().into_owned(),
                total_installed_bytes,
                installed_count,
            },
            packs,
        })
    }

    /// Resolves the on-disk `.onnx` model path and recorded SHA-256 if `pack_id` is installed and intact.
    pub fn resolve_installed_pack_with_hash(&self, pack_id: &str) -> Option<(PathBuf, String)> {
        let spec = find_pack_spec(pack_id)?;
        let registry = self.load_registry().ok()?;
        let rec = registry.packs.get(pack_id)?;
        let safe_name = Path::new(&rec.filename)
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|n| !n.is_empty() && *n == rec.filename)
            .unwrap_or(spec.filename);
        let model_path = self.packs_dir.join(spec.id).join(safe_name);
        let meta = fs::metadata(&model_path).ok()?;
        if meta.len() == rec.size_bytes && meta.len() > 0 {
            Some((model_path, rec.sha256.clone()))
        } else {
            None
        }
    }

    /// Resolves the on-disk `.onnx` model path if `pack_id` is installed and intact.
    pub fn resolve_installed_pack_path(&self, pack_id: &str) -> Option<PathBuf> {
        self.resolve_installed_pack_with_hash(pack_id)
            .map(|(p, _)| p)
    }

    /// Imports an ONNX Runtime shared library (`onnxruntime.dll` / `.dylib` / `.so`) into
    /// `<data_dir>/ai-packs/runtime/`, validating extension & size first, staging in the isolated
    /// managed directory, and verifying `OrtGetApiBase` >= v17 BEFORE committing.
    pub fn install_runtime_from_file(&self, source_path: &Path) -> Result<AiRuntimeStatus> {
        ensure!(
            source_path.is_file(),
            "E_NOT_FOUND: ONNX Runtime 文件不存在：{}",
            source_path.display()
        );
        let expected_ext = if cfg!(target_os = "windows") {
            "dll"
        } else if cfg!(target_os = "macos") {
            "dylib"
        } else {
            "so"
        };
        let actual_ext = source_path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_default();
        ensure!(
            actual_ext == expected_ext,
            "E_INVALID: 运行库扩展名应为 .{expected_ext}（收到 .{actual_ext}）"
        );
        let meta = fs::metadata(source_path)?;
        ensure!(meta.len() > 0, "E_INVALID: 运行库文件为空");
        ensure!(
            meta.len() <= MAX_AI_PACK_BYTES,
            "E_LIMIT: 运行库文件超过 256 MiB 安全上限"
        );

        let lib_name = if cfg!(target_os = "windows") {
            "onnxruntime.dll"
        } else if cfg!(target_os = "macos") {
            "libonnxruntime.dylib"
        } else {
            "libonnxruntime.so"
        };
        let rt_dir = self.packs_dir.join("runtime");
        fs::create_dir_all(&rt_dir)?;
        let dest = rt_dir.join(lib_name);
        let tmp = rt_dir.join(format!("staging.{}.{expected_ext}", uuid::Uuid::new_v4()));
        if let Err(err) = copy_and_hash(source_path, &tmp, MAX_AI_PACK_BYTES) {
            let _ = fs::remove_file(&tmp);
            return Err(err);
        }
        // Probe only AFTER isolating the file inside Lumen's managed runtime directory
        let probe = match crate::ort_runtime::probe_runtime_lib(&tmp) {
            Ok(p) => p,
            Err(err) => {
                let _ = fs::remove_file(&tmp);
                return Err(err);
            }
        };
        // Evict any cached OrtRuntime/Session pointing at the old managed DLL BEFORE replacing it.
        crate::ort_runtime::evict_runtime_under(&rt_dir);
        replace_file_atomically(&tmp, &dest)?;

        // On Windows, if DirectML.dll exists beside the imported onnxruntime.dll, copy it safely too.
        #[cfg(target_os = "windows")]
        if let Some(src_dir) = source_path.parent() {
            let dml = src_dir.join("DirectML.dll");
            if dml.is_file() {
                let dml_dst = rt_dir.join("DirectML.dll");
                let dml_tmp = rt_dir.join(format!("DirectML.dll.{}.tmp", uuid::Uuid::new_v4()));
                if copy_and_hash(&dml, &dml_tmp, MAX_AI_PACK_BYTES).is_ok() {
                    let _ = replace_file_atomically(&dml_tmp, &dml_dst);
                } else {
                    let _ = fs::remove_file(&dml_tmp);
                }
            }
        }

        crate::ort_runtime::clear_runtime_caches();
        // Invalidate stale builtin/ONNX caches for Super-Res, AI Denoise, and Semantic Masks.
        crate::super_res::clear_memory_cache();
        crate::semantic_mask::clear_memory_cache();
        let _ = fs::remove_dir_all(&self.sr_cache_dir);
        let _ = fs::remove_dir_all(&self.cache_dir);
        let _ = fs::remove_dir_all(&self.masks_cache_dir);

        let mut snap = self.snapshot_filtered(false, true)?;
        if snap.runtime.runtime_version.is_none() {
            snap.runtime.runtime_version = probe.version;
        }
        Ok(snap.runtime)
    }

    /// Removes the managed ONNX Runtime directory under `<data_dir>/ai-packs/runtime/`.
    pub fn remove_runtime(&self) -> Result<AiRuntimeStatus> {
        let rt_dir = self.packs_dir.join("runtime");
        // Drop cached sessions + managed OrtRuntime BEFORE deleting DLLs (required on Windows).
        crate::ort_runtime::evict_runtime_under(&rt_dir);
        if rt_dir.exists() {
            if let Err(err) = fs::remove_dir_all(&rt_dir) {
                // On Windows, if an in-flight inference worker still holds an Arc<OrtRuntime>,
                // move the directory to a tombstone name so it is immediately inactive and swept on next startup.
                let tombstone = self
                    .packs_dir
                    .join(format!("runtime.removed.{}", uuid::Uuid::new_v4()));
                fs::rename(&rt_dir, &tombstone).with_context(|| {
                    format!("E_IN_USE: 无法移除正在使用的 ONNX 运行库目录 ({err})")
                })?;
            }
        }
        crate::ort_runtime::clear_runtime_caches();
        crate::super_res::clear_memory_cache();
        crate::semantic_mask::clear_memory_cache();
        let _ = fs::remove_dir_all(&self.sr_cache_dir);
        let _ = fs::remove_dir_all(&self.cache_dir);
        let _ = fs::remove_dir_all(&self.masks_cache_dir);
        Ok(self.snapshot_filtered(false, true)?.runtime)
    }

    /// Returns the active engine descriptor (`"onnx:<id>"` or `"builtin:<fallback>"`) for a category.
    pub fn active_engine_for(&self, category: AiPackCategory) -> String {
        let fallback = AI_PACK_CATALOG
            .iter()
            .find(|s| s.category == category)
            .map(|s| s.fallback_engine)
            .unwrap_or("builtin");
        let Ok(snap) = self.snapshot(false) else {
            return fallback.to_owned();
        };
        snap.packs
            .into_iter()
            .find(|p| p.category == category)
            .map(|p| p.active_engine)
            .unwrap_or_else(|| fallback.to_owned())
    }

    /// Installs an optional AI pack from a local `.onnx` / `.nebpack` file into Lumen's
    /// managed `<data_dir>/ai-packs/<pack_id>/` directory with atomic rename and SHA-256 verification.
    pub fn install_from_file(
        &self,
        pack_id: &str,
        source_path: &Path,
        expected_sha256: Option<&str>,
    ) -> Result<AiPackView> {
        let spec = find_pack_spec(pack_id)
            .ok_or_else(|| anyhow::anyhow!("E_INVALID: Unknown AI pack '{pack_id}'"))?;
        ensure!(
            source_path.is_file(),
            "E_NOT_FOUND: Model file does not exist: {}",
            source_path.display()
        );
        let meta = fs::metadata(source_path)?;
        ensure!(meta.len() > 0, "E_INVALID: Model file is empty");
        ensure!(
            meta.len() <= MAX_AI_PACK_BYTES,
            "E_LIMIT: Model file exceeds 256 MiB safety limit"
        );
        let ext = source_path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_default();
        ensure!(
            matches!(ext.as_str(), "onnx" | "nebpack" | "ort" | "bin"),
            "E_INVALID: Unsupported model extension '.{ext}' (expected .onnx or .nebpack)"
        );

        let pack_dir = self.packs_dir.join(spec.id);
        fs::create_dir_all(&pack_dir)?;
        let dest = pack_dir.join(spec.filename);
        let tmp = pack_dir.join(format!("{}.{}.tmp", spec.filename, uuid::Uuid::new_v4()));

        let (size_bytes, sha256) = match copy_and_hash(source_path, &tmp, MAX_AI_PACK_BYTES) {
            Ok(pair) => pair,
            Err(err) => {
                let _ = fs::remove_file(&tmp);
                return Err(err);
            }
        };
        if let Some(expected) = expected_sha256.map(str::trim).filter(|s| !s.is_empty()) {
            if !sha256.eq_ignore_ascii_case(expected) {
                let _ = fs::remove_file(&tmp);
                bail!(
                    "E_CHECKSUM: SHA-256 mismatch for {pack_id} (expected {expected}, got {sha256})"
                );
            }
        }
        // When ONNX Runtime is available and the pack is a wired image-to-image ONNX slot,
        // pre-validate the 4D NCHW C=3 signature for ALL extensions BEFORE committing so
        // corrupt or mismatched models cannot bypass validation via renamed extensions.
        let expected_scale = match spec.id {
            "sr-2x" => Some(2),
            "sr-4x" => Some(4),
            "nafnet-denoise" => Some(1),
            _ => None,
        };
        if expected_scale.is_some() {
            if let Some((rt_path, load_mode, _)) = self.resolved_runtime() {
                if let Err(err) = crate::ort_runtime::validate_image_model(
                    &rt_path,
                    load_mode,
                    &tmp,
                    expected_scale,
                ) {
                    let _ = fs::remove_file(&tmp);
                    return Err(err);
                }
            }
        } else if let Some(min_channels) = match spec.id {
            "mask-subject" => Some(1usize),
            "mask-scene" => Some(15usize),
            _ => None,
        } {
            if let Some((rt_path, load_mode, _)) = self.resolved_runtime() {
                if let Err(err) =
                    crate::ort_runtime::validate_mask_model(&rt_path, load_mode, &tmp, min_channels)
                {
                    let _ = fs::remove_file(&tmp);
                    return Err(err);
                }
            }
        }

        replace_file_atomically(&tmp, &dest)?;
        crate::ort_runtime::clear_session_cache();
        if spec.category == AiPackCategory::Denoise {
            crate::denoise_ai::clear_memory_cache();
            if self.cache_dir.exists() {
                let _ = fs::remove_dir_all(&self.cache_dir);
            }
        } else if spec.category == AiPackCategory::SuperRes {
            crate::super_res::clear_memory_cache();
            if self.sr_cache_dir.exists() {
                let _ = fs::remove_dir_all(&self.sr_cache_dir);
            }
        } else if spec.category == AiPackCategory::Segmentation {
            crate::semantic_mask::clear_memory_cache();
            if self.masks_cache_dir.exists() {
                let _ = fs::remove_dir_all(&self.masks_cache_dir);
            }
        }

        let mut registry = self.load_registry()?;
        let source_label = source_path
            .file_name()
            .and_then(|n| n.to_str())
            .map(|n| format!("local:{n}"))
            .unwrap_or_else(|| "local_import".to_owned());
        let record = AiPackInstallRecord {
            id: spec.id.to_owned(),
            version: spec.version.to_owned(),
            filename: spec.filename.to_owned(),
            sha256,
            size_bytes,
            installed_at: Utc::now().to_rfc3339(),
            source_label,
        };
        registry.packs.insert(spec.id.to_owned(), record.clone());
        self.save_registry(&registry)?;

        let (runtime_available, _) = self.detect_runtime();
        Ok(self.inspect_pack(spec, Some(&record), runtime_available, false))
    }

    /// Removes an installed AI pack and cleans any managed AI intermediate cache.
    pub fn remove(&self, pack_id: &str) -> Result<AiPackView> {
        let spec = find_pack_spec(pack_id)
            .ok_or_else(|| anyhow::anyhow!("E_INVALID: Unknown AI pack '{pack_id}'"))?;
        // Release cached ORT sessions holding file handles BEFORE removing files on Windows.
        crate::ort_runtime::clear_session_cache();
        let pack_dir = self.packs_dir.join(spec.id);
        if pack_dir.exists() {
            fs::remove_dir_all(&pack_dir)?;
        }
        if spec.category == AiPackCategory::Denoise {
            crate::denoise_ai::clear_memory_cache();
            if self.cache_dir.exists() {
                let _ = fs::remove_dir_all(&self.cache_dir);
            }
        } else if spec.category == AiPackCategory::SuperRes {
            crate::super_res::clear_memory_cache();
            if self.sr_cache_dir.exists() {
                let _ = fs::remove_dir_all(&self.sr_cache_dir);
            }
        } else if spec.category == AiPackCategory::Segmentation {
            crate::semantic_mask::clear_memory_cache();
            if self.masks_cache_dir.exists() {
                let _ = fs::remove_dir_all(&self.masks_cache_dir);
            }
        }
        let mut registry = self.load_registry()?;
        registry.packs.remove(spec.id);
        self.save_registry(&registry)?;

        let (runtime_available, _) = self.detect_runtime();
        Ok(self.inspect_pack(spec, None, runtime_available, false))
    }
}

fn replace_file_atomically(tmp: &Path, dst: &Path) -> Result<()> {
    match fs::rename(tmp, dst) {
        Ok(()) => Ok(()),
        Err(first_err) => {
            // Windows returns AlreadyExists/PermissionDenied when replacing an existing file.
            // Keep a backup so the destination is never lost if the rename fails mid-way.
            if dst.exists() {
                let backup = dst.with_extension(format!("bak.{}", uuid::Uuid::new_v4()));
                fs::rename(dst, &backup).with_context(|| {
                    format!(
                        "E_IO: Cannot stage backup before replacing {}",
                        dst.display()
                    )
                })?;
                if let Err(err) = fs::rename(tmp, dst) {
                    let _ = fs::rename(&backup, dst);
                    return Err(err)
                        .with_context(|| format!("E_IO: Cannot replace {}", dst.display()));
                }
                let _ = fs::remove_file(&backup);
                Ok(())
            } else {
                Err(first_err).with_context(|| format!("E_IO: Cannot commit {}", dst.display()))
            }
        }
    }
}

fn copy_and_hash(src: &Path, dst: &Path, max_bytes: u64) -> Result<(u64, String)> {
    let file = File::open(src)?;
    let mut reader = file.take(max_bytes.saturating_add(1));
    let mut writer = File::create(dst)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total = total.saturating_add(n as u64);
        ensure!(
            total <= max_bytes,
            "E_LIMIT: Model file exceeds 256 MiB safety limit"
        );
        writer.write_all(&buf[..n])?;
        hasher.update(&buf[..n]);
    }
    writer.sync_all()?;
    Ok((total, hex_lower(&hasher.finalize())))
}

fn sha256_file(path: &Path) -> Result<String> {
    let mut reader = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex_lower(&hasher.finalize()))
}

fn hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}
