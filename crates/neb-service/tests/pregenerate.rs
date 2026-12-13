use neb_core::PreviewTier;
use neb_service::{PregenerateReport, Service};
use serde_json::json;
use std::fs;
use std::sync::atomic::{AtomicBool, Ordering};

const PHOTO: &[u8] = b"P6\n2 1\n255\n\xff\x00\x00\x00\xff\x00";

#[test]
fn pregeneration_renders_each_local_photo_once_and_stops_when_cancelled() {
    let data = tempfile::tempdir().unwrap();
    let photos = tempfile::tempdir().unwrap();
    for index in 0..3 {
        fs::write(photos.path().join(format!("photo-{index}.ppm")), PHOTO).unwrap();
    }
    let svc = Service::open(data.path()).unwrap();
    let library = svc
        .execute("library.add", json!({"name":"相册","root":photos.path()}))
        .unwrap();
    let id = library["id"].as_str().unwrap();
    svc.execute("library.scan", json!({"library_id":id}))
        .unwrap();

    let cancelled = AtomicBool::new(true);
    assert_eq!(
        svc.pregenerate_previews(id, PreviewTier::T512, &cancelled)
            .unwrap(),
        PregenerateReport {
            cancelled: true,
            ..Default::default()
        }
    );
    let run = AtomicBool::new(false);
    let first = svc
        .pregenerate_previews(id, PreviewTier::T512, &run)
        .unwrap();
    assert_eq!((first.rendered, first.cached, first.failed), (3, 0, 0));
    let second = svc
        .pregenerate_previews(id, PreviewTier::T512, &run)
        .unwrap();
    assert_eq!((second.rendered, second.cached, second.failed), (0, 3, 0));

    // A missing photo is skipped rather than reported as a failure.
    fs::remove_file(photos.path().join("photo-0.ppm")).unwrap();
    svc.execute("library.scan", json!({"library_id":id}))
        .unwrap();
    let third = svc
        .pregenerate_previews(id, PreviewTier::T512, &run)
        .unwrap();
    assert_eq!((third.rendered, third.cached, third.failed), (0, 2, 0));

    // On-demand previews of the same tier read what was rendered in the background.
    drop(svc);
    let svc = Service::open(data.path()).unwrap();
    let listed = svc.execute("asset.list", json!({"library_id":id})).unwrap();
    let asset = listed["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|asset| asset["filename"] == "photo-1.ppm")
        .unwrap()
        .clone();
    let image = svc
        .preview_image(asset["id"].as_str().unwrap(), PreviewTier::T512, false)
        .unwrap();
    assert!(image.jpeg.starts_with(&[0xFF, 0xD8]));
    let again = svc
        .pregenerate_previews(id, PreviewTier::T512, &run)
        .unwrap();
    assert_eq!(again.rendered, 0);
}

#[test]
fn pregeneration_with_progress_reports_start_and_completion_counts() {
    let data = tempfile::tempdir().unwrap();
    let photos = tempfile::tempdir().unwrap();
    for index in 0..5 {
        fs::write(photos.path().join(format!("p-{index}.ppm")), PHOTO).unwrap();
    }
    let svc = Service::open(data.path()).unwrap();
    let library = svc
        .execute(
            "library.add",
            json!({"name":"进度测试","root":photos.path()}),
        )
        .unwrap();
    let id = library["id"].as_str().unwrap();
    svc.execute("library.scan", json!({"library_id":id}))
        .unwrap();

    let run = AtomicBool::new(false);
    let mut ticks = Vec::new();
    let report = svc
        .pregenerate_previews_with_progress(id, PreviewTier::T256, &run, |done, total| {
            ticks.push((done, total));
        })
        .unwrap();
    assert_eq!(report.rendered, 5);
    assert_eq!(ticks.first(), Some(&(0, 5)));
    assert_eq!(ticks.last(), Some(&(5, 5)));
    assert!(ticks.contains(&(4, 5)));
}

#[test]
fn exact_report_includes_a_partial_batch_when_cancelled_and_recovers_on_retry() {
    let data = tempfile::tempdir().unwrap();
    let photos = tempfile::tempdir().unwrap();
    for index in 0..6 {
        fs::write(photos.path().join(format!("p-{index}.ppm")), PHOTO).unwrap();
    }
    let svc = Service::open(data.path()).unwrap();
    let library = svc
        .execute(
            "library.add",
            json!({"name":"中断测试","root":photos.path()}),
        )
        .unwrap();
    let id = library["id"].as_str().unwrap();
    svc.execute("library.scan", json!({"library_id":id}))
        .unwrap();

    let cancel = AtomicBool::new(false);
    let mut updates = vec![];
    let report = svc
        .pregenerate_previews_with_report(id, PreviewTier::T256, &cancel, |report, total| {
            updates.push((report.rendered, report.processed(), total));
            if report.processed() == 2 {
                cancel.store(true, Ordering::Release);
            }
        })
        .unwrap();
    assert_eq!(updates, vec![(0, 0, 6), (1, 1, 6), (2, 2, 6)]);
    assert!(report.cancelled);
    assert_eq!(report.processed(), 2);
    cancel.store(false, Ordering::Release);
    let resumed = svc
        .pregenerate_previews(id, PreviewTier::T256, &cancel)
        .unwrap();
    assert_eq!(
        (resumed.cached, resumed.rendered, resumed.failed),
        (2, 4, 0)
    );
}

#[test]
fn no_local_work_memory_only_and_missing_library_are_distinct() {
    let data = tempfile::tempdir().unwrap();
    let photos = tempfile::tempdir().unwrap();
    let svc = Service::open(data.path()).unwrap();
    let library = svc
        .execute(
            "library.add",
            json!({"name":"缓存测试","root":photos.path()}),
        )
        .unwrap();
    let id = library["id"].as_str().unwrap();
    let run = AtomicBool::new(false);
    let run_grid = |id| svc.pregenerate_previews(id, PreviewTier::T256, &run);
    assert_eq!(run_grid("missing").unwrap_err().code, "E_NOT_FOUND");
    assert_eq!(
        svc.pregenerate_previews(id, PreviewTier::P2560, &run)
            .unwrap_err()
            .code,
        "E_INVALID"
    );
    assert_eq!(run_grid(id).unwrap().skip_reason, Some("no_local_assets"));
    fs::write(photos.path().join("p.ppm"), PHOTO).unwrap();
    svc.execute("library.scan", json!({"library_id":id}))
        .unwrap();
    svc.execute("cache.policy.set", json!({"preview_policy":"memory_only"}))
        .unwrap();
    let skipped = run_grid(id).unwrap();
    assert_eq!(skipped.skip_reason, Some("memory_only"));
    assert_eq!(
        (skipped.skipped, skipped.rendered, skipped.cached),
        (1, 0, 0)
    );
    svc.execute("cache.policy.set", json!({"preview_policy":"automatic"}))
        .unwrap();
    assert_eq!(run_grid(id).unwrap().rendered, 1);
}

#[test]
fn damaged_photo_is_counted_as_an_error_without_stopping_the_rest() {
    let data = tempfile::tempdir().unwrap();
    let photos = tempfile::tempdir().unwrap();
    for name in ["good.ppm", "bad.ppm"] {
        fs::write(photos.path().join(name), PHOTO).unwrap();
    }
    let svc = Service::open(data.path()).unwrap();
    let library = svc
        .execute(
            "library.add",
            json!({"name":"损坏照片","root":photos.path()}),
        )
        .unwrap();
    let id = library["id"].as_str().unwrap();
    svc.execute("library.scan", json!({"library_id":id}))
        .unwrap();
    fs::write(photos.path().join("bad.ppm"), b"invalid photo").unwrap();
    let run = AtomicBool::new(false);
    let result = svc
        .pregenerate_previews(id, PreviewTier::T256, &run)
        .unwrap();
    assert_eq!(
        (result.rendered, result.failed, result.processed()),
        (1, 1, 2)
    );
    fs::write(photos.path().join("bad.ppm"), PHOTO).unwrap();
    let retried = svc
        .pregenerate_previews(id, PreviewTier::T256, &run)
        .unwrap();
    assert_eq!(
        (retried.cached, retried.rendered, retried.failed),
        (1, 1, 0)
    );
}

#[test]
fn storage_probe_command_checks_local_directory_without_saving_source() {
    let data = tempfile::tempdir().unwrap();
    let folder = tempfile::tempdir().unwrap();
    fs::write(folder.path().join("sample.ppm"), PHOTO).unwrap();
    let svc = Service::open(data.path()).unwrap();

    let probed = svc
        .execute(
            "storage.probe",
            json!({
                "name": "",
                "kind": "local",
                "endpoint": folder.path(),
                "remember_credentials": false
            }),
        )
        .unwrap();
    assert_eq!(probed["connected"], true);
    assert_eq!(probed["availability"], "online");
    assert_eq!(svc.execute("storage.list", json!({})).unwrap(), json!([]));
}
