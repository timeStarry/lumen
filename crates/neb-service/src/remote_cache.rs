//! Application cache policy and remote rendering. Catalog identity never follows
//! the physical cache root; a lease protects every original used by a renderer.
use super::*;
use anyhow::bail;
use neb_core::{Asset, CacheLease};
use neb_storage::RangeReadError;
use std::{
    fs::OpenOptions,
    io::{Seek, SeekFrom, Write},
};

fn snapshot_capture_fields(snapshot: &Value) -> (String, &'static str) {
    if let (Some(date), Some(status)) = (
        snapshot["captured_at"].as_str(),
        snapshot["capture_status"].as_str(),
    ) {
        match (date.is_empty(), status) {
            (false, "available") => return (date.to_owned(), "available"),
            (true, "missing") => return (String::new(), "missing"),
            (true, "pending") => return (String::new(), "pending"),
            _ => {}
        }
    }
    // Pre-capture-index snapshots have neither field. Existing Original EXIF
    // proves a date, but an absent/invalid optional metadata field never proves
    // that a bounded check of this pinned original has completed.
    let metadata = serde_json::from_value(snapshot["metadata"].clone()).unwrap_or_default();
    let capture = neb_core::capture_time::from_metadata(&metadata);
    if capture.status == neb_core::capture_time::CaptureStatus::Available {
        (capture.captured_at, "available")
    } else {
        (String::new(), "pending")
    }
}

const STREAM_PREVIEW_MAX_BYTES: u64 = 128 * 1024 * 1024;
const JPEG_RANGE_MIN_BYTES: u64 = 2 * 1024 * 1024;
const MAX_REMOTE_IMAGE_BYTES: u64 = 512 * 1024 * 1024;
const MAX_REMOTE_VIDEO_BYTES: u64 = 32 * 1024 * 1024 * 1024;
const DEFAULT_MEDIA_SLICE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_MEDIA_SLICE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_FULL_MEDIA_BODY_BYTES: u64 = 32 * 1024 * 1024;
// Older baked entries may contain an uncropped coordinate mapping, or
// even unedited pixels. Keep unedited/offline camera bases addressable.
const EDIT_RENDER_REVISION: &str = ":edit-v2";

#[derive(Clone, Copy)]
enum PreviewRead {
    NonBlocking,
    Managed,
    DefaultOnly,
}

fn remote_download_limit(asset: &Asset) -> u64 {
    if asset.kind == "video" {
        MAX_REMOTE_VIDEO_BYTES
    } else {
        MAX_REMOTE_IMAGE_BYTES
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ByteRangeSpec {
    FromTo(u64, Option<u64>),
    Suffix(u64),
}

#[derive(Debug)]
pub struct MediaChunk {
    pub bytes: Vec<u8>,
    pub start: u64,
    pub end: u64,
    pub total_len: u64,
    pub content_type: &'static str,
    pub partial: bool,
}

pub struct MediaStream {
    pub reader: Option<Box<dyn Read + Send>>,
    pub start: u64,
    pub end: u64,
    pub total_len: u64,
    pub content_type: &'static str,
    pub partial: bool,
}

struct LeasedReader<R> {
    inner: R,
    _lease: Option<CacheLease>,
}

impl<R: Read> Read for LeasedReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.inner.read(buf)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DownloadPriority {
    /// Interactive viewer (`P2560` / `Full`): FIFO order + 1 dedicated burst slot
    /// so opening a photo never stalls behind 4 background transfers.
    Viewer,
    /// Explicit user asset actions (`fetch_original`, `refresh`, `offline.set`, `export`, `focus`): FIFO order.
    Standard,
    /// Grid thumbnails (`T256` / `T512` / `T1024`): LIFO order so the most recently
    /// scrolled-into-view thumbnails dispatch first.
    Thumbnail,
}

#[derive(Default)]
pub(crate) struct DownloadScheduler {
    state: Mutex<DownloadState>,
    changed: Condvar,
}

#[derive(Default)]
struct DownloadState {
    active_total: usize,
    active_viewer: usize,
    next_ticket: u64,
    viewer_queue: VecDeque<u64>,
    standard_queue: VecDeque<u64>,
    thumbnail_queue: VecDeque<u64>,
}

impl DownloadState {
    fn can_acquire(&self, priority: DownloadPriority, ticket: u64) -> bool {
        match priority {
            DownloadPriority::Viewer => {
                (self.active_total < 4 || (self.active_total < 5 && self.active_viewer == 0))
                    && self.viewer_queue.front() == Some(&ticket)
            }
            DownloadPriority::Standard => {
                self.active_total < 4
                    && self.viewer_queue.is_empty()
                    && self.standard_queue.front() == Some(&ticket)
            }
            DownloadPriority::Thumbnail => {
                self.active_total < 4
                    && self.viewer_queue.is_empty()
                    && self.standard_queue.is_empty()
                    && self.thumbnail_queue.back() == Some(&ticket)
            }
        }
    }

    fn remove_ticket(&mut self, priority: DownloadPriority, ticket: u64) {
        let queue = match priority {
            DownloadPriority::Viewer => &mut self.viewer_queue,
            DownloadPriority::Standard => &mut self.standard_queue,
            DownloadPriority::Thumbnail => &mut self.thumbnail_queue,
        };
        queue.retain(|queued| *queued != ticket);
    }
}

pub(crate) struct DownloadSlot<'a> {
    scheduler: &'a DownloadScheduler,
    priority: DownloadPriority,
}

impl Drop for DownloadSlot<'_> {
    fn drop(&mut self) {
        if let Ok(mut state) = self.scheduler.state.lock() {
            state.active_total = state.active_total.saturating_sub(1);
            if self.priority == DownloadPriority::Viewer {
                state.active_viewer = state.active_viewer.saturating_sub(1);
            }
            self.scheduler.changed.notify_all();
        }
    }
}

impl DownloadScheduler {
    pub(crate) fn acquire(&self, priority: DownloadPriority) -> Result<DownloadSlot<'_>> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| anyhow!("Download state unavailable"))?;
        let ticket = state.next_ticket;
        state.next_ticket = state.next_ticket.wrapping_add(1);
        match priority {
            DownloadPriority::Viewer => state.viewer_queue.push_back(ticket),
            DownloadPriority::Standard => state.standard_queue.push_back(ticket),
            DownloadPriority::Thumbnail => state.thumbnail_queue.push_back(ticket),
        }
        while !state.can_acquire(priority, ticket) {
            state = match self.changed.wait(state) {
                Ok(guard) => guard,
                Err(_) => return Err(anyhow!("Download state unavailable")),
            };
        }
        state.remove_ticket(priority, ticket);
        state.active_total += 1;
        if priority == DownloadPriority::Viewer {
            state.active_viewer += 1;
        }
        Ok(DownloadSlot {
            scheduler: self,
            priority,
        })
    }
}

/// Releases one reserved `preview_writes` slot when dropped.
struct PendingWrite(Arc<AtomicUsize>);

impl Drop for PendingWrite {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

impl Service {
    fn download_slot(&self) -> Result<DownloadSlot<'_>> {
        self.downloads.acquire(DownloadPriority::Standard)
    }

    fn download_slot_with_priority(&self, priority: DownloadPriority) -> Result<DownloadSlot<'_>> {
        self.downloads.acquire(priority)
    }

    pub(super) fn adopt_legacy_cache(&self) -> Result<()> {
        if self.cache.legacy_adoption_complete()? {
            return Ok(());
        }
        let Ok(cache_root) = fs::canonicalize(&self.cache_root) else {
            self.cache.mark_legacy_adoption_complete()?;
            return Ok(());
        };
        for asset in self.core.remote_assets()? {
            self.adopt_legacy_asset(&asset, &cache_root)?;
        }
        self.cache.mark_legacy_adoption_complete()?;
        Ok(())
    }

    fn adopt_legacy_asset(&self, asset: &Asset, cache_root: &Path) -> Result<()> {
        if !Path::new(&asset.path).is_file() || self.cache.original_registered(&asset.id)? {
            return Ok(());
        }
        let library = self.core.library(&asset.library_id)?;
        // Only catalog-proven files under this app's historical cache root.
        if fs::canonicalize(&library.root).is_ok_and(|root| root.starts_with(cache_root))
            && Path::new(&asset.path).parent() == Some(Path::new(&library.root))
        {
            self.cache
                .adopt_original(&asset.id, Path::new(&asset.path))?;
            self.core.bind_original_revision(&asset.id)?;
        }
        Ok(())
    }

    pub(super) fn asset_value(&self, asset: &Asset) -> Result<Value> {
        let mut value = serde_json::to_value(asset)?;
        if let Some(variants) = self.core.asset_variants(asset)? {
            value["variants"] = variants;
        }
        if asset.source_key.is_some() {
            let pinned = self.cache.is_pinned(&asset.id)?;
            value["cache_pinned"] = json!(pinned);
            if pinned {
                if let Some(snapshot) = self.core.original_snapshot(&asset.id)? {
                    for field in ["width", "height", "metadata", "size", "availability"] {
                        value[field] = snapshot[field].clone();
                    }
                    let (captured_at, capture_status) = snapshot_capture_fields(&snapshot);
                    value["captured_at"] = json!(captured_at);
                    value["capture_status"] = json!(capture_status);
                    value["cache_update_available"] =
                        json!(!self.core.original_revision_current(&asset.id)?);
                }
            }
        }
        Ok(value)
    }

    fn refresh_local(&self, asset: Asset, force: bool) -> Result<Asset> {
        if force {
            self.core.invalidate_asset(&asset.id)?;
            return self.core.refresh_asset(&asset.id);
        }
        match self.core.refresh_asset(&asset.id) {
            Ok(fresh) => Ok(fresh),
            Err(error) if error.to_string().starts_with("E_OFFLINE:") => Ok(asset),
            Err(error) => Err(error),
        }
    }

    fn original(&self, asset: &Asset, force: bool) -> Result<Option<CacheLease>> {
        let Some(key) = asset.source_key.as_deref() else {
            return Ok(None);
        };
        // A failed refresh must leave its previous ordinary (unpinned) version
        // intact. Its reservation cannot evict the file it is replacing.
        let _previous = if force {
            self.cache.acquire_original(&asset.id)?
        } else {
            None
        };
        if !force {
            if let Some(lease) = self.current_original(asset)? {
                return Ok(Some(lease));
            }
        }
        let max_bytes = remote_download_limit(asset);
        ensure!(
            asset.size <= max_bytes,
            "E_LIMIT: Remote media exceeds download limit"
        );
        let library = self.core.library(&asset.library_id)?;
        let source = library
            .storage_id
            .as_deref()
            .context("E_NOT_FOUND: Remote library has no storage source")?;
        let generation = if force {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos()
                .to_string()
        } else {
            format!("{}:{}", self.core.asset_fingerprint(&asset.id)?, asset.size)
        };
        let object_key = format!("{}:{generation}.{}", asset.id, asset.extension);
        let download_bound = if asset.size == 0 {
            max_bytes
        } else {
            asset.size
        };
        let reservation = self
            .cache
            .reserve(&object_key, "original", download_bound)?;
        // Lazy network reader captures credentials while locked, then performs
        // all HTTP and streaming I/O after the storage registry lock is released.
        let reader = self
            .storage
            .lock()
            .map_err(|_| anyhow!("Storage state unavailable"))?
            .open_reader(source, key)?;
        let mut reader = BoundedImageReader {
            inner: reader,
            remaining: download_bound,
        };
        let mut file = OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(reservation.path())?;
        let hash = if force {
            None
        } else {
            self.core.asset_sha256(&asset.id)?
        };
        let integrity = neb_core::OriginalIntegrity {
            size: Some(asset.size),
            sha256: hash.as_deref(),
        };
        // An explicit refresh is how users select a new same-sized remote
        // revision. Replace its old digest only after the complete copy lands.
        // A fingerprint worker can publish the previous revision's SHA-256
        // during the GET, even if the catalog had no digest before the read.
        let refreshed = if force {
            Some(integrity.copy_with_sha256(&mut reader, &mut file)?)
        } else {
            integrity.copy_to(&mut reader, &mut file)?;
            None
        };
        file.flush()?;
        file.sync_all()?;
        drop(file);
        let lease = reservation.commit(Some(&asset.id))?;
        self.core.invalidate_asset(&asset.id)?;
        self.core.refresh_asset(&asset.id)?;
        if let Some((size, digest)) = refreshed {
            let version = self.core.asset_fingerprint(&asset.id)?;
            ensure!(
                self.core
                    .record_asset_sha256(&asset.id, &version, size, &digest)?,
                "E_CONFLICT: The remote asset changed while refreshing its digest"
            );
        }
        self.core.bind_original_revision(&asset.id)?;
        if self.cache.is_pinned(&asset.id)? {
            self.core.save_original_snapshot(&asset.id)?;
        }
        Ok(Some(lease))
    }

    fn current_original(&self, asset: &Asset) -> Result<Option<CacheLease>> {
        let mut lease = self.cache.acquire_original(&asset.id)?;
        if lease.is_none() && !self.cache.original_registered(&asset.id)? {
            // Recover a late file left by an older process without rescanning
            // every remote catalog entry on every modern application startup.
            if let Ok(root) = fs::canonicalize(&self.cache_root) {
                self.adopt_legacy_asset(asset, &root)?;
                lease = self.cache.acquire_original(&asset.id)?;
            }
        }
        if self.cache.is_pinned(&asset.id)? {
            ensure!(
                lease.is_some(),
                "E_CACHE_PIN_MISSING: 固定的离线原图不可用，请重新连接缓存盘或手动刷新此图片。"
            );
            return Ok(lease);
        }
        if lease.is_some() && !self.core.original_revision_current(&asset.id)? {
            return Ok(None);
        }
        Ok(lease.filter(|lease| {
            asset.size == 0 || fs::metadata(lease.path()).is_ok_and(|info| info.len() == asset.size)
        }))
    }

    /// `preview-v3:<id>:<stamp>:<size>:<crop json>:<tier>[:edit-vN][:sensor-vN][:raw]`. Local stamps come
    /// from the file itself, so an on-disk change alters the key (and ETag)
    /// before any refresh. Remote stamps are catalog/snapshot fields; no I/O
    /// beyond SQLite and a local stat is performed.
    pub(super) fn preview_key(
        &self,
        asset: &Asset,
        tier: PreviewTier,
        uncropped: bool,
    ) -> Result<String> {
        self.preview_key_with_mode(asset, tier, uncropped, false)
    }

    pub(super) fn preview_key_with_mode(
        &self,
        asset: &Asset,
        tier: PreviewTier,
        uncropped: bool,
        prefer_raw: bool,
    ) -> Result<String> {
        if asset.source_key.is_none() {
            return Ok(Self::format_local_preview_key(
                asset,
                &self.core.preview_fingerprint(&asset.id, uncropped)?,
                tier,
                prefer_raw,
            ));
        }
        let kind_suffix = preview_pipeline_suffix(&asset.kind);
        let mode_suffix = if prefer_raw { ":raw" } else { "" };
        let snapshot = if self.cache.is_pinned(&asset.id)? {
            self.core.original_snapshot(&asset.id)?
        } else {
            None
        };
        let fingerprint = match &snapshot {
            Some(snapshot) => snapshot["_cache_fingerprint"]
                .as_str()
                .context("E_CACHE: Invalid offline snapshot")?
                .to_owned(),
            None => self.core.asset_fingerprint(&asset.id)?,
        };
        let size = snapshot
            .as_ref()
            .and_then(|s| s["size"].as_u64())
            .unwrap_or(asset.size);
        let edit_suffix = if uncropped {
            String::new()
        } else {
            asset
                .effective_edit()
                .filter(neb_core::EditRecipe::has_non_crop_edits)
                .map(|e| format!(":e={}{EDIT_RENDER_REVISION}", e.stable_hash()))
                .unwrap_or_default()
        };
        Ok(format!(
            "preview-v3:{}:{}:{}:{}:{}{edit_suffix}{kind_suffix}{mode_suffix}",
            asset.id,
            fingerprint,
            size,
            serde_json::to_string(&if uncropped { None } else { asset.crop })?,
            tier.as_str()
        ))
    }

    pub(super) fn format_local_preview_key(
        asset: &Asset,
        base_fp: &str,
        tier: PreviewTier,
        prefer_raw: bool,
    ) -> String {
        let kind_suffix = preview_pipeline_suffix(&asset.kind);
        let mode_suffix = if prefer_raw { ":raw" } else { "" };
        // The same edited asset can also request its uncropped base. Only
        // the actual fingerprint tells us whether this key bakes a recipe.
        let edit_suffix = if base_fp.contains(":e=") {
            EDIT_RENDER_REVISION
        } else {
            ""
        };
        // A relocated library retains its asset IDs. Same timestamp and size
        // on a different share must not resurrect a render from the old root.
        let share = super::cached_preview::share_path(&asset.path)
            .map(|path| {
                let hash = Sha256::new()
                    .chain_update(&asset.library_id)
                    .chain_update([0])
                    .chain_update(path)
                    .finalize();
                format!(":unc={}", hex::encode(hash))
            })
            .unwrap_or_default();
        format!(
            "preview-v3:{base_fp}{share}:{}{edit_suffix}{kind_suffix}{mode_suffix}",
            tier.as_str()
        )
    }

    pub(super) fn etag_for_key(key: &str) -> String {
        format!("\"{}\"", hex::encode(Sha256::digest(key.as_bytes())))
    }

    pub(super) fn preview_etag_for(
        &self,
        asset: &Asset,
        tier: PreviewTier,
        uncropped: bool,
        prefer_raw: bool,
    ) -> Result<String> {
        let key = self.preview_key_with_mode(asset, tier, uncropped, prefer_raw)?;
        Ok(Self::etag_for_key(&key))
    }

    /// Memory first, then disk. Local lookups never wait for a busy cache.
    pub(super) fn stored_preview(
        &self,
        key: &str,
        local: bool,
    ) -> Result<Option<Arc<PreviewImage>>> {
        let read = if local {
            PreviewRead::NonBlocking
        } else {
            PreviewRead::Managed
        };
        self.read_stored_preview(key, read)
    }

    pub(super) fn restored_preview(&self, key: &str) -> Result<Option<Arc<PreviewImage>>> {
        self.read_stored_preview(key, PreviewRead::DefaultOnly)
    }

    fn read_stored_preview(
        &self,
        key: &str,
        read: PreviewRead,
    ) -> Result<Option<Arc<PreviewImage>>> {
        if let Some(image) = self.previews.get(key) {
            return Ok(Some(image));
        }
        let bytes = match read {
            PreviewRead::NonBlocking => self.cache.try_preview_get(key),
            PreviewRead::Managed => self.cache.preview_get(key),
            PreviewRead::DefaultOnly => self.cache.default_preview_get(key),
        };
        let bytes = match bytes {
            Ok(bytes) => bytes,
            Err(error) if Self::optional_preview_cache_error(&error) => None,
            Err(error) => return Err(error),
        };
        let image = if let Some(bytes) = bytes {
            Arc::new(PreviewImage::from_envelope(&bytes)?)
        } else {
            // Keep previously cached camera previews usable offline. An older sensor
            // render (even in the default viewer tier) must never pass this bridge.
            let Some(legacy) = key
                .strip_suffix(neb_core::RAW_RENDER_REVISION)
                .filter(|k| !k.contains(":e="))
            else {
                return Ok(None);
            };
            let Some(image) = self.read_stored_preview(legacy, read)? else {
                return Ok(None);
            };
            if !matches!(
                image.source.as_str(),
                "embedded_jpeg" | "remote_embedded_jpeg"
            ) {
                return Ok(None);
            }
            image
        };
        self.previews.put(key.to_owned(), Arc::clone(&image));
        Ok(Some(image))
    }

    fn optional_preview_cache_error(error: &anyhow::Error) -> bool {
        [
            "E_CACHE_BUDGET:",
            "E_CACHE_SPACE:",
            "E_CACHE_BUSY:",
            "E_CACHE_OFFLINE:",
        ]
        .iter()
        .any(|code| error.to_string().starts_with(code))
    }

    /// Background local preview writes still in flight.
    pub fn pending_preview_writes(&self) -> usize {
        self.preview_writes.load(Ordering::Acquire)
    }

    /// Disk persistence is best effort for local originals. No remote slot or
    /// cache maintenance may delay returning decoded pixels.
    fn persist_local_preview(&self, key: String, image: &Arc<PreviewImage>) {
        let mut count = self.preview_writes.load(Ordering::Acquire);
        let persist = loop {
            if count >= 2 {
                break false;
            }
            match self.preview_writes.compare_exchange_weak(
                count,
                count + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break true,
                Err(current) => count = current,
            }
        };
        if !persist {
            return;
        }
        let cache = Arc::clone(&self.cache);
        let pending = Arc::clone(&self.preview_writes);
        let image = Arc::clone(image);
        if std::thread::Builder::new()
            .name("local-preview-cache".into())
            .spawn(move || {
                // Released on unwind too, so a panicking write cannot leave
                // quiesce waiting for a write that will never finish.
                let _pending = PendingWrite(pending);
                let _ = cache.preview_put(&key, &image.to_envelope());
            })
            .is_err()
        {
            self.preview_writes.fetch_sub(1, Ordering::AcqRel);
        }
    }

    fn try_cascade_local_preview(
        &self,
        asset: &Asset,
        base_fp: &str,
        tier: PreviewTier,
        prefer_raw: bool,
        memory_only: bool,
    ) -> Result<Option<Arc<PreviewImage>>> {
        for higher_tier in tier.higher_standard_tiers() {
            let higher_key =
                Self::format_local_preview_key(asset, base_fp, *higher_tier, prefer_raw);
            let higher = if memory_only {
                self.previews.get(&higher_key)
            } else {
                self.stored_preview(&higher_key, true)?
            };
            if let Some(higher) = higher {
                if let Ok(downsampled) = neb_core::downsample_preview(&higher, tier) {
                    return Ok(Some(Arc::new(downsampled)));
                }
            }
        }
        Ok(None)
    }

    fn try_cascade_preview(
        &self,
        asset: &Asset,
        tier: PreviewTier,
        uncropped: bool,
        prefer_raw: bool,
        local: bool,
        memory_only: bool,
    ) -> Result<Option<Arc<PreviewImage>>> {
        for higher_tier in tier.higher_standard_tiers() {
            let higher_key =
                self.preview_key_with_mode(asset, *higher_tier, uncropped, prefer_raw)?;
            let higher = if memory_only {
                self.previews.get(&higher_key)
            } else {
                self.stored_preview(&higher_key, local)?
            };
            if let Some(higher) = higher {
                if let Ok(downsampled) = neb_core::downsample_preview(&higher, tier) {
                    return Ok(Some(Arc::new(downsampled)));
                }
            }
        }
        Ok(None)
    }

    pub(super) fn render_preview_with_mode(
        &self,
        asset: &Asset,
        tier: PreviewTier,
        uncropped: bool,
        prefer_raw: bool,
    ) -> Result<Arc<PreviewImage>> {
        if asset.source_key.is_none() {
            // Compute canonicalized path + live stat fingerprint ONCE for the
            // primary lookup, higher-tier cascade, and Core decode (avoiding up
            // to 5 redundant SMB canonicalize+stat round-trips per preview).
            let (resolved_path, base_fp) = self
                .core
                .preview_fingerprint_with_path(&asset.id, uncropped)?;
            let key = Self::format_local_preview_key(asset, &base_fp, tier, prefer_raw);
            let local_policy = self
                .cache
                .try_preview_policy()
                .unwrap_or_else(|| "automatic".into());
            let memory_only = local_policy == "memory_only";
            if let Some(image) = if memory_only {
                self.previews.get(&key)
            } else {
                self.stored_preview(&key, true)?
            } {
                return Ok(image);
            }
            if let Some(cascaded) =
                self.try_cascade_local_preview(asset, &base_fp, tier, prefer_raw, memory_only)?
            {
                self.previews.put(key.clone(), Arc::clone(&cascaded));
                if !memory_only {
                    self.persist_local_preview(key, &cascaded);
                }
                return Ok(cascaded);
            }
            // Fast path for grid/filmstrip thumbnails after editing: reuse an already-cached
            // uncropped p2560 base preview in memory/disk instead of re-reading and re-demosaicing
            // the 25MB+ RAW file from disk/SMB on every slider auto-save.
            if !uncropped && tier.is_grid() {
                if let Some(recipe) = asset.effective_edit().filter(|r| {
                    r.has_non_crop_edits()
                        && r.super_res.scale == 1
                        && r.detail.denoise_mode != "ai"
                }) {
                    if let Ok((_, uncropped_fp)) =
                        self.core.preview_fingerprint_with_path(&asset.id, true)
                    {
                        // Embedded JPEGs cannot serve as the input of a sensor recipe.
                        let mode_raw = asset.kind == "raw";
                        let base_key = Self::format_local_preview_key(
                            asset,
                            &uncropped_fp,
                            PreviewTier::P2560,
                            mode_raw,
                        );
                        let base_hit = if memory_only {
                            self.previews.get(&base_key)
                        } else {
                            self.stored_preview(&base_key, true)?
                        };
                        if let Some(base_img) = base_hit {
                            let arc = Arc::new(base_img.with_edit(&recipe, tier)?);
                            self.previews.put(key.clone(), Arc::clone(&arc));
                            if !memory_only {
                                self.persist_local_preview(key, &arc);
                            }
                            return Ok(arc);
                        }
                    }
                }
            }
            let image = self.core.preview_image_for_resolved(
                asset,
                &resolved_path,
                &base_fp,
                tier,
                uncropped,
                prefer_raw,
            )?;
            self.previews.put(key.clone(), Arc::clone(&image));
            if !memory_only {
                self.persist_local_preview(key, &image);
            }
            return Ok(image);
        }

        let key = self.preview_key_with_mode(asset, tier, uncropped, prefer_raw)?;

        let policy = self.cache.preview_policy()?;
        let memory_only = policy == "memory_only";
        if let Some(image) = if memory_only {
            self.previews.get(&key)
        } else {
            self.stored_preview(&key, false)?
        } {
            return Ok(image);
        }
        if let Some(cascaded) =
            self.try_cascade_preview(asset, tier, uncropped, prefer_raw, false, memory_only)?
        {
            if !memory_only {
                if let Err(error) = self.cache.preview_put(&key, &cascaded.to_envelope()) {
                    if !Self::optional_preview_cache_error(&error) {
                        return Err(error);
                    }
                }
            }
            self.previews.put(key, Arc::clone(&cascaded));
            return Ok(cascaded);
        }

        // Fast path for remote edited previews: reuse any locally cached uncropped base preview
        // (e.g. p2560 already fetched when opening/editing the photo) and apply the EditRecipe
        // locally in ~5ms instead of re-downloading the photo from NAS/WebDAV/S3 on every edit.
        if !uncropped {
            if let Some(recipe) = asset.effective_edit().filter(|r| {
                r.has_non_crop_edits() && r.super_res.scale == 1 && r.detail.denoise_mode != "ai"
            }) {
                let candidate_tiers = match tier {
                    PreviewTier::Full => &[PreviewTier::Full][..],
                    PreviewTier::P2560 => &[PreviewTier::P2560, PreviewTier::Full][..],
                    PreviewTier::T1024 => {
                        &[PreviewTier::P2560, PreviewTier::T1024, PreviewTier::Full][..]
                    }
                    PreviewTier::T512 => {
                        &[PreviewTier::P2560, PreviewTier::T1024, PreviewTier::T512][..]
                    }
                    PreviewTier::T256 => &[
                        PreviewTier::P2560,
                        PreviewTier::T1024,
                        PreviewTier::T512,
                        PreviewTier::T256,
                    ][..],
                };
                for &cand in candidate_tiers {
                    let base_key = self.preview_key_with_mode(asset, cand, true, prefer_raw)?;
                    let cached_base = if memory_only {
                        self.previews.get(&base_key)
                    } else {
                        self.stored_preview(&base_key, false)?
                    };
                    if let Some(base_img) = cached_base {
                        let arc = Arc::new(base_img.with_edit(&recipe, tier)?);
                        if !memory_only {
                            let _ = self.cache.preview_put(&key, &arc.to_envelope());
                        }
                        self.previews.put(key, Arc::clone(&arc));
                        return Ok(arc);
                    }
                }
            }
        }

        let priority = if tier.is_grid() {
            DownloadPriority::Thumbnail
        } else {
            DownloadPriority::Viewer
        };
        let _slot = self.download_slot_with_priority(priority)?;

        if let Some(image) = if memory_only {
            self.previews.get(&key)
        } else {
            self.stored_preview(&key, false)?
        } {
            return Ok(image);
        }
        if let Some(cascaded) =
            self.try_cascade_preview(asset, tier, uncropped, prefer_raw, false, memory_only)?
        {
            if !memory_only {
                if let Err(error) = self.cache.preview_put(&key, &cascaded.to_envelope()) {
                    if !Self::optional_preview_cache_error(&error) {
                        return Err(error);
                    }
                }
            }
            self.previews.put(key, Arc::clone(&cascaded));
            return Ok(cascaded);
        }

        let lease = self.current_original(asset)?;
        if lease.is_some() && !self.cache.is_pinned(&asset.id)? {
            self.core.refresh_asset(&asset.id)?;
            self.core.bind_original_revision(&asset.id)?;
        }

        let pending_edit = if lease.is_none() && !uncropped {
            asset
                .effective_edit()
                .filter(neb_core::EditRecipe::has_non_crop_edits)
        } else {
            None
        };
        let fetch_uncropped = uncropped || pending_edit.is_some();
        let (mut image, companion_p2560) = if lease.is_some() {
            (
                self.core
                    .preview_image_with_mode(&asset.id, tier, uncropped, prefer_raw)?,
                None,
            )
        } else if prefer_raw {
            // The no-lease path bakes the recipe once below.
            self.fallback_remote_preview(asset, tier, fetch_uncropped, true, &policy)?
        } else {
            let should_try_range = asset.kind == "raw"
                || asset.kind == "video"
                || matches!(asset.extension.as_str(), "tif" | "tiff")
                || (matches!(asset.extension.as_str(), "jpg" | "jpeg")
                    && (asset.size == 0
                        || asset.size >= JPEG_RANGE_MIN_BYTES
                        || policy == "manual"));
            let fetch_crop = if fetch_uncropped { None } else { asset.crop };
            if should_try_range {
                match self.range_preview_bundle(asset, fetch_crop, tier) {
                    Ok((primary, companion)) => (Arc::new(primary), companion),
                    Err(error) if Self::may_fallback(&error) => self.fallback_remote_preview(
                        asset,
                        tier,
                        fetch_uncropped,
                        prefer_raw,
                        &policy,
                    )?,
                    Err(error)
                        if matches!(
                            Self::range_read_error(&error),
                            Some(RangeReadError::BudgetExceeded)
                        ) =>
                    {
                        // A bounded attempt must not silently become a much larger
                        // transfer. Let the existing explicit-download action recover.
                        bail!("E_DOWNLOAD_REQUIRED: 此图片的内嵌预览超出分段读取上限，可下载原图后再尝试预览。")
                    }
                    Err(error) => return Err(error),
                }
            } else {
                self.fallback_remote_preview(asset, tier, fetch_uncropped, prefer_raw, &policy)?
            }
        };

        if let Some(recipe) = pending_edit {
            // A single stream/range read may also yield a larger, uncropped
            // viewer base. Use it for crops just as the warm path does. Finish
            // the edit before publishing anything under its cache key.
            let base = companion_p2560.as_ref().unwrap_or(&image);
            let edited = base.with_edit(&recipe, tier)?;
            let fresh_base = self.core.asset(&asset.id)?;
            let base_key = self.preview_key_with_mode(&fresh_base, tier, true, prefer_raw)?;
            if !memory_only {
                let _ = self.cache.preview_put(&base_key, &image.to_envelope());
            }
            self.previews.put(base_key, image);
            image = Arc::new(edited);
        }

        if let Some(inspection) = image.extras.get("inspection") {
            self.core.record_remote_inspection(&asset.id, inspection)?;
        }
        // Refresh the original fingerprint, but never publish pixels from a
        // previous edit under a recipe saved during a long transfer.
        let fresh = self.core.asset(&asset.id)?;
        if same_preview_edit(asset, &fresh, uncropped) {
            let key = self.preview_key_with_mode(&fresh, tier, uncropped, prefer_raw)?;
            if !memory_only {
                if let Err(error) = self.cache.preview_put(&key, &image.to_envelope()) {
                    if !Self::optional_preview_cache_error(&error) {
                        return Err(error);
                    }
                }
            }
            self.previews.put(key, Arc::clone(&image));
        }

        if let Some(companion) =
            companion_p2560.filter(|_| same_preview_edit(asset, &fresh, fetch_uncropped))
        {
            let companion_key = self.preview_key_with_mode(
                &fresh,
                PreviewTier::P2560,
                fetch_uncropped,
                prefer_raw,
            )?;
            let companion = Arc::new(companion);
            if !memory_only {
                let _ = self
                    .cache
                    .preview_put(&companion_key, &companion.to_envelope());
            }
            self.previews.put(companion_key, companion);
        }
        Ok(image)
    }

    fn fallback_remote_preview(
        &self,
        asset: &Asset,
        tier: PreviewTier,
        uncropped: bool,
        prefer_raw: bool,
        policy: &str,
    ) -> Result<(Arc<PreviewImage>, Option<PreviewImage>)> {
        if asset.kind == "video" {
            if policy != "manual" && asset.size > 0 && asset.size <= 16 * 1024 * 1024 {
                if let Ok((primary, companion)) =
                    self.stream_remote_preview(asset, uncropped, tier, false)
                {
                    return Ok((Arc::new(primary), companion));
                }
            }
            let (primary, companion) = neb_core::fallback_video_slate(&asset.extension, tier)?;
            return Ok((Arc::new(primary), companion));
        }
        match policy {
            "manual" => {
                self.require_automatic_download()?;
                unreachable!()
            }
            "stream_preview" | "memory_only" => {
                let (primary, companion) =
                    self.stream_remote_preview(asset, uncropped, tier, prefer_raw)?;
                Ok((Arc::new(primary), companion))
            }
            _ => {
                let _lease = self.original(asset, false)?;
                let primary = self
                    .core
                    .preview_image_with_mode(&asset.id, tier, uncropped, prefer_raw)?;
                Ok((primary, None))
            }
        }
    }

    fn stream_remote_preview(
        &self,
        asset: &Asset,
        uncropped: bool,
        tier: PreviewTier,
        prefer_raw: bool,
    ) -> Result<(PreviewImage, Option<PreviewImage>)> {
        ensure!(
            asset.size <= STREAM_PREVIEW_MAX_BYTES,
            "E_DOWNLOAD_REQUIRED: 此远程原图超过流式内存解码上限（128 MiB），可手动下载原图后预览。"
        );
        let library = self.core.library(&asset.library_id)?;
        let source = library
            .storage_id
            .as_deref()
            .context("E_NOT_FOUND: Remote library has no storage source")?;
        let key = asset
            .source_key
            .as_deref()
            .context("E_INVALID: Not a remote image")?;
        let download_bound = if asset.size == 0 {
            STREAM_PREVIEW_MAX_BYTES
        } else {
            asset.size
        };
        let reader = self
            .storage
            .lock()
            .map_err(|_| anyhow!("Storage state unavailable"))?
            .open_reader(source, key)?;
        let mut reader = BoundedImageReader {
            inner: reader,
            remaining: download_bound,
        };
        let capacity = usize::try_from(asset.size)
            .unwrap_or(0)
            .min(16 * 1024 * 1024);
        let mut bytes = Vec::with_capacity(capacity);
        reader.read_to_end(&mut bytes)?;
        ensure!(
            asset.size == 0 || u64::try_from(bytes.len())? == asset.size,
            "E_CONFLICT: Remote original size changed; rescan the library before retrying"
        );
        let crop = if uncropped { None } else { asset.crop };
        let result =
            neb_core::stream_preview_from_bytes(&bytes, &asset.extension, crop, tier, prefer_raw)?;
        drop(bytes);
        Ok(result)
    }

    pub(super) fn super_res_base_preview_key(
        &self,
        asset: &Asset,
        tier: PreviewTier,
        scale: u8,
        max_edge: Option<u32>,
    ) -> Result<String> {
        ensure!(
            asset.source_key.is_none(),
            "E_UNSUPPORTED: 远端图库照片暂不支持原地超分辨率"
        );
        let (_, base_fp) = self.core.preview_fingerprint_with_path(&asset.id, true)?;
        let sr_tag = self.ai_packs.ai_super_res_fingerprint_tag(scale);
        let cap_tag = max_edge.map(|e| format!(":max{e}")).unwrap_or_default();
        Ok(format!(
            "local-sr:{}:{}:{}{sr_tag}{cap_tag}{}",
            tier.as_str(),
            asset.id,
            base_fp,
            preview_pipeline_suffix(&asset.kind)
        ))
    }

    pub(super) fn render_super_res_base_preview(
        &self,
        asset: &Asset,
        tier: PreviewTier,
        scale: u8,
        max_edge: Option<u32>,
    ) -> Result<Arc<PreviewImage>> {
        ensure!(
            asset.source_key.is_none(),
            "E_UNSUPPORTED: 远端图库照片暂不支持原地超分辨率"
        );
        let key = self.super_res_base_preview_key(asset, tier, scale, max_edge)?;
        if let Some(hit) = self.previews.get(&key) {
            return Ok(hit);
        }
        let source_path = self.core.local_original_path(&asset.id)?;
        let rendered = Arc::new(neb_core::preview_super_res_base_cached(
            &source_path,
            scale,
            tier,
            max_edge,
            &self.ai_packs,
        )?);
        self.previews.put(key, Arc::clone(&rendered));
        Ok(rendered)
    }

    /// IPC shape: preview metadata, its tier and live asset metadata; no pixels.
    fn preview_value(&self, asset: &Asset, params: &Value) -> Result<Value> {
        let (tier, uncropped, prefer_raw) = preview_request_with_mode(params)?;
        let sr_scale = params
            .get("super_res_scale")
            .and_then(Value::as_u64)
            .and_then(|v| u8::try_from(v).ok())
            .filter(|v| matches!(v, 1 | 2 | 4))
            .unwrap_or(1);
        let max_edge = params
            .get("max_edge")
            .and_then(Value::as_u64)
            .and_then(|v| u32::try_from(v).ok())
            .filter(|v| (256..=16_384).contains(v));
        let image = if uncropped && sr_scale > 1 {
            self.render_super_res_base_preview(asset, tier, sr_scale, max_edge)?
        } else {
            self.render_preview_with_mode(asset, tier, uncropped, prefer_raw)?
        };
        let mut value = image.meta();
        value["tier"] = json!(tier.as_str());
        value["asset"] = self.asset_value(&self.core.asset(&asset.id)?)?;
        Ok(value)
    }

    fn range_preview_bundle(
        &self,
        asset: &Asset,
        crop: Option<neb_core::Crop>,
        tier: PreviewTier,
    ) -> Result<(PreviewImage, Option<PreviewImage>)> {
        ensure!(
            asset.kind == "raw"
                || asset.kind == "video"
                || matches!(asset.extension.as_str(), "tif" | "tiff" | "jpg" | "jpeg"),
            "E_UNSUPPORTED_CODEC: This format requires the original file for rendering"
        );
        let library = self.core.library(&asset.library_id)?;
        let source = library
            .storage_id
            .as_deref()
            .context("E_NOT_FOUND: Remote library has no storage source")?;
        let mut reader = self
            .storage
            .lock()
            .map_err(|_| anyhow!("Storage state unavailable"))?
            .open_range_reader(
                source,
                asset
                    .source_key
                    .as_deref()
                    .context("E_INVALID: Not a remote image")?,
            )?;
        let identity = reader.metadata()?;
        ensure!(
            asset.size == 0 || identity.length == asset.size,
            "E_CONFLICT: Remote image changed; rescan the library"
        );
        let result = neb_core::remote_preview_bundle(
            &mut reader,
            identity.length,
            &asset.extension,
            crop,
            tier,
        );
        // Optional EXIF parsing must not hide a failed/changed transport.
        reader.metadata()?;
        result
    }

    fn range_read_error(error: &anyhow::Error) -> Option<&RangeReadError> {
        error.chain().find_map(|cause| {
            cause.downcast_ref::<RangeReadError>().or_else(|| {
                cause
                    .downcast_ref::<std::io::Error>()
                    .and_then(RangeReadError::from_io)
            })
        })
    }

    pub(super) fn may_fallback(error: &anyhow::Error) -> bool {
        if let Some(error) = Self::range_read_error(error) {
            return error.is_fallback_allowed();
        }
        // A well-formed version-locked file may lack a standard embedded JPEG.
        error.to_string().starts_with("E_DECODE")
            || error.to_string().starts_with("E_UNSUPPORTED_CODEC")
    }

    fn require_automatic_download(&self) -> Result<()> {
        ensure!(self.cache.preview_policy()? != "manual", "E_DOWNLOAD_REQUIRED: 此图片需要下载原图才能预览。可手动下载，或在缓存设置中开启自动下载。");
        Ok(())
    }

    fn remote_focus_value(&self, asset: &Asset) -> Result<Value> {
        if !matches!(asset.extension.as_str(), "jpg" | "jpeg" | "tif" | "tiff")
            && asset.kind != "raw"
        {
            return Ok(
                json!({"status":"unsupported","reason":"此格式不提供可用的相机对焦坐标。","source":null,"coordinate_space":"oriented_full_image","orientation":1,"regions":[]}),
            );
        }
        let library = self.core.library(&asset.library_id)?;
        let mut reader = self
            .storage
            .lock()
            .map_err(|_| anyhow!("Storage state unavailable"))?
            .open_range_reader(
                library
                    .storage_id
                    .as_deref()
                    .context("E_NOT_FOUND: Remote library has no storage source")?,
                asset
                    .source_key
                    .as_deref()
                    .context("E_INVALID: Not a remote image")?,
            )?;
        let identity = reader.metadata()?;
        ensure!(
            asset.size == 0 || identity.length == asset.size,
            "E_CONFLICT: Remote image changed; rescan the library"
        );
        let focus = neb_core::remote_focus(&mut reader, identity.length);
        reader.metadata()?;
        Ok(serde_json::to_value(focus)?)
    }

    /// Serializes every operation on one asset, in-process and across processes.
    pub(super) fn with_asset_operation<T>(
        &self,
        id: &str,
        operation: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        let lock = {
            let mut operations = self
                .asset_operations
                .lock()
                .map_err(|_| anyhow!("Asset operation state unavailable"))?;
            operations.retain(|_, lock| Arc::strong_count(lock) > 1);
            operations
                .entry(id.to_owned())
                .or_insert_with(|| Arc::new(Mutex::new(())))
                .clone()
        };
        let _asset_operation = lock
            .lock()
            .map_err(|_| anyhow!("Asset operation state unavailable"))?;
        let lock_root = self.data_dir.join("catalog/asset-locks");
        fs::create_dir_all(&lock_root)?;
        let lock_path = lock_root.join(format!(
            "{}.lock",
            hex::encode(Sha256::digest(id.as_bytes()))
        ));
        let process_lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock_path)?;
        process_lock.lock()?;
        let _process_asset = ProcessCatalogGuard(process_lock);
        operation()
    }

    /// Local originals are re-inspected before reading, as for `asset.preview`.
    pub(super) fn preview_asset(&self, id: &str) -> Result<Asset> {
        let asset = self.core.asset(id)?;
        if asset.source_key.is_none() {
            return self.refresh_local(asset, false);
        }
        Ok(asset)
    }

    pub(super) fn asset_dispatch(&self, command: &str, params: Value) -> Result<Value> {
        let id = string(&params, "id")?.to_owned();
        self.with_asset_operation(&id, || self.asset_command(&id, command, params))
    }

    fn asset_command(&self, id: &str, command: &str, params: Value) -> Result<Value> {
        // Pins can outlive a removed catalog record. Their settings-list action
        // must remain usable without looking up that now-absent asset.
        if command == "asset.offline.set" && params.get("pinned") == Some(&Value::Bool(false)) {
            let stats = self.cache.set_pinned(id, false)?;
            return Ok(json!({"asset_id":id,"pinned":false,"stats":stats}));
        }
        let mut asset = self.core.asset(id)?;
        // Metadata requests are also issued by automatic selection/restore.
        // An explicit refresh or render may still inspect a network folder.
        if command == "asset.get"
            && asset.source_key.is_none()
            && (neb_core::is_network_path(&asset.path)
                || neb_core::is_network_path(&self.core.library(&asset.library_id)?.root))
        {
            return self.asset_value(&asset);
        }
        if asset.source_key.is_none()
            && matches!(
                command,
                "asset.get"
                    | "asset.preview"
                    | "asset.histogram"
                    | "asset.focus"
                    | "asset.export"
                    | "asset.export_original"
                    | "asset.refresh"
            )
        {
            asset = self.refresh_local(asset, command == "asset.refresh")?;
        }
        match command {
            "asset.get" => self.asset_value(&asset),
            "asset.preview" => self.preview_value(&asset, &params),
            "asset.refresh" | "asset.fetch_original" => {
                if asset.source_key.is_none() {
                    return self.asset_value(&asset);
                }
                let _slot = self.download_slot()?;
                let _lease = self.original(&asset, command == "asset.refresh")?;
                self.asset_value(&self.core.asset(id)?)
            }
            "asset.offline.set" => {
                ensure!(
                    asset.source_key.is_some(),
                    "E_INVALID: Local originals do not need offline caching"
                );
                let pinned = params
                    .get("pinned")
                    .and_then(Value::as_bool)
                    .context("E_INVALID: pinned must be boolean")?;
                // A second pin validates the existing lease. Only an explicit
                // refresh may replace its snapshot with a newer remote revision.
                let already_pinned = pinned && self.cache.is_pinned(id)?;
                let _slot = self.download_slot()?;
                let _lease = if pinned {
                    self.original(&asset, false)?
                } else {
                    None
                };
                let stats = self.cache.set_pinned(id, pinned)?;
                if pinned && !already_pinned {
                    self.core.save_original_snapshot(id)?;
                }
                Ok(json!({"asset_id":id,"pinned":pinned,"stats":stats}))
            }
            "asset.histogram" if asset.kind == "video" => {
                bail!("E_UNSUPPORTED: 视频文件无静态像素直方图。");
            }
            "asset.histogram" => {
                // Reuse the exact viewer mode. Never answer a sensor request with the
                // camera JPEG's histogram (or an unedited histogram in range metadata).
                let (_, uncropped, prefer_raw) = preview_request_with_mode(&params)?;
                let key_for = |a: &Asset| {
                    self.preview_key_with_mode(a, PreviewTier::P2560, uncropped, prefer_raw)
                };
                let key = key_for(&asset)?;
                let remote = asset.source_key.is_some();
                if let Some(mut hit) = self.histograms.get(&key) {
                    if remote {
                        hit["asset"] = self.asset_value(&self.core.asset(id)?)?;
                    }
                    return Ok(hit);
                }
                let image = self.render_preview_with_mode(
                    &asset,
                    PreviewTier::P2560,
                    uncropped,
                    prefer_raw,
                )?;
                let mut histogram = neb_core::histogram_from_jpeg(&image.jpeg, &image.source)?;
                if remote {
                    let fresh = self.core.asset(id)?;
                    if same_preview_edit(&asset, &fresh, uncropped) {
                        self.histograms.put(key_for(&fresh)?, histogram.clone());
                        histogram["asset"] = self.asset_value(&fresh)?;
                    } else {
                        histogram["asset"] = self.asset_value(&asset)?;
                    }
                } else {
                    self.histograms.put(key, histogram.clone());
                }
                Ok(histogram)
            }
            "asset.focus" if asset.source_key.is_some() => {
                let _slot = self.download_slot()?;
                let lease = self.current_original(&asset)?;
                if lease.is_some() {
                    return self.core.dispatch(command, params);
                }
                match self.remote_focus_value(&asset) {
                    Ok(value) => Ok(value),
                    Err(error) if Self::may_fallback(&error) => Ok(
                        json!({"status":"unsupported","reason":"远程预览未提供可用的对焦坐标。","source":null,"coordinate_space":"oriented_full_image","orientation":1,"regions":[]}),
                    ),
                    Err(error) => Err(error),
                }
            }
            "asset.export" => {
                if asset.source_key.is_none() {
                    return self.core.dispatch(command, params);
                }
                let _slot = self.download_slot()?;
                let _lease = self.original(&asset, false)?;
                self.core.dispatch(command, params)
            }
            "asset.export_original" => {
                let Some(key) = asset.source_key.as_deref() else {
                    return self.core.dispatch(command, params);
                };
                let destination = string(&params, "destination")?;
                let hash = self.core.asset_sha256(id)?;
                let integrity = neb_core::OriginalIntegrity {
                    size: Some(asset.size),
                    sha256: hash.as_deref(),
                };
                if let Some(lease) = self.current_original(&asset)? {
                    // A pinned copy deliberately survives a remote revision change.
                    // Compare it with its own snapshot, never the newer remote hash.
                    if self.core.original_revision_current(id)? {
                        return integrity.export_file(lease.path(), Path::new(destination));
                    }
                    let snapshot = self.core.original_snapshot(id)?.unwrap_or_default();
                    return neb_core::OriginalIntegrity {
                        size: snapshot["size"].as_u64(),
                        sha256: snapshot["_cache_sha256"].as_str(),
                    }
                    .export_file(lease.path(), Path::new(destination));
                }
                let max_bytes = remote_download_limit(&asset);
                ensure!(
                    asset.size <= max_bytes,
                    "E_LIMIT: Remote media exceeds download limit"
                );
                let _slot = self.download_slot()?;
                let library = self.core.library(&asset.library_id)?;
                let source = library
                    .storage_id
                    .as_deref()
                    .context("E_NOT_FOUND: Remote library has no storage source")?;
                let download_bound = if asset.size == 0 {
                    max_bytes
                } else {
                    asset.size
                };
                let reader = self
                    .storage
                    .lock()
                    .map_err(|_| anyhow!("Storage state unavailable"))?
                    .open_reader(source, key)?;
                let reader = BoundedImageReader {
                    inner: reader,
                    remaining: download_bound,
                };
                integrity.export_reader(reader, Path::new(destination))
            }
            "asset.rate" | "asset.flag" | "asset.label" | "asset.crop" | "asset.reset_crop" => {
                self.core.dispatch(command, params.clone())?;
                self.enqueue_remote_xmp_if_enabled(std::slice::from_ref(&id.to_owned()), false);
                self.asset_value(&self.core.asset(id)?)
            }
            _ => self.core.dispatch(command, params),
        }
    }

    fn protected_cache_roots(&self) -> Result<Vec<PathBuf>> {
        let mut roots = vec![
            self.data_dir.join("catalog"),
            self.data_dir.join("storage"),
            self.data_dir.join("ingest"),
        ];
        for library in self.core.libraries()? {
            if library
                .storage_id
                .as_deref()
                .map(|id| self.source(id).map(|s| s.kind == "local"))
                .transpose()?
                .unwrap_or(true)
            {
                roots.push(PathBuf::from(library.root));
            }
        }
        for source in self
            .storage
            .lock()
            .map_err(|_| anyhow!("Storage state unavailable"))?
            .list()
        {
            if source.kind == "local" {
                roots.push(PathBuf::from(source.endpoint));
            }
        }
        Ok(roots)
    }

    pub(super) fn cache_dispatch(&self, command: &str, params: Value) -> Result<Value> {
        match command {
            "cache.stats" => self.cache.state(),
            "cache.policy.set" => self.cache.set_policy(params),
            "cache.prune" => self.cache.prune(
                params.clone(),
                params
                    .get("dry_run")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            ),
            "cache.location.check" => self.cache.location_check(
                Path::new(string(&params, "path")?),
                &self.protected_cache_roots()?,
            ),
            "cache.migration.plan" => self.cache.migration_plan(
                Path::new(string(&params, "path")?),
                params.get("mode").and_then(Value::as_str).unwrap_or("all"),
                params
                    .get("allow_overage")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                &self.protected_cache_roots()?,
            ),
            "cache.migration.start" => self.cache.migration_start(
                string(&params, "plan_id")?,
                params
                    .get("allow_overage")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            ),
            "cache.migration.get" => self.cache.migration_get(string(&params, "id")?),
            "cache.migration.cancel" => self.cache.migration_cancel(string(&params, "id")?),
            _ => Err(anyhow!("Unknown command: {command}")),
        }
    }

    /// Streams a bounded byte slice of a video original for `neb://localhost/media/<id>/<rev>`.
    /// Never reads an entire large video into memory and never acquires global catalog write locks.
    pub fn read_media(
        &self,
        id: &str,
        range: Option<ByteRangeSpec>,
        head_only: bool,
    ) -> std::result::Result<MediaChunk, CommandError> {
        let asset = self.core.asset(id).map_err(CommandError::from)?;
        if asset.kind != "video" {
            return Err(CommandError {
                code: "E_UNSUPPORTED_CODEC",
                message: "E_UNSUPPORTED_CODEC: Media stream is only available for video assets"
                    .into(),
            });
        }
        let content_type = neb_core::video::mime_type(&asset.extension);

        let local_lease = if asset.source_key.is_some() {
            self.current_original(&asset).map_err(CommandError::from)?
        } else {
            None
        };
        if asset.source_key.is_none() || local_lease.is_some() {
            let path = if let Some(ref lease) = local_lease {
                lease.path().to_path_buf()
            } else {
                self.core
                    .resolve_local_asset_path(&asset)
                    .map_err(CommandError::from)?
            };
            let mut file = File::open(&path).map_err(|err| {
                if err.kind() == std::io::ErrorKind::NotFound {
                    CommandError {
                        code: "E_OFFLINE",
                        message: "E_OFFLINE: Original video file is unavailable".into(),
                    }
                } else {
                    CommandError::from(anyhow::Error::from(err))
                }
            })?;
            let total_len = file
                .metadata()
                .map_err(|e| CommandError::from(anyhow::Error::from(e)))?
                .len();
            if total_len == 0 {
                if range.is_some() {
                    return Err(CommandError {
                        code: "E_RANGE_UNSATISFIABLE",
                        message: "0".into(),
                    });
                }
                return Ok(MediaChunk {
                    bytes: Vec::new(),
                    start: 0,
                    end: 0,
                    total_len: 0,
                    content_type,
                    partial: false,
                });
            }
            let (start, end, partial) = resolve_local_range(range, total_len, head_only)?;
            if head_only {
                return Ok(MediaChunk {
                    bytes: Vec::new(),
                    start,
                    end,
                    total_len,
                    content_type,
                    partial,
                });
            }
            let slice_len = (end - start + 1) as usize;
            file.seek(SeekFrom::Start(start))
                .map_err(|e| CommandError::from(anyhow::Error::from(e)))?;
            let mut bytes = Vec::with_capacity(slice_len);
            file.take(slice_len as u64)
                .read_to_end(&mut bytes)
                .map_err(|e| CommandError::from(anyhow::Error::from(e)))?;
            let actual_end = if bytes.is_empty() {
                start
            } else {
                start + bytes.len() as u64 - 1
            };
            return Ok(MediaChunk {
                bytes,
                start,
                end: actual_end,
                total_len,
                content_type,
                partial,
            });
        }

        let key = asset.source_key.as_deref().ok_or_else(|| CommandError {
            code: "E_INVALID",
            message: "E_INVALID: Missing remote source key".into(),
        })?;
        let library = self
            .core
            .library(&asset.library_id)
            .map_err(CommandError::from)?;
        let source = library.storage_id.as_deref().ok_or_else(|| CommandError {
            code: "E_NOT_FOUND",
            message: "E_NOT_FOUND: Remote library has no storage source".into(),
        })?;

        if head_only && asset.size > 0 {
            let (start, end, partial) = resolve_local_range(range, asset.size, true)?;
            return Ok(MediaChunk {
                bytes: Vec::new(),
                start,
                end,
                total_len: asset.size,
                content_type,
                partial,
            });
        }

        let fetch_slice = self
            .storage
            .lock()
            .map_err(|_| CommandError {
                code: "E_WORKER",
                message: "Storage state unavailable".into(),
            })?
            .prepare_media_slice(source, key)
            .map_err(CommandError::from)?;

        let (start, req_end) = match range {
            Some(ByteRangeSpec::Suffix(suffix_len)) => {
                if suffix_len == 0 {
                    return Err(CommandError {
                        code: "E_RANGE_UNSATISFIABLE",
                        message: asset.size.to_string(),
                    });
                }
                if asset.size > 0 {
                    let take = suffix_len.min(MAX_MEDIA_SLICE_BYTES).min(asset.size);
                    (asset.size - take, asset.size - 1)
                } else {
                    (0, DEFAULT_MEDIA_SLICE_BYTES - 1)
                }
            }
            Some(ByteRangeSpec::FromTo(s, opt_e)) => {
                if asset.size > 0 && s >= asset.size {
                    return Err(CommandError {
                        code: "E_RANGE_UNSATISFIABLE",
                        message: asset.size.to_string(),
                    });
                }
                let cap = if opt_e.is_some() {
                    MAX_MEDIA_SLICE_BYTES - 1
                } else {
                    DEFAULT_MEDIA_SLICE_BYTES - 1
                };
                let mut e = opt_e
                    .map(|req| req.min(s.saturating_add(cap)))
                    .unwrap_or_else(|| s.saturating_add(cap));
                if asset.size > 0 {
                    e = e.min(asset.size - 1);
                }
                if e < s {
                    return Err(CommandError {
                        code: "E_RANGE_UNSATISFIABLE",
                        message: asset.size.to_string(),
                    });
                }
                (s, if head_only { s } else { e })
            }
            None => {
                let mut e = DEFAULT_MEDIA_SLICE_BYTES - 1;
                if asset.size > 0 {
                    e = e.min(asset.size - 1);
                }
                (0, if head_only { 0 } else { e })
            }
        };

        let slice = fetch_slice(start, req_end).map_err(|err| {
            let msg = format!("{err:#}");
            if let Some(total) = msg.strip_prefix("E_RANGE_UNSATISFIABLE:") {
                CommandError {
                    code: "E_RANGE_UNSATISFIABLE",
                    message: total.trim().to_owned(),
                }
            } else {
                CommandError::from(err)
            }
        })?;

        Ok(MediaChunk {
            bytes: if head_only { Vec::new() } else { slice.bytes },
            start: slice.start,
            end: if head_only && range.is_none() && slice.total_len > 0 {
                slice.total_len - 1
            } else {
                slice.end
            },
            total_len: slice.total_len,
            content_type,
            partial: if head_only && range.is_none() {
                false
            } else {
                slice.partial || range.is_some()
            },
        })
    }

    /// Opens an unbuffered byte-range stream for the loopback HTTP media server so
    /// native `AVPlayer` / `WebView2` media decoders can seek `moov` atoms and stream
    /// multi-gigabyte videos in `64 KiB` socket chunks without `WKURLSchemeHandler` buffering.
    pub fn open_media_stream(
        &self,
        id: &str,
        range: Option<ByteRangeSpec>,
        head_only: bool,
    ) -> std::result::Result<MediaStream, CommandError> {
        let asset = self.core.asset(id).map_err(CommandError::from)?;
        if asset.kind != "video" {
            return Err(CommandError {
                code: "E_UNSUPPORTED_CODEC",
                message: "E_UNSUPPORTED_CODEC: Media stream is only available for video assets"
                    .into(),
            });
        }
        let content_type = neb_core::video::mime_type(&asset.extension);

        let local_lease = if asset.source_key.is_some() {
            self.current_original(&asset).map_err(CommandError::from)?
        } else {
            None
        };
        if asset.source_key.is_none() || local_lease.is_some() {
            let path = if let Some(ref lease) = local_lease {
                lease.path().to_path_buf()
            } else {
                self.core
                    .resolve_local_asset_path(&asset)
                    .map_err(CommandError::from)?
            };
            let mut file = File::open(&path).map_err(|err| {
                if err.kind() == std::io::ErrorKind::NotFound {
                    CommandError {
                        code: "E_OFFLINE",
                        message: "E_OFFLINE: Original video file is unavailable".into(),
                    }
                } else {
                    CommandError::from(anyhow::Error::from(err))
                }
            })?;
            let total_len = file
                .metadata()
                .map_err(|e| CommandError::from(anyhow::Error::from(e)))?
                .len();
            if total_len == 0 {
                if range.is_some() {
                    return Err(CommandError {
                        code: "E_RANGE_UNSATISFIABLE",
                        message: "0".into(),
                    });
                }
                return Ok(MediaStream {
                    reader: if head_only {
                        None
                    } else {
                        Some(Box::new(std::io::empty()))
                    },
                    start: 0,
                    end: 0,
                    total_len: 0,
                    content_type,
                    partial: false,
                });
            }
            let (start, end, partial) = resolve_stream_range(range, total_len)?;
            if head_only {
                return Ok(MediaStream {
                    reader: None,
                    start,
                    end,
                    total_len,
                    content_type,
                    partial,
                });
            }
            file.seek(SeekFrom::Start(start))
                .map_err(|e| CommandError::from(anyhow::Error::from(e)))?;
            let take_len = end - start + 1;
            return Ok(MediaStream {
                reader: Some(Box::new(LeasedReader {
                    inner: file.take(take_len),
                    _lease: local_lease,
                })),
                start,
                end,
                total_len,
                content_type,
                partial,
            });
        }

        let key = asset.source_key.as_deref().ok_or_else(|| CommandError {
            code: "E_INVALID",
            message: "E_INVALID: Missing remote source key".into(),
        })?;
        let library = self
            .core
            .library(&asset.library_id)
            .map_err(CommandError::from)?;
        let source = library.storage_id.as_deref().ok_or_else(|| CommandError {
            code: "E_NOT_FOUND",
            message: "E_NOT_FOUND: Remote library has no storage source".into(),
        })?;

        if head_only && asset.size > 0 {
            let (start, end, partial) = resolve_stream_range(range, asset.size)?;
            return Ok(MediaStream {
                reader: None,
                start,
                end,
                total_len: asset.size,
                content_type,
                partial,
            });
        }

        let open_remote = self
            .storage
            .lock()
            .map_err(|_| CommandError {
                code: "E_WORKER",
                message: "Storage state unavailable".into(),
            })?
            .prepare_media_stream(source, key)
            .map_err(CommandError::from)?;

        let req = match range {
            None => neb_storage::MediaRangeRequest::Full,
            Some(ByteRangeSpec::FromTo(start, opt_end)) => {
                if asset.size > 0 && start >= asset.size {
                    return Err(CommandError {
                        code: "E_RANGE_UNSATISFIABLE",
                        message: asset.size.to_string(),
                    });
                }
                let clamped_end = match (opt_end, asset.size) {
                    (Some(e), sz) if sz > 0 => Some(e.min(sz - 1)),
                    (Some(e), _) => Some(e),
                    (None, sz) if sz > 0 => Some(sz - 1),
                    (None, _) => None,
                };
                if let Some(e) = clamped_end {
                    if e < start {
                        return Err(CommandError {
                            code: "E_RANGE_UNSATISFIABLE",
                            message: asset.size.to_string(),
                        });
                    }
                }
                neb_storage::MediaRangeRequest::FromTo(start, clamped_end)
            }
            Some(ByteRangeSpec::Suffix(suffix_len)) => {
                if suffix_len == 0 {
                    return Err(CommandError {
                        code: "E_RANGE_UNSATISFIABLE",
                        message: asset.size.to_string(),
                    });
                }
                neb_storage::MediaRangeRequest::Suffix(suffix_len)
            }
        };

        let upstream = open_remote(req).map_err(|err| {
            let msg = format!("{err:#}");
            if let Some(total) = msg.strip_prefix("E_RANGE_UNSATISFIABLE:") {
                CommandError {
                    code: "E_RANGE_UNSATISFIABLE",
                    message: total.trim().to_owned(),
                }
            } else {
                CommandError::from(err)
            }
        })?;

        Ok(MediaStream {
            reader: if head_only {
                None
            } else {
                Some(upstream.reader)
            },
            start: upstream.start,
            end: upstream.end,
            total_len: upstream.total_len,
            content_type,
            partial: upstream.partial,
        })
    }
}

fn resolve_stream_range(
    range: Option<ByteRangeSpec>,
    total_len: u64,
) -> std::result::Result<(u64, u64, bool), CommandError> {
    match range {
        Some(ByteRangeSpec::Suffix(suffix_len)) => {
            if suffix_len == 0 || total_len == 0 {
                return Err(CommandError {
                    code: "E_RANGE_UNSATISFIABLE",
                    message: total_len.to_string(),
                });
            }
            let take = suffix_len.min(total_len);
            Ok((total_len - take, total_len - 1, true))
        }
        Some(ByteRangeSpec::FromTo(start, opt_end)) => {
            if start >= total_len {
                return Err(CommandError {
                    code: "E_RANGE_UNSATISFIABLE",
                    message: total_len.to_string(),
                });
            }
            let end = opt_end
                .map(|req| req.min(total_len - 1))
                .unwrap_or(total_len - 1);
            if end < start {
                return Err(CommandError {
                    code: "E_RANGE_UNSATISFIABLE",
                    message: total_len.to_string(),
                });
            }
            Ok((start, end, true))
        }
        None => Ok((0, total_len - 1, false)),
    }
}

fn resolve_local_range(
    range: Option<ByteRangeSpec>,
    total_len: u64,
    head_only: bool,
) -> std::result::Result<(u64, u64, bool), CommandError> {
    match range {
        Some(ByteRangeSpec::Suffix(suffix_len)) => {
            if suffix_len == 0 || total_len == 0 {
                return Err(CommandError {
                    code: "E_RANGE_UNSATISFIABLE",
                    message: total_len.to_string(),
                });
            }
            let take = suffix_len.min(MAX_MEDIA_SLICE_BYTES).min(total_len);
            Ok((total_len - take, total_len - 1, true))
        }
        Some(ByteRangeSpec::FromTo(start, opt_end)) => {
            if start >= total_len {
                return Err(CommandError {
                    code: "E_RANGE_UNSATISFIABLE",
                    message: total_len.to_string(),
                });
            }
            let cap = if opt_end.is_some() {
                MAX_MEDIA_SLICE_BYTES - 1
            } else {
                DEFAULT_MEDIA_SLICE_BYTES - 1
            };
            let max_end = start.saturating_add(cap).min(total_len - 1);
            let end = opt_end.map(|req| req.min(max_end)).unwrap_or(max_end);
            if end < start {
                return Err(CommandError {
                    code: "E_RANGE_UNSATISFIABLE",
                    message: total_len.to_string(),
                });
            }
            Ok((start, end, true))
        }
        None => {
            if head_only || total_len <= MAX_FULL_MEDIA_BODY_BYTES {
                Ok((0, total_len - 1, false))
            } else {
                Ok((0, (DEFAULT_MEDIA_SLICE_BYTES - 1).min(total_len - 1), true))
            }
        }
    }
}

fn same_preview_edit(requested: &Asset, current: &Asset, uncropped: bool) -> bool {
    uncropped || (requested.crop == current.crop && requested.edit == current.edit)
}

fn preview_pipeline_suffix(kind: &str) -> &'static str {
    match kind {
        "video" => ":vid2",
        "raw" => neb_core::RAW_RENDER_REVISION,
        _ => "",
    }
}

/// `tier` wins; legacy `max_size` maps to the smallest covering tier.
fn preview_request_with_mode(params: &Value) -> Result<(PreviewTier, bool, bool)> {
    let tier = match (params.get("tier"), params.get("max_size")) {
        (Some(tier), _) => tier
            .as_str()
            .and_then(PreviewTier::parse)
            .context("E_INVALID: Unknown preview tier")?,
        (None, Some(max_size)) => {
            let max_size = max_size
                .as_u64()
                .context("E_INVALID: max_size must be an integer")?;
            ensure!(
                (32..=4096).contains(&max_size),
                "E_INVALID: Preview max_size must be between 32 and 4096"
            );
            PreviewTier::for_max_size(max_size as u32)
        }
        (None, None) => PreviewTier::P2560,
    };
    let uncropped = params
        .get("uncropped")
        .map(|v| v.as_bool().context("E_INVALID: uncropped must be boolean"))
        .transpose()?
        .unwrap_or(false);
    let prefer_raw = params
        .get("prefer_raw")
        .map(|v| v.as_bool().context("E_INVALID: prefer_raw must be boolean"))
        .transpose()?
        .unwrap_or(false);
    Ok((tier, uncropped, prefer_raw))
}

#[cfg(test)]
mod sensor_cache_tests {
    use super::{
        preview_pipeline_suffix, PreviewImage, PreviewTier, Service, EDIT_RENDER_REVISION,
    };
    use neb_core::{Crop, EditRecipe};
    use std::sync::Arc;

    #[test]
    fn stale_edited_keys_expire_but_an_offline_camera_base_can_be_rebaked() {
        let data = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let service = Service::open(data.path()).unwrap();
        let library = service.core.add_library("synthetic", root.path()).unwrap();
        service
            .core
            .bind_storage(&library.id, "offline", "album")
            .unwrap();
        let mut asset = service
            .core
            .register_remote_asset(&library.id, "album/camera.nef", "cached.nef", 1024)
            .unwrap();
        let crop = Crop {
            x: 0.25,
            y: 0.0,
            width: 0.5,
            height: 1.0,
        };
        let mut recipe = EditRecipe::from_crop(crop);
        recipe.tone.exposure = 1.0;
        asset.crop = Some(crop);
        asset.edit = Some(recipe);
        let tier = PreviewTier::P2560;
        let base_key = service
            .preview_key_with_mode(&asset, tier, true, false)
            .unwrap();
        let edit_key = service
            .preview_key_with_mode(&asset, tier, false, false)
            .unwrap();
        let raw_key = service
            .preview_key_with_mode(&asset, tier, false, true)
            .unwrap();
        assert_eq!(raw_key, format!("{edit_key}:raw"));
        assert!(!base_key.contains(EDIT_RENDER_REVISION));
        assert!(edit_key.contains(EDIT_RENDER_REVISION));
        assert!(edit_key.ends_with(neb_core::RAW_RENDER_REVISION));
        let local_base = Service::format_local_preview_key(&asset, "id:1:1024:null", tier, false);
        let local_edit =
            Service::format_local_preview_key(&asset, "id:1:1024:null:e=hash", tier, false);
        assert!(!local_base.contains(EDIT_RENDER_REVISION));
        assert!(local_edit.contains(EDIT_RENDER_REVISION));

        let rgb = image::RgbImage::from_pixel(32, 24, image::Rgb([40, 80, 100]));
        let camera = Arc::new(PreviewImage {
            jpeg: neb_core::encode_srgb_jpeg(&rgb, 88).unwrap(),
            width: 32,
            height: 24,
            source: "remote_embedded_jpeg".into(),
            coordinate_mapping: None,
            extras: Default::default(),
        });
        let legacy = base_key
            .strip_suffix(neb_core::RAW_RENDER_REVISION)
            .unwrap();
        service.previews.put(legacy.to_owned(), Arc::clone(&camera));
        service.previews.put(
            edit_key.replace(EDIT_RENDER_REVISION, ""),
            Arc::clone(&camera),
        );
        assert!(service.stored_preview(&edit_key, false).unwrap().is_none());
        let result = service
            .render_preview_with_mode(&asset, tier, false, false)
            .unwrap();
        assert_eq!((result.width, result.height), (16, 24));
        assert_eq!(
            result.coordinate_mapping.as_ref().unwrap()["crop"],
            serde_json::json!(crop)
        );
        assert_ne!(result.jpeg, camera.jpeg);
        assert!(service.stored_preview(&raw_key, false).unwrap().is_none());
    }

    #[test]
    fn legacy_camera_previews_remain_usable_but_sensor_bases_and_edits_expire() {
        let data = tempfile::tempdir().unwrap();
        let service = Service::open(data.path()).unwrap();
        let revision = preview_pipeline_suffix("raw");
        assert!(!revision.is_empty());
        assert_eq!(preview_pipeline_suffix("image"), "");
        assert_eq!(preview_pipeline_suffix("video"), ":vid2");
        for (id, source, suffix, reusable) in [
            ("a", "remote_embedded_jpeg", "", true),
            ("b", "embedded_jpeg", "", true),
            ("c", "raw_demosaic", "", false),
            ("d", "embedded_jpeg", ":e=old-edit", false),
        ] {
            let key = format!("preview-v3:{id}:stamp:256:null:t512{suffix}");
            service.previews.put(
                key.clone(),
                Arc::new(PreviewImage {
                    jpeg: vec![1, 2],
                    width: 1,
                    height: 1,
                    source: source.to_string(),
                    coordinate_mapping: None,
                    extras: Default::default(),
                }),
            );
            assert_eq!(
                service
                    .stored_preview(&format!("{key}{revision}"), false)
                    .unwrap()
                    .is_some(),
                reusable
            );
            assert!(service
                .stored_preview(&format!("{key}{revision}:raw"), true)
                .unwrap()
                .is_none());
        }
    }
}

#[cfg(test)]
mod pinned_capture_tests {
    use super::snapshot_capture_fields;
    use serde_json::json;

    #[test]
    fn snapshot_capture_fields_keep_checked_state_and_upgrade_only_known_legacy_dates() {
        assert_eq!(
            snapshot_capture_fields(
                &json!({"captured_at":"2026-10-17T00:12:34.000000000","capture_status":"available","metadata":{"Captured":"2026:10:17 00:12:34"}})
            ),
            ("2026-10-17T00:12:34.000000000".into(), "available")
        );
        assert_eq!(
            snapshot_capture_fields(
                &json!({"captured_at":"","capture_status":"missing","metadata":{}})
            ),
            (String::new(), "missing")
        );
        assert_eq!(
            snapshot_capture_fields(&json!({"metadata":{"Captured":"2026-10-17 00:12:34"}})),
            ("2026-10-17T00:12:34.000000000".into(), "available")
        );
        for metadata in [
            json!({}),
            json!({"Captured":"invalid"}),
            json!({"EXIF DateTime":"2026:10:17 00:12:34"}),
        ] {
            assert_eq!(
                snapshot_capture_fields(&json!({"metadata":metadata})),
                (String::new(), "pending")
            );
        }
    }
}

#[cfg(test)]
mod pending_write_tests {
    use super::*;

    #[test]
    fn pending_write_is_released_when_the_writer_panics() {
        let pending = Arc::new(AtomicUsize::new(1));
        let guard = PendingWrite(Arc::clone(&pending));
        let result = std::thread::spawn(move || {
            let _pending = guard;
            panic!("preview write failed");
        })
        .join();
        assert!(result.is_err());
        assert_eq!(pending.load(Ordering::Acquire), 0);
    }

    #[test]
    fn quiesce_times_out_while_a_preview_write_is_held() {
        let data = tempfile::tempdir().unwrap();
        let service = Service::open(data.path()).unwrap();
        service.preview_writes.fetch_add(1, Ordering::AcqRel);
        let held = PendingWrite(Arc::clone(&service.preview_writes));
        let report = service
            .quiesce(std::time::Duration::from_millis(120))
            .unwrap();
        assert!(report.timed_out);
        assert_eq!(report.pending_writes, 1);
        drop(held);
        let report = service
            .quiesce(std::time::Duration::from_millis(120))
            .unwrap();
        assert!(!report.timed_out);
        assert_eq!(report.pending_writes, 0);
    }
}

#[cfg(test)]
mod scheduler_tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn viewer_has_interactive_burst_slot_and_thumbnails_wake_lifo() {
        let scheduler = Arc::new(DownloadScheduler::default());
        let g1 = scheduler.acquire(DownloadPriority::Thumbnail).unwrap();
        let g2 = scheduler.acquire(DownloadPriority::Thumbnail).unwrap();
        let g3 = scheduler.acquire(DownloadPriority::Thumbnail).unwrap();
        let g4 = scheduler.acquire(DownloadPriority::Thumbnail).unwrap();
        // Even with 4 thumbnails active, 1 interactive Viewer slot succeeds immediately!
        let gv1 = scheduler.acquire(DownloadPriority::Viewer).unwrap();

        let order = Arc::new(Mutex::new(Vec::<&'static str>::new()));
        let spawn_waiter = |prio: DownloadPriority, label: &'static str, expected_q: usize| {
            let sched = Arc::clone(&scheduler);
            let ord = Arc::clone(&order);
            let handle = std::thread::spawn(move || {
                let _slot = sched.acquire(prio).unwrap();
                ord.lock().unwrap().push(label);
                std::thread::sleep(Duration::from_millis(15));
            });
            let deadline = std::time::Instant::now() + Duration::from_secs(2);
            loop {
                let st = scheduler.state.lock().unwrap();
                let q_len = match prio {
                    DownloadPriority::Viewer => st.viewer_queue.len(),
                    DownloadPriority::Standard => st.standard_queue.len(),
                    DownloadPriority::Thumbnail => st.thumbnail_queue.len(),
                };
                drop(st);
                if q_len >= expected_q {
                    break;
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "waiter {label} did not queue"
                );
                std::thread::sleep(Duration::from_millis(1));
            }
            handle
        };

        let t1 = spawn_waiter(DownloadPriority::Thumbnail, "T1", 1);
        let t2 = spawn_waiter(DownloadPriority::Thumbnail, "T2", 2);
        let t3 = spawn_waiter(DownloadPriority::Thumbnail, "T3", 3);
        let s1 = spawn_waiter(DownloadPriority::Standard, "S1", 1);
        let v2 = spawn_waiter(DownloadPriority::Viewer, "V2", 1);

        // Release 1 slot at a time so wake order is strictly serialized:
        // First drop gv1 -> active_total becomes 4, active_viewer becomes 0 -> V2 wakes immediately!
        drop(gv1);
        v2.join().unwrap();

        // Now active_total is 4 (g1..g4). Drop g4 -> active_total becomes 3 -> S1 wakes before thumbnails!
        drop(g4);
        s1.join().unwrap();

        // Now drop g3 -> T3 (most recent LIFO thumbnail) wakes before T2 and T1!
        drop(g3);
        t3.join().unwrap();
        t2.join().unwrap();
        t1.join().unwrap();
        drop((g1, g2));

        assert_eq!(*order.lock().unwrap(), vec!["V2", "S1", "T3", "T2", "T1"]);
    }
}
