//! Native Windows smoke test. Use a real watcher and a disposable service
//! catalog, without any registered location or images from the user's library.
use super::*;
use base64::Engine;
use std::fs;

#[test]
#[ignore = "requires a filesystem with live Windows change notifications"]
fn indexed_import_does_not_rescan_but_later_external_files_do() {
    let tmp = tempfile::tempdir().unwrap();
    let service = Service::open(tmp.path().join("app")).unwrap();
    let card = tmp.path().join("card");
    let dest = tmp.path().join("library");
    fs::create_dir_all(&card).unwrap();
    fs::create_dir_all(&dest).unwrap();
    let root = dunce::canonicalize(&dest).unwrap();
    let png = base64::engine::general_purpose::STANDARD.decode(
        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="
    ).unwrap();
    fs::write(card.join("sample.png"), &png).unwrap();
    let library = service
        .execute("library.add", json!({"name":"trial","root":root}))
        .unwrap();
    let id = library["id"].as_str().unwrap().to_owned();
    let plan = service.execute("import.plan", json!({
        "source":card, "destination":root, "rules":{"date_basis":"import","subfolder":"example"}
    })).unwrap();

    let (tx, rx) = mpsc::channel();
    let origin = root.clone();
    let events = tx.clone();
    let key = id.clone();
    let mut watcher = notify::recommended_watcher(move |result: notify::Result<notify::Event>| {
        let Ok(event) = result else { return };
        for path in event.paths {
            if relevant(&event.kind, &path, &origin) {
                eprintln!(
                    "Observed {:?} {:?}",
                    event.kind,
                    path.strip_prefix(&origin).unwrap()
                );
                let _ = events.send((key.clone(), Change::classify(&event.kind, &path)));
            }
        }
    })
    .unwrap();
    watcher.watch(&root, RecursiveMode::Recursive).unwrap();
    let mut window = ImportWatch::begin(tx, &id).unwrap();
    let result = service
        .execute(
            "import.execute",
            json!({"plan_id":plan["id"], "library_id":id}),
        )
        .unwrap();
    window.complete(&result);
    drop(window);
    assert_eq!(result["copied"], 1);
    assert_eq!(result["indexing"]["indexed"], 1, "{result}");
    let mut changes = Changes::default();
    let mut queued = false;
    let mut events = 0;
    while let Ok((_, event)) = rx.recv_timeout(Duration::from_millis(400)) {
        if matches!(event, Change::Added(_)) {
            events += 1;
        }
        queued = changes.observe(event);
    }
    assert!(events > 0, "did not receive file notifications");
    assert!(
        !queued,
        "own import scheduled an unnecessary full library scan"
    );

    fs::write(root.join("outside.png"), png).unwrap();
    let (_, event) = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("external change");
    let mut external = Changes::default();
    assert!(external.observe(event));
    assert!(external.due().is_some());
}
