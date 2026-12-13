//! Planning is observable and cancellable without creating an executable import.
use neb_ingest::{IngestService, OrganizeRules, PlanOptions, PlanProgress, RemoteLibrary};
use std::{
    fs,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
};

struct Fixture {
    _root: tempfile::TempDir,
    card: PathBuf,
    library: PathBuf,
    service: IngestService,
}

impl Fixture {
    fn new(n: usize) -> Self {
        let root = tempfile::tempdir().unwrap();
        let card = root.path().join("card");
        let library = root.path().join("library");
        let dcim = card.join("DCIM");
        fs::create_dir_all(&dcim).unwrap();
        fs::create_dir_all(library.join("old")).unwrap();
        for i in 0..n {
            fs::write(dcim.join(format!("相片-{i:04}.JPG")), i.to_le_bytes()).unwrap();
        }
        fs::write(library.join("old/renamed.JPEG"), 0usize.to_le_bytes()).unwrap();
        let service = IngestService::open(root.path().join("state")).unwrap();
        Self {
            _root: root,
            card,
            library,
            service,
        }
    }

    fn plan(&mut self, options: PlanOptions<'_>) -> anyhow::Result<neb_ingest::ImportPlan> {
        self.service.plan_with_progress(
            &self.card,
            &self.library,
            &OrganizeRules::default(),
            true,
            None,
            options,
        )
    }
}

#[test]
fn first_photo_then_bounded_basenames_and_stage_totals() {
    let mut f = Fixture::new(80);
    let events = Mutex::new(Vec::new());
    let plan = f
        .plan(PlanOptions {
            progress: Some(&|event| events.lock().unwrap().push(event)),
            cancel: None,
        })
        .unwrap();
    let events = events.into_inner().unwrap();
    let first = events.iter().find(|e| e.source_files > 0).unwrap();
    assert_eq!(
        (
            first.stage.as_str(),
            first.source_files,
            first.sample_files.len()
        ),
        ("source", 1, 1)
    );
    let mut stages = Vec::new();
    for event in &events {
        if stages.last() != Some(&event.stage.as_str()) {
            stages.push(event.stage.as_str());
        }
        assert_eq!(event.sample_files.len(), event.source_files.min(6));
        assert_eq!(
            event.formats.values().map(|n| n.count).sum::<usize>(),
            event.source_files
        );
        for name in event.sample_files.iter().chain(&event.current_file) {
            assert!(!name.contains(['/', '\\']));
        }
        assert!(event.total.is_none_or(|total| event.done <= total));
    }
    assert_eq!(
        stages,
        [
            "source",
            "dates",
            "destination",
            "compare",
            "verify",
            "confirm"
        ]
    );
    let last = events.last().unwrap();
    assert_eq!(last.source_files, 80);
    assert_eq!(last.stage, "confirm");
    assert_eq!(last.total, Some(1));
    assert_eq!(last.formats.len(), 1);
    assert_eq!(last.formats["jpeg"].count, 80);
    assert_eq!(last.formats["jpeg"].bytes, last.source_bytes);
    assert_eq!(last.source_bytes, 80 * size_of::<usize>() as u64);
    assert_eq!(last.total, Some(last.done));
    assert_eq!(plan.duplicate_count, 1);
    assert_eq!(
        plan.items[0].duplicate_path.as_deref(),
        Some("old/renamed.JPEG")
    );
    assert!(f.service.history().unwrap().is_empty());
}

#[test]
fn cancelling_inside_each_stage_does_not_publish_or_displace_a_review() {
    let mut f = Fixture::new(4);
    let ready = f.plan(PlanOptions::default()).unwrap();
    for stage in [
        "source",
        "dates",
        "destination",
        "compare",
        "verify",
        "confirm",
    ] {
        let token = AtomicBool::new(false);
        let error = f
            .plan(PlanOptions {
                cancel: Some(&token),
                progress: Some(&|event: PlanProgress| {
                    if event.stage == stage && event.done == 1 {
                        token.store(true, Ordering::Relaxed);
                    }
                }),
            })
            .unwrap_err();
        assert!(
            error.to_string().starts_with("E_CANCELLED"),
            "{stage}: {error}"
        );
        assert_eq!(fs::read_dir(&f.library).unwrap().count(), 1);
        assert!(f.service.history().unwrap().is_empty());
    }
    let stale = f.plan(PlanOptions::default()).unwrap();
    f.service.discard_plan(&stale.id);
    f.service.discard_plan(&stale.id);
    assert!(f.service.execute(&stale.id).is_err());
    assert!(f.service.history().unwrap().is_empty());
    assert_eq!(f.service.execute(&ready.id).unwrap().copied, 3);
    f.service.discard_plan(&ready.id);
    assert_eq!(f.service.history().unwrap().len(), 1);
}

#[test]
fn remote_planning_uses_the_same_cancellation_without_network_access() {
    let mut f = Fixture::new(4);
    let location = serde_json::from_value(serde_json::json!({
        "id": "nas", "name": "offline", "kind": "webdav",
        "endpoint": "https://example.invalid", "root": "/"
    }))
    .unwrap();
    let token = AtomicBool::new(false);
    let error = f
        .service
        .plan_remote_library_with_progress(
            &f.card,
            RemoteLibrary {
                id: "photos",
                prefix: "trip",
                location: &location,
            },
            &OrganizeRules::default(),
            true,
            &[],
            None,
            PlanOptions {
                cancel: Some(&token),
                progress: Some(&|event: PlanProgress| {
                    assert_ne!(event.stage, "destination");
                    if event.stage == "compare" && event.done > 0 {
                        token.store(true, Ordering::Relaxed);
                    }
                }),
            },
        )
        .unwrap_err();
    assert!(error.to_string().starts_with("E_CANCELLED"));
    assert!(f.service.history().unwrap().is_empty());
}

#[test]
fn cross_format_sizes_and_other_xmp_stems_do_not_require_a_sample() {
    let mut f = Fixture::new(0);
    for name in ["one.NEF", "one.JPG", "one.XMP", "other.NEF", "other.XMP"] {
        fs::write(f.card.join("DCIM").join(name), 0usize.to_le_bytes()).unwrap();
    }
    let events = Mutex::new(Vec::new());
    let plan = f
        .plan(PlanOptions {
            progress: Some(&|event| events.lock().unwrap().push(event)),
            cancel: None,
        })
        .unwrap();
    assert_eq!(plan.items.len(), 5);
    assert!(plan.items.iter().all(|item| {
        item.status == "pending" && item.quick_fingerprint.is_empty() && item.sha256.is_empty()
    }));
    assert!(events
        .into_inner()
        .unwrap()
        .iter()
        .all(|event| { event.stage != "destination" || event.done == 0 }));
    let target = f.library.join(
        &plan
            .items
            .iter()
            .find(|i| i.source.ends_with("one.NEF"))
            .unwrap()
            .relative_path,
    );
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    fs::write(&target, 0usize.to_le_bytes()).unwrap();
    let second = f.plan(PlanOptions::default()).unwrap();
    assert_eq!(second.duplicate_count, 1);
    assert_eq!(
        second.items.iter().filter(|i| !i.sha256.is_empty()).count(),
        1
    );
    fs::write(target, 1usize.to_le_bytes()).unwrap();
    let third = f.plan(PlanOptions::default()).unwrap();
    assert_eq!(third.duplicate_count, 0);
}

#[test]
fn a_loose_and_an_exact_source_can_match_the_same_destination() {
    let mut f = Fixture::new(0);
    for name in ["loose.NEF", "exact.NEF", "exact.XMP"] {
        fs::write(f.card.join("DCIM").join(name), b"content").unwrap();
    }
    fs::create_dir_all(f.library.join("unknown-date")).unwrap();
    fs::write(f.library.join("unknown-date/exact.NEF"), b"content").unwrap();
    let plan = f.plan(PlanOptions::default()).unwrap();
    assert_eq!(plan.duplicate_count, 2);
    for item in &plan.items {
        if item.source.ends_with(".NEF") {
            assert_eq!(
                item.duplicate_path.as_deref(),
                Some("unknown-date/exact.NEF")
            );
            assert_eq!(item.sha256.len(), 64);
        } else {
            assert_eq!(item.status, "pending");
        }
    }
}

#[test]
fn distinct_headers_filter_equal_lengths_without_hiding_collisions() {
    let mut f = Fixture::new(0);
    let photos = f.card.join("DCIM");
    let mut bytes = vec![0; 192 * 1024];
    for (name, prefix, middle) in [
        ("A.NEF", 1, 0),
        ("B.NEF", 2, 0),
        ("C.NEF", 2, 0),
        ("D.NEF", 2, 1),
    ] {
        bytes[42] = prefix;
        bytes[96 * 1024] = middle;
        fs::write(photos.join(name), &bytes).unwrap();
    }
    let plan = f.plan(PlanOptions::default()).unwrap();
    assert_eq!((plan.items.len(), plan.duplicate_count), (4, 1));
    assert!(plan.items[0].quick_fingerprint.is_empty());
    assert!(plan.items[1..].iter().all(|item| item.sha256.len() == 64));
    assert_eq!(plan.items[2].status, "duplicate");
    assert_eq!(plan.items[3].status, "pending");
    // Even with many same-size target files, A needs a full digest before
    // being skipped. D shares both prefix and end samples but differs inside.
    for i in 0..28 {
        bytes[42] = 11 + i;
        fs::write(f.library.join(format!("old/test{i}.nef")), &bytes).unwrap();
    }
    fs::copy(photos.join("A.NEF"), f.library.join("old/renamed.NEF")).unwrap();
    let plan = f.plan(PlanOptions::default()).unwrap();
    assert_eq!(plan.duplicate_count, 2);
    assert_eq!(
        plan.items[0].duplicate_path.as_deref(),
        Some("old/renamed.NEF")
    );
    assert_eq!(plan.items[0].sha256.len(), 64);
    assert_eq!(plan.items[3].status, "pending");
    assert!(plan.warnings.is_empty());
}
