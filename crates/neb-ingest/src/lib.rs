//! High-throughput, non-destructive local/SD-card and remote import with restart-safe journals.
use anyhow::{bail, ensure, Context, Result};
use chrono::Utc;
use neb_storage::{hash_reader, validate_key, RemoteWriter, ScopedDestination, ScopedSource};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs,
    io::{self, Read},
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::UNIX_EPOCH,
};
use uuid::Uuid;

mod backup;
mod capture;
mod dedup;
mod discovery;
mod execution;
mod identity;
mod inventory;
mod journal;
mod layout;
mod matching;
pub mod organize;
mod paths;
mod planning;
mod publication;
mod remote;
mod remote_job;
mod review;
use backup::BackupGroup;
use dedup::{existing_match, verified_source_sha};
use discovery::DiscoveredFile;
use execution::TransferProgress;
use inventory::Inventory;
use journal::JournalCheckpoint;
use layout::Layout;
use organize::DateBasis;
pub use organize::{OrganizeRules, RenameMode};
use paths::ReviewedRoot;
use planning::Planning;
pub use planning::{PlanOptions, PlanProgress};
use publication::FileVersion;
pub use review::RemoteLibrary;

const REMOTE_UPLOAD_CONCURRENCY: usize = 4;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ImportItem {
    pub source: String,
    /// Destination path relative to the destination root; never the source key.
    pub relative_path: String,
    pub size: u64,
    pub status: String,
    pub sha256: String,
    pub date_source: String,
    pub duplicate_path: Option<String>,
    pub source_relative_path: String,
    pub modified_nanos: u128,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub quick_fingerprint: String,
    /// Process-local review state, never supplied by a client or journal.
    #[serde(skip)]
    source_identity: Option<identity::FileId>,
}

impl ImportItem {
    fn batch_token(&self) -> Option<&str> {
        (!self.sha256.is_empty()).then_some(self.sha256.as_str())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ImportPlan {
    pub id: String,
    pub source: String,
    pub destination: String,
    pub layout: String,
    /// The frozen organization rules this plan was made with.
    pub rules: OrganizeRules,
    /// Day used when `date_basis` is `import`; frozen at planning time.
    pub import_day: String,
    pub deduplicate: bool,
    pub items: Vec<ImportItem>,
    pub total_bytes: u64,
    pub duplicate_count: usize,
    pub warnings: Vec<String>,
    pub created_at: String,
    /// Remote target: the WebDAV/S3 location and the library prefix inside it.
    #[serde(default)]
    pub destination_location: Option<String>,
    #[serde(default)]
    pub destination_prefix: String,
    /// Same name, size and capture day as an indexed file whose content was never
    /// hashed. Skipped by default; reported as unverified, never as a duplicate.
    #[serde(default)]
    pub likely_duplicate_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup_destination: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StagedFile {
    pub written_bytes: u64,
    pub total_bytes: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ImportProgress {
    pub plan_id: String,
    pub status: String,
    pub total_items: usize,
    pub done_items: usize,
    pub total_bytes: u64,
    /// All completed items, including verified duplicates and failures.
    #[serde(default)]
    pub processed_bytes: u64,
    /// Successfully published primary bytes only. Excludes backups and skips.
    pub copied_bytes: u64,
    /// Current local primary file, not yet published. Excluded from both counters above.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub staged: Option<StagedFile>,
    pub current_file: Option<String>,
    pub backup_copied: usize,
    pub cancelling: bool,
}

#[derive(Default)]
pub struct ExecuteOptions<'a> {
    pub selected_sources: Option<HashSet<String>>,
    pub backup_destination: Option<PathBuf>,
    pub include_likely_duplicates: bool,
    pub progress: Option<&'a (dyn Fn(ImportProgress) + Send + Sync)>,
    pub cancel: Option<&'a AtomicBool>,
}

/// What the target library already holds, from its catalog. Planning a remote
/// import never downloads files to compare them.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct KnownAsset {
    /// Location-relative key, including the library prefix.
    pub key: String,
    pub size: u64,
    pub sha256: Option<String>,
    pub filename: String,
    /// Camera capture time as indexed (`YYYY-MM-DDT...`), empty when unknown.
    pub captured_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ItemResult {
    pub source: String,
    pub destination: String,
    pub status: String,
    pub size: u64,
    pub sha256: Option<String>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ImportResult {
    pub id: String,
    pub plan_id: String,
    pub source: String,
    pub destination: String,
    pub status: String,
    pub started_at: String,
    pub finished_at: Option<String>,
    pub total: usize,
    pub copied: usize,
    pub duplicates: usize,
    pub failed: usize,
    pub items: Vec<ItemResult>,
    /// Aligned with local receipts, never restored from a journal or IPC.
    #[serde(skip)]
    local_versions: Vec<Option<FileVersion>>,
    pub originals_retained: bool,
    /// Rules frozen in the executed plan; absent in journals from older versions.
    #[serde(default)]
    pub rules: Option<OrganizeRules>,
    #[serde(default)]
    pub skipped_unselected: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backup_destination: Option<String>,
    #[serde(default)]
    pub backup_copied: usize,
    #[serde(default)]
    pub backup_failed: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub backup_errors: Vec<String>,
    /// Existing copies remain valid if the journal volume becomes unavailable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub journal_error: Option<String>,
}

enum ReviewedDestination {
    Local(ReviewedRoot),
    Remote {
        catalog_matches: HashSet<String>,
        binding: Option<review::LibraryBinding>,
    },
}

struct ReviewedImport {
    plan: ImportPlan,
    source_identity: identity::FileId,
    destination: ReviewedDestination,
    backup: Option<(PathBuf, ReviewedRoot)>,
    preserve_names: HashSet<String>,
}

/// Single-pass reader that verifies source length and modification timestamp at EOF
/// before the caller commits the destination file or WebDAV `MOVE`.
struct VerifiedSourceReader {
    file: fs::File,
    expected_size: u64,
    expected_modified: u128,
    bytes_read: u64,
    verified_eof: bool,
}

impl VerifiedSourceReader {
    fn open(scope: &ScopedSource, item: &ImportItem) -> Result<Self> {
        let (file, metadata) = scope.open_file_with_metadata(&item.source_relative_path)?;
        if !metadata.is_file()
            || metadata.len() != item.size
            || modified_nanos(&metadata)? != item.modified_nanos
            || Some(identity::opened(&file, &metadata)?) != item.source_identity
        {
            bail!("Source changed after planning; create a fresh plan");
        }
        Ok(Self {
            file,
            expected_size: item.size,
            expected_modified: item.modified_nanos,
            bytes_read: 0,
            verified_eof: false,
        })
    }
}

impl Read for VerifiedSourceReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let count = self.file.read(buf)?;
        self.bytes_read += count as u64;
        if self.bytes_read > self.expected_size {
            return Err(io::Error::other(
                "Source changed after planning; create a fresh plan",
            ));
        }
        // HTTP clients with a known Content-Length need not request another
        // read at EOF. Verify before handing them the last chunk as well.
        if (count == 0 || self.bytes_read == self.expected_size) && !self.verified_eof {
            if self.bytes_read != self.expected_size {
                return Err(io::Error::other(
                    "Source changed after planning; create a fresh plan",
                ));
            }
            let after = self.file.metadata()?;
            let after_modified = after
                .modified()
                .map_err(io::Error::other)?
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            if after.len() != self.expected_size || after_modified != self.expected_modified {
                return Err(io::Error::other(
                    "Source changed after planning; create a fresh plan",
                ));
            }
            self.verified_eof = true;
        }
        Ok(count)
    }
}

pub struct IngestService {
    history_dir: PathBuf,
    plans: HashMap<String, ReviewedImport>,
    plan_order: std::collections::VecDeque<String>,
}

impl IngestService {
    /// Drop a completed review when the requester cancelled while the plan was
    /// being delivered. Running imports already own their reviews and journals.
    pub fn discard_plan(&mut self, id: &str) {
        self.plans.remove(id);
        self.plan_order.retain(|key| key != id);
    }

    pub fn open(data_dir: impl AsRef<Path>) -> Result<Self> {
        let history_dir = data_dir.as_ref().join("imports");
        fs::create_dir_all(&history_dir)?;
        Ok(Self {
            history_dir,
            plans: HashMap::new(),
            plan_order: std::collections::VecDeque::new(),
        })
    }

    /// A folder is a source, whether removable, mounted, or selected manually.
    /// Planning is read-only and does not register or modify a card.
    /// Compatibility entry: `preserve` or `date` (capture day, `Y-M-D`).
    pub fn plan(
        &mut self,
        source: impl AsRef<Path>,
        destination: impl AsRef<Path>,
        layout: &str,
        deduplicate: bool,
    ) -> Result<ImportPlan> {
        let rules = OrganizeRules::from_legacy_layout(layout)?;
        self.plan_with_rules(source, destination, &rules, deduplicate)
    }

    pub fn plan_with_rules(
        &mut self,
        source: impl AsRef<Path>,
        destination: impl AsRef<Path>,
        rules: &OrganizeRules,
        deduplicate: bool,
    ) -> Result<ImportPlan> {
        self.plan_with_options(source, destination, rules, deduplicate, None)
    }

    pub fn plan_with_options(
        &mut self,
        source: impl AsRef<Path>,
        destination: impl AsRef<Path>,
        rules: &OrganizeRules,
        deduplicate: bool,
        backup_destination: Option<&Path>,
    ) -> Result<ImportPlan> {
        self.plan_with_progress(
            source,
            destination,
            rules,
            deduplicate,
            backup_destination,
            PlanOptions::default(),
        )
    }

    pub fn plan_with_progress(
        &mut self,
        source: impl AsRef<Path>,
        destination: impl AsRef<Path>,
        rules: &OrganizeRules,
        deduplicate: bool,
        backup_destination: Option<&Path>,
        options: PlanOptions<'_>,
    ) -> Result<ImportPlan> {
        let progress = Planning::new(options);
        progress.check()?;
        rules.validate()?;
        let layout = match rules.date_basis {
            DateBasis::Preserve => "preserve",
            _ => "date",
        };
        let import_day = chrono::Local::now().format("%Y-%m-%d").to_string();
        let source = fs::canonicalize(source.as_ref()).context("Import source is unavailable")?;
        if !source.is_dir() {
            bail!("Import source must be a directory");
        }
        let destination = prospective_root(destination.as_ref())?;
        if paths::overlap_at_review(&destination, &source) {
            bail!("Import source and destination must be separate directory trees");
        }
        let destination_capability = ReviewedRoot::new(&destination)?;
        let backup = match backup_destination {
            Some(raw) => Some(prepare_backup_root(&source, Some(&destination), raw)?),
            None => None,
        };
        let source_scope = ScopedSource::open(&source)?;
        let mut inventory = Inventory::read(&source, &source_scope, rules, &import_day, &progress)?;
        if deduplicate {
            inventory.compare_local(
                &source_scope,
                &destination,
                rules.include_videos,
                &progress,
            )?;
        } else {
            exclude_incomplete_groups(
                &mut inventory.items,
                &inventory.preserve_names,
                &mut inventory.warnings,
            );
        }
        let Inventory {
            items,
            preserve_names,
            warnings,
            ..
        } = inventory;
        let duplicate_count = items
            .iter()
            .filter(|item| item.status == "duplicate")
            .count();
        let total_bytes = items
            .iter()
            .filter(|item| item.status != "duplicate")
            .map(|item| item.size)
            .sum();

        let plan = ImportPlan {
            id: Uuid::new_v4().to_string(),
            source: source.to_string_lossy().into_owned(),
            destination: destination.to_string_lossy().into_owned(),
            layout: layout.to_string(),
            rules: rules.clone(),
            import_day,
            deduplicate,
            items,
            total_bytes,
            duplicate_count,
            warnings,
            created_at: Utc::now().to_rfc3339(),
            destination_location: None,
            destination_prefix: String::new(),
            likely_duplicate_count: 0,
            backup_destination: backup
                .as_ref()
                .map(|(root, _)| root.to_string_lossy().into_owned()),
        };
        progress.check()?;
        self.remember_review(ReviewedImport {
            plan: plan.clone(),
            source_identity: source_scope.identity()?,
            destination: ReviewedDestination::Local(destination_capability),
            backup,
            preserve_names,
        });
        Ok(plan)
    }

    pub fn execute(&mut self, plan_id: &str) -> Result<ImportResult> {
        self.execute_with_options(plan_id, ExecuteOptions::default())
    }

    pub fn execute_with_options(
        &mut self,
        plan_id: &str,
        options: ExecuteOptions<'_>,
    ) -> Result<ImportResult> {
        let (reviewed, skipped_unselected, source_scope) =
            self.take_reviewed(plan_id, None, &options)?;
        let plan = &reviewed.plan;
        let destination = Path::new(&plan.destination);
        let ReviewedDestination::Local(prepared) = &reviewed.destination else {
            bail!("This plan targets a remote location; execute it with a remote writer");
        };
        let scoped_destination = prepared.materialize()?;
        let backup_target = materialize_backup(&reviewed, Some(destination))?;
        let active_items = &plan.items;
        let mut result = ImportResult::begin(plan, skipped_unselected);
        let mut journal = JournalCheckpoint::start(&self.history_dir, &result)?;
        let mut group_members: HashMap<String, Vec<&ImportItem>> = HashMap::new();
        for item in active_items {
            if reviewed.preserve_names.contains(&item.source_relative_path) {
                group_members
                    .entry(capture_group(&item.source_relative_path))
                    .or_default()
                    .push(item);
            }
        }
        let mut group_errors = conflicting_companion_groups(active_items, &group_members);
        let mut checked_groups = HashSet::new();
        let mut verified_batch: HashMap<String, String> = HashMap::new();
        let mut backup_group = BackupGroup::default();
        let mut progress = TransferProgress::new(plan);
        let mut was_cancelled = false;
        progress.emit(&options, &result, None);
        // Filenames like A.PORTRAIT.JPG can sort between A.NEF and A.XMP.
        // Process a started group contiguously before honoring cancellation.
        let mut ordered = Vec::with_capacity(active_items.len());
        for item in active_items {
            if reviewed.preserve_names.contains(&item.source_relative_path) {
                let members = &group_members[&capture_group(&item.source_relative_path)];
                if members[0].source_relative_path == item.source_relative_path {
                    ordered.extend(members.iter().copied());
                }
            } else {
                ordered.push(item);
            }
        }
        for item in ordered {
            let preserve_name = reviewed.preserve_names.contains(&item.source_relative_path);
            let group = preserve_name.then(|| capture_group(&item.source_relative_path));
            let cancelling = options
                .cancel
                .is_some_and(|flag| flag.load(Ordering::Relaxed));
            let mid_companion_group = group.as_ref().is_some_and(|g| checked_groups.contains(g));
            if !mid_companion_group {
                if result.journal_error.is_some() {
                    break;
                }
                if cancelling {
                    was_cancelled = true;
                    break;
                }
                backup_group = BackupGroup::default();
            }
            progress.emit(&options, &result, Some(&item.source_relative_path));
            let duplicate_identity = item
                .batch_token()
                .map(|tok| dedup_identity(&item.relative_path, tok, preserve_name));
            let outcome = (|| -> Result<(ItemResult, Option<FileVersion>)> {
                if let Some(group) = &group {
                    if let Some(error) = group_errors.get(group) {
                        bail!("{error}");
                    }
                    if checked_groups.insert(group.clone()) {
                        identity::check_group(&source_scope, &group_members[group])?;
                        preflight_companion_targets(
                            &source_scope,
                            &scoped_destination,
                            &group_members[group],
                            plan.deduplicate,
                            |_, _| Ok(()),
                        )?;
                    }
                }
                execute_item(
                    &source_scope,
                    (destination, &scoped_destination),
                    item,
                    plan.deduplicate,
                    preserve_name,
                    duplicate_identity
                        .as_ref()
                        .and_then(|id| verified_batch.get(id))
                        .map(String::as_str),
                    progress.observe_local(&options, &result, item),
                )
            })();
            let item_result = match outcome {
                Ok((item_result, version)) => {
                    result.local_versions.push(version);
                    let primary_key = if duplicate_identity.is_some() || backup_target.is_some() {
                        Path::new(&item_result.destination)
                            .strip_prefix(destination)
                            .ok()
                            .map(|key| key.to_string_lossy().replace('\\', "/"))
                    } else {
                        None
                    };
                    if item_result.status == "duplicate" {
                        result.duplicates += 1;
                    } else {
                        result.copied += 1;
                    }
                    if let Some(backup_scoped) = &backup_target {
                        let backup = primary_key
                            .as_deref()
                            .context("E_INVALID: 不能核实备份对应的主文件。")
                            .and_then(|key| {
                                backup_group.copy(
                                    &source_scope,
                                    backup_scoped,
                                    item,
                                    group.as_ref().map(|key| group_members[key].as_slice()),
                                    item_result.sha256.as_deref(),
                                    Some((&scoped_destination, key)),
                                )
                            });
                        result.record_backup(&item.source_relative_path, backup);
                    }
                    if let (Some(id), Some(key)) = (duplicate_identity, primary_key) {
                        verified_batch.insert(id, key);
                    }
                    item_result
                }
                Err(error) => {
                    if let Some(group) = group {
                        group_errors.entry(group).or_insert_with(|| {
                            format!(
                                "XMP companion group stopped after {} failed: {error:#}. Already verified files are retained; no remaining member will be published. Choose a new destination directory and retry the complete group",
                                item.source_relative_path
                            )
                        });
                    }
                    result.failed += 1;
                    result.local_versions.push(None);
                    ItemResult {
                        source: item.source.clone(),
                        destination: destination
                            .join(&item.relative_path)
                            .to_string_lossy()
                            .into_owned(),
                        status: "failed".to_string(),
                        size: item.size,
                        sha256: None,
                        error: Some(format!("{error:#}")),
                    }
                }
            };
            progress.record(&item_result);
            result.items.push(item_result);
            journal.record_item(&mut result);
            progress.emit(&options, &result, Some(&item.source_relative_path));
        }
        journal.complete(&mut result, was_cancelled);
        progress.emit(&options, &result, None);
        Ok(result)
    }

    /// Plan an import into a WebDAV/S3 library. Read-only on both sides: source
    /// files are only sampled/hashed on exact byte-size collisions, and the
    /// destination is judged from `known` catalog records without network traffic.
    pub fn plan_remote(
        &mut self,
        source: impl AsRef<Path>,
        location_id: &str,
        prefix: &str,
        rules: &OrganizeRules,
        deduplicate: bool,
        known: &[KnownAsset],
    ) -> Result<ImportPlan> {
        self.plan_remote_with_options(source, location_id, prefix, rules, deduplicate, known, None)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn plan_remote_with_options(
        &mut self,
        source: impl AsRef<Path>,
        location_id: &str,
        prefix: &str,
        rules: &OrganizeRules,
        deduplicate: bool,
        known: &[KnownAsset],
        backup_destination: Option<&Path>,
    ) -> Result<ImportPlan> {
        self.plan_remote_with_progress(
            source,
            location_id,
            prefix,
            rules,
            deduplicate,
            known,
            backup_destination,
            PlanOptions::default(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn plan_remote_with_progress(
        &mut self,
        source: impl AsRef<Path>,
        location_id: &str,
        prefix: &str,
        rules: &OrganizeRules,
        deduplicate: bool,
        known: &[KnownAsset],
        backup_destination: Option<&Path>,
        options: PlanOptions<'_>,
    ) -> Result<ImportPlan> {
        let progress = Planning::new(options);
        progress.check()?;
        rules.validate()?;
        let prefix = prefix.trim_matches('/').to_owned();
        validate_key(&prefix, true)?;
        let import_day = chrono::Local::now().format("%Y-%m-%d").to_string();
        let source = fs::canonicalize(source.as_ref()).context("Import source is unavailable")?;
        if !source.is_dir() {
            bail!("Import source must be a directory");
        }
        let backup = match backup_destination {
            Some(raw) => Some(prepare_backup_root(&source, None, raw)?),
            None => None,
        };
        let source_scope = ScopedSource::open(&source)?;
        let mut inventory = Inventory::read(&source, &source_scope, rules, &import_day, &progress)?;
        let catalog_matches = if deduplicate {
            inventory.compare_remote(&source_scope, known, &prefix, &progress)?
        } else {
            exclude_incomplete_groups(
                &mut inventory.items,
                &inventory.preserve_names,
                &mut inventory.warnings,
            );
            HashSet::new()
        };
        let Inventory {
            items,
            preserve_names,
            warnings,
            ..
        } = inventory;
        let count = |status: &str| items.iter().filter(|item| item.status == status).count();
        let plan = ImportPlan {
            id: Uuid::new_v4().to_string(),
            source: source.to_string_lossy().into_owned(),
            destination: format!("location:{location_id}/{prefix}"),
            layout: match rules.date_basis {
                DateBasis::Preserve => "preserve",
                _ => "date",
            }
            .to_string(),
            rules: rules.clone(),
            import_day,
            deduplicate,
            total_bytes: items
                .iter()
                .filter(|item| item.status == "pending")
                .map(|item| item.size)
                .sum(),
            duplicate_count: count("duplicate"),
            likely_duplicate_count: count("likely_duplicate"),
            items,
            warnings,
            created_at: Utc::now().to_rfc3339(),
            destination_location: Some(location_id.to_owned()),
            destination_prefix: prefix,
            backup_destination: backup
                .as_ref()
                .map(|(root, _)| root.to_string_lossy().into_owned()),
        };
        progress.check()?;
        self.remember_review(ReviewedImport {
            plan: plan.clone(),
            source_identity: source_scope.identity()?,
            destination: ReviewedDestination::Remote {
                catalog_matches,
                binding: None,
            },
            backup,
            preserve_names,
        });
        Ok(plan)
    }

    /// Publish a reviewed remote plan across concurrent streaming workers.
    pub fn execute_remote(
        &mut self,
        plan_id: &str,
        writer: &RemoteWriter,
        include_likely: bool,
    ) -> Result<ImportResult> {
        self.execute_remote_with_options(
            plan_id,
            writer,
            ExecuteOptions {
                include_likely_duplicates: include_likely,
                ..ExecuteOptions::default()
            },
        )
    }

    pub fn execute_remote_with_options(
        &mut self,
        plan_id: &str,
        writer: &RemoteWriter,
        options: ExecuteOptions<'_>,
    ) -> Result<ImportResult> {
        self.execute_remote_scoped(plan_id, writer, options)
            .map(|(result, _)| result)
    }

    /// Retain the original source directory handle for bounded reads of
    /// verified sidecars during catalog registration.
    pub fn execute_remote_scoped(
        &mut self,
        plan_id: &str,
        writer: &RemoteWriter,
        options: ExecuteOptions<'_>,
    ) -> Result<(ImportResult, ScopedSource)> {
        self.validate_writer_revision(plan_id, writer.revision())?;
        let (reviewed, skipped_unselected, source_scope) =
            self.take_reviewed(plan_id, Some(writer.location_id()), &options)?;
        let plan = &reviewed.plan;
        let preserve_names = &reviewed.preserve_names;
        let ReviewedDestination::Remote {
            catalog_matches, ..
        } = &reviewed.destination
        else {
            bail!("This plan does not target this remote location");
        };
        let remote = remote::RemoteTarget {
            source: &source_scope,
            writer,
            prefix: &plan.destination_prefix,
            catalog_matches,
            include_likely: options.include_likely_duplicates,
        };
        let backup = materialize_backup(&reviewed, None)?;
        let result = ImportResult::begin(plan, skipped_unselected);
        let journal = JournalCheckpoint::start(&self.history_dir, &result)?;
        let job = remote_job::RemoteBatch {
            target: remote,
            plan,
            preserve_names,
            backup: backup.as_ref(),
            options: &options,
        };
        let result = job.run(result, journal);
        Ok((result, source_scope))
    }

    pub fn history(&self) -> Result<Vec<ImportResult>> {
        journal::history(&self.history_dir, Ok)
    }

    /// Project one local receipt at a time without acquiring the mutable
    /// service or retaining all of the per-file rows for summary requests.
    /// The application must have opened this ingest data directory already.
    pub fn read_history<T>(
        data_dir: &Path,
        project: impl FnMut(ImportResult) -> Result<T>,
    ) -> Result<Vec<T>> {
        journal::history(&data_dir.join("imports"), project)
    }
}

fn upload_remote_item(
    source_scope: &ScopedSource,
    writer: &RemoteWriter,
    destination_prefix: &str,
    item: &ImportItem,
    preserve_name: bool,
) -> Result<ItemResult> {
    validate_key(&item.source_relative_path, false)?;
    validate_key(&item.relative_path, false)?;
    let mut cached_sha = (!item.sha256.is_empty()).then(|| item.sha256.clone());
    if writer.kind() == "s3" && cached_sha.is_none() {
        let mut reader = VerifiedSourceReader::open(source_scope, item)?;
        let (size, sha) = hash_reader(&mut reader)?;
        ensure!(size == item.size, "Source content changed after planning");
        cached_sha = Some(sha);
    }

    for attempt in 0..100 {
        let relative = if attempt == 0 {
            item.relative_path.clone()
        } else {
            let sha = match &cached_sha {
                Some(sha) => sha.as_str(),
                None => {
                    let mut reader = VerifiedSourceReader::open(source_scope, item)?;
                    let (_, sha) = hash_reader(&mut reader)?;
                    cached_sha = Some(sha);
                    cached_sha.as_deref().unwrap()
                }
            };
            collision_key(&item.relative_path, sha, attempt)?
        };
        let key = join_key(destination_prefix, &relative);
        let reader = VerifiedSourceReader::open(source_scope, item)?;
        match writer.put_new_streaming(&key, reader, item.size, cached_sha.as_deref()) {
            Ok(actual_sha) => {
                return Ok(ItemResult {
                    source: item.source.clone(),
                    destination: key,
                    status: "copied".into(),
                    size: item.size,
                    sha256: Some(actual_sha),
                    error: None,
                });
            }
            Err(error) if format!("{error:#}").contains("E_CONFLICT") => {
                if preserve_name {
                    bail!("Filename conflict in an XMP companion group at {key}: individual files cannot be renamed without breaking pairing. Choose another prefix; all source files are retained");
                }
            }
            Err(error) => return Err(error),
        }
    }
    bail!("Too many filename conflicts for {}", item.relative_path)
}

fn preflight_companion_targets(
    source_scope: &ScopedSource,
    destination: &ScopedDestination,
    items: &[&ImportItem],
    deduplicate: bool,
    validate_existing: impl Fn(&ImportItem, fs::File) -> Result<()>,
) -> Result<()> {
    for item in items {
        if !destination.exists(&item.relative_path)? {
            continue;
        }
        if deduplicate {
            if let Some(verified) =
                existing_match(source_scope, destination, &item.relative_path, item, None)?
            {
                validate_existing(item, verified.file)?;
                continue;
            }
        }
        bail!(
            "Filename conflict at {} blocks the entire XMP companion group before publication. Choose a new destination directory; all source files are retained",
            item.relative_path
        );
    }
    Ok(())
}

fn conflicting_companion_groups(
    items: &[ImportItem],
    groups: &HashMap<String, Vec<&ImportItem>>,
) -> HashMap<String, String> {
    if groups.is_empty() {
        return HashMap::new();
    }
    let mut claims: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for item in items
        .iter()
        .filter(|item| is_pairable(&item.source_relative_path))
    {
        claims
            .entry(capture_group(&item.relative_path).to_lowercase())
            .or_default()
            .insert(capture_group(&item.source_relative_path));
    }
    let mut errors = HashMap::new();
    for (target_stem, source_groups) in claims {
        if source_groups.len() < 2 || !source_groups.iter().any(|group| groups.contains_key(group))
        {
            continue;
        }
        let examples = source_groups
            .iter()
            .take(3)
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        let message = format!(
            "Multiple source groups map to target stem {target_stem}: {} groups (examples: {examples}). The entire XMP companion group is blocked to prevent mixed pairing. Choose a new destination directory or preserve source folders",
            source_groups.len()
        );
        for group in source_groups {
            if groups.contains_key(&group) {
                errors.entry(group).or_insert_with(|| message.clone());
            }
        }
    }
    errors
}

fn execute_item(
    source_scope: &ScopedSource,
    target: (&Path, &ScopedDestination),
    item: &ImportItem,
    deduplicate: bool,
    preserve_name: bool,
    batch_duplicate: Option<&str>,
    written: impl FnMut(u64),
) -> Result<(ItemResult, Option<FileVersion>)> {
    let (destination, scoped) = target;
    validate_key(&item.source_relative_path, false)?;
    validate_key(&item.relative_path, false)?;
    let receipt = |key: &str, status: &str, sha, version| {
        (
            ItemResult {
                source: item.source.clone(),
                destination: destination.join(key).to_string_lossy().into_owned(),
                status: status.to_string(),
                size: item.size,
                sha256: Some(sha),
                error: None,
            },
            version,
        )
    };
    let publish = |key: &str, mut reader: VerifiedSourceReader, expected: Option<&str>| {
        let (_, sha, version) = scoped.publish_inspected(
            &mut reader,
            key,
            expected,
            // The final read precedes sync_all. The card or this file can be
            // replaced during sync; recheck the name before committing.
            |_, _| VerifiedSourceReader::open(source_scope, item).map(drop),
            FileVersion::staged,
            written,
        )?;
        Ok(receipt(key, "copied", sha, version))
    };
    // Lightweight open + metadata precheck (0 content bytes read before dedup check).
    let precheck_reader = VerifiedSourceReader::open(source_scope, item)?;
    let mut target_exists = false;
    if deduplicate {
        let keys = [
            batch_duplicate,
            item.duplicate_path.as_deref(),
            Some(item.relative_path.as_str()),
        ];
        for (idx, &candidate) in keys.iter().enumerate() {
            let Some(key) = candidate else { continue };
            if keys[..idx].contains(&candidate) {
                continue;
            }
            // A new filename is the common case. Avoid a failing open and a
            // second parent traversal on a share. Publication still rechecks
            // the target and always uses a no-replace operation.
            if key == item.relative_path {
                target_exists = scoped.exists(key)?;
                if !target_exists {
                    continue;
                }
            }
            if let Some(known) = existing_match(source_scope, scoped, key, item, None)? {
                return Ok(receipt(key, "duplicate", known.sha, Some(known.version)));
            }
        }
    } else {
        target_exists = scoped.exists(&item.relative_path)?;
    }

    if !target_exists {
        let expected = (!item.sha256.is_empty()).then_some(item.sha256.as_str());
        return publish(&item.relative_path, precheck_reader, expected);
    }

    drop(precheck_reader);
    if preserve_name {
        bail!("Filename conflict in an XMP companion group: individual files cannot be renamed without breaking pairing. Choose a new destination directory; all source files are retained");
    }

    let suffix_sha = verified_source_sha(source_scope, item)?;
    for attempt in 1..100 {
        let key = collision_key(&item.relative_path, &suffix_sha, attempt)?;
        if scoped.exists(&key)? {
            if deduplicate {
                if let Some(known) =
                    existing_match(source_scope, scoped, &key, item, Some(&suffix_sha))?
                {
                    return Ok(receipt(&key, "duplicate", known.sha, Some(known.version)));
                }
            }
            continue;
        }
        let reader = VerifiedSourceReader::open(source_scope, item)?;
        return publish(&key, reader, Some(&suffix_sha));
    }
    bail!("Too many filename conflicts; no existing file was replaced")
}

fn collision_key(key: &str, hash: &str, attempt: usize) -> Result<String> {
    if attempt == 0 {
        return Ok(key.to_string());
    }
    ensure!(hash.len() >= 12, "Collision suffix requires a content hash");
    let path = Path::new(key);
    let stem = path
        .file_stem()
        .context("Missing filename")?
        .to_string_lossy();
    let extension = path
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    let suffix = if attempt == 1 {
        String::new()
    } else {
        format!("-{attempt}")
    };
    Ok(path
        .with_file_name(format!("{stem}-{}{suffix}{extension}", &hash[..12]))
        .to_string_lossy()
        .replace('\\', "/"))
}

fn prospective_root(path: &Path) -> Result<PathBuf> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    if absolute
        .components()
        .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        bail!("Import root must not contain relative traversal");
    }
    let mut existing = absolute.as_path();
    let mut missing = Vec::new();
    while !existing.exists() {
        missing.push(
            existing
                .file_name()
                .context("Invalid import root")?
                .to_os_string(),
        );
        existing = existing
            .parent()
            .context("Import root has no existing parent")?;
    }
    let mut resolved = fs::canonicalize(existing)?;
    for part in missing.iter().rev() {
        validate_key(&part.to_string_lossy(), false)?;
        resolved.push(part);
    }
    Ok(resolved)
}

fn modified_nanos(metadata: &fs::Metadata) -> Result<u128> {
    Ok(metadata
        .modified()?
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos())
}

fn is_video_path(path: &Path) -> bool {
    let extension = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    matches!(
        extension.as_str(),
        "mov" | "mp4" | "m4v" | "webm" | "3gp" | "avi" | "mkv" | "mts" | "m2ts"
    )
}

fn is_video_key(key: &str) -> bool {
    is_video_path(Path::new(key))
}

fn supported_with_options(path: &Path, include_videos: bool) -> bool {
    if !include_videos && is_video_path(path) {
        return false;
    }
    supported(path)
}

fn supported(path: &Path) -> bool {
    let extension = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    [
        "jpg", "jpeg", "png", "tif", "tiff", "webp", "avif", "heic", "heif", "gif", "bmp", "dng",
        "nef", "nrw", "cr2", "cr3", "arw", "srf", "sr2", "raf", "orf", "rw2", "pef", "srw", "3fr",
        "fff", "iiq", "rwl", "x3f", "raw", "mov", "mp4", "m4v", "webm", "3gp", "avi", "mkv", "mts",
        "m2ts", "xmp",
    ]
    .contains(&extension.as_str())
}

fn extension_role(key: &str) -> String {
    let extension = Path::new(key)
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match extension.as_str() {
        "jpg" => "jpeg".to_string(),
        "tif" => "tiff".to_string(),
        _ => extension,
    }
}

fn is_video_role(role: &str) -> bool {
    matches!(
        role,
        "mov" | "mp4" | "m4v" | "webm" | "3gp" | "avi" | "mkv" | "mts" | "m2ts"
    )
}

fn is_pairable(key: &str) -> bool {
    !is_video_role(&extension_role(key))
}

fn capture_group(key: &str) -> String {
    Path::new(key)
        .with_extension("")
        .to_string_lossy()
        .replace('\\', "/")
}

fn dedup_identity(target: &str, hash: &str, preserve_name: bool) -> String {
    let role = extension_role(target);
    if preserve_name || role == "xmp" {
        format!("{role}\0{target}\0{hash}")
    } else {
        format!("{role}\0{hash}")
    }
}

fn prepare_backup_root(
    source: &Path,
    primary_destination: Option<&Path>,
    raw_backup: &Path,
) -> Result<(PathBuf, ReviewedRoot)> {
    let backup = prospective_root(raw_backup)?;
    if paths::overlap_at_review(&backup, source) {
        bail!("E_INVALID: Secondary backup destination must be separate from source");
    }
    if let Some(primary) = primary_destination {
        if paths::overlap_at_review(&backup, primary) {
            bail!(
                "E_INVALID: Secondary backup destination must be separate from primary destination"
            );
        }
    }
    let prepared = ReviewedRoot::new(&backup)?;
    Ok((backup, prepared))
}

fn materialize_backup(
    reviewed: &ReviewedImport,
    primary: Option<&Path>,
) -> Result<Option<ScopedDestination>> {
    let backup = reviewed
        .backup
        .as_ref()
        .map(|(_, prepared)| prepared.materialize())
        .transpose()?;
    if backup.is_some() || primary.is_some() {
        paths::separate_roots(
            Path::new(&reviewed.plan.source),
            primary,
            reviewed.backup.as_ref().map(|(path, _)| path.as_path()),
        )?;
    }
    Ok(backup)
}

fn join_key(prefix: &str, relative: &str) -> String {
    if prefix.is_empty() {
        relative.to_owned()
    } else {
        format!("{prefix}/{relative}")
    }
}

/// Members of XMP companion groups keep their exact names.
fn companion_names(files: &[DiscoveredFile], unavailable: &[String]) -> HashSet<String> {
    let keys = || files.iter().map(|entry| &entry.key).chain(unavailable);
    let sidecars: HashSet<_> = keys()
        .filter(|key| extension_role(key) == "xmp")
        .map(|key| capture_group(key))
        .collect();
    if sidecars.is_empty() {
        return HashSet::new();
    }
    keys()
        .filter(|key| sidecars.contains(&capture_group(key)))
        .cloned()
        .collect()
}

/// A companion group with an unreadable member is excluded as a whole.
fn exclude_incomplete_groups(
    items: &mut Vec<ImportItem>,
    preserve_names: &HashSet<String>,
    warnings: &mut Vec<String>,
) {
    let planned: HashSet<_> = items
        .iter()
        .map(|item| item.source_relative_path.clone())
        .collect();
    let incomplete: BTreeSet<_> = preserve_names
        .iter()
        .filter(|key| !planned.contains(*key))
        .map(|key| capture_group(key))
        .collect();
    for group in &incomplete {
        warnings.push(format!(
            "Incomplete XMP companion group {group} was excluded from the plan because a source member could not be read. No member of this group will be imported; restore source access and create a new plan"
        ));
    }
    items.retain(|item| !incomplete.contains(&capture_group(&item.source_relative_path)));
}
