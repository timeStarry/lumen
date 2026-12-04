//! Two-level managed cache for non-destructive Super-Resolution base images (`<data_dir>/cache/ai-super-res/`).
//!
//! Architecture invariants:
//! - Source photos and original folders are never touched.
//! - Cache key depends ONLY on `(source_fingerprint, engine_or_model_sha256, scale)` —
//!   100% independent of tone/WB/curve/color/detail/crop sliders so subsequent edits reuse the cached
//!   super-res base in `< 5 ms` without ever re-running inference or re-decoding the full RAW.
//! - L1 in-memory hot cache holds up to `MEM_CACHE_CAP = 2` frames capped at `MEM_CACHE_LIMIT_BYTES = 640 MiB`.
//! - L2 disk cache stores lossless fast-compressed PNGs + tiny `.json` metadata sidecar with atomic write
//!   and true LRU eviction at `2 GiB`.
//! - Grid thumbnails and non-edit previews run with `allow_compute = false` and never trigger cold inference.

use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{bail, Result};
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{ColorType, ImageEncoder, RgbImage};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::ai_packs::AiPackManager;
use crate::icc::{self, KnownGamut};

use super::{
    builtin, ort_ffi, pack_id_for_scale, upscale_rgb_tiled, validate_output_bounds,
    SuperResProgress, SR_TILE_OVERLAP, SR_TILE_SIZE,
};

const DISK_CACHE_LIMIT_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const MEM_CACHE_CAP: usize = 2;
const MEM_CACHE_LIMIT_BYTES: usize = 640 * 1024 * 1024;

#[derive(Clone)]
pub struct SuperResBaseContext<'a> {
    pub ai_packs: &'a AiPackManager,
    pub source_fingerprint: String,
    /// `"raw_demosaic"` | `"embedded_jpeg"` | `"raster"`
    pub decode_source: &'static str,
    pub orientation: u8,
    pub scale: u8,
    /// When `false`, only L1/L2 cache hits are returned — never runs cold inference.
    pub allow_compute: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SuperResBaseMeta {
    pub source_width: u32,
    pub source_height: u32,
    pub width: u32,
    pub height: u32,
    pub scale: u8,
    pub decode_source: String,
    pub gamut: String,
    pub orientation: u8,
    pub engine: String,
    pub execution_provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_reason: Option<String>,
}

#[derive(Debug, Clone)]
pub struct SuperResBaseOutcome {
    pub image: Arc<RgbImage>,
    pub meta: SuperResBaseMeta,
    pub cache_hit: bool,
}

struct MemCacheEntry {
    key: String,
    image: Arc<RgbImage>,
    meta: SuperResBaseMeta,
    bytes: usize,
}

static MEM_CACHE: OnceLock<Mutex<VecDeque<MemCacheEntry>>> = OnceLock::new();

pub fn clear_memory_cache() {
    if let Some(lock) = MEM_CACHE.get() {
        if let Ok(mut guard) = lock.lock() {
            guard.clear();
        }
    }
}

pub fn has_memory_cache_entries() -> bool {
    MEM_CACHE
        .get()
        .and_then(|lock| lock.lock().ok())
        .is_some_and(|guard| !guard.is_empty())
}

fn mem_cache_get(key: &str) -> Option<(Arc<RgbImage>, SuperResBaseMeta)> {
    let lock = MEM_CACHE.get_or_init(|| Mutex::new(VecDeque::with_capacity(MEM_CACHE_CAP)));
    let mut guard = lock.lock().ok()?;
    let pos = guard.iter().position(|e| e.key == key)?;
    let entry = guard.remove(pos)?;
    let out = (Arc::clone(&entry.image), entry.meta.clone());
    guard.push_front(entry);
    Some(out)
}

fn mem_cache_put(key: String, image: Arc<RgbImage>, meta: SuperResBaseMeta) {
    let lock = MEM_CACHE.get_or_init(|| Mutex::new(VecDeque::with_capacity(MEM_CACHE_CAP)));
    let Ok(mut guard) = lock.lock() else {
        return;
    };
    let entry_bytes = image.as_raw().len();
    guard.retain(|e| e.key != key);
    let mut total_bytes: usize = guard.iter().map(|e| e.bytes).sum();
    while !guard.is_empty()
        && (guard.len() >= MEM_CACHE_CAP || total_bytes + entry_bytes > MEM_CACHE_LIMIT_BYTES)
    {
        if let Some(evicted) = guard.pop_back() {
            total_bytes = total_bytes.saturating_sub(evicted.bytes);
        }
    }
    guard.push_front(MemCacheEntry {
        key,
        image,
        meta,
        bytes: entry_bytes,
    });
}

pub fn gamut_to_tag(g: KnownGamut) -> &'static str {
    match g {
        KnownGamut::Srgb => "srgb",
        KnownGamut::DisplayP3 => "p3",
        KnownGamut::AdobeRgb => "adobergb",
    }
}

pub fn gamut_from_tag(tag: &str) -> KnownGamut {
    match tag {
        "p3" => KnownGamut::DisplayP3,
        "adobergb" => KnownGamut::AdobeRgb,
        _ => KnownGamut::Srgb,
    }
}

pub fn compute_cache_key(source_fingerprint: &str, engine_or_model_sha: &str, scale: u8) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"lumen-ai-sr-v2|");
    hasher.update(source_fingerprint.as_bytes());
    hasher.update(b"|");
    hasher.update(engine_or_model_sha.as_bytes());
    hasher.update(b"|");
    hasher.update(format!("{scale}").as_bytes());
    hex::encode(hasher.finalize())
}

fn touch_file(path: &Path) {
    if let Ok(file) = fs::OpenOptions::new().write(true).open(path) {
        let _ = file.set_modified(SystemTime::now());
    }
}

fn read_disk_meta(cache_dir: &Path, key: &str) -> Option<SuperResBaseMeta> {
    let png_path = cache_dir.join(format!("{key}.png"));
    let meta_path = cache_dir.join(format!("{key}.json"));
    if !png_path.is_file() || !meta_path.is_file() {
        return None;
    }
    let raw = fs::read_to_string(&meta_path).ok()?;
    serde_json::from_str(&raw).ok()
}

fn read_disk_entry(cache_dir: &Path, key: &str) -> Option<(RgbImage, SuperResBaseMeta)> {
    let meta = read_disk_meta(cache_dir, key)?;
    let png_path = cache_dir.join(format!("{key}.png"));
    let img = image::open(&png_path).ok()?.to_rgb8();
    if img.width() != meta.width || img.height() != meta.height {
        let _ = fs::remove_file(&png_path);
        let _ = fs::remove_file(cache_dir.join(format!("{key}.json")));
        return None;
    }
    touch_file(&png_path);
    Some((img, meta))
}

fn write_disk_entry(cache_dir: &Path, key: &str, img: &RgbImage, meta: &SuperResBaseMeta) {
    if fs::create_dir_all(cache_dir).is_err() {
        return;
    }
    let png_dest = cache_dir.join(format!("{key}.png"));
    let meta_dest = cache_dir.join(format!("{key}.json"));
    let nonce = uuid::Uuid::new_v4();
    let png_tmp = cache_dir.join(format!("{key}.{nonce}.tmp.png"));
    let meta_tmp = cache_dir.join(format!("{key}.{nonce}.tmp.json"));

    let write_ok = (|| -> Result<(), ()> {
        let file = File::create(&png_tmp).map_err(|_| ())?;
        let writer = BufWriter::new(file);
        let encoder =
            PngEncoder::new_with_quality(writer, CompressionType::Fast, FilterType::Adaptive);
        encoder
            .write_image(
                img.as_raw(),
                img.width(),
                img.height(),
                ColorType::Rgb8.into(),
            )
            .map_err(|_| ())?;
        let meta_bytes = serde_json::to_vec(meta).map_err(|_| ())?;
        fs::write(&meta_tmp, meta_bytes).map_err(|_| ())?;
        Ok(())
    })()
    .is_ok();

    if write_ok {
        let png_moved = replace_cache_file(&png_tmp, &png_dest);
        let meta_moved = replace_cache_file(&meta_tmp, &meta_dest);
        if png_moved && meta_moved {
            evict_disk_cache_lru(cache_dir, DISK_CACHE_LIMIT_BYTES, &png_dest);
            return;
        }
    }
    let _ = fs::remove_file(&png_tmp);
    let _ = fs::remove_file(&meta_tmp);
}

fn replace_cache_file(tmp: &Path, dest: &Path) -> bool {
    if fs::rename(tmp, dest).is_ok() {
        return true;
    }
    // Same-key content is deterministic; on Windows where rename doesn't overwrite,
    // if dest already exists and is non-empty, keep it idempotently rather than creating a miss window.
    if fs::metadata(dest).is_ok_and(|m| m.is_file() && m.len() > 0) {
        let _ = fs::remove_file(tmp);
        return true;
    }
    let _ = fs::remove_file(dest);
    fs::rename(tmp, dest).is_ok()
}

fn evict_disk_cache_lru(cache_dir: &Path, limit_bytes: u64, keep_path: &Path) {
    let Ok(entries) = fs::read_dir(cache_dir) else {
        return;
    };
    let mut files: Vec<(PathBuf, u64, SystemTime)> = Vec::new();
    let mut total: u64 = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if !name.ends_with(".png") || name.ends_with(".tmp.png") {
            continue;
        }
        if let Ok(meta) = entry.metadata() {
            if !meta.is_file() {
                continue;
            }
            let len = meta.len();
            let mtime = meta.modified().unwrap_or(UNIX_EPOCH);
            total = total.saturating_add(len);
            files.push((path, len, mtime));
        }
    }
    if total <= limit_bytes {
        return;
    }
    files.sort_by_key(|(_, _, mtime)| *mtime);
    for (path, len, _) in files {
        if total <= limit_bytes {
            break;
        }
        if path == keep_path {
            continue;
        }
        if fs::remove_file(&path).is_ok() {
            let sidecar = path.with_extension("json");
            let _ = fs::remove_file(sidecar);
            total = total.saturating_sub(len);
        }
    }
}

struct ResolvedSrEngine {
    engine: String,
    execution_provider: String,
    key_identity: String,
    fallback_reason: Option<String>,
    runtime_and_model: Option<(PathBuf, crate::ort_runtime::RuntimeLoadMode, PathBuf)>,
}

fn resolve_engine(ai_packs: &AiPackManager, scale: u8) -> Result<ResolvedSrEngine> {
    let pack_id = pack_id_for_scale(u32::from(scale))?;
    let rt_res = ai_packs.resolved_runtime();
    let model_res = ai_packs.resolve_installed_pack_with_hash(pack_id);
    match (rt_res, model_res) {
        (Some((rt_path, load_mode, ep)), Some((model_path, sha256))) => Ok(ResolvedSrEngine {
            engine: format!("onnx:{pack_id}"),
            execution_provider: ep,
            key_identity: format!("onnx:{pack_id}:{sha256}"),
            fallback_reason: None,
            runtime_and_model: Some((rt_path, load_mode, model_path)),
        }),
        (None, None) => Ok(ResolvedSrEngine {
            engine: builtin::BUILTIN_ENGINE_ID.to_owned(),
            execution_provider: "builtin".to_owned(),
            key_identity: builtin::BUILTIN_ENGINE_ID.to_owned(),
            fallback_reason: Some(format!("未安装 ONNX Runtime 与 {scale}× 模型包")),
            runtime_and_model: None,
        }),
        (None, Some(_)) => Ok(ResolvedSrEngine {
            engine: builtin::BUILTIN_ENGINE_ID.to_owned(),
            execution_provider: "builtin".to_owned(),
            key_identity: builtin::BUILTIN_ENGINE_ID.to_owned(),
            fallback_reason: Some("未检测到 ONNX Runtime 运行库".to_owned()),
            runtime_and_model: None,
        }),
        (Some(_), None) => Ok(ResolvedSrEngine {
            engine: builtin::BUILTIN_ENGINE_ID.to_owned(),
            execution_provider: "builtin".to_owned(),
            key_identity: builtin::BUILTIN_ENGINE_ID.to_owned(),
            fallback_reason: Some(format!("未安装 {scale}× 超分模型包")),
            runtime_and_model: None,
        }),
    }
}

/// Instant (<1ms) metadata-only cache probe — checks L1 memory or L2 `.json` + `.png` existence
/// strictly for the currently configured primary engine (so installing ONNX never falsely hits stale builtin cache).
pub fn probe_super_res_cache_meta(
    source_fingerprint: &str,
    scale: u8,
    ai_packs: &AiPackManager,
) -> Option<SuperResBaseMeta> {
    let resolved = resolve_engine(ai_packs, scale).ok()?;
    let primary_key = compute_cache_key(source_fingerprint, &resolved.key_identity, scale);
    if let Some((_, meta)) = mem_cache_get(&primary_key) {
        return Some(meta);
    }
    if let Some(meta) = read_disk_meta(ai_packs.sr_cache_dir(), &primary_key) {
        return Some(meta);
    }
    None
}

fn lookup_super_res_primary_only(
    source_fingerprint: &str,
    scale: u8,
    ai_packs: &AiPackManager,
) -> Option<SuperResBaseOutcome> {
    let resolved = resolve_engine(ai_packs, scale).ok()?;
    let key = compute_cache_key(source_fingerprint, &resolved.key_identity, scale);
    if let Some((image, meta)) = mem_cache_get(&key) {
        return Some(SuperResBaseOutcome {
            image,
            meta,
            cache_hit: true,
        });
    }
    if let Some((img, meta)) = read_disk_entry(ai_packs.sr_cache_dir(), &key) {
        let arc = Arc::new(img);
        mem_cache_put(key, Arc::clone(&arc), meta.clone());
        return Some(SuperResBaseOutcome {
            image: arc,
            meta,
            cache_hit: true,
        });
    }
    None
}

/// Fast L1/L2 cache lookup (`allow_compute = false`) that loads the cached upscaled image
/// directly without needing to decode the source RAW file first.
pub fn lookup_super_res_base(
    source_fingerprint: &str,
    scale: u8,
    ai_packs: &AiPackManager,
) -> Option<SuperResBaseOutcome> {
    let resolved = resolve_engine(ai_packs, scale).ok()?;
    let keys: Vec<String> = if resolved.key_identity != builtin::BUILTIN_ENGINE_ID {
        vec![
            compute_cache_key(source_fingerprint, &resolved.key_identity, scale),
            compute_cache_key(source_fingerprint, builtin::BUILTIN_ENGINE_ID, scale),
        ]
    } else {
        vec![compute_cache_key(
            source_fingerprint,
            &resolved.key_identity,
            scale,
        )]
    };
    let cache_dir = ai_packs.sr_cache_dir();
    for key in keys {
        if let Some((image, meta)) = mem_cache_get(&key) {
            return Some(SuperResBaseOutcome {
                image,
                meta,
                cache_hit: true,
            });
        }
        if let Some((img, meta)) = read_disk_entry(cache_dir, &key) {
            let arc = Arc::new(img);
            mem_cache_put(key, Arc::clone(&arc), meta.clone());
            return Some(SuperResBaseOutcome {
                image: arc,
                meta,
                cache_hit: true,
            });
        }
    }
    None
}

/// Resolves (from L1/L2 cache or by running tiled super-resolution when `ctx.allow_compute` is true)
/// an uncropped, unedited super-resolution base image matching `source_gamut`.
pub fn resolve_super_res_base<P>(
    src: &RgbImage,
    source_gamut: KnownGamut,
    ctx: &SuperResBaseContext<'_>,
    cancel: Option<&AtomicBool>,
    mut on_progress: P,
) -> Result<Option<SuperResBaseOutcome>>
where
    P: FnMut(SuperResProgress),
{
    let (src_w, src_h) = src.dimensions();
    let (dst_w, dst_h) = validate_output_bounds(src_w, src_h, u32::from(ctx.scale))?;

    // Fast path: when computing (`allow_compute = true`), only match the primary engine key so
    // installing ONNX Runtime/models isn't masked by stale builtin cache; fallback hits happen only
    // in non-computing preview lookups or after an actual ONNX init failure below.
    let fast_hit = if ctx.allow_compute {
        lookup_super_res_primary_only(&ctx.source_fingerprint, ctx.scale, ctx.ai_packs)
    } else {
        lookup_super_res_base(&ctx.source_fingerprint, ctx.scale, ctx.ai_packs)
    };
    if let Some(hit) = fast_hit {
        if hit.meta.source_width == src_w && hit.meta.source_height == src_h {
            return Ok(Some(hit));
        }
    }
    if !ctx.allow_compute {
        return Ok(None);
    }
    if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
        bail!("E_CANCELLED: 已取消超分辨率重建");
    }

    let resolved = resolve_engine(ctx.ai_packs, ctx.scale)?;
    let mut engine = resolved.engine.clone();
    let mut execution_provider = resolved.execution_provider.clone();
    let mut fallback_reason = resolved.fallback_reason.clone();
    let mut key_identity = resolved.key_identity.clone();
    let mut onnx_session: Option<Arc<ort_ffi::OrtSuperResSession>> = None;

    if let Some((rt_path, load_mode, model_path)) = &resolved.runtime_and_model {
        match ort_ffi::OrtSuperResSession::open_cached(rt_path, *load_mode, model_path) {
            Ok(sess) => {
                execution_provider = sess.provider().to_owned();
                onnx_session = Some(sess);
            }
            Err(err) => {
                engine = builtin::BUILTIN_ENGINE_ID.to_owned();
                execution_provider = "builtin".to_owned();
                key_identity = builtin::BUILTIN_ENGINE_ID.to_owned();
                fallback_reason = Some(format!("ONNX 初始化失败，已回退内置引擎：{err}"));
                let fb_key = compute_cache_key(&ctx.source_fingerprint, &key_identity, ctx.scale);
                if let Some((img, meta)) = mem_cache_get(&fb_key) {
                    if meta.source_width == src_w && meta.source_height == src_h {
                        return Ok(Some(SuperResBaseOutcome {
                            image: img,
                            meta,
                            cache_hit: true,
                        }));
                    }
                } else if let Some((img, meta)) =
                    read_disk_entry(ctx.ai_packs.sr_cache_dir(), &fb_key)
                {
                    if meta.source_width == src_w && meta.source_height == src_h {
                        let arc = Arc::new(img);
                        mem_cache_put(fb_key, Arc::clone(&arc), meta.clone());
                        return Ok(Some(SuperResBaseOutcome {
                            image: arc,
                            meta,
                            cache_hit: true,
                        }));
                    }
                }
            }
        }
    }

    on_progress(SuperResProgress {
        phase: "decode".to_owned(),
        completed_tiles: 0,
        total_tiles: 1,
        percent: 4,
        engine: engine.clone(),
        execution_provider: execution_provider.clone(),
    });

    let onnx_needs_gamut_roundtrip = onnx_session.is_some() && source_gamut != KnownGamut::Srgb;
    let working_src = if onnx_needs_gamut_roundtrip {
        let mut cloned = src.clone();
        icc::convert_rgb_image(&mut cloned, source_gamut, KnownGamut::Srgb);
        std::borrow::Cow::Owned(cloned)
    } else {
        std::borrow::Cow::Borrowed(src)
    };

    let tile_max = onnx_session
        .as_ref()
        .and_then(|s| s.fixed_tile_hw())
        .map(|(fh, fw)| fh.min(fw).min(SR_TILE_SIZE))
        .unwrap_or(SR_TILE_SIZE);
    let overlap = SR_TILE_OVERLAP.min(tile_max / 4).max(4);

    let mut total_tiles_done = 0usize;
    let scale_u32 = u32::from(ctx.scale);
    let mut dst_rgb = if let Some(sess) = &onnx_session {
        let eng_clone = engine.clone();
        let ep_clone = execution_provider.clone();
        upscale_rgb_tiled(
            working_src.as_ref(),
            scale_u32,
            tile_max,
            overlap,
            cancel,
            |tile, tw, th| sess.infer_tile(tile, tw, th, scale_u32, 1),
            |done, total| {
                total_tiles_done = total;
                let pct = 5 + ((done * 87) / total.max(1)).min(87);
                on_progress(SuperResProgress {
                    phase: "upscale".to_owned(),
                    completed_tiles: done,
                    total_tiles: total,
                    percent: pct as u8,
                    engine: eng_clone.clone(),
                    execution_provider: ep_clone.clone(),
                });
            },
        )?
    } else {
        let eng_clone = engine.clone();
        let ep_clone = execution_provider.clone();
        upscale_rgb_tiled(
            working_src.as_ref(),
            scale_u32,
            tile_max,
            overlap,
            cancel,
            |tile, tw, th| Ok(builtin::upscale_tile(tile, tw, th, scale_u32, source_gamut)),
            |done, total| {
                total_tiles_done = total;
                let pct = 5 + ((done * 87) / total.max(1)).min(87);
                on_progress(SuperResProgress {
                    phase: "upscale".to_owned(),
                    completed_tiles: done,
                    total_tiles: total,
                    percent: pct as u8,
                    engine: eng_clone.clone(),
                    execution_provider: ep_clone.clone(),
                });
            },
        )?
    };
    drop(working_src);
    drop(onnx_session);

    if onnx_needs_gamut_roundtrip {
        icc::convert_rgb_image(&mut dst_rgb, KnownGamut::Srgb, source_gamut);
    }

    if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
        bail!("E_CANCELLED: 已取消超分辨率重建");
    }

    on_progress(SuperResProgress {
        phase: "cache".to_owned(),
        completed_tiles: total_tiles_done,
        total_tiles: total_tiles_done.max(1),
        percent: 94,
        engine: engine.clone(),
        execution_provider: execution_provider.clone(),
    });

    let meta = SuperResBaseMeta {
        source_width: src_w,
        source_height: src_h,
        width: dst_w,
        height: dst_h,
        scale: ctx.scale,
        decode_source: ctx.decode_source.to_owned(),
        gamut: gamut_to_tag(source_gamut).to_owned(),
        orientation: ctx.orientation,
        engine: engine.clone(),
        execution_provider: execution_provider.clone(),
        fallback_reason: fallback_reason.clone(),
    };

    let final_key = compute_cache_key(&ctx.source_fingerprint, &key_identity, ctx.scale);
    write_disk_entry(ctx.ai_packs.sr_cache_dir(), &final_key, &dst_rgb, &meta);
    let arc = Arc::new(dst_rgb);
    mem_cache_put(final_key, Arc::clone(&arc), meta.clone());

    on_progress(SuperResProgress {
        phase: "done".to_owned(),
        completed_tiles: total_tiles_done.max(1),
        total_tiles: total_tiles_done.max(1),
        percent: 100,
        engine,
        execution_provider,
    });

    Ok(Some(SuperResBaseOutcome {
        image: arc,
        meta,
        cache_hit: false,
    }))
}
