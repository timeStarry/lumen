use super::*;
use serde_json::json;

#[test]
fn stale_cancel_and_completion_cannot_stop_a_new_run_of_the_same_library() {
    let state = Pregeneration::default();
    let first = state.start("library".into(), None).unwrap();
    assert!(state
        .start("library".into(), Some(first.id.clone()))
        .is_err());
    assert!(state.start("library".into(), Some(String::new())).is_err());
    assert!(!first.cancel.load(Ordering::Acquire));
    let second = state.start("library".into(), None).unwrap();
    assert!(first.cancel.load(Ordering::Acquire));
    assert!(!state.cancel_matching(Some(&first.id)));
    state.finish(&first);
    assert!(!second.cancel.load(Ordering::Acquire));
    assert!(state.cancel_matching(Some(&second.id)));
    assert!(second.cancel.load(Ordering::Acquire));
    state.finish(&second);
    assert!(!state.cancel_matching(Some(&second.id)));

    let update = state.start("library".into(), None).unwrap();
    state.cancel();
    assert!(update.cancel.load(Ordering::Acquire));
}

#[test]
fn running_event_rate_is_bounded_by_time_even_for_thousands_of_cache_hits() {
    let start = Instant::now();
    let mut previous = None;
    let emitted = (0..10_000)
        .filter(|tick| should_emit(&mut previous, start + Duration::from_micros(tick * 100)))
        .collect::<Vec<_>>();
    assert_eq!(emitted, vec![0, 2000, 4000, 6000, 8000]);
}

#[test]
fn terminal_payload_counts_every_attempt_independently_of_the_last_event() {
    let state = Pregeneration::default();
    let job = state.start("library".into(), None).unwrap();
    let mut event = PregenerateProgressEvent::new(&job);
    event.update(PregenerateReport::default(), 8);
    let report = PregenerateReport {
        rendered: 2,
        cached: 1,
        failed: 1,
        skipped: 1,
        cancelled: true,
        ..Default::default()
    };
    let payload = serde_json::to_value(event.clone().finish(Ok(report))).unwrap();
    assert_eq!(
        payload,
        json!({
            "job_id":job.id,"library_id":"library","processed":5,"total":8,
            "status":"cancelled","rendered":2,"cached":1,"failed":1,"skipped":1,
            "cancelled":true,"skip_reason":null,"error":null
        })
    );

    let partial = PregenerateReport {
        rendered: 7,
        failed: 1,
        ..Default::default()
    };
    let failed = event.finish(Ok(partial));
    assert_eq!(
        (failed.status, failed.processed, failed.report.failed),
        ("failed", 8, 1)
    );
}

#[test]
fn renderer_returns_real_terminal_state_even_without_any_event_subscribers() {
    let root = tempfile::tempdir().unwrap();
    let photos = tempfile::tempdir().unwrap();
    let svc = Service::open(root.path()).unwrap();
    let state = Pregeneration::default();
    let missing = state.start("missing".into(), None).unwrap();
    let fatal = render(&svc, &missing, PreviewTier::T256, |_| {});
    assert_eq!(fatal.status, "failed");
    assert!(fatal.error.is_some());
    assert_eq!((fatal.report.failed, fatal.processed), (0, 0));

    let library = svc
        .execute("library.add", json!({"name":"本地","root":photos.path()}))
        .unwrap();
    let job = state
        .start(library["id"].as_str().unwrap().into(), None)
        .unwrap();
    let empty = render(&svc, &job, PreviewTier::T256, |_| {});
    assert_eq!(empty.status, "skipped");
    assert_eq!(empty.report.skip_reason, Some("no_local_assets"));
    std::fs::write(
        photos.path().join("test.ppm"),
        b"P6\n2 1\n255\n\xff\x00\x00\x00\xff\x00",
    )
    .unwrap();
    svc.execute("library.scan", json!({"library_id":job.library_id}))
        .unwrap();
    let done = render(&svc, &job, PreviewTier::T256, |_| {});
    assert_eq!(
        (done.status, done.report.rendered, done.total),
        ("completed", 1, 1)
    );
    let interrupted = render(&svc, &job, PreviewTier::T256, |event| {
        assert_eq!(
            (event.status, event.processed, event.total),
            ("running", 0, 1)
        );
        state.cancel();
    });
    assert_eq!(
        (interrupted.status, interrupted.processed, interrupted.total),
        ("cancelled", 0, 1)
    );
}
