//! Optional local ONNX Deep Denoise (`nafnet-denoise`, 1× tiled U-Net with two-level cache).
//!
//! Architecture invariants:
//! - Runs ONLY when `recipe.detail.denoise_mode == "ai"` and `(chroma > 0 || luma > 0)`.
//! - Main source files are never touched; clean 100%-denoised base frames live exclusively inside
//!   Lumen's managed cache (`<data_dir>/cache/ai-denoise/`) with a 512 MiB LRU ceiling + 2-frame
//!   in-memory hot cache.
//! - Cache key is `sha256(source_fingerprint, model_sha256, tier_tag, width, height)` — completely
//!   independent of slider values! Dragging `chroma`, `luma`, `detail`, or any tone/color slider
//!   reuses the cached clean base in `< 5 ms` via linear `(Y, Cr, Cb)` blending.
//! - Uses `align_multiple = 16` reflect padding so 4-level U-Net architectures (NAFNet-SIDD/GoPro)
//!   never fail on non-16 edge tiles.
//! - Gallery small thumbnails (`allow_compute = false`) reuse warm cache if present and never
//!   trigger cold ONNX inference while scrolling.

use std::borrow::Cow;
use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{ColorType, ImageEncoder, RgbImage};
use sha2::{Digest, Sha256};

use crate::ai_packs::AiPackManager;
use crate::icc::{convert_rgb_image, KnownGamut};
use crate::ort_runtime::{run_tiled_rgb, OrtImageSession};

pub const NAFNET_PACK_ID: &str = "nafnet-denoise";
const DENOISE_TILE_SIZE: u32 = 512;
const DENOISE_TILE_OVERLAP: u32 = 32;
const DENOISE_ALIGN_MULTIPLE: u32 = 16;
const DISK_CACHE_LIMIT_BYTES: u64 = 512 * 1024 * 1024;
const MEM_CACHE_CAP: usize = 2;

#[derive(Clone)]
pub struct AiDenoiseContext<'a> {
    pub ai_packs: &'a AiPackManager,
    /// Stable source file fingerprint (e.g. canonical path + size + mtime or asset hash).
    pub source_fingerprint: String,
    /// Preview/export scale bucket (`"p2560"`, `"full"`, `"thumb"`, etc.).
    pub tier_tag: &'static str,
    /// Decode pipeline discriminator (`"raw"`, `"embedded"`, `"raster"`).
    pub decode_source: &'static str,
    /// When `false` (gallery thumbnails), only warm cache entries are used — never cold ONNX.
    pub allow_compute: bool,
}

#[derive(Debug, Clone)]
pub struct AiDenoiseOutcome {
    pub clean_rgb: Arc<RgbImage>,
    pub provider: String,
    pub cache_hit: bool,
}

struct MemCacheEntry {
    key: String,
    image: Arc<RgbImage>,
}

static MEM_CACHE: OnceLock<Mutex<VecDeque<MemCacheEntry>>> = OnceLock::new();

/// Fast check used by thumbnail paths to skip registry/stat I/O when no AI denoise frames are hot.
pub fn has_memory_cache_entries() -> bool {
    MEM_CACHE
        .get()
        .and_then(|c| c.lock().ok())
        .is_some_and(|g| !g.is_empty())
}

/// Clears the 2-frame in-memory AI denoise hot cache (e.g. when pack is removed/replaced).
pub fn clear_memory_cache() {
    if let Some(cache) = MEM_CACHE.get() {
        if let Ok(mut guard) = cache.lock() {
            guard.clear();
        }
    }
}

fn mem_cache_get(key: &str) -> Option<Arc<RgbImage>> {
    let cache = MEM_CACHE.get_or_init(|| Mutex::new(VecDeque::new()));
    let mut guard = cache.lock().ok()?;
    let pos = guard.iter().position(|e| e.key == key)?;
    let entry = guard.remove(pos)?;
    let img = Arc::clone(&entry.image);
    guard.push_back(entry);
    Some(img)
}

fn mem_cache_put(key: String, image: Arc<RgbImage>) {
    let cache = MEM_CACHE.get_or_init(|| Mutex::new(VecDeque::new()));
    if let Ok(mut guard) = cache.lock() {
        if let Some(pos) = guard.iter().position(|e| e.key == key) {
            guard.remove(pos);
        }
        while guard.len() >= MEM_CACHE_CAP {
            guard.pop_front();
        }
        guard.push_back(MemCacheEntry { key, image });
    }
}

fn gamut_tag(g: KnownGamut) -> &'static str {
    match g {
        KnownGamut::Srgb => "srgb",
        KnownGamut::DisplayP3 => "p3",
        KnownGamut::AdobeRgb => "adobergb",
    }
}

fn compute_cache_key(
    source_fingerprint: &str,
    model_sha256: &str,
    tier_tag: &str,
    decode_source: &str,
    source_gamut: KnownGamut,
    w: u32,
    h: u32,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"lumen-ai-denoise-v2|");
    hasher.update(source_fingerprint.as_bytes());
    hasher.update(b"|");
    hasher.update(model_sha256.as_bytes());
    hasher.update(b"|");
    hasher.update(tier_tag.as_bytes());
    hasher.update(b"|");
    hasher.update(decode_source.as_bytes());
    hasher.update(b"|");
    hasher.update(gamut_tag(source_gamut).as_bytes());
    hasher.update(format!("|{w}x{h}").as_bytes());
    hex::encode(hasher.finalize())
}

fn disk_cache_path(ai_packs: &AiPackManager, key: &str) -> PathBuf {
    ai_packs.cache_dir().join(format!("{key}.png"))
}

fn load_disk_cached_rgb(ai_packs: &AiPackManager, key: &str, w: u32, h: u32) -> Option<RgbImage> {
    let path = disk_cache_path(ai_packs, key);
    if !path.is_file() {
        return None;
    }
    let img = image::open(&path).ok()?.to_rgb8();
    if img.width() == w && img.height() == h {
        // Touch mtime on hit so `prune_disk_cache` evicts true LRU instead of FIFO.
        if let Ok(file) = fs::OpenOptions::new().write(true).open(&path) {
            let _ = file.set_modified(SystemTime::now());
        }
        Some(img)
    } else {
        let _ = fs::remove_file(&path);
        None
    }
}

fn store_disk_cached_rgb(ai_packs: &AiPackManager, key: &str, rgb: &RgbImage) {
    let dir = ai_packs.cache_dir();
    if fs::create_dir_all(dir).is_err() {
        return;
    }
    let final_path = disk_cache_path(ai_packs, key);
    let tmp_path = dir.join(format!("{key}.{}.tmp.png", uuid::Uuid::new_v4()));
    let encoded_ok = File::create(&tmp_path)
        .ok()
        .and_then(|file| {
            let writer = BufWriter::new(file);
            let encoder =
                PngEncoder::new_with_quality(writer, CompressionType::Fast, FilterType::Adaptive);
            encoder
                .write_image(
                    rgb.as_raw(),
                    rgb.width(),
                    rgb.height(),
                    ColorType::Rgb8.into(),
                )
                .ok()
        })
        .is_some();
    if !encoded_ok {
        let _ = fs::remove_file(&tmp_path);
        return;
    }
    // Cache entries for the same key are content-idempotent: if a concurrent writer already
    // committed `final_path`, simply discard our temp file without deleting theirs.
    if fs::rename(&tmp_path, &final_path).is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    prune_disk_cache(dir, DISK_CACHE_LIMIT_BYTES, &final_path);
}

fn prune_disk_cache(dir: &Path, limit_bytes: u64, keep_path: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(PathBuf, u64, u128)> = Vec::new();
    let mut total = 0u64;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let is_tmp = path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.ends_with(".tmp.png"));
        if is_tmp {
            continue;
        }
        if let Ok(meta) = entry.metadata() {
            let len = meta.len();
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            total = total.saturating_add(len);
            if path != keep_path {
                files.push((path, len, mtime));
            }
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
        if fs::remove_file(&path).is_ok() {
            total = total.saturating_sub(len);
        }
    }
}

/// Computes or loads the cached 100%-denoised base RGB image (in `source_gamut`).
///
/// Returns `None` cleanly if `nafnet-denoise` or ONNX Runtime is unavailable, if `allow_compute`
/// is `false` on a cache miss, or if inference fails (caller falls back to fast wavelet denoise).
pub fn resolve_ai_denoised_base(
    src: &RgbImage,
    source_gamut: KnownGamut,
    ctx: &AiDenoiseContext<'_>,
) -> Option<AiDenoiseOutcome> {
    let (w, h) = src.dimensions();
    if w == 0 || h == 0 {
        return None;
    }
    if !ctx.allow_compute && !has_memory_cache_entries() {
        return None;
    }
    let (rt_path, load_mode, model_path, model_sha256) =
        ctx.ai_packs.resolved_runtime_and_model(NAFNET_PACK_ID)?;

    let cache_key = compute_cache_key(
        &ctx.source_fingerprint,
        &model_sha256,
        ctx.tier_tag,
        ctx.decode_source,
        source_gamut,
        w,
        h,
    );
    if let Some(hit) = mem_cache_get(&cache_key) {
        return Some(AiDenoiseOutcome {
            clean_rgb: hit,
            provider: "cache".to_owned(),
            cache_hit: true,
        });
    }
    if let Some(disk_hit) = load_disk_cached_rgb(ctx.ai_packs, &cache_key, w, h) {
        let arc = Arc::new(disk_hit);
        mem_cache_put(cache_key, Arc::clone(&arc));
        return Some(AiDenoiseOutcome {
            clean_rgb: arc,
            provider: "cache".to_owned(),
            cache_hit: true,
        });
    }
    if !ctx.allow_compute {
        return None;
    }

    let session = OrtImageSession::open_cached(&rt_path, load_mode, &model_path).ok()?;
    let provider = session.provider().to_owned();

    // Open-source NAFNet weights are trained in sRGB gamma domain.
    // Borrow `src` directly when already sRGB to avoid a full-frame RGB clone (~135 MB at 45MP).
    let srgb_in: Cow<'_, RgbImage> = if source_gamut == KnownGamut::Srgb {
        Cow::Borrowed(src)
    } else {
        let mut copy = src.clone();
        convert_rgb_image(&mut copy, source_gamut, KnownGamut::Srgb);
        Cow::Owned(copy)
    };

    let tile_max = session
        .fixed_tile_hw()
        .map(|(fh, fw)| fh.min(fw).min(DENOISE_TILE_SIZE))
        .unwrap_or(DENOISE_TILE_SIZE);
    let overlap = DENOISE_TILE_OVERLAP.min(tile_max / 4).max(4);
    let cancel = AtomicBool::new(false);

    let mut clean_rgb = run_tiled_rgb(
        srgb_in.as_ref(),
        1,
        tile_max,
        overlap,
        &cancel,
        |tile, tw, th| session.infer_tile(tile, tw, th, 1, DENOISE_ALIGN_MULTIPLE),
        |_, _| {},
    )
    .ok()?;
    drop(srgb_in);

    if source_gamut != KnownGamut::Srgb {
        convert_rgb_image(&mut clean_rgb, KnownGamut::Srgb, source_gamut);
    }

    store_disk_cached_rgb(ctx.ai_packs, &cache_key, &clean_rgb);
    let arc = Arc::new(clean_rgb);
    mem_cache_put(cache_key, Arc::clone(&arc));

    Some(AiDenoiseOutcome {
        clean_rgb: arc,
        provider,
        cache_hit: false,
    })
}

/// Blends original linear RGB (`src_lin`) toward AI-denoised sRGB/gamut `u8` buffer (`clean_raw`)
/// via the precomputed 256-entry `eotf` LUT in opponent `(Y, Cr, Cb)` space — zero intermediate
/// `Vec<f32>` allocation (~545 MB peak RAM saved at 45MP).
pub fn blend_ai_denoise_with_eotf(
    src_lin: &mut [f32],
    clean_raw: &[u8],
    eotf: &[f32; 256],
    chroma_nr: f32,
    luma_nr: f32,
    detail_preserve: f32,
) {
    let alpha_c = chroma_nr.clamp(0.0, 1.0);
    // Smooth monotonic detail preservation across the full 0..100 slider range (zero deadzone).
    let detail_factor = (1.0 - 0.65 * detail_preserve.clamp(0.0, 1.0)).clamp(0.35, 1.0);
    let alpha_y = (luma_nr.clamp(0.0, 1.0) * detail_factor).clamp(0.0, 1.0);
    if alpha_c <= 1e-4 && alpha_y <= 1e-4 {
        return;
    }

    let n = (src_lin.len() / 3).min(clean_raw.len() / 3);
    for i in 0..n {
        let p = i * 3;
        let sr = src_lin[p];
        let sg = src_lin[p + 1];
        let sb = src_lin[p + 2];
        let dr = eotf[clean_raw[p] as usize];
        let dg = eotf[clean_raw[p + 1] as usize];
        let db = eotf[clean_raw[p + 2] as usize];

        let sy = 0.2126 * sr + 0.7152 * sg + 0.0722 * sb;
        let dy = 0.2126 * dr + 0.7152 * dg + 0.0722 * db;

        let sc_r = sr - sy;
        let sc_g = sg - sy;
        let sc_b = sb - sy;
        let dc_r = dr - dy;
        let dc_g = dg - dy;
        let dc_b = db - dy;

        let oy = sy + (dy - sy) * alpha_y;
        let oc_r = sc_r + (dc_r - sc_r) * alpha_c;
        let oc_g = sc_g + (dc_g - sc_g) * alpha_c;
        let oc_b = sc_b + (dc_b - sc_b) * alpha_c;

        src_lin[p] = (oy + oc_r).max(0.0);
        src_lin[p + 1] = (oy + oc_g).max(0.0);
        src_lin[p + 2] = (oy + oc_b).max(0.0);
    }
}

/// Transfers a 1× AI-denoising residual (`clean_1x - orig_1x` in linear `(Y, Cr, Cb)` space)
/// onto a 2×/4× super-resolved linear RGB buffer (`sr_lin`) via bilinear upsampling.
/// Runs NAFNet at 1× (4×–16× faster, reusing the 1× NAFNet cache) while preserving 100%
/// of super-resolution high-frequency detail.
#[allow(clippy::too_many_arguments)]
pub fn blend_ai_denoise_upscaled_with_eotf(
    sr_lin: &mut [f32],
    sr_w: usize,
    sr_h: usize,
    orig_1x: &[u8],
    clean_1x: &[u8],
    orig_w: usize,
    orig_h: usize,
    eotf: &[f32; 256],
    chroma_nr: f32,
    luma_nr: f32,
    detail_preserve: f32,
) {
    let alpha_c = chroma_nr.clamp(0.0, 1.0);
    let detail_factor = (1.0 - 0.65 * detail_preserve.clamp(0.0, 1.0)).clamp(0.35, 1.0);
    let alpha_y = (luma_nr.clamp(0.0, 1.0) * detail_factor).clamp(0.0, 1.0);
    if (alpha_c <= 1e-4 && alpha_y <= 1e-4)
        || sr_w == 0
        || sr_h == 0
        || orig_w == 0
        || orig_h == 0
        || orig_1x.len() < orig_w * orig_h * 3
        || clean_1x.len() < orig_w * orig_h * 3
        || sr_lin.len() < sr_w * sr_h * 3
    {
        return;
    }

    // Precompute compact 1× linear residual field `[dR, dG, dB]` (already weighted by alpha_y / alpha_c).
    let mut delta_1x = vec![0.0_f32; orig_w * orig_h * 3];
    for i in 0..(orig_w * orig_h) {
        let p = i * 3;
        let sr = eotf[orig_1x[p] as usize];
        let sg = eotf[orig_1x[p + 1] as usize];
        let sb = eotf[orig_1x[p + 2] as usize];
        let dr = eotf[clean_1x[p] as usize];
        let dg = eotf[clean_1x[p + 1] as usize];
        let db = eotf[clean_1x[p + 2] as usize];

        let sy = 0.2126 * sr + 0.7152 * sg + 0.0722 * sb;
        let dy = 0.2126 * dr + 0.7152 * dg + 0.0722 * db;

        let d_y = (dy - sy) * alpha_y;
        let d_cr = ((dr - dy) - (sr - sy)) * alpha_c;
        let d_cg = ((dg - dy) - (sg - sy)) * alpha_c;
        let d_cb = ((db - dy) - (sb - sy)) * alpha_c;

        delta_1x[p] = d_y + d_cr;
        delta_1x[p + 1] = d_y + d_cg;
        delta_1x[p + 2] = d_y + d_cb;
    }

    let scale_x = (orig_w as f32) / (sr_w as f32);
    let scale_y = (orig_h as f32) / (sr_h as f32);
    let max_x = (orig_w - 1) as f32;
    let max_y = (orig_h - 1) as f32;

    for y in 0..sr_h {
        let fy = (((y as f32) + 0.5) * scale_y - 0.5).clamp(0.0, max_y);
        let y0 = fy.floor() as usize;
        let y1 = (y0 + 1).min(orig_h - 1);
        let ty = fy - (y0 as f32);
        let wy0 = 1.0 - ty;
        let row0 = y0 * orig_w * 3;
        let row1 = y1 * orig_w * 3;
        let dst_row = y * sr_w * 3;

        for x in 0..sr_w {
            let fx = (((x as f32) + 0.5) * scale_x - 0.5).clamp(0.0, max_x);
            let x0 = fx.floor() as usize;
            let x1 = (x0 + 1).min(orig_w - 1);
            let tx = fx - (x0 as f32);
            let wx0 = 1.0 - tx;

            let p00 = row0 + x0 * 3;
            let p10 = row0 + x1 * 3;
            let p01 = row1 + x0 * 3;
            let p11 = row1 + x1 * 3;

            let w00 = wx0 * wy0;
            let w10 = tx * wy0;
            let w01 = wx0 * ty;
            let w11 = tx * ty;

            let dp = dst_row + x * 3;
            for c in 0..3 {
                let d = delta_1x[p00 + c] * w00
                    + delta_1x[p10 + c] * w10
                    + delta_1x[p01 + c] * w01
                    + delta_1x[p11 + c] * w11;
                sr_lin[dp + c] = (sr_lin[dp + c] + d).max(0.0);
            }
        }
    }
}

/// Builds a fast, filesystem-safe fingerprint for a local file (`canonical_path + len + mtime`).
pub fn fingerprint_for_path(path: &Path) -> String {
    let canon = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let (len, mtime) = fs::metadata(path)
        .map(|m| {
            let mt = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            (m.len(), mt)
        })
        .unwrap_or((0, 0));
    let mut key = format!("{}|{len}|{mtime}", canon.to_string_lossy());
    if path
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|ext| crate::image_kind(&ext.to_ascii_lowercase()) == Some("raw"))
    {
        key.push_str(crate::RAW_RENDER_REVISION);
    }
    key
}
