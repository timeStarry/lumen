//! Import from a card into a WebDAV library through the service, against a loopback
//! server that honours no-overwrite. Never contacts a real NAS.
use neb_service::Service;
use serde_json::json;
use std::{
    collections::HashMap,
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
    thread,
};

type Store = Arc<Mutex<HashMap<String, Vec<u8>>>>;

fn serve_with_mode(allow_overwrite: bool, forbid_root_write: bool) -> (String, Store) {
    let (endpoint, store, _) = counted_server(allow_overwrite, forbid_root_write);
    (endpoint, store)
}

fn counted_server(
    allow_overwrite: bool,
    forbid_root_write: bool,
) -> (String, Store, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let store: Store = Arc::default();
    let shared = store.clone();
    let connections = Arc::new(AtomicUsize::new(0));
    let accepted = connections.clone();
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            accepted.fetch_add(1, Ordering::SeqCst);
            let store = shared.clone();
            thread::spawn(move || handle(stream, &store, allow_overwrite, forbid_root_write));
        }
    });
    (format!("http://127.0.0.1:{port}/dav/"), store, connections)
}

fn handle(mut stream: TcpStream, store: &Store, allow_overwrite: bool, forbid_root_write: bool) {
    let mut data = Vec::new();
    let mut buffer = [0u8; 8192];
    let end = loop {
        match stream.read(&mut buffer) {
            Ok(0) | Err(_) => return,
            Ok(n) => data.extend_from_slice(&buffer[..n]),
        }
        if let Some(i) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
    };
    let head = String::from_utf8_lossy(&data[..end]).to_string();
    let mut lines = head.lines();
    let mut first = lines.next().unwrap().split(' ');
    let method = first.next().unwrap().to_owned();
    let path = first.next().unwrap().to_owned();
    let headers: HashMap<String, String> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_owned()))
        .collect();
    let length: usize = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let mut body = data[end..].to_vec();
    while body.len() < length {
        let n = stream.read(&mut buffer).unwrap_or(0);
        if n == 0 {
            break;
        }
        body.extend_from_slice(&buffer[..n]);
    }
    let in_photos = path.starts_with("/dav/photos/");
    let mut files = store.lock().unwrap();
    let head_length = (method == "HEAD").then(|| files.get(&path).map_or(0, Vec::len));
    let (status, reply): (&str, Vec<u8>) = match method.as_str() {
        "PROPFIND" if path == "/dav/photos/" || path == "/dav/photos" => {
            ("207 Multi-Status", vec![])
        }
        "HEAD" => (
            if files.contains_key(&path) {
                "200 OK"
            } else {
                "404 Not Found"
            },
            vec![],
        ),
        "GET" => match files.get(&path) {
            Some(bytes) => ("200 OK", bytes.clone()),
            None => ("404 Not Found", vec![]),
        },
        "DELETE" => {
            files.remove(&path);
            ("204 No Content", vec![])
        }
        "MKCOL" if forbid_root_write && !in_photos => ("403 Forbidden", vec![]),
        "MKCOL" => ("201 Created", vec![]),
        "PUT" if forbid_root_write && !in_photos => ("403 Forbidden", vec![]),
        "PUT" if !allow_overwrite && files.contains_key(&path) => {
            ("412 Precondition Failed", vec![])
        }
        "PUT" => {
            files.insert(path, body);
            ("201 Created", vec![])
        }
        "MOVE" => {
            let destination = headers["destination"]
                .splitn(4, '/')
                .nth(3)
                .map(|p| format!("/{p}"))
                .unwrap();
            if !allow_overwrite && files.contains_key(&destination) {
                ("412 Precondition Failed", vec![])
            } else {
                let bytes = files.remove(&path).unwrap_or_default();
                files.insert(destination, bytes);
                ("201 Created", vec![])
            }
        }
        _ => ("405 Method Not Allowed", vec![]),
    };
    drop(files);
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        head_length.unwrap_or(reply.len())
    );
    let _ = stream.write_all(&reply);
}

#[test]
fn card_imports_into_a_nas_library_auto_verifying_prefix_write_safety() {
    let (endpoint, store) = serve_with_mode(false, true);
    let data = tempfile::tempdir().unwrap();
    let card = tempfile::tempdir().unwrap();
    fs::create_dir_all(card.path().join("DCIM/100")).unwrap();
    fs::write(card.path().join("DCIM/100/a.jpg"), b"jpeg bytes").unwrap();
    let svc = Service::open(data.path()).unwrap();
    let source = svc
        .execute(
            "storage.add",
            json!({"name":"NAS","kind":"webdav","endpoint":endpoint,"username":"u","password":"p","remember_credentials":false}),
        )
        .unwrap();
    let library = svc
        .execute(
            "library.add",
            json!({"name":"NAS 照片","storage_id":source["id"],"prefix":"photos"}),
        )
        .unwrap();
    let listed = svc.execute("storage.list", json!({})).unwrap();
    assert_eq!(listed[0]["write_capability"], "unverified");
    // A failed root write must not probe the first registered library implicitly.
    let root = svc
        .execute("storage.write_check", json!({"id":source["id"]}))
        .unwrap();
    assert!(root.get("prefix").is_none(), "empty root prefix is omitted");
    assert_eq!(root["write_capability"], "unverified");
    assert_eq!(
        svc.execute("library.list", json!({})).unwrap()[0]["write_capability"],
        "unverified"
    );
    for ambiguous in [
        json!({"id":source["id"], "library_id":library["id"], "prefix":"other"}),
        json!({"id":source["id"], "prefix":false}),
        json!({"id":source["id"], "library_id":null}),
    ] {
        assert_eq!(
            svc.execute("storage.write_check", ambiguous)
                .unwrap_err()
                .code,
            "E_INVALID"
        );
    }
    let rules = json!({"date_basis":"import","subfolder":"Z8"});
    let plan = svc
        .execute(
            "import.plan",
            json!({"source":card.path(),"library_id":library["id"],"rules":rules}),
        )
        .unwrap();
    assert_eq!(plan["write_capability"], "unverified");
    assert!(store.lock().unwrap().is_empty(), "planning never writes");
    // Executing automatically verifies safe no-overwrite inside `photos/` without
    // requiring a separate manual jump to Locations, even when root `/dav/` is read-only.
    let result = svc
        .execute(
            "import.execute",
            json!({"plan_id":plan["id"],"library_id":library["id"]}),
        )
        .unwrap();
    assert_eq!(result["copied"], 1, "{result}");
    assert_eq!(result["indexing"]["indexed"], 1);
    let day = plan["import_day"].as_str().unwrap();
    let key = format!("photos/Z8/{day}/a.jpg");
    assert_eq!(store.lock().unwrap().len(), 1, "test object removed");
    assert_eq!(store.lock().unwrap()[&format!("/dav/{key}")], b"jpeg bytes");
    let libraries = svc.execute("library.list", json!({})).unwrap();
    assert_eq!(libraries[0]["write_capability"], "verified");
    assert_eq!(
        svc.execute("storage.list", json!({})).unwrap()[0]["write_capability"],
        "unverified"
    );
    // The library lists the published photo at its location key, tagged by batch.
    let assets = svc
        .execute(
            "asset.list",
            json!({"library_id":library["id"],"import_batch_id":result["batch"]["id"]}),
        )
        .unwrap();
    assert_eq!(assets["total"], 1);
    assert_eq!(assets["items"][0]["key"], key);
    assert_eq!(result["batch"]["asset_count"], 1);
    // A second plan sees the stored hash and skips without any download.
    let again = svc
        .execute(
            "import.plan",
            json!({"source":card.path(),"library_id":library["id"],"rules":rules}),
        )
        .unwrap();
    assert_eq!(again["duplicate_count"], 1);
    assert_eq!(again["write_capability"], "verified");
    assert!(
        card.path().join("DCIM/100/a.jpg").exists(),
        "card originals retained"
    );
}

#[test]
fn nas_import_refuses_unsafe_overwriting_server_before_uploading_any_photo() {
    let (endpoint, store) = serve_with_mode(true, false);
    let data = tempfile::tempdir().unwrap();
    let card = tempfile::tempdir().unwrap();
    fs::write(card.path().join("a.jpg"), b"jpeg bytes").unwrap();
    let svc = Service::open(data.path()).unwrap();
    let source = svc
        .execute(
            "storage.add",
            json!({"name":"Unsafe NAS","kind":"webdav","endpoint":endpoint,"username":"u","password":"p","remember_credentials":false}),
        )
        .unwrap();
    let library = svc
        .execute(
            "library.add",
            json!({"name":"Unsafe 照片","storage_id":source["id"],"prefix":"photos"}),
        )
        .unwrap();
    let plan = svc
        .execute(
            "import.plan",
            json!({"source":card.path(),"library_id":library["id"],"rules":{"date_basis":"none"}}),
        )
        .unwrap();
    let refused = svc
        .execute(
            "import.execute",
            json!({"plan_id":plan["id"],"library_id":library["id"]}),
        )
        .unwrap_err();
    assert_eq!(refused.code, "E_UNSUPPORTED");
    assert!(
        store.lock().unwrap().is_empty(),
        "probe object must be cleaned up and zero user photos uploaded"
    );
}

#[test]
fn mismatched_library_or_invalid_subset_is_rejected_before_probing_writes() {
    let (endpoint, store) = serve_with_mode(false, false);
    let data = tempfile::tempdir().unwrap();
    let card = tempfile::tempdir().unwrap();
    fs::write(card.path().join("A.jpg"), b"photo").unwrap();
    let svc = Service::open(data.path()).unwrap();
    let source = svc
        .execute(
            "storage.add",
            json!({"name":"NAS","kind":"webdav","endpoint":endpoint,"remember_credentials":false}),
        )
        .unwrap();
    let add_library = |folder: &str| {
        svc.execute(
            "library.add",
            json!({"name":folder,"storage_id":source["id"],"prefix":folder}),
        )
        .unwrap()
    };
    let photos = add_library("photos");
    let other = add_library("other");
    let plan = svc
        .execute(
            "import.plan",
            json!({"source":card.path(),"library_id":photos["id"]}),
        )
        .unwrap();
    for request in [
        json!({"plan_id":plan["id"],"library_id":other["id"]}),
        json!({"plan_id":plan["id"],"library_id":photos["id"],"selected_sources":[]}),
        json!({"plan_id":plan["id"],"library_id":photos["id"],"selected_sources":["A.jpg","typo"]}),
        json!({"plan_id":plan["id"],"library_id":photos["id"],"backup_destination":data.path()}),
        json!({"plan_id":plan["id"],"library_id":photos["id"],"include_likely_duplicates":"true"}),
        json!({"plan_id":"unknown","library_id":photos["id"]}),
        json!({"plan_id":plan["id"]}),
    ] {
        let error = svc.execute("import.execute", request).unwrap_err();
        assert_eq!(error.code, "E_INVALID", "{error:?}");
        assert!(store.lock().unwrap().is_empty());
        let libraries = svc.execute("library.list", json!({})).unwrap();
        assert!(libraries
            .as_array()
            .unwrap()
            .iter()
            .all(|library| library["write_capability"] == "unverified"));
        assert_eq!(svc.execute("import.history", json!({})).unwrap(), json!([]));
        assert_eq!(
            svc.execute("import.status", json!({})).unwrap()["active"],
            false
        );
    }
    let result = svc
        .execute(
            "import.execute",
            json!({
                "plan_id":plan["id"],"library_id":photos["id"], "selected_sources":["A.jpg"]
            }),
        )
        .unwrap();
    assert_eq!(result["copied"], 1);
    assert_eq!(store.lock().unwrap()["/dav/photos/A.jpg"], b"photo");
    assert_eq!(
        svc.execute(
            "import.execute",
            json!({
                "plan_id":plan["id"],"library_id":photos["id"]
            })
        )
        .unwrap_err()
        .code,
        "E_INVALID"
    );
}

#[test]
fn publishing_a_deleted_key_replaces_the_digest_and_ordinary_cache_even_at_the_same_size() {
    use sha2::{Digest, Sha256};

    let (endpoint, store) = serve_with_mode(false, true);
    let data = tempfile::tempdir().unwrap();
    let card = tempfile::tempdir().unwrap();
    let photo = card.path().join("mountain.jpg");
    let svc = Service::open(data.path()).unwrap();
    let catalog = neb_core::Core::open(data.path().join("catalog")).unwrap();
    let source = svc
        .execute(
            "storage.add",
            json!({
                "name":"NAS", "kind":"webdav", "endpoint":endpoint,
                "username":"u", "password":"p", "remember_credentials":false
            }),
        )
        .unwrap();
    let library = svc
        .execute(
            "library.add",
            json!({
                "name":"NAS", "storage_id":source["id"], "prefix":"photos"
            }),
        )
        .unwrap();
    let plan = |deduplicate: bool| {
        svc.execute(
            "import.plan",
            json!({
                "source":card.path(), "library_id":library["id"], "deduplicate":deduplicate
            }),
        )
        .unwrap()
    };
    let import = || {
        let result = svc
            .execute(
                "import.execute",
                json!({
                    "plan_id":plan(false)["id"], "library_id":library["id"]
                }),
            )
            .unwrap();
        assert_eq!(result["copied"], 1, "{result}");
        assert_eq!(result["indexing"]["indexed"], 1, "{result}");
        let assets = svc
            .execute("asset.list", json!({"library_id":library["id"]}))
            .unwrap();
        assert_eq!(assets["total"], 1);
        assets["items"][0].clone()
    };
    let mut original = Vec::new();
    image::codecs::jpeg::JpegEncoder::new(&mut original)
        .encode(&[12, 36, 54], 1, 1, image::ExtendedColorType::Rgb8)
        .unwrap();
    // Valid JPEGs differing by one trailing byte have equal file lengths.
    original.push(0);
    fs::write(&photo, &original).unwrap();
    let first = import();
    let id = first["id"].as_str().unwrap();
    svc.execute("asset.rate", json!({"id":id,"rating":4}))
        .unwrap();
    svc.execute("asset.fetch_original", json!({"id":id}))
        .unwrap();
    let revision = catalog.asset_fingerprint(id).unwrap();
    let path = format!("/dav/{}", first["key"].as_str().unwrap());
    let mut previous = original.clone();
    for (step, pinned) in [(1, false), (2, true)] {
        if pinned {
            svc.execute("asset.offline.set", json!({"id":id,"pinned":true}))
                .unwrap();
        }
        // External deletion without a rescan leaves a stale, non-missing row.
        assert_eq!(store.lock().unwrap().remove(&path).unwrap(), previous);
        let mut current = original.clone();
        *current.last_mut().unwrap() = step;
        fs::write(&photo, &current).unwrap();
        let next = import();
        assert_eq!(next["id"], id);
        assert_eq!(next["rating"], 4);
        assert_ne!(catalog.asset_fingerprint(id).unwrap(), revision);
        assert_eq!(
            catalog.asset_sha256(id).unwrap(),
            Some(hex::encode(Sha256::digest(&current)))
        );
        assert!(!catalog.original_revision_current(id).unwrap());
        assert_eq!(plan(true)["duplicate_count"], 1);
        fs::write(&photo, &previous).unwrap();
        assert_eq!(plan(true)["duplicate_count"], 0);

        if pinned {
            let snapshot = catalog.original_snapshot(id).unwrap().unwrap();
            svc.execute("asset.offline.set", json!({"id":id,"pinned":true}))
                .unwrap();
            assert_eq!(catalog.original_snapshot(id).unwrap().unwrap(), snapshot);
            assert_eq!(
                snapshot["_cache_sha256"],
                hex::encode(Sha256::digest(&previous))
            );
        }
        let exported = data.path().join(format!("output-{step}.jpg"));
        svc.execute(
            "asset.export_original",
            json!({"id":id, "destination":exported}),
        )
        .unwrap();
        assert_eq!(
            fs::read(&exported).unwrap(),
            if pinned { &previous } else { &current }.as_slice()
        );
        if pinned {
            assert_eq!(
                svc.execute("asset.get", json!({"id":id})).unwrap()["cache_update_available"],
                true
            );
        } else {
            svc.execute("asset.fetch_original", json!({"id":id}))
                .unwrap();
        }
        previous = current;
    }
}

#[test]
fn selected_remote_duplicates_must_still_match_the_catalog_before_any_network_access() {
    let (endpoint, store, connections) = counted_server(false, true);
    let data = tempfile::tempdir().unwrap();
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    fs::write(first.path().join("mountain.jpg"), b"first").unwrap();
    fs::write(second.path().join("mountain.jpg"), b"other").unwrap();
    let cli = Service::open(data.path()).unwrap();
    let source = cli
        .execute(
            "storage.add",
            json!({"name":"NAS","kind":"webdav","endpoint":endpoint,"remember_credentials":false}),
        )
        .unwrap();
    let library = cli
        .execute(
            "library.add",
            json!({"name":"Album","storage_id":source["id"],"prefix":"photos"}),
        )
        .unwrap();
    let library_id = library["id"].as_str().unwrap();
    // Only the publishing instance has session credentials. A stale plan
    // must be rejected even before requesting credentials on the desktop.
    let desktop = Service::open(data.path()).unwrap();
    let plan = |service: &Service, card: &tempfile::TempDir, deduplicate: bool| {
        service
            .execute(
                "import.plan",
                json!({"source":card.path(),"library_id":library_id,"deduplicate":deduplicate}),
            )
            .unwrap()
    };
    let publish = |card: &tempfile::TempDir| {
        let result = cli
            .execute(
                "import.execute",
                json!({"plan_id":plan(&cli,card,false)["id"],"library_id":library_id}),
            )
            .unwrap();
        assert_eq!(result["copied"], 1, "{result}");
        assert_eq!(result["indexing"]["indexed"], 1, "{result}");
    };
    let expect_conflict = |service: &Service, review: &serde_json::Value, only: Option<&str>| {
        let history = service.execute("import.history", json!({})).unwrap();
        let before = connections.load(Ordering::SeqCst);
        let error = service
            .execute(
                "import.execute",
                json!({
                    "plan_id":review["id"], "library_id":library_id,
                    "selected_sources":only.map(|key| [key])
                }),
            )
            .unwrap_err();
        assert_eq!(error.code, "E_CONFLICT", "{error:?}");
        assert_eq!(connections.load(Ordering::SeqCst), before);
        assert_eq!(
            service.execute("import.history", json!({})).unwrap(),
            history
        );
        assert_eq!(
            service.execute("import.status", json!({})).unwrap()["active"],
            false
        );
    };

    publish(&first);
    fs::write(first.path().join("new.jpg"), b"new").unwrap();
    let review = plan(&desktop, &first, true);
    let selected = plan(&cli, &first, true);
    assert_eq!(review["duplicate_count"], 1);
    assert_eq!(selected["duplicate_count"], 1);
    let path = "/dav/photos/mountain.jpg";
    assert_eq!(store.lock().unwrap().remove(path).unwrap(), b"first");
    publish(&second);
    expect_conflict(&desktop, &review, None);
    expect_conflict(&cli, &selected, Some("mountain.jpg"));
    assert_eq!(
        fs::read(first.path().join("mountain.jpg")).unwrap(),
        b"first"
    );
    assert_eq!(store.lock().unwrap()[path], b"other");

    // A rejected preflight does not consume the plan. The stale unchecked
    // match must not prevent uploading the independent selection.
    let subset = cli
        .execute(
            "import.execute",
            json!({"plan_id":selected["id"],"library_id":library_id,"selected_sources":["new.jpg"]}),
        )
        .unwrap();
    assert_eq!(subset["copied"], 1, "{subset}");
    assert_eq!(subset["skipped_unselected"], 1);
    assert_eq!(store.lock().unwrap()["/dav/photos/new.jpg"], b"new");
    assert_eq!(store.lock().unwrap()[path], b"other");

    // A valid match may be at a different key from the proposed filename.
    let renamed = tempfile::tempdir().unwrap();
    fs::write(renamed.path().join("different.jpg"), b"other").unwrap();
    let current = plan(&cli, &renamed, true);
    assert_eq!(current["duplicate_count"], 1);
    let result = cli
        .execute(
            "import.execute",
            json!({"plan_id":current["id"],"library_id":library_id}),
        )
        .unwrap();
    assert_eq!(result["duplicates"], 1, "{result}");
    assert_eq!(result["items"][0]["destination"], "photos/mountain.jpg");

    // A scan can also mark the exact row missing, then rediscover the key
    // without a verified digest. Neither state proves the reviewed match.
    let pending = plan(&cli, &second, true);
    assert_eq!(pending["duplicate_count"], 1);
    let catalog = neb_core::Core::open(data.path().join("catalog")).unwrap();
    catalog
        .finish_remote_scan(library_id, &["photos/new.jpg".into()])
        .unwrap();
    expect_conflict(&cli, &pending, None);
    let (asset, _) = catalog
        .register_remote_asset_status(library_id, "photos/mountain.jpg", "rediscovered.jpg", 5)
        .unwrap();
    assert_eq!(catalog.asset_sha256(&asset.id).unwrap(), None);
    expect_conflict(&cli, &pending, None);
}

#[test]
fn a_saved_connection_change_prevents_the_old_plan_from_probing_or_uploading() {
    // Any TCP connection would be an error. A failed write probe can clean
    // up its object, so checking only a server's final directory is weaker.
    let sentinel = TcpListener::bind("127.0.0.1:0").unwrap();
    sentinel.set_nonblocking(true).unwrap();
    let endpoint = format!("http://{}/dav/", sentinel.local_addr().unwrap());
    let data = tempfile::tempdir().unwrap();
    let card = tempfile::tempdir().unwrap();
    fs::write(card.path().join("A.jpg"), b"photo").unwrap();
    let desktop = Service::open(data.path()).unwrap();
    let cli = Service::open(data.path()).unwrap();
    let source = desktop
        .execute(
            "storage.add",
            json!({"name":"Photos","kind":"webdav","endpoint":endpoint,
            "remember_credentials":false, "username":"first-account","password":"synthetic-first"}),
        )
        .unwrap();
    let library = desktop
        .execute(
            "library.add",
            json!({"name":"Album","storage_id":source["id"],"prefix":"photos"}),
        )
        .unwrap();
    let plan = desktop
        .execute(
            "import.plan",
            json!({"source":card.path(),"library_id":library["id"]}),
        )
        .unwrap();
    let new_source = cli
        .execute(
            "storage.add",
            json!({"name":"Photos","kind":"webdav","endpoint":endpoint,
            "remember_credentials":false, "username":"first-account","password":"synthetic-second",
            "expected_id":source["id"], "expected_revision":source["revision"]}),
        )
        .unwrap();
    assert_ne!(source["revision"], new_source["revision"]);
    assert_eq!(library["source_revision"], source["revision"]);
    let out = data.path().join("untouched.jpg");
    for (command, params) in [
        (
            "storage.check",
            json!({"id":source["id"],"expected_revision":source["revision"]}),
        ),
        (
            "storage.browse",
            json!({"id":source["id"],"expected_revision":source["revision"]}),
        ),
        (
            "storage.fetch",
            json!({"id":source["id"],"key":"A.jpg","destination":out,"expected_revision":source["revision"]}),
        ),
        (
            "storage.write_check",
            json!({"id":source["id"],"expected_revision":source["revision"]}),
        ),
        (
            "storage.write_check",
            json!({"id":source["id"],"library_id":library["id"],"expected_prefix":"other"}),
        ),
        (
            "import.plan",
            json!({"library_id":library["id"],"source":card.path(),"expected_revision":source["revision"]}),
        ),
        (
            "import.plan",
            json!({"library_id":library["id"],"source":card.path(),"expected_prefix":"other"}),
        ),
    ] {
        let error = desktop.execute(command, params).unwrap_err();
        assert_eq!(error.code, "E_CONFLICT", "{command}: {error:?}");
    }
    assert!(!out.exists());
    let error = desktop
        .execute(
            "import.execute",
            json!({"plan_id":plan["id"],"library_id":library["id"]}),
        )
        .unwrap_err();
    assert_eq!(error.code, "E_CONFLICT", "{error:?}");
    assert!(error.message.contains("review the import plan again"));
    assert_eq!(
        sentinel.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    assert_eq!(
        desktop.execute("import.history", json!({})).unwrap(),
        json!([])
    );
    assert_eq!(
        desktop.execute("import.status", json!({})).unwrap()["active"],
        false
    );
    assert_eq!(fs::read(card.path().join("A.jpg")).unwrap(), b"photo");
}
