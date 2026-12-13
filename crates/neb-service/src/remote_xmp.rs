//! Remote `.xmp` sidecar read/write sync over WebDAV and S3.
//!
//! Original media files remain strictly read-only. Sidecars live beside each
//! remote asset (`<stem>.xmp` or an existing companion `.xmp`) and preserve
//! third-party Camera Raw (`crs:*`) and Dublin Core tags on every update.
use super::import_sidecar::SidecarIndex;
use super::*;
use neb_core::{xmp, Asset};
use neb_storage::{RemoteWriter, StorageBrowser};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{Arc, Condvar, Mutex},
    thread::JoinHandle,
    time::{Duration, Instant},
};

/// Capture the caller's view before queuing or draining background work. A
/// reconnect can reuse a storage id, but must never inherit outstanding writes.
#[derive(Clone, PartialEq, Eq, Hash)]
struct Connection {
    id: String,
    revision: String,
}

impl Connection {
    fn capture<T>(
        &self,
        storage: &Mutex<StorageRegistry>,
        snapshot: impl FnOnce(&StorageRegistry) -> Result<T>,
    ) -> Result<T> {
        storage
            .lock()
            .map_err(|_| anyhow!("Storage state unavailable"))?
            .capture(&self.id, Some(&self.revision), snapshot)
    }
}

#[derive(PartialEq, Eq, Hash)]
struct Binding {
    library_id: String,
    prefix: String,
    paired: bool,
    connection: Connection,
}

impl Binding {
    fn check_library(&self, core: &Core) -> Result<()> {
        let library = core.library(&self.library_id)?;
        ensure!(
            library.storage_id.as_deref() == Some(self.connection.id.as_str())
                && library.source_prefix == self.prefix,
            "E_CONFLICT: 图片库已重新绑定，请重新同步 XMP。"
        );
        Ok(())
    }

    fn check_target(&self, core: &Core, asset: &Asset) -> Result<()> {
        self.check_library(core)?;
        let key = asset
            .source_key
            .as_deref()
            .context("Missing remote source")?;
        let prefix = self.prefix.trim_matches('/');
        ensure!(
            asset.library_id == self.library_id
                && (prefix.is_empty()
                    || key
                        .trim_start_matches('/')
                        .strip_prefix(prefix)
                        .is_some_and(|tail| tail.starts_with('/')))
                && core.remote_id_for_key(&self.library_id, key)?.as_deref()
                    == Some(asset.id.as_str()),
            "E_CONFLICT: 远端照片位置已变更，请重新同步 XMP。"
        );
        Ok(())
    }

    fn verify(&self, core: &Core, storage: &Mutex<StorageRegistry>, asset: &Asset) -> Result<()> {
        self.check_target(core, asset)?;
        self.connection.capture(storage, |_| Ok(()))
    }
}

#[derive(PartialEq, Eq, Hash)]
struct QueuedAsset {
    id: String,
    source_key: String,
    binding: Arc<Binding>,
}

#[derive(Default)]
struct QueueState {
    queue: VecDeque<Arc<QueuedAsset>>,
    pending_keywords: HashMap<Arc<QueuedAsset>, bool>,
    in_flight: usize,
    stop: bool,
}

/// Background queue that flushes automatic `.xmp` updates for remote assets
/// without blocking interactive rating, flagging, cropping, or keywording.
pub(crate) struct RemoteXmpSyncer {
    state: Arc<Mutex<QueueState>>,
    notify: Arc<Condvar>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl RemoteXmpSyncer {
    pub(crate) fn new() -> Self {
        Self {
            state: Arc::new(Mutex::new(QueueState::default())),
            notify: Arc::new(Condvar::new()),
            worker: Mutex::new(None),
        }
    }

    fn ensure_worker(&self, core: &Arc<Core>, storage: &Arc<Mutex<StorageRegistry>>) {
        let Ok(mut slot) = self.worker.lock() else {
            return;
        };
        if slot.is_some() {
            return;
        }
        let core = Arc::clone(core);
        let storage = Arc::clone(storage);
        let state = Arc::clone(&self.state);
        let notify = Arc::clone(&self.notify);
        if let Ok(handle) = std::thread::Builder::new()
            .name("neb-remote-xmp".into())
            .spawn(move || worker_loop(core, storage, state, notify))
        {
            *slot = Some(handle);
        }
    }

    fn enqueue(
        &self,
        core: &Arc<Core>,
        storage: &Arc<Mutex<StorageRegistry>>,
        items: Vec<(Arc<QueuedAsset>, bool)>,
    ) {
        if items.is_empty() {
            return;
        }
        self.ensure_worker(core, storage);
        let Ok(mut guard) = self.state.lock() else {
            return;
        };
        if guard.stop {
            return;
        }
        for (id, force_keywords) in items {
            let already_queued = guard.pending_keywords.contains_key(&id);
            let entry = guard.pending_keywords.entry(id.clone()).or_insert(false);
            *entry |= force_keywords;
            if !already_queued {
                guard.queue.push_back(id);
            }
        }
        self.notify.notify_all();
    }

    pub(crate) fn pending_count(&self) -> usize {
        self.state
            .lock()
            .map(|guard| guard.queue.len() + guard.in_flight)
            .unwrap_or(0)
    }

    pub(crate) fn flush(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let Ok(mut guard) = self.state.lock() else {
            return false;
        };
        while guard.queue.len() + guard.in_flight > 0 {
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            let Ok((next, _)) = self.notify.wait_timeout(guard, deadline - now) else {
                return false;
            };
            guard = next;
        }
        true
    }

    pub(crate) fn shutdown(&self) {
        if let Ok(mut guard) = self.state.lock() {
            guard.stop = true;
            self.notify.notify_all();
        }
        if let Ok(mut slot) = self.worker.lock() {
            if let Some(handle) = slot.take() {
                let _ = handle.join();
            }
        }
    }
}

impl Drop for RemoteXmpSyncer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn worker_loop(
    core: Arc<Core>,
    storage: Arc<Mutex<StorageRegistry>>,
    state: Arc<Mutex<QueueState>>,
    notify: Arc<Condvar>,
) {
    let mut writers = XmpWriters::new();
    let mut dir_indexes = DirectoryIndexes::new();
    loop {
        let next_item = {
            let Ok(mut guard) = state.lock() else {
                return;
            };
            while guard.queue.is_empty() && !guard.stop {
                writers.clear();
                dir_indexes.clear();
                guard = match notify.wait(guard) {
                    Ok(g) => g,
                    Err(_) => return,
                };
            }
            if guard.stop && guard.queue.is_empty() {
                return;
            }
            let id = guard.queue.pop_front().expect("checked non-empty");
            let force_keywords = guard.pending_keywords.remove(&id).unwrap_or(false);
            guard.in_flight += 1;
            (id, force_keywords)
        };

        let (target, force_keywords) = next_item;
        // Automatic sync is best effort. Preserve local marks on disconnection
        // or a stale target and never migrate queued edits to a new connection.
        let _ = (|| -> Result<()> {
            let asset = core.asset(&target.id)?;
            if !core.remote_xmp_auto_write()?
                || asset.source_key.as_deref() != Some(target.source_key.as_str())
            {
                return Ok(());
            }
            let binding = &target.binding;
            binding.check_target(&core, &asset)?;
            let (writer, browser) = xmp_writer(&mut writers, &storage, &binding.connection)?;
            let verify = || {
                ensure!(
                    core.remote_xmp_auto_write()?,
                    "Remote XMP auto-write disabled"
                );
                binding.verify(&core, &storage, &asset)
            };
            let index = directory_index(
                &mut dir_indexes,
                browser,
                &binding.connection,
                &target.source_key,
                &verify,
            )?;
            sync_remote_asset_xmp(writer, &asset, force_keywords, index, None, verify)?;
            Ok(())
        })();

        if let Ok(mut guard) = state.lock() {
            guard.in_flight = guard.in_flight.saturating_sub(1);
            if guard.queue.is_empty() && guard.in_flight == 0 {
                notify.notify_all();
            }
        }
    }
}

fn parent_dir_of_key(key: &str) -> &str {
    key.rsplit_once('/').map(|(dir, _)| dir).unwrap_or("")
}

type Snapshots<T> = HashMap<Connection, Result<T, String>>;
type XmpWriters = Snapshots<(RemoteWriter, StorageBrowser)>;
type DirectoryIndexes = HashMap<(Connection, String), Result<SidecarIndex, String>>;

/// Revalidate even a cached handle. No registry lock escapes into network I/O.
fn snapshot<'a, T>(
    cache: &'a mut Snapshots<T>,
    storage: &Mutex<StorageRegistry>,
    connection: &Connection,
    open: impl FnOnce(&StorageRegistry, &str) -> Result<T>,
) -> Result<&'a T> {
    connection.capture(storage, |registry| {
        cache
            .entry(connection.clone())
            .or_insert_with(|| open(registry, &connection.id).map_err(|e| format!("{e:#}")));
        Ok(())
    })?;
    cache
        .get(connection)
        .expect("captured above")
        .as_ref()
        .map_err(|message| anyhow!("{message}"))
}

fn xmp_writer<'a>(
    writers: &'a mut XmpWriters,
    storage: &Mutex<StorageRegistry>,
    connection: &Connection,
) -> Result<&'a (RemoteWriter, StorageBrowser)> {
    snapshot(writers, storage, connection, |registry, id| {
        Ok((registry.open_writer(id)?, registry.open_browser(id)?))
    })
}

/// Share one bounded, non-recursive listing per exact parent and connection.
/// Remember failed listings too, so a denied folder doesn't trigger one
/// network request per selected asset or fall back to a guessed write target.
fn directory_index<'a>(
    indexes: &'a mut DirectoryIndexes,
    browser: &StorageBrowser,
    connection: &Connection,
    source_key: &str,
    verify: &impl Fn() -> Result<()>,
) -> Result<&'a mut SidecarIndex> {
    let parent = parent_dir_of_key(source_key);
    indexes
        .entry((connection.clone(), parent.to_owned()))
        .or_insert_with(|| {
            index_remote_dir_sidecars(browser, parent, verify).map_err(|e| format!("{e:#}"))
        })
        .as_mut()
        .map_err(|message| anyhow!("{message}"))
}

fn index_remote_dir_sidecars(
    browser: &StorageBrowser,
    parent_dir: &str,
    verify: &impl Fn() -> Result<()>,
) -> Result<SidecarIndex> {
    let mut cursor: Option<String> = None;
    let mut seen_cursors = HashSet::new();
    let mut sidecars = SidecarIndex::default();
    for _ in 0..64 {
        if cursor.is_some() {
            verify()?;
        }
        let page = browser
            .browse(parent_dir, 1000, cursor.as_deref())
            .map_err(|_| {
                anyhow!("E_REMOTE: 无法核实照片所在目录的 XMP，请检查连接和目录列举权限后重试。")
            })?;
        for entry in page.entries {
            if entry.is_dir || parent_dir_of_key(&entry.key) != parent_dir {
                continue;
            }
            let is_xmp = Path::new(&entry.key)
                .extension()
                .and_then(|v| v.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("xmp"));
            if is_xmp {
                sidecars.insert(entry.key);
            }
        }
        match page.next_cursor {
            None => return Ok(sidecars),
            Some(next) => {
                ensure!(
                    seen_cursors.insert(next.clone()),
                    "E_REMOTE: 目录分页重复，未能核实全部 XMP。"
                );
                cursor = Some(next);
            }
        }
    }
    anyhow::bail!("E_LIMIT: 照片所在目录超过 64 页，未能核实全部 XMP。")
}

fn sync_remote_asset_xmp(
    writer: &RemoteWriter,
    asset: &Asset,
    force_keywords: bool,
    index: &mut SidecarIndex,
    seen: Option<&mut HashSet<(String, String)>>,
    verify: impl Fn() -> Result<()>,
) -> Result<Option<String>> {
    let Some(source_key) = asset.source_key.as_deref() else {
        return Ok(None);
    };
    let existing = index.resolve(source_key)?;
    let target_key = existing
        .map(str::to_owned)
        .or_else(|| xmp::default_sidecar_key_for_write(source_key))
        .context("E_INVALID: Remote key has no valid file stem")?;
    if let Some(seen) = seen {
        if !seen.insert((writer.location_id().to_owned(), target_key.clone())) {
            return Ok(None);
        }
    }
    let read_existing = || {
        verify()?;
        writer
            .read_sidecar(&target_key, xmp::MAX_XMP_BYTES)?
            .context("E_CONFLICT: 目录中的 XMP 已变动，请重新同步。")
    };
    let mut current_sidecar = existing.map(|_| read_existing()).transpose()?;
    let kw_arg = if force_keywords || !asset.keywords.is_empty() {
        Some(asset.keywords.as_slice())
    } else {
        None
    };

    for attempt in 0..2 {
        let existing_xml = match &current_sidecar {
            Some(sidecar) => {
                ensure!(
                    sidecar.bytes.len() as u64 <= xmp::MAX_XMP_BYTES,
                    "E_LIMIT: Existing XMP sidecar exceeds 2 MiB limit"
                );
                Some(
                    std::str::from_utf8(&sidecar.bytes)
                        .context("E_INVALID: Existing XMP sidecar is not valid UTF-8")?,
                )
            }
            None => None,
        };
        let effective_edit = asset.effective_edit();
        let Some(bytes) = xmp::prepare_sidecar_bytes_with_edit(
            existing_xml,
            asset.rating,
            &asset.flag,
            Some(&asset.color_label),
            asset.crop,
            effective_edit.as_ref(),
            kw_arg,
        )?
        else {
            return Ok(None);
        };
        let etag = current_sidecar.as_ref().and_then(|s| s.etag.as_deref());
        let create_only = current_sidecar.is_none();
        verify()?;
        match writer.write_sidecar(&target_key, &bytes, etag, create_only) {
            Ok(()) => {
                index.insert(target_key.clone());
                return Ok(Some(target_key));
            }
            // Only retry a known key with a fresh ETag. If creation collides
            // with an unlisted file, never turn that into an overwrite.
            Err(err)
                if !create_only && attempt == 0 && format!("{err:#}").contains("E_CONFLICT") =>
            {
                current_sidecar = Some(read_existing()?);
            }
            Err(err) => return Err(err),
        }
    }
    unreachable!("loop returns on second attempt")
}

impl Service {
    /// Pin the process-local revision before resolving even a large selection.
    /// Refreshing first could silently redirect an old command to a new account.
    fn xmp_revisions(&self) -> Result<HashMap<String, String>> {
        Ok(self
            .storage
            .lock()
            .map_err(|_| anyhow!("Storage state unavailable"))?
            .list()
            .into_iter()
            .map(|config| (config.id, config.revision))
            .collect())
    }

    fn xmp_bindings<'a>(
        &self,
        revisions: &HashMap<String, String>,
        library_ids: impl Iterator<Item = &'a str>,
    ) -> HashMap<String, Arc<Binding>> {
        let mut bindings = HashMap::new();
        for id in library_ids.collect::<HashSet<_>>() {
            let Ok(library) = self.core.library(id) else {
                continue;
            };
            let Some(storage_id) = library.storage_id else {
                continue;
            };
            let Some(revision) = revisions.get(&storage_id) else {
                continue;
            };
            bindings.insert(
                id.to_owned(),
                Arc::new(Binding {
                    library_id: library.id,
                    prefix: library.source_prefix,
                    paired: library.pair_raw_jpeg,
                    connection: Connection {
                        id: storage_id,
                        revision: revision.clone(),
                    },
                }),
            );
        }
        bindings
    }

    pub(crate) fn enqueue_remote_xmp_if_enabled(&self, ids: &[String], force_keywords: bool) {
        if ids.is_empty() || !self.core.remote_xmp_auto_write().unwrap_or(false) {
            return;
        }
        let Ok(revisions) = self.xmp_revisions() else {
            return;
        };
        let expanded = self
            .core
            .expand_pair_members(ids)
            .unwrap_or_else(|_| ids.to_vec());
        let targets: Vec<_> = expanded
            .into_iter()
            .filter_map(|id| {
                let asset = self.core.asset(&id).ok()?;
                Some((id, asset.library_id, asset.source_key?))
            })
            .collect();
        if targets.is_empty() {
            return;
        }
        let bindings =
            self.xmp_bindings(&revisions, targets.iter().map(|(_, lib, _)| lib.as_str()));
        let mut remote_items = Vec::new();
        let mut seen_pair_targets = HashSet::new();
        for (id, library_id, source_key) in targets {
            let Some(binding) = bindings.get(&library_id) else {
                continue;
            };
            if binding.paired {
                if let Some(default_key) = xmp::default_sidecar_key_for_write(&source_key) {
                    if !seen_pair_targets.insert((library_id, default_key)) {
                        continue;
                    }
                }
            }
            let target = QueuedAsset {
                id,
                source_key,
                binding: Arc::clone(binding),
            };
            remote_items.push((Arc::new(target), force_keywords));
        }
        if !remote_items.is_empty() {
            self.remote_xmp
                .enqueue(&self.core, &self.storage, remote_items);
        }
    }

    pub fn flush_remote_xmp(&self, timeout: Duration) -> bool {
        self.remote_xmp.flush(timeout)
    }

    pub(crate) fn write_xmp_sidecars(&self, params: Value) -> Result<Value> {
        #[derive(Deserialize)]
        struct TargetArgs {
            ids: Option<Vec<String>>,
            library_id: Option<String>,
        }
        let args: TargetArgs = serde_json::from_value(params)?;
        let revisions = self.xmp_revisions();
        let library_wide = args.library_id.is_some();
        let assets = self
            .core
            .resolve_xmp_assets(args.ids.as_deref(), args.library_id.as_deref())?;

        let mut local_ids = Vec::new();
        let mut remote_assets = Vec::new();
        for asset in assets {
            if asset.source_key.is_some() {
                remote_assets.push(asset);
            } else {
                local_ids.push(asset.id);
            }
        }
        if remote_assets.is_empty() {
            if local_ids.is_empty() {
                return Ok(json!({"written": 0, "skipped": 0, "errors": []}));
            }
            return self
                .core
                .dispatch("asset.xmp.write", json!({ "ids": local_ids }));
        }

        let bindings = self.xmp_bindings(
            &revisions?,
            remote_assets.iter().map(|asset| asset.library_id.as_str()),
        );
        // Drain pending auto-write items first so background writes never race manual sync.
        let _ = self.remote_xmp.flush(Duration::from_secs(10));

        if library_wide {
            // In remote RAW+JPEG paired libraries, per-file marks live on the rated variant
            // (typically the raster representative in the grid). Process marked / raster items
            // before unmarked RAW siblings so shared `<stem>.xmp` sidecars are never clobbered.
            let has_marks = |a: &Asset| {
                a.rating > 0
                    || a.flag != "none"
                    || a.color_label != "none"
                    || a.crop.is_some()
                    || !a.keywords.is_empty()
            };
            remote_assets.sort_by_key(|a| (!has_marks(a), a.kind == "raw"));
        }

        let mut written = 0usize;
        let mut skipped = 0usize;
        let mut failed: Vec<Value> = Vec::new();
        if !local_ids.is_empty() {
            let local_report = self
                .core
                .dispatch("asset.xmp.write", json!({ "ids": local_ids }))?;
            written += local_report["written"].as_u64().unwrap_or(0) as usize;
            skipped += local_report["skipped"].as_u64().unwrap_or(0) as usize;
            if let Some(errs) = local_report["errors"].as_array() {
                failed.extend(errs.iter().cloned());
            }
        }

        let mut writers = XmpWriters::new();
        let mut dir_indexes = DirectoryIndexes::new();
        let mut seen_sidecars = HashSet::new();

        for asset in remote_assets {
            let source_key = asset.source_key.as_deref().unwrap_or_default();
            let outcome = (|| -> Result<Option<String>> {
                let binding = bindings
                    .get(&asset.library_id)
                    .context("E_CONFLICT: 远端连接已变更，请重新同步 XMP。")?;
                binding.check_target(&self.core, &asset)?;
                let (writer, browser) =
                    xmp_writer(&mut writers, &self.storage, &binding.connection)?;
                let verify = || binding.verify(&self.core, &self.storage, &asset);
                let index = directory_index(
                    &mut dir_indexes,
                    browser,
                    &binding.connection,
                    source_key,
                    &verify,
                )?;
                sync_remote_asset_xmp(
                    writer,
                    &asset,
                    true,
                    index,
                    Some(&mut seen_sidecars),
                    verify,
                )
            })();
            match outcome {
                Ok(Some(_)) => written += 1,
                Ok(None) => skipped += 1,
                Err(error) => failed.push(json!({
                    "id": asset.id,
                    "path": source_key,
                    "message": format!("{error:#}"),
                })),
            }
        }

        Ok(json!({
            "written": written,
            "skipped": skipped,
            "errors": failed,
        }))
    }

    pub(crate) fn read_xmp_sidecars(&self, params: Value) -> Result<Value> {
        #[derive(Deserialize)]
        struct TargetArgs {
            ids: Option<Vec<String>>,
            library_id: Option<String>,
        }
        let args: TargetArgs = serde_json::from_value(params)?;
        let revisions = self.xmp_revisions();

        let assets = self
            .core
            .resolve_xmp_assets(args.ids.as_deref(), args.library_id.as_deref())?;

        let mut local_ids = Vec::new();
        let mut remote_assets = Vec::new();
        for asset in assets {
            if asset.source_key.is_some() {
                remote_assets.push(asset);
            } else {
                local_ids.push(asset.id);
            }
        }
        if remote_assets.is_empty() {
            if local_ids.is_empty() {
                return Ok(json!({"updated": 0, "skipped": 0, "errors": []}));
            }
            let mut value = self
                .core
                .dispatch("asset.xmp.read", json!({ "ids": local_ids }))?;
            if let Some(obj) = value.as_object_mut() {
                obj.remove("crop_changed_ids");
            }
            return Ok(value);
        }

        let bindings = self.xmp_bindings(
            &revisions?,
            remote_assets.iter().map(|asset| asset.library_id.as_str()),
        );
        // Drain pending auto-write items first so stale remote sidecars do not clobber fresh marks.
        let _ = self.remote_xmp.flush(Duration::from_secs(10));

        let mut updated = 0usize;
        let mut skipped = 0usize;
        let mut failed: Vec<Value> = Vec::new();
        if !local_ids.is_empty() {
            let local_report = self
                .core
                .dispatch("asset.xmp.read", json!({ "ids": local_ids }))?;
            updated += local_report["updated"].as_u64().unwrap_or(0) as usize;
            skipped += local_report["skipped"].as_u64().unwrap_or(0) as usize;
            if let Some(errs) = local_report["errors"].as_array() {
                failed.extend(errs.iter().cloned());
            }
        }

        let mut browsers = Snapshots::<StorageBrowser>::new();
        let mut dir_indexes = DirectoryIndexes::new();
        let mut sidecar_cache: HashMap<(Connection, String), Vec<u8>> = HashMap::new();
        let mut pending_updates: HashMap<String, Vec<_>> = HashMap::new();

        for asset in remote_assets {
            let source_key = asset.source_key.as_deref().unwrap_or_default();
            let loaded = (|| -> Result<Option<Vec<u8>>> {
                let binding = bindings
                    .get(&asset.library_id)
                    .context("E_CONFLICT: 远端连接已变更，请重新同步 XMP。")?;
                binding.check_target(&self.core, &asset)?;
                let browser = snapshot(
                    &mut browsers,
                    &self.storage,
                    &binding.connection,
                    StorageRegistry::open_browser,
                )?;
                let verify = || binding.verify(&self.core, &self.storage, &asset);
                let index = directory_index(
                    &mut dir_indexes,
                    browser,
                    &binding.connection,
                    source_key,
                    &verify,
                )?;
                let Some(key) = index.resolve(source_key)? else {
                    return Ok(None);
                };
                let cache_key = (binding.connection.clone(), key.to_owned());
                if let Some(cached) = sidecar_cache.get(&cache_key) {
                    return Ok(Some(cached.clone()));
                }
                verify()?;
                let bytes = browser.read_sidecar(key, xmp::MAX_XMP_BYTES)?;
                if let Some(bytes) = &bytes {
                    sidecar_cache.insert(cache_key, bytes.clone());
                }
                Ok(bytes)
            })();

            match loaded {
                Ok(Some(bytes)) => match xmp::parse_xmp_bytes(&bytes) {
                    Ok(sidecar) => {
                        if let Some(update) = neb_core::compute_xmp_update(&asset, sidecar) {
                            pending_updates
                                .entry(asset.library_id.clone())
                                .or_default()
                                .push(((asset.id.clone(), source_key.to_owned()), update));
                        } else {
                            skipped += 1;
                        }
                    }
                    Err(error) => failed.push(json!({
                        "id": asset.id,
                        "path": source_key,
                        "message": format!("{error:#}"),
                    })),
                },
                Ok(None) => skipped += 1,
                Err(error) => failed.push(json!({
                    "id": asset.id,
                    "path": source_key,
                    "message": format!("{error:#}"),
                })),
            }
        }

        // A GET may have been in flight during reconnection. Recheck under
        // the storage lock through the local-only commit, independently per library.
        for (library_id, group) in pending_updates {
            let binding = &bindings[&library_id];
            let (members, updates): (Vec<_>, Vec<_>) = group.into_iter().unzip();
            let outcome = binding.connection.capture(&self.storage, |_| {
                binding.check_library(&self.core)?;
                self.core.apply_xmp_updates(updates)
            });
            match outcome {
                Ok((count, _)) => updated += count,
                Err(error) => {
                    for (id, path) in members {
                        failed.push(json!({
                            "id": id,
                            "path": path,
                            "message": format!("{error:#}"),
                        }));
                    }
                }
            }
        }

        Ok(json!({
            "updated": updated,
            "skipped": skipped,
            "errors": failed,
        }))
    }
}
