use super::*;
use std::{
    fs,
    path::Path,
    sync::{mpsc, TryLockError},
    thread,
    time::{Duration, Instant},
};

fn fixture(root: &Path) -> (Service, Value, Value) {
    let service = Service::open(root.join("app")).unwrap();
    let source = root.join("card");
    let destination = root.join("library");
    fs::create_dir(&source).unwrap();
    fs::create_dir(&destination).unwrap();
    fs::write(source.join("NEW.NEF"), b"test photo").unwrap();
    let library = service
        .execute("library.add", json!({"name":"Library","root":destination}))
        .unwrap();
    let request = json!({"source":source,"destination":destination,"library_id":library["id"]});
    let plan = service.execute("import.plan", request.clone()).unwrap();
    let receipt = service
        .execute(
            "import.execute",
            json!({"plan_id":plan["id"],"library_id":library["id"]}),
        )
        .unwrap();
    assert_eq!(receipt["copied"], 1);
    assert_eq!(receipt["batch"]["asset_count"], 1);
    (service, request, receipt)
}

#[test]
fn history_finishes_while_a_real_scan_holds_ingest_waiting_for_storage() {
    const TIMEOUT: Duration = Duration::from_secs(10);
    let temp = tempfile::tempdir().unwrap();
    let (service, mut request, receipt) = fixture(temp.path());
    request["scan_id"] = json!("blocked");
    // No timing assumptions about disk speed: the worker cannot finish until
    // the test releases this guard or sends a cancellation.
    thread::scope(|scope| {
        let registry = service.storage.lock().unwrap();
        let scanner = scope.spawn(|| service.execute("import.plan", request));
        let started = Instant::now();
        while !matches!(service.ingest.try_lock(), Err(TryLockError::WouldBlock)) {
            assert!(started.elapsed() < TIMEOUT);
            thread::yield_now();
        }
        let (tx, rx) = mpsc::channel();
        let app = &service;
        scope.spawn(move || {
            let now = Instant::now();
            let summary = app.execute("import.history", json!({"summary":true}));
            let full = app.execute("import.history", json!({}));
            let _ = tx.send((summary, full, now.elapsed()));
        });
        let done = rx.recv_timeout(TIMEOUT);
        let cancel = service
            .execute("import.plan.cancel", json!({"scan_id":"blocked"}))
            .unwrap();
        drop(registry);
        let cancelled = scanner.join().unwrap().unwrap_err();
        assert_eq!(cancel["status"], "stopping");
        assert_eq!(cancelled.code, "E_CANCELLED");
        let (summary, full, elapsed) =
            done.expect("history waited for the scanning device or ingest mutex");
        eprintln!("summary + full history while ingest and storage held: {elapsed:?}");
        let summary = summary.unwrap();
        let full = full.unwrap();
        assert_eq!(summary[0]["batch"], receipt["batch"]);
        assert_eq!(summary[0]["library_id"], receipt["library_id"]);
        assert_eq!(summary[0]["items"], json!([]));
        assert_eq!(summary[0]["receipt_counts"]["copied"], 1);
        assert_eq!(full[0]["items"], receipt["items"]);
        assert!(full[0].get("batch").is_none());
        assert!(full[0].get("receipt_counts").is_none());
    });
}

#[test]
fn optional_links_require_live_catalog_rows_and_never_block_journal_recovery() {
    let temp = tempfile::tempdir().unwrap();
    let (service, _, receipt) = fixture(temp.path());
    let summary = || {
        service
            .execute("import.history", json!({"summary":true}))
            .unwrap()
    };
    let connection =
        rusqlite::Connection::open(temp.path().join("app/catalog/catalog.sqlite3")).unwrap();
    let id = receipt["id"].as_str().unwrap();
    assert_eq!(summary()[0]["batch"]["id"], id);
    // The service must not infer the link from a destination path or reuse a
    // stale cached link after a hidden, removed, or changed library.
    for sql in [
        "UPDATE libraries SET hidden=1",
        "UPDATE libraries SET hidden=0; UPDATE import_batches SET source='other'",
        "ALTER TABLE import_batches RENAME TO unavailable",
    ] {
        connection.execute_batch(sql).unwrap();
        let history = summary();
        assert_eq!(history[0]["id"], id);
        assert_eq!(history[0]["receipt_counts"]["total"], 1);
        assert!(history[0].get("batch").is_none());
        assert!(history[0].get("library_id").is_none());
    }
}

fn receipt(n: usize, status: &str) -> Value {
    json!({
        "source":format!("card/DCIM/IMG_{n}.NEF"),
        "destination":format!("album/IMG_{n}.NEF"),
        "size":2048, "status":status, "sha256":"a".repeat(64),
        "error":(status=="failed").then_some("read failed")
    })
}

fn large_history(count: usize) -> Value {
    let items: Vec<_> = (0..count).map(|n| receipt(n, "copied")).collect();
    json!({
        "id":"legacy-id", "plan_id":"p", "source":"card", "destination":"photos",
        "status":"completed", "started_at":"2026-12-01", "originals_retained":true,
        "total":count, "copied":count, "duplicates":0, "failed":0, "items":items,
    })
}

#[test]
fn summary_retains_failures_and_counts_actual_receipts_including_unknown_states() {
    let temp = tempfile::tempdir().unwrap();
    let service = Service::open(temp.path()).unwrap();
    let path = temp.path().join("ingest/imports/job.json");
    let mut job = large_history(1);
    for status in ["duplicate", "likely_duplicate", "failed", "unknown"] {
        job["items"]
            .as_array_mut()
            .unwrap()
            .push(receipt(2, status));
    }
    job["backup_errors"] = json!(["backup offline"]);
    fs::write(&path, job.to_string()).unwrap();
    let summary = service
        .execute("import.history", json!({"summary":true}))
        .unwrap();
    let row = &summary[0];
    assert_eq!(row["items"], json!([receipt(2, "failed")]));
    assert_eq!(row["backup_errors"], job["backup_errors"]);
    assert_eq!(row["duplicates"], 0);
    assert_eq!(row["total"], 1);
    assert_eq!(
        row["receipt_counts"],
        json!({
            "total":5,"copied":1,"duplicate":1,"likely_duplicate":1,"failed":1
        })
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), job.to_string());
    assert_eq!(
        service
            .execute("import.history", json!({"summary":"yes"}))
            .unwrap_err()
            .code,
        "E_INVALID"
    );
    fs::write(&path, b"not valid json").unwrap();
    assert!(service
        .execute("import.history", json!({"summary":true}))
        .is_err());
    fs::write(&path, job.to_string()).unwrap();
    let full = service
        .execute("import.history", json!({"summary":false}))
        .unwrap();
    assert_eq!(full[0]["items"], job["items"]);
}

#[test]
fn ten_thousand_successes_do_not_cross_the_summary_ipc_boundary() {
    let temp = tempfile::tempdir().unwrap();
    let service = Service::open(temp.path()).unwrap();
    let path = temp.path().join("ingest/imports/job.json");
    fs::write(&path, large_history(10_000).to_string()).unwrap();
    let read = |summary| {
        let now = Instant::now();
        let result = service
            .execute("import.history", json!({"summary":summary}))
            .unwrap();
        let bytes = serde_json::to_vec(&result).unwrap().len();
        eprintln!(
            "10k history summary={summary}: {bytes} IPC bytes in {:?}",
            now.elapsed()
        );
        (bytes, result)
    };
    let (compact, results) = read(true);
    assert_eq!(results[0]["receipt_counts"]["copied"], 10_000);
    assert_eq!(results[0]["items"], json!([]));
    let (full, _) = read(false);
    assert!(compact < full / 100);
}
