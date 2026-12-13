use super::*;
use crate::Service;
use std::{fs, sync::mpsc, thread};

const TIMEOUT: Duration = Duration::from_secs(10);

fn source(root: &std::path::Path) -> Value {
    let card = root.join("source");
    fs::create_dir(&card).unwrap();
    fs::write(card.join("image.jpg"), b"test").unwrap();
    json!({"scan_id":"new-1", "source":card, "destination":root.join("output")})
}

#[test]
fn service_tracks_current_scan_and_preserves_legacy_plans() {
    let temp = tempfile::tempdir().unwrap();
    let app = Service::open(temp.path().join("app")).unwrap();
    let mut params = source(temp.path());
    let key = json!({"scan_id":"new-1"});
    let status = || app.execute("import.plan.status", key.clone()).unwrap();
    assert_eq!(
        status(),
        json!({"scan_id":"new-1","status":"idle","progress":null})
    );
    let plan = thread::scope(|scope| {
        // A local preview requires no storage connection or network probe.
        let registry = app.storage.lock().unwrap();
        let (tx, rx) = mpsc::channel();
        let service = &app;
        let query = params.clone();
        scope.spawn(move || tx.send(service.execute("import.plan", query)).unwrap());
        let response = rx.recv_timeout(TIMEOUT);
        drop(registry);
        response.unwrap().unwrap()
    });
    assert_eq!(plan["items"].as_array().unwrap().len(), 1);
    assert_eq!(status()["status"], "completed");
    let counters = &status()["progress"];
    assert_eq!(counters["source_files"], 1);
    assert_eq!(counters["source_bytes"], 4);
    assert_eq!(counters["sample_files"], json!([]));
    assert!(counters["current_file"].is_null());
    assert!(!status().to_string().contains("image.jpg"));
    assert_eq!(
        app.execute("import.plan.cancel", key).unwrap()["status"],
        "completed"
    );
    assert_eq!(
        app.execute("import.plan", params.clone()).unwrap_err().code,
        "E_CONFLICT"
    );
    params.as_object_mut().unwrap().remove("scan_id");
    let legacy = app.execute("import.plan", params).unwrap();
    assert_eq!(plan["items"], legacy["items"]);
    assert!(plan.get("scan_id").is_none());
    assert!(!temp.path().join("output").exists());
    // A cancel sent after receiving a completed plan cannot revoke it.
    app.execute("import.execute", json!({"plan_id":plan["id"]}))
        .unwrap();
    assert_eq!(
        fs::read(temp.path().join("output/image.jpg")).unwrap(),
        b"test"
    );
    assert_eq!(
        fs::read(temp.path().join("source/image.jpg")).unwrap(),
        b"test"
    );
}

#[test]
fn stop_queued_scan_without_taking_transfer_or_storage_locks() {
    let temp = tempfile::tempdir().unwrap();
    let app = Service::open(temp.path().join("app")).unwrap();
    let params = source(temp.path());
    let _transfer = app.import_progress.acquire("copy").unwrap();
    thread::scope(|scope| {
        let ingest = app.ingest.lock().unwrap();
        let storage = app.storage.lock().unwrap();
        let (done, result) = mpsc::channel();
        let service = &app;
        let req = params.clone();
        scope.spawn(move || done.send(service.execute("import.plan", req)).unwrap());
        let (tx, rx) = mpsc::channel();
        let request = params.clone();
        scope.spawn(move || {
            let key = json!({"scan_id":"new-1"});
            let start = Instant::now();
            loop {
                let status = service.execute("import.plan.status", key.clone()).unwrap();
                if status["status"] == "queued" {
                    break;
                }
                assert!(start.elapsed() < TIMEOUT);
                thread::yield_now();
            }
            assert_eq!(
                service.execute("import.plan", request).unwrap_err().code,
                "E_IN_USE"
            );
            let cancel = service.execute("import.plan.cancel", key.clone()).unwrap();
            assert_eq!(cancel["status"], "stopping");
            let err = result.recv_timeout(TIMEOUT).unwrap().unwrap_err();
            assert_eq!(err.code, "E_CANCELLED");
            assert_eq!(
                service.execute("import.plan.status", key).unwrap()["status"],
                "cancelled"
            );
            tx.send(()).unwrap();
        });
        let stopped = rx.recv_timeout(TIMEOUT);
        drop((ingest, storage));
        stopped.expect("stopping a plan must not block on a running transfer");
    });
    assert!(!app.import_progress.cancel.load(Ordering::Acquire));
    assert!(!temp.path().join("output").exists());
}

#[test]
fn malformed_ids_early_cancel_and_failure_are_distinct() {
    let temp = tempfile::tempdir().unwrap();
    let app = Service::open(temp.path()).unwrap();
    for id in [
        json!(null),
        json!(""),
        json!(1),
        json!("a/../b"),
        json!("a\nb"),
        json!("x".repeat(129)),
    ] {
        for op in ["import.plan", "import.plan.status", "import.plan.cancel"] {
            assert_eq!(
                app.execute(op, json!({"scan_id":id})).unwrap_err().code,
                "E_INVALID"
            );
        }
    }
    let request = json!({"scan_id":"early"});
    for _ in 0..2 {
        assert_eq!(
            app.execute("import.plan.cancel", request.clone()).unwrap()["status"],
            "cancelled"
        );
    }
    assert_eq!(
        app.execute("import.plan", request).unwrap_err().code,
        "E_CANCELLED"
    );
    let next = json!({"scan_id": "fresh"});
    assert!(app.execute("import.plan", next.clone()).is_err());
    assert_eq!(
        app.execute("import.plan.status", next).unwrap()["status"],
        "failed"
    );
}

#[test]
fn verify_tracks_library_candidates_separately_from_source_files() {
    let tracker = Tracker::default();
    let key = json!({"scan_id":"checking"});
    let request = tracker.begin(&key).unwrap();
    let report = |checked| {
        request.update(Some(PlanProgress {
            stage: "verify".into(),
            done: 83,
            total: Some(166),
            targets_done: Some(checked),
            targets_total: Some(175),
            ..Default::default()
        }));
    };
    report(92);
    report(87);
    let snapshot = tracker.query(&key, false).unwrap();
    assert_eq!(snapshot["progress"]["total"], 166);
    assert_eq!(snapshot["progress"]["done"], 83);
    assert_eq!(snapshot["progress"]["targets_done"], 92);
    assert_eq!(snapshot["progress"]["targets_total"], 175);
    request.finish(Ok(())).unwrap();
}

#[test]
fn old_callbacks_and_cancellation_do_not_cross_attempts() {
    let scans = Tracker::default();
    let a = json!({"scan_id":"a"});
    let b = json!({"scan_id":"b"});
    let first = scans.begin(&a).unwrap();
    let next = scans.begin(&b).unwrap();
    let tick = |stage: &str, done: usize, total| {
        Some(PlanProgress {
            stage: stage.to_owned(),
            done,
            total,
            current_file: Some("sample.jpg".into()),
            sample_files: vec!["sample.jpg".into()],
            ..Default::default()
        })
    };
    first.update(tick("source", 13, None));
    first.update(tick("source", 1, Some(13)));
    first.update(tick("source", 11, None));
    assert_eq!(scans.query(&a, false).unwrap()["progress"]["done"], 1);
    first.update(tick("compare", 7, Some(13)));
    first.update(tick("compare", 1, Some(13)));
    first.update(tick("dates", 13, Some(13)));
    let poll = scans.query(&a, false).unwrap();
    assert_eq!(poll["progress"]["done"], 7);
    assert_eq!(poll["progress"]["stage"], "compare");
    next.update(tick("source", 1, None));
    scans.query(&a, true).unwrap();
    first.update(tick("verify", 1, Some(13)));
    assert_eq!(scans.query(&a, false).unwrap()["status"], "stopping");
    assert!(first.finish(Ok("plan")).is_err());
    assert_eq!(scans.query(&a, true).unwrap()["status"], "cancelled");
    assert_eq!(scans.query(&b, false).unwrap()["status"], "running");
    assert!(!next.token().unwrap().load(Ordering::Acquire));
    next.finish(Ok(())).unwrap();
}

#[test]
fn cancellation_after_freezing_a_plan_retires_its_capability() {
    let temp = tempfile::tempdir().unwrap();
    let app = Service::open(temp.path().join("app")).unwrap();
    let params = source(temp.path());
    let scan = app.plan_scans.begin(&params).unwrap();
    let mut ingest = app.ingest.lock().unwrap();
    let mut issued = None;
    let result = app.review_import(&mut ingest, &scan, &params, &mut issued);
    let id = issued.clone().unwrap();
    assert_eq!(result.as_ref().unwrap()["id"], id);
    // Stop after ingestion has allocated a plan, but before its ID is returned.
    let stop = app.plan_scans.query(&params, true).unwrap();
    assert_eq!(stop["status"], "stopping");
    let finished = Service::finish_review(&mut ingest, scan, issued, result);
    let error = crate::CommandError::from(finished.unwrap_err());
    assert_eq!(error.code, "E_CANCELLED");
    assert!(ingest.execute(&id).is_err());
    assert_eq!(
        app.plan_scans.query(&params, false).unwrap()["status"],
        "cancelled"
    );
    assert!(!temp.path().join("output").exists());
}

#[test]
fn stale_results_and_unknown_cancellations_are_bounded_and_expire() {
    let scans = Tracker::default();
    let key = json!({"scan_id":"active"});
    let active = scans.begin(&key).unwrap();
    for n in 0..MAX_RECENT * 2 {
        scans
            .begin(&json!({"scan_id":format!("old-{n}")}))
            .unwrap()
            .finish(Ok(()))
            .unwrap();
    }
    assert!(scans.state().scans.len() <= MAX_RECENT);
    for n in 0..MAX_EARLY {
        scans
            .query(&json!({"scan_id":format!("early-{n}")}), true)
            .unwrap();
    }
    assert!(scans.query(&json!({"scan_id":"one-more"}), true).is_err());
    assert_eq!(scans.query(&key, true).unwrap()["status"], "stopping");
    assert!(active.finish(Ok(())).is_err());
    scans.state().expire(Instant::now() + RETENTION);
    assert_eq!(scans.query(&key, false).unwrap()["status"], "idle");
    assert!(scans.state().scans.is_empty());
    assert!(scans.state().early.is_empty());
}
