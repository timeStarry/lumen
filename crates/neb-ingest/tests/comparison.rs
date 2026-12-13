//! Verify source-unit progress and the boundary between streaming and indexed matches.
use neb_ingest::{IngestService, OrganizeRules, PlanOptions, PlanProgress};
#[path = "comparison/recheck.rs"]
mod recheck;

use std::{
    fs,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
};

struct Fixture {
    _temp: tempfile::TempDir,
    source: PathBuf,
    target: PathBuf,
    service: IngestService,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("card");
        let target = temp.path().join("library");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&target).unwrap();
        let service = IngestService::open(temp.path().join("state")).unwrap();
        Self {
            _temp: temp,
            source,
            target,
            service,
        }
    }

    fn plan(&mut self, options: PlanOptions<'_>) -> anyhow::Result<neb_ingest::ImportPlan> {
        self.service.plan_with_progress(
            &self.source,
            &self.target,
            &OrganizeRules::from_legacy_layout("preserve").unwrap(),
            true,
            None,
            options,
        )
    }
}

#[test]
fn distinct_card_sizes_are_streamed_without_a_second_sample_or_doubled_progress() {
    let mut f = Fixture::new();
    for n in 0..166 {
        let bytes = vec![n as u8; n + 1];
        fs::write(f.source.join(format!("card-{n:03}.JPG")), &bytes).unwrap();
        fs::write(f.target.join(format!("renamed-{n:03}.JPEG")), &bytes).unwrap();
    }
    fs::write(f.source.join("new.NEF"), b"new").unwrap();
    let events = Mutex::new(Vec::new());
    let plan = f
        .plan(PlanOptions {
            progress: Some(&|e| events.lock().unwrap().push(e)),
            cancel: None,
        })
        .unwrap();
    assert_eq!((plan.items.len(), plan.duplicate_count), (167, 166));
    assert!(plan.warnings.is_empty());
    for (n, item) in plan.items[..166].iter().enumerate() {
        assert_eq!(item.source_relative_path, format!("card-{n:03}.JPG"));
        assert_eq!(item.duplicate_path, Some(format!("renamed-{n:03}.JPEG")));
        assert_eq!(item.sha256.len(), 64);
        assert!(item.quick_fingerprint.is_empty());
    }
    let events = events.into_inner().unwrap();
    for event in &events {
        assert_ne!(event.stage, "compare");
        if event.stage != "verify" {
            let json = serde_json::to_value(event).unwrap();
            assert!(json.get("targets_total").is_none() && json.get("targets_done").is_none());
            continue;
        }
        assert_eq!(event.total, Some(166));
        assert_eq!(event.targets_total, Some(166));
        assert_eq!(event.targets_done, Some(event.done));
        assert!(event
            .current_file
            .as_deref()
            .is_none_or(|s| s.starts_with("card-")));
    }
    assert_eq!(events.last().unwrap().done, 166);
    assert_eq!(events.last().unwrap().source_files, 167);
}

#[test]
fn many_matches_have_their_own_counter_and_stable_duplicate_paths() {
    let mut f = Fixture::new();
    fs::write(f.source.join("one.JPG"), b"first").unwrap();
    fs::write(f.source.join("two.NEF"), b"other").unwrap();
    fs::write(f.target.join("two.NEF"), b"other").unwrap();
    for i in (0..37).rev() {
        fs::write(f.target.join(format!("copy-{i:02}.JPG")), b"first").unwrap();
    }
    let events = Mutex::new(Vec::new());
    let plan = f
        .plan(PlanOptions {
            progress: Some(&|e: PlanProgress| {
                if e.stage == "verify" {
                    events.lock().unwrap().push(e)
                }
            }),
            cancel: None,
        })
        .unwrap();
    assert_eq!(plan.duplicate_count, 2);
    assert_eq!(plan.items[0].duplicate_path.as_deref(), Some("copy-00.JPG"));
    let events = events.into_inner().unwrap();
    let last = events.last().unwrap();
    assert_eq!((last.done, last.total), (2, Some(2)));
    assert_eq!(
        (last.targets_done, last.targets_total),
        (Some(38), Some(38))
    );
    for steps in events.windows(2) {
        assert!(steps[0].done <= steps[1].done && steps[0].targets_done <= steps[1].targets_done);
        assert!(steps[1]
            .current_file
            .as_deref()
            .is_none_or(|s| !s.starts_with("copy-")));
    }
}

#[test]
fn cancellation_during_target_only_work_does_not_return_a_partial_review() {
    let mut f = Fixture::new();
    fs::write(f.source.join("one.NEF"), b"first").unwrap();
    for i in 0..16 {
        fs::write(f.target.join(format!("{i}.NEF")), b"first").unwrap();
    }
    let cancel = AtomicBool::new(false);
    let error = f
        .plan(PlanOptions {
            cancel: Some(&cancel),
            progress: Some(&|e: PlanProgress| {
                if e.targets_done == Some(1) {
                    assert_eq!(e.done, 0);
                    assert_eq!(e.current_file, None);
                    cancel.store(true, Ordering::Release);
                }
            }),
        })
        .unwrap_err();
    assert!(error.to_string().starts_with("E_CANCELLED"));
    assert!(f.service.history().unwrap().is_empty());
    assert_eq!(f.plan(PlanOptions::default()).unwrap().duplicate_count, 1);
}

#[test]
fn changed_target_falls_back_to_pending_and_changed_source_excludes_its_group() {
    for changed_source in [false, true] {
        let mut f = Fixture::new();
        for root in [&f.source, &f.target] {
            fs::write(root.join("A.NEF"), b"original").unwrap();
            fs::write(root.join("A.XMP"), b"edits").unwrap();
        }
        let changed = if changed_source { &f.source } else { &f.target }.join("A.NEF");
        let plan = f
            .plan(PlanOptions {
                cancel: None,
                progress: Some(&|e: PlanProgress| {
                    if e.stage == "verify" && e.done == 0 {
                        fs::write(&changed, b"changed length").unwrap();
                    }
                }),
            })
            .unwrap();
        assert!(!plan.warnings.is_empty());
        if changed_source {
            assert!(plan.items.is_empty());
        } else {
            assert_eq!(plan.items.len(), 2);
            assert_eq!(plan.items[0].status, "pending");
            assert_eq!(plan.items[1].status, "duplicate");
        }
    }
}

#[test]
fn a_renamed_target_is_not_eligible_for_an_xmp_pair() {
    let mut f = Fixture::new();
    for (source, target, content) in [
        ("A.NEF", "B.NEF", "photo"),
        ("A.XMP", "B.XMP", "sidecar"),
        ("movie.MOV", "movie.MOV", "video"),
    ] {
        fs::write(f.source.join(source), content).unwrap();
        fs::write(f.target.join(target), content).unwrap();
    }
    let plan = f.plan(PlanOptions::default()).unwrap();
    assert_eq!(plan.duplicate_count, 1);
    assert!(plan.items[..2].iter().all(|i| i.status == "pending"));
    assert_eq!(plan.items[2].status, "duplicate");
    assert!(!plan.items[2].quick_fingerprint.is_empty());
}

#[test]
fn a_same_size_rewrite_of_a_direct_match_cannot_be_skipped_at_execution() {
    let mut f = Fixture::new();
    let input = f.source.join("A.NEF");
    let existing = f.target.join("A.NEF");
    let original = vec![3; 192 * 1024];
    fs::write(&input, &original).unwrap();
    fs::write(&existing, &original).unwrap();
    let modified = fs::metadata(&existing).unwrap().modified().unwrap();
    let plan = f.plan(PlanOptions::default()).unwrap();
    assert_eq!(plan.duplicate_count, 1);
    assert!(plan.items[0].quick_fingerprint.is_empty());

    let mut changed = original.clone();
    changed[96 * 1024] += 1;
    fs::write(&existing, &changed).unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&existing)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    let updated = f.plan(PlanOptions::default()).unwrap();
    assert_eq!(updated.duplicate_count, 0);
    let execution = f.service.execute(&plan.id).unwrap();
    assert_eq!(
        (execution.copied, execution.duplicates, execution.failed),
        (1, 0, 0)
    );
    assert_eq!(fs::read(&existing).unwrap(), changed);
    assert_eq!(fs::read(&input).unwrap(), original);
    assert_eq!(fs::read(&execution.items[0].destination).unwrap(), original);
}

#[test]
fn cancellation_of_parallel_pairs_keeps_the_earlier_review_executable() {
    let mut f = Fixture::new();
    for n in 1..=12 {
        let name = format!("{n}.NEF");
        for root in [&f.source, &f.target] {
            fs::write(root.join(&name), vec![0; n]).unwrap();
        }
    }
    let original = f.plan(PlanOptions::default()).unwrap();
    let stop = AtomicBool::new(false);
    let aborted = f.plan(PlanOptions {
        cancel: Some(&stop),
        progress: Some(&|event: PlanProgress| {
            if event.stage == "verify" && event.done == 1 {
                assert_eq!(event.targets_done, Some(1));
                stop.store(true, Ordering::Release);
            }
        }),
    });
    assert!(aborted.unwrap_err().to_string().starts_with("E_CANCELLED"));
    assert!(f.service.history().unwrap().is_empty());
    assert_eq!(f.service.execute(&original.id).unwrap().duplicates, 12);
}
