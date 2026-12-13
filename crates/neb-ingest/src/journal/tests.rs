use super::*;
use crate::{IngestService, ItemResult};
use serde_json::{json, Value};
use std::io::Write;
use tempfile::{tempdir, TempDir};
use uuid::Uuid;

struct Job {
    _dir: TempDir,
    service: IngestService,
    journal: JournalCheckpoint,
    result: ImportResult,
}

impl Job {
    fn new(total: usize) -> Self {
        let dir = tempdir().unwrap();
        let service = IngestService::open(dir.path()).unwrap();
        let result: ImportResult = serde_json::from_value(json!({
            "id": Uuid::new_v4().to_string(), "plan_id": "plan", "source": "card",
            "destination": "library", "status": "running", "started_at": "2026-12-01",
            "total": total, "copied": 0, "duplicates": 0, "failed": 0, "items": [],
            "originals_retained": true, "backup_destination": "backup",
        }))
        .unwrap();
        let path = service.history_dir.join(format!("{}.json", result.id));
        let mut journal = JournalCheckpoint::new(path);
        journal.flush(&result).unwrap();
        Self {
            _dir: dir,
            service,
            journal,
            result,
        }
    }

    fn add(&mut self, status: &str) {
        let result = &mut self.result;
        let source = format!("DSC_{:06}.NEF", result.items.len());
        match status {
            "copied" => {
                result.copied += 1;
                result.record_backup(&source, Ok(true));
            }
            "failed" => result.failed += 1,
            "duplicate" => {
                result.duplicates += 1;
                result.record_backup(&source, Err(anyhow::anyhow!("backup volume unavailable")));
            }
            "likely_duplicate" => result.duplicates += 1,
            _ => unreachable!(),
        }
        result.items.push(ItemResult {
            source: source.clone(),
            destination: format!("album/{source}"),
            status: status.into(),
            size: 2048,
            sha256: Some("a".repeat(64)),
            error: (status == "failed").then(|| "read failure".into()),
        });
        self.journal.record_item(result);
    }

    fn checkpoint(&mut self, status: &str) {
        self.journal.last_flush = Instant::now() - Duration::from_secs(6);
        self.add(status);
        assert!(
            self.result.journal_error.is_none(),
            "{:?}",
            self.result.journal_error
        );
    }

    fn snapshot(&self) -> Value {
        serde_json::from_slice(&fs::read(&self.journal.path).unwrap()).unwrap()
    }

    fn log(&self) -> PathBuf {
        self.journal.path.with_extension("partial")
    }

    fn history(&self) -> ImportResult {
        let mut results = self.service.history().unwrap();
        assert_eq!(results.len(), 1);
        results.pop().unwrap()
    }
}

#[test]
fn active_writer_is_not_an_interruption_and_orphan_markers_do_not_hide_recovery() {
    let mut job = Job::new(400);
    let path = job.journal.path.clone();
    let marker = job
        ._dir
        .path()
        .join(format!(".import-{}.active", job.result.id));
    let owner = writer::Lease::acquire(&path).unwrap();
    job.add("copied");
    job.checkpoint("duplicate");
    let other = IngestService::open(job._dir.path()).unwrap();
    assert!(other.history().unwrap().is_empty());
    assert!(marker.exists());
    drop(owner);
    assert!(!marker.exists());
    // A crash closes the handle but leaves the old marker file on disk.
    fs::write(&marker, []).unwrap();
    let history = other.history().unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].status, "interrupted");
    assert_eq!(history[0].items.len(), 2);
    assert_eq!(history[0].duplicates, 1);
    assert!(marker.is_file(), "reading history must not clean up files");
}

#[test]
fn writer_cleanup_preserves_an_unrelated_replacement_marker() {
    let job = Job::new(2);
    let owner = writer::Lease::acquire(&job.journal.path).unwrap();
    let marker = job
        ._dir
        .path()
        .join(format!(".import-{}.active", job.result.id));
    fs::rename(&marker, job._dir.path().join("moved")).unwrap();
    fs::write(&marker, b"user data").unwrap();
    drop(owner);
    assert_eq!(fs::read(&marker).unwrap(), b"user data");
}

#[test]
fn small_imports_and_the_first_receipt_keep_the_snapshot_format() {
    for total in [SNAPSHOT_ITEMS, SNAPSHOT_ITEMS + 1] {
        let mut job = Job::new(total);
        assert_eq!(job.snapshot(), json!(job.result));
        job.add("copied");
        assert_eq!(job.snapshot(), json!(job.result));
        assert!(!job.log().exists());
        job.add("duplicate");
        assert_eq!(job.history().items.len(), 1);
        if total == SNAPSHOT_ITEMS {
            job.checkpoint("copied");
            assert_eq!(job.snapshot(), json!(job.result));
            assert!(!job.log().exists());
        }
    }
}

#[test]
fn interrupted_state_preserves_completion_order_backups_and_legacy_readers() {
    let mut job = Job::new(1000);
    job.add("duplicate");
    let first = json!(job.result);
    job.checkpoint("copied");
    job.add("likely_duplicate");
    job.add("failed");
    job.checkpoint("duplicate");
    let legacy: ImportResult = serde_json::from_value(job.snapshot()).unwrap();
    assert_eq!(json!(legacy), first);
    let mut interrupted = json!(job.result);
    interrupted["status"] = json!("interrupted");
    assert_eq!(json!(job.history()), interrupted);
    // The last receipt was in flight when cancelled. Remote jobs reorder all
    // finished receipts just before the definitive snapshot.
    job.add("copied");
    job.result.items.reverse();
    job.journal.complete(&mut job.result, true);
    assert_eq!(job.result.status, "cancelled");
    assert_eq!(job.snapshot(), json!(job.result));
    assert_eq!(json!(job.history()), json!(job.result));
    assert!(!job.log().exists());
    fs::write(job.log(), b"orphaned data").unwrap();
    assert_eq!(json!(job.history()), json!(job.result));
}

#[test]
fn only_committed_frames_are_read_and_torn_or_forged_receipts_are_rejected() {
    let mut job = Job::new(1000);
    job.add("copied");
    job.checkpoint("duplicate");
    let previous = job.history();
    let previous_bytes = fs::metadata(job.log()).unwrap().len();
    job.checkpoint("copied");
    let committed = job.history();
    assert_eq!(committed.items.len(), 3);
    let mut bytes = fs::read(job.log()).unwrap();
    let mut file = fs::OpenOptions::new().append(true).open(job.log()).unwrap();
    file.write_all(b"uncommitted bytes").unwrap();
    assert_eq!(json!(job.history()), json!(committed));
    drop(file);
    fs::write(job.log(), &bytes[..bytes.len() - 1]).unwrap();
    let mut restored = job.history();
    assert!(restored.journal_error.take().is_some());
    assert_eq!(json!(restored), json!(previous));
    let pos = bytes[previous_bytes as usize..]
        .windows(4)
        .position(|v| v == b"DSC_")
        .unwrap();
    bytes[previous_bytes as usize + pos] = b'Z';
    fs::write(job.log(), &bytes).unwrap();
    assert_eq!(job.history().items.len(), 2);
    bytes[previous_bytes as usize - 4..previous_bytes as usize].fill(0xff);
    fs::write(job.log(), &bytes).unwrap();
    let first = job.history();
    assert!(first.journal_error.is_some());
    assert_eq!(first.items.len(), 1);
}

#[test]
fn invalid_or_mismatched_headers_fall_back_without_polluting_other_history() {
    let mut job = Job::new(1000);
    job.add("copied");
    job.checkpoint("copied");
    let snapshot = job.snapshot();
    for (field, invalid) in [
        ("id", json!("../unrelated")),
        ("copied", json!(usize::MAX)),
        ("checkpoint_v1", json!({"path": "../unrelated"})),
    ] {
        let mut forged = snapshot.clone();
        forged[field] = invalid;
        fs::write(&job.journal.path, serde_json::to_vec(&forged).unwrap()).unwrap();
        let history = job.history();
        assert_eq!(history.items.len(), 1);
        assert!(history.journal_error.is_some());
    }
}

#[test]
#[cfg(any(unix, windows))]
fn links_to_valid_journal_content_are_not_followed() {
    #[cfg(unix)]
    use std::os::unix::fs::symlink;
    #[cfg(windows)]
    use std::os::windows::fs::symlink_file as symlink;
    let mut job = Job::new(1000);
    job.add("copied");
    job.checkpoint("copied");
    let original = job.log().with_extension("saved");
    fs::rename(job.log(), &original).unwrap();
    let linked = symlink(&original, job.log());
    #[cfg(windows)]
    if linked
        .as_ref()
        .is_err_and(|e| e.raw_os_error() == Some(1314))
    {
        // Creating a symlink requires Developer Mode or a privileged token.
        return;
    }
    linked.unwrap();
    symlink(&job.journal.path, job.log().with_extension("link.json")).unwrap();
    assert_eq!(job.history().items.len(), 1);
    job.journal.complete(&mut job.result, false);
    assert!(job.log().is_symlink());
    assert!(original.exists());
}

#[test]
fn unrelated_siblings_are_never_overwritten_trusted_or_cleaned_up() {
    let mut job = Job::new(1000);
    job.add("copied");
    fs::write(job.log(), b"existing").unwrap();
    job.journal.last_flush = Instant::now() - Duration::from_secs(6);
    job.add("duplicate");
    assert!(job
        .result
        .journal_error
        .as_ref()
        .unwrap()
        .starts_with("E_IO:"));
    job.journal.complete(&mut job.result, false);
    assert_eq!(job.result.status, "partial");
    assert_eq!(job.history().items.len(), 2);
    assert_eq!(fs::read(job.log()).unwrap(), b"existing");

    let mut job = Job::new(1000);
    job.add("copied");
    job.checkpoint("copied");
    let original = job.log().with_extension("saved");
    fs::rename(job.log(), &original).unwrap();
    fs::copy(&original, job.log()).unwrap();
    assert_eq!(job.history().items.len(), 1);
    job.journal.complete(&mut job.result, false);
    assert!(job.log().exists());
    assert_eq!(job.history().items.len(), 2);
}

#[test]
fn failed_final_replace_keeps_the_last_durable_checkpoint_and_live_receipts() {
    let mut job = Job::new(1000);
    job.add("copied");
    job.checkpoint("copied");
    let saved = job.journal.path.with_extension("saved");
    fs::rename(&job.journal.path, &saved).unwrap();
    fs::create_dir(&job.journal.path).unwrap();
    job.add("copied");
    job.journal.complete(&mut job.result, false);
    assert_eq!(job.result.status, "partial");
    assert_eq!(job.result.copied, 3);
    assert!(job.result.journal_error.is_some());
    fs::remove_dir(&job.journal.path).unwrap();
    fs::rename(saved, &job.journal.path).unwrap();
    let interrupted = job.history();
    assert_eq!(interrupted.status, "interrupted");
    assert_eq!(interrupted.copied, 2);
}

#[test]
fn ten_thousand_receipts_have_linear_checkpoint_bytes() {
    let mut job = Job::new(10_001);
    job.add("copied");
    let mut header_bytes = fs::metadata(&job.journal.path).unwrap().len();
    for _ in 0..100 {
        for _ in 0..99 {
            job.add("copied");
        }
        job.checkpoint("copied");
        header_bytes += fs::metadata(&job.journal.path).unwrap().len();
    }
    let appended = fs::metadata(job.log()).unwrap().len();
    assert_eq!(job.history().items.len(), 10_001);
    job.journal.complete(&mut job.result, false);
    let final_bytes = fs::metadata(&job.journal.path).unwrap().len();
    assert!(appended + header_bytes < 2 * final_bytes);
    assert_eq!(job.history().copied, 10_001);
    eprintln!("100 checkpoints: {header_bytes} header + {appended} appended; final {final_bytes}");
}
