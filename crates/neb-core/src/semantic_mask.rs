//! Optional local ONNX Semantic Segmentation & Subject Saliency Masks
//! (`mask-subject` via Silueta/U2-Net + `mask-scene` via PP-MobileSeg ADE20K).
//!
//! Architecture invariants:
//! - Runs ONLY when the required pack and local ONNX Runtime are installed under `ai_packs`.
//! - Never fabricates fake masks when models are absent: missing packs are reported honestly
//!   via `missing_packs` so CLI agents and the desktop UI can guide installation cleanly.
//! - Soft 8-bit probability planes (<= 512px long edge, O(N) Box Guided Filter edge-snapped
//!   to luminance) live exclusively under `<data_dir>/cache/ai-masks/` (256 MiB LRU) + 32-plane
//!   in-memory hot LRU, keyed by `sha256(source_fingerprint, model_sha256, target, decode_source)`.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs::{self, File};
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{imageops, ColorType, GrayImage, ImageEncoder, RgbImage};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::ai_packs::AiPackManager;
use crate::ort_runtime::OrtMaskSession;

pub const PACK_MASK_SUBJECT: &str = "mask-subject";
pub const PACK_MASK_SCENE: &str = "mask-scene";

pub const SEMANTIC_MASK_TARGETS: &[&str] = &[
    "subject",
    "background",
    "sky",
    "person",
    "foliage",
    "water",
    "building",
];

const MASK_MAX_EDGE: u32 = 512;
const DISK_CACHE_LIMIT_BYTES: u64 = 256 * 1024 * 1024;
const MEM_CACHE_CAP: usize = 32;

const IMAGENET_MEAN: [f32; 3] = [0.485, 0.456, 0.406];
const IMAGENET_STD: [f32; 3] = [0.229, 0.224, 0.225];

const ADE20K_SKY: &[usize] = &[2];
const ADE20K_PERSON: &[usize] = &[12];
const ADE20K_FOLIAGE: &[usize] = &[4, 9, 17, 66, 72];
const ADE20K_WATER: &[usize] = &[21, 26, 60, 109, 113, 128];
const ADE20K_BUILDING: &[usize] = &[1, 25, 48, 61, 84];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SemanticMaskTarget {
    Subject,
    Background,
    Sky,
    Person,
    Foliage,
    Water,
    Building,
}

impl SemanticMaskTarget {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Subject => "subject",
            Self::Background => "background",
            Self::Sky => "sky",
            Self::Person => "person",
            Self::Foliage => "foliage",
            Self::Water => "water",
            Self::Building => "building",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "subject" => Some(Self::Subject),
            "background" => Some(Self::Background),
            "sky" => Some(Self::Sky),
            "person" => Some(Self::Person),
            "foliage" => Some(Self::Foliage),
            "water" => Some(Self::Water),
            "building" => Some(Self::Building),
            _ => None,
        }
    }

    pub fn pack_id(self) -> &'static str {
        match self {
            Self::Subject | Self::Background => PACK_MASK_SUBJECT,
            Self::Sky | Self::Person | Self::Foliage | Self::Water | Self::Building => {
                PACK_MASK_SCENE
            }
        }
    }
}

/// Soft R8 probability mask (`0..=255` -> `0.0..=1.0`) aligned to the photo's oriented frame.
#[derive(Debug, Clone)]
pub struct SemanticMaskMap {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

impl SemanticMaskMap {
    pub fn from_f32_plane(width: u32, height: u32, vals: &[f32]) -> Self {
        let data = vals
            .iter()
            .map(|&v| {
                if v.is_finite() {
                    (v.clamp(0.0, 1.0) * 255.0).round() as u8
                } else {
                    0
                }
            })
            .collect();
        Self {
            width,
            height,
            data,
        }
    }

    /// Bilinearly samples the mask at normalized coordinates `u, v in [0, 1]`.
    #[inline]
    pub fn sample_bilinear(&self, u: f32, v: f32) -> f32 {
        let w = self.width as usize;
        let h = self.height as usize;
        if w == 0 || h == 0 || self.data.len() < w * h {
            return 0.0;
        }
        let gx = (u.clamp(0.0, 1.0) * (w as f32) - 0.5).clamp(0.0, (w - 1) as f32);
        let gy = (v.clamp(0.0, 1.0) * (h as f32) - 0.5).clamp(0.0, (h - 1) as f32);
        let x0 = gx.floor() as usize;
        let y0 = gy.floor() as usize;
        let x1 = (x0 + 1).min(w - 1);
        let y1 = (y0 + 1).min(h - 1);
        let fx = gx - x0 as f32;
        let fy = gy - y0 as f32;

        let p00 = f32::from(self.data[y0 * w + x0]);
        let p10 = f32::from(self.data[y0 * w + x1]);
        let p01 = f32::from(self.data[y1 * w + x0]);
        let p11 = f32::from(self.data[y1 * w + x1]);

        let top = p00 + (p10 - p00) * fx;
        let bot = p01 + (p11 - p01) * fx;
        ((top + (bot - top) * fy) / 255.0).clamp(0.0, 1.0)
    }

    /// Percentage of pixels with mask probability >= 0.35.
    pub fn coverage_pct(&self) -> f64 {
        if self.data.is_empty() {
            return 0.0;
        }
        let active = self.data.iter().filter(|&&v| v >= 90).count();
        ((active as f64 / self.data.len() as f64) * 10_000.0).round() / 100.0
    }

    /// Normalized `[x, y, width, height]` bounding box of pixels with mask probability >= 0.35.
    pub fn bbox(&self) -> Option<[f64; 4]> {
        let w = self.width as usize;
        let h = self.height as usize;
        if w == 0 || h == 0 || self.data.len() < w * h {
            return None;
        }
        let mut min_x = w;
        let mut min_y = h;
        let mut max_x = 0usize;
        let mut max_y = 0usize;
        let mut count = 0usize;
        for y in 0..h {
            let row = &self.data[y * w..(y + 1) * w];
            for (x, &v) in row.iter().enumerate() {
                if v >= 90 {
                    min_x = min_x.min(x);
                    min_y = min_y.min(y);
                    max_x = max_x.max(x);
                    max_y = max_y.max(y);
                    count += 1;
                }
            }
        }
        if count == 0 {
            return None;
        }
        let r4 = |v: f64| (v * 10_000.0).round() / 10_000.0;
        Some([
            r4(min_x as f64 / w as f64),
            r4(min_y as f64 / h as f64),
            r4((max_x - min_x + 1) as f64 / w as f64),
            r4((max_y - min_y + 1) as f64 / h as f64),
        ])
    }
}

#[derive(Clone)]
pub struct AiSemanticMaskContext<'a> {
    pub ai_packs: &'a AiPackManager,
    pub source_fingerprint: String,
    pub decode_source: &'static str,
    pub allow_compute: bool,
}

#[derive(Debug, Clone, Default)]
pub struct SemanticMaskResolution {
    pub maps: BTreeMap<String, Arc<SemanticMaskMap>>,
    pub missing_packs: Vec<String>,
    pub provider: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SemanticTargetSummary {
    pub target: String,
    pub pack_id: String,
    pub available: bool,
    pub coverage_pct: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bbox: Option<[f64; 4]>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SemanticMasksReport {
    pub runtime_available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    pub subject_pack_ready: bool,
    pub scene_pack_ready: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing_packs: Vec<String>,
    pub targets: Vec<SemanticTargetSummary>,
}

struct MemMaskEntry {
    key: String,
    map: Arc<SemanticMaskMap>,
}

static MEM_MASK_CACHE: OnceLock<Mutex<VecDeque<MemMaskEntry>>> = OnceLock::new();

pub fn clear_memory_cache() {
    if let Some(cache) = MEM_MASK_CACHE.get() {
        if let Ok(mut guard) = cache.lock() {
            guard.clear();
        }
    }
}

fn mem_cache_get(key: &str) -> Option<Arc<SemanticMaskMap>> {
    let cache = MEM_MASK_CACHE.get_or_init(|| Mutex::new(VecDeque::new()));
    let mut guard = cache.lock().ok()?;
    let pos = guard.iter().position(|e| e.key == key)?;
    let entry = guard.remove(pos)?;
    let map = Arc::clone(&entry.map);
    guard.push_back(entry);
    Some(map)
}

fn mem_cache_put(key: String, map: Arc<SemanticMaskMap>) {
    let cache = MEM_MASK_CACHE.get_or_init(|| Mutex::new(VecDeque::new()));
    if let Ok(mut guard) = cache.lock() {
        if let Some(pos) = guard.iter().position(|e| e.key == key) {
            guard.remove(pos);
        }
        while guard.len() >= MEM_CACHE_CAP {
            guard.pop_front();
        }
        guard.push_back(MemMaskEntry { key, map });
    }
}

fn compute_cache_key(
    source_fingerprint: &str,
    model_sha256: &str,
    target: SemanticMaskTarget,
    decode_source: &str,
    w: u32,
    h: u32,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"lumen-ai-mask-v1|");
    hasher.update(source_fingerprint.as_bytes());
    hasher.update(b"|");
    hasher.update(model_sha256.as_bytes());
    hasher.update(b"|");
    hasher.update(target.as_str().as_bytes());
    hasher.update(b"|");
    hasher.update(decode_source.as_bytes());
    hasher.update(format!("|{w}x{h}").as_bytes());
    hex::encode(hasher.finalize())
}

fn disk_cache_path(ai_packs: &AiPackManager, key: &str) -> PathBuf {
    ai_packs.masks_cache_dir().join(format!("{key}.png"))
}

fn load_disk_cached_mask(
    ai_packs: &AiPackManager,
    key: &str,
    w: u32,
    h: u32,
) -> Option<SemanticMaskMap> {
    let path = disk_cache_path(ai_packs, key);
    if !path.is_file() {
        return None;
    }
    let gray: GrayImage = image::open(&path).ok()?.to_luma8();
    if gray.width() == w && gray.height() == h {
        if let Ok(file) = fs::OpenOptions::new().write(true).open(&path) {
            let _ = file.set_modified(SystemTime::now());
        }
        Some(SemanticMaskMap {
            width: w,
            height: h,
            data: gray.into_raw(),
        })
    } else {
        let _ = fs::remove_file(&path);
        None
    }
}

fn store_disk_cached_mask(ai_packs: &AiPackManager, key: &str, map: &SemanticMaskMap) {
    let dir = ai_packs.masks_cache_dir();
    if fs::create_dir_all(dir).is_err() {
        return;
    }
    let final_path = disk_cache_path(ai_packs, key);
    let tmp_path = dir.join(format!("{key}.{}.tmp.png", uuid::Uuid::new_v4()));
    let ok = File::create(&tmp_path)
        .ok()
        .and_then(|file| {
            let writer = BufWriter::new(file);
            let encoder =
                PngEncoder::new_with_quality(writer, CompressionType::Fast, FilterType::Adaptive);
            encoder
                .write_image(&map.data, map.width, map.height, ColorType::L8.into())
                .ok()
        })
        .is_some();
    if !ok {
        let _ = fs::remove_file(&tmp_path);
        return;
    }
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
        if path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.ends_with(".tmp.png"))
        {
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

fn work_dimensions(w: u32, h: u32) -> (u32, u32) {
    let max_edge = w.max(h);
    if max_edge <= MASK_MAX_EDGE {
        return (w.max(1), h.max(1));
    }
    let scale = MASK_MAX_EDGE as f64 / max_edge as f64;
    (
        ((w as f64) * scale).round().max(1.0) as u32,
        ((h as f64) * scale).round().max(1.0) as u32,
    )
}

fn preprocess_imagenet_nchw(img: &RgbImage, dst_w: usize, dst_h: usize) -> Vec<f32> {
    let resized = imageops::resize(
        img,
        dst_w as u32,
        dst_h as u32,
        imageops::FilterType::Triangle,
    );
    let plane = dst_w * dst_h;
    let mut out = vec![0.0_f32; 3 * plane];
    let raw = resized.as_raw();
    for i in 0..plane {
        let o = i * 3;
        out[i] = (f32::from(raw[o]) / 255.0 - IMAGENET_MEAN[0]) / IMAGENET_STD[0];
        out[plane + i] = (f32::from(raw[o + 1]) / 255.0 - IMAGENET_MEAN[1]) / IMAGENET_STD[1];
        out[2 * plane + i] = (f32::from(raw[o + 2]) / 255.0 - IMAGENET_MEAN[2]) / IMAGENET_STD[2];
    }
    out
}

fn resize_plane_bilinear(src: &[f32], sw: usize, sh: usize, dw: usize, dh: usize) -> Vec<f32> {
    if sw == dw && sh == dh {
        return src.to_vec();
    }
    if sw == 0 || sh == 0 || dw == 0 || dh == 0 {
        return vec![0.0; dw * dh];
    }
    let mut out = vec![0.0_f32; dw * dh];
    let inv_dw = 1.0 / dw as f32;
    let inv_dh = 1.0 / dh as f32;
    for y in 0..dh {
        let gy = (((y as f32 + 0.5) * inv_dh) * sh as f32 - 0.5).clamp(0.0, (sh - 1) as f32);
        let y0 = gy.floor() as usize;
        let y1 = (y0 + 1).min(sh - 1);
        let fy = gy - y0 as f32;
        for x in 0..dw {
            let gx = (((x as f32 + 0.5) * inv_dw) * sw as f32 - 0.5).clamp(0.0, (sw - 1) as f32);
            let x0 = gx.floor() as usize;
            let x1 = (x0 + 1).min(sw - 1);
            let fx = gx - x0 as f32;
            let p00 = src[y0 * sw + x0];
            let p10 = src[y0 * sw + x1];
            let p01 = src[y1 * sw + x0];
            let p11 = src[y1 * sw + x1];
            let top = p00 + (p10 - p00) * fx;
            let bot = p01 + (p11 - p01) * fx;
            out[y * dw + x] = (top + (bot - top) * fy).clamp(0.0, 1.0);
        }
    }
    out
}

/// Separable O(N) 2D box mean filter with clamped boundary conditions.
fn box_mean_2d(src: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    if r == 0 || w == 0 || h == 0 {
        return src.to_vec();
    }
    let mut horiz = vec![0.0_f32; w * h];
    let mut prefix = vec![0.0_f64; w + 1];
    for y in 0..h {
        let row = &src[y * w..(y + 1) * w];
        prefix[0] = 0.0;
        for x in 0..w {
            prefix[x + 1] = prefix[x] + f64::from(row[x]);
        }
        let out_row = &mut horiz[y * w..(y + 1) * w];
        for (x, slot) in out_row.iter_mut().enumerate() {
            let x0 = x.saturating_sub(r);
            let x1 = (x + r).min(w - 1);
            *slot = ((prefix[x1 + 1] - prefix[x0]) / (x1 - x0 + 1) as f64) as f32;
        }
    }

    let mut out = vec![0.0_f32; w * h];
    let mut col_prefix = vec![0.0_f64; h + 1];
    for x in 0..w {
        col_prefix[0] = 0.0;
        for y in 0..h {
            col_prefix[y + 1] = col_prefix[y] + f64::from(horiz[y * w + x]);
        }
        for y in 0..h {
            let y0 = y.saturating_sub(r);
            let y1 = (y + r).min(h - 1);
            out[y * w + x] = ((col_prefix[y1 + 1] - col_prefix[y0]) / (y1 - y0 + 1) as f64) as f32;
        }
    }
    out
}

/// Fast O(N) Box Guided Filter snapping a soft mask `p` onto luminance guide `guide`.
fn guided_filter_box(guide: &[f32], p: &[f32], w: usize, h: usize, r: usize, eps: f32) -> Vec<f32> {
    let n = w * h;
    let mean_i = box_mean_2d(guide, w, h, r);
    let mean_p = box_mean_2d(p, w, h, r);
    let mut ii = vec![0.0_f32; n];
    let mut ip = vec![0.0_f32; n];
    for k in 0..n {
        ii[k] = guide[k] * guide[k];
        ip[k] = guide[k] * p[k];
    }
    let corr_i = box_mean_2d(&ii, w, h, r);
    let corr_ip = box_mean_2d(&ip, w, h, r);

    let mut a = vec![0.0_f32; n];
    let mut b = vec![0.0_f32; n];
    for k in 0..n {
        let var_i = (corr_i[k] - mean_i[k] * mean_i[k]).max(0.0);
        let cov_ip = corr_ip[k] - mean_i[k] * mean_p[k];
        a[k] = cov_ip / (var_i + eps);
        b[k] = mean_p[k] - a[k] * mean_i[k];
    }
    let mean_a = box_mean_2d(&a, w, h, r);
    let mean_b = box_mean_2d(&b, w, h, r);
    let mut q = vec![0.0_f32; n];
    for k in 0..n {
        q[k] = (mean_a[k] * guide[k] + mean_b[k]).clamp(0.0, 1.0);
    }
    q
}

fn luma_guide(img: &RgbImage) -> Vec<f32> {
    let raw = img.as_raw();
    let n = (img.width() as usize) * (img.height() as usize);
    let mut guide = Vec::with_capacity(n);
    for i in 0..n {
        let o = i * 3;
        let y = (0.2126 * f32::from(raw[o])
            + 0.7152 * f32::from(raw[o + 1])
            + 0.0722 * f32::from(raw[o + 2]))
            / 255.0;
        guide.push(y);
    }
    guide
}

fn run_subject_pack(
    src_work: &RgbImage,
    guide_y: &[f32],
    ctx: &AiSemanticMaskContext<'_>,
) -> Option<(Arc<SemanticMaskMap>, Arc<SemanticMaskMap>, String)> {
    let (rt_path, load_mode, model_path, model_sha) =
        ctx.ai_packs.resolved_runtime_and_model(PACK_MASK_SUBJECT)?;
    let (ww, wh) = src_work.dimensions();

    let subj_key = compute_cache_key(
        &ctx.source_fingerprint,
        &model_sha,
        SemanticMaskTarget::Subject,
        ctx.decode_source,
        ww,
        wh,
    );
    let bg_key = compute_cache_key(
        &ctx.source_fingerprint,
        &model_sha,
        SemanticMaskTarget::Background,
        ctx.decode_source,
        ww,
        wh,
    );

    if let (Some(s), Some(b)) = (mem_cache_get(&subj_key), mem_cache_get(&bg_key)) {
        return Some((s, b, "cache".to_owned()));
    }
    if let (Some(s), Some(b)) = (
        load_disk_cached_mask(ctx.ai_packs, &subj_key, ww, wh),
        load_disk_cached_mask(ctx.ai_packs, &bg_key, ww, wh),
    ) {
        let sa = Arc::new(s);
        let ba = Arc::new(b);
        mem_cache_put(subj_key, Arc::clone(&sa));
        mem_cache_put(bg_key, Arc::clone(&ba));
        return Some((sa, ba, "cache".to_owned()));
    }
    if !ctx.allow_compute {
        return None;
    }

    let sess = OrtMaskSession::open_cached(&rt_path, load_mode, &model_path).ok()?;
    let (in_h, in_w) = sess
        .fixed_in_hw()
        .map(|(h, w)| (h as usize, w as usize))
        .unwrap_or((320, 320));
    let nchw = preprocess_imagenet_nchw(src_work, in_w, in_h);
    let out = sess.infer_nchw_f32(&nchw, in_h, in_w).ok()?;
    let plane_len = out.height * out.width;
    if out.data.len() < plane_len || plane_len == 0 {
        return None;
    }
    let ch0 = &out.data[..plane_len];
    let needs_sigmoid = ch0
        .iter()
        .any(|&v| v.is_finite() && (v < -0.05 || v > 1.05));
    let raw_probs: Vec<f32> = ch0
        .iter()
        .map(|&v| {
            if !v.is_finite() {
                0.0
            } else if needs_sigmoid {
                1.0 / (1.0 + (-v.clamp(-20.0, 20.0)).exp())
            } else {
                v.clamp(0.0, 1.0)
            }
        })
        .collect();

    let resized =
        resize_plane_bilinear(&raw_probs, out.width, out.height, ww as usize, wh as usize);
    let r_gf = ((ww.max(wh) as usize) / 48).clamp(3, 10);
    let q_subj = guided_filter_box(guide_y, &resized, ww as usize, wh as usize, r_gf, 0.004);
    let q_bg: Vec<f32> = q_subj.iter().map(|&v| (1.0 - v).clamp(0.0, 1.0)).collect();

    let subj_map = Arc::new(SemanticMaskMap::from_f32_plane(ww, wh, &q_subj));
    let bg_map = Arc::new(SemanticMaskMap::from_f32_plane(ww, wh, &q_bg));
    store_disk_cached_mask(ctx.ai_packs, &subj_key, &subj_map);
    store_disk_cached_mask(ctx.ai_packs, &bg_key, &bg_map);
    mem_cache_put(subj_key, Arc::clone(&subj_map));
    mem_cache_put(bg_key, Arc::clone(&bg_map));
    Some((subj_map, bg_map, sess.provider().to_owned()))
}

fn run_scene_pack(
    src_work: &RgbImage,
    guide_y: &[f32],
    needed: &[SemanticMaskTarget],
    ctx: &AiSemanticMaskContext<'_>,
) -> Option<(BTreeMap<SemanticMaskTarget, Arc<SemanticMaskMap>>, String)> {
    let (rt_path, load_mode, model_path, model_sha) =
        ctx.ai_packs.resolved_runtime_and_model(PACK_MASK_SCENE)?;
    let (ww, wh) = src_work.dimensions();

    const ALL_SCENE: [SemanticMaskTarget; 5] = [
        SemanticMaskTarget::Sky,
        SemanticMaskTarget::Person,
        SemanticMaskTarget::Foliage,
        SemanticMaskTarget::Water,
        SemanticMaskTarget::Building,
    ];

    let mut cached = BTreeMap::new();
    let mut all_needed_hit = true;
    for &t in needed {
        let key = compute_cache_key(
            &ctx.source_fingerprint,
            &model_sha,
            t,
            ctx.decode_source,
            ww,
            wh,
        );
        if let Some(m) = mem_cache_get(&key) {
            cached.insert(t, m);
        } else if let Some(m) = load_disk_cached_mask(ctx.ai_packs, &key, ww, wh) {
            let arc = Arc::new(m);
            mem_cache_put(key, Arc::clone(&arc));
            cached.insert(t, arc);
        } else {
            all_needed_hit = false;
        }
    }
    if all_needed_hit {
        return Some((cached, "cache".to_owned()));
    }
    if !ctx.allow_compute {
        return None;
    }

    let sess = OrtMaskSession::open_cached(&rt_path, load_mode, &model_path).ok()?;
    let (in_h, in_w) = sess
        .fixed_in_hw()
        .map(|(h, w)| (h as usize, w as usize))
        .unwrap_or((512, 512));
    let nchw = preprocess_imagenet_nchw(src_work, in_w, in_h);
    let out = sess.infer_nchw_f32(&nchw, in_h, in_w).ok()?;
    let classes = out.channels;
    let plane = out.height * out.width;
    if classes < 2 || plane == 0 || out.data.len() < classes * plane {
        return None;
    }

    let mut sky = vec![0.0_f32; plane];
    let mut person = vec![0.0_f32; plane];
    let mut foliage = vec![0.0_f32; plane];
    let mut water = vec![0.0_f32; plane];
    let mut building = vec![0.0_f32; plane];

    for px in 0..plane {
        let mut max_v = f32::NEG_INFINITY;
        for c in 0..classes {
            let v = out.data[c * plane + px];
            if v.is_finite() && v > max_v {
                max_v = v;
            }
        }
        if !max_v.is_finite() {
            continue;
        }
        let mut denom = 0.0_f32;
        for c in 0..classes {
            let v = out.data[c * plane + px];
            if v.is_finite() {
                denom += (v - max_v).exp();
            }
        }
        let inv_denom = 1.0 / denom.max(1e-12);
        let sum_group = |ids: &[usize]| -> f32 {
            ids.iter()
                .filter(|&&c| c < classes)
                .map(|&c| {
                    let v = out.data[c * plane + px];
                    if v.is_finite() {
                        (v - max_v).exp() * inv_denom
                    } else {
                        0.0
                    }
                })
                .sum::<f32>()
                .clamp(0.0, 1.0)
        };
        sky[px] = sum_group(ADE20K_SKY);
        person[px] = sum_group(ADE20K_PERSON);
        foliage[px] = sum_group(ADE20K_FOLIAGE);
        water[px] = sum_group(ADE20K_WATER);
        building[px] = sum_group(ADE20K_BUILDING);
    }

    let r_gf = ((ww.max(wh) as usize) / 48).clamp(3, 10);
    let raw_pairs: [(SemanticMaskTarget, Vec<f32>); 5] = [
        (SemanticMaskTarget::Sky, sky),
        (SemanticMaskTarget::Person, person),
        (SemanticMaskTarget::Foliage, foliage),
        (SemanticMaskTarget::Water, water),
        (SemanticMaskTarget::Building, building),
    ];

    let mut out_maps = BTreeMap::new();
    for (target, raw_plane) in raw_pairs {
        let resized =
            resize_plane_bilinear(&raw_plane, out.width, out.height, ww as usize, wh as usize);
        let q = guided_filter_box(guide_y, &resized, ww as usize, wh as usize, r_gf, 0.004);
        let arc = Arc::new(SemanticMaskMap::from_f32_plane(ww, wh, &q));
        let key = compute_cache_key(
            &ctx.source_fingerprint,
            &model_sha,
            target,
            ctx.decode_source,
            ww,
            wh,
        );
        store_disk_cached_mask(ctx.ai_packs, &key, &arc);
        mem_cache_put(key, Arc::clone(&arc));
        if ALL_SCENE.contains(&target) {
            out_maps.insert(target, arc);
        }
    }

    Some((out_maps, sess.provider().to_owned()))
}

/// Resolves semantic masks for the requested `targets` using installed ONNX packs + cache.
/// Missing packs or absent ONNX Runtime are recorded honestly in `missing_packs`.
pub fn resolve_semantic_masks_for_targets(
    src: &RgbImage,
    targets: &[SemanticMaskTarget],
    ctx: &AiSemanticMaskContext<'_>,
) -> SemanticMaskResolution {
    if targets.is_empty() || src.width() == 0 || src.height() == 0 {
        return SemanticMaskResolution::default();
    }
    let unique: BTreeSet<SemanticMaskTarget> = targets.iter().copied().collect();
    let need_subject = unique.contains(&SemanticMaskTarget::Subject)
        || unique.contains(&SemanticMaskTarget::Background);
    let scene_targets: Vec<SemanticMaskTarget> = unique
        .iter()
        .copied()
        .filter(|t| t.pack_id() == PACK_MASK_SCENE)
        .collect();

    let (ww, wh) = work_dimensions(src.width(), src.height());
    let work_img = if ww == src.width() && wh == src.height() {
        src.clone()
    } else {
        imageops::resize(src, ww, wh, imageops::FilterType::Triangle)
    };
    let guide_y = luma_guide(&work_img);

    let mut res = SemanticMaskResolution::default();
    let mut missing = BTreeSet::new();

    if need_subject {
        if let Some((subj, bg, prov)) = run_subject_pack(&work_img, &guide_y, ctx) {
            res.provider = Some(prov);
            if unique.contains(&SemanticMaskTarget::Subject) {
                res.maps.insert("subject".to_owned(), subj);
            }
            if unique.contains(&SemanticMaskTarget::Background) {
                res.maps.insert("background".to_owned(), bg);
            }
        } else {
            missing.insert(PACK_MASK_SUBJECT.to_owned());
        }
    }

    if !scene_targets.is_empty() {
        if let Some((scene_maps, prov)) = run_scene_pack(&work_img, &guide_y, &scene_targets, ctx) {
            if res.provider.is_none() || res.provider.as_deref() == Some("cache") {
                res.provider = Some(prov);
            }
            for t in scene_targets {
                if let Some(m) = scene_maps.get(&t) {
                    res.maps.insert(t.as_str().to_owned(), Arc::clone(m));
                }
            }
        } else {
            missing.insert(PACK_MASK_SCENE.to_owned());
        }
    }

    res.missing_packs = missing.into_iter().collect();
    res
}

/// Computes a full semantic-mask availability & coverage summary for an asset.
pub fn detect_semantic_masks_summary(
    src: &RgbImage,
    ctx: &AiSemanticMaskContext<'_>,
) -> SemanticMasksReport {
    let runtime = ctx.ai_packs.resolved_runtime();
    let runtime_available = runtime.is_some();
    let subject_pack_ready = ctx
        .ai_packs
        .resolved_runtime_and_model(PACK_MASK_SUBJECT)
        .is_some();
    let scene_pack_ready = ctx
        .ai_packs
        .resolved_runtime_and_model(PACK_MASK_SCENE)
        .is_some();

    let all_targets = [
        SemanticMaskTarget::Subject,
        SemanticMaskTarget::Background,
        SemanticMaskTarget::Sky,
        SemanticMaskTarget::Person,
        SemanticMaskTarget::Foliage,
        SemanticMaskTarget::Water,
        SemanticMaskTarget::Building,
    ];
    let resolved = resolve_semantic_masks_for_targets(src, &all_targets, ctx);
    let provider = resolved.provider.or_else(|| runtime.map(|(_, _, p)| p));

    let targets = all_targets
        .into_iter()
        .map(|t| {
            if let Some(map) = resolved.maps.get(t.as_str()) {
                SemanticTargetSummary {
                    target: t.as_str().to_owned(),
                    pack_id: t.pack_id().to_owned(),
                    available: true,
                    coverage_pct: map.coverage_pct(),
                    bbox: map.bbox(),
                }
            } else {
                SemanticTargetSummary {
                    target: t.as_str().to_owned(),
                    pack_id: t.pack_id().to_owned(),
                    available: false,
                    coverage_pct: 0.0,
                    bbox: None,
                }
            }
        })
        .collect();

    SemanticMasksReport {
        runtime_available,
        provider,
        subject_pack_ready,
        scene_pack_ready,
        missing_packs: resolved.missing_packs,
        targets,
    }
}
