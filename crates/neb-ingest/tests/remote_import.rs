//! Remote import against a loopback WebDAV stand-in that honours no-overwrite.
#[path = "remote_import/source_identity.rs"]
mod source_identity;

use neb_ingest::{ExecuteOptions, IngestService, KnownAsset, OrganizeRules};
use neb_storage::{RemoteWriter, StorageRegistry};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::{Arc, Mutex},
    thread,
};

type Store = Arc<Mutex<HashMap<String, Vec<u8>>>>;

fn serve() -> (String, Store) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let store: Store = Arc::default();
    let shared = store.clone();
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let store = shared.clone();
            thread::spawn(move || handle(stream, &store));
        }
    });
    (format!("http://127.0.0.1:{port}/dav/"), store)
}

fn handle(mut stream: TcpStream, store: &Store) {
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
    let mut files = store.lock().unwrap();
    let head_length = (method == "HEAD").then(|| files.get(&path).map_or(0, Vec::len));
    let (status, reply): (&str, Vec<u8>) = match method.as_str() {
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
        "MKCOL" => ("201 Created", vec![]),
        "PUT" if files.contains_key(&path) => ("412 Precondition Failed", vec![]),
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
            if files.contains_key(&destination) {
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

fn sha(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn remote_fixture() -> (tempfile::TempDir, IngestService, RemoteWriter, Store) {
    let (endpoint, store) = serve();
    let state = tempfile::tempdir().unwrap();
    let mut registry = StorageRegistry::open(state.path()).unwrap();
    let id = registry
        .add(
            serde_json::from_value(serde_json::json!({
                "name":"NAS","kind":"webdav","endpoint":endpoint,"remember_credentials":false
            }))
            .unwrap(),
        )
        .unwrap()
        .id;
    let service = IngestService::open(state.path()).unwrap();
    (state, service, registry.open_writer(&id).unwrap(), store)
}

#[test]
fn remote_subset_uploads_its_own_copy_if_the_planned_original_was_not_selected() {
    let (_state, mut ingest, writer, store) = remote_fixture();
    let card = tempfile::tempdir().unwrap();
    let rules = OrganizeRules::from_legacy_layout("preserve").unwrap();
    for name in ["A.NEF", "B.NEF"] {
        fs::write(card.path().join(name), b"same bytes").unwrap();
    }
    let plan = ingest
        .plan_remote(
            card.path(),
            writer.location_id(),
            "photos",
            &rules,
            true,
            &[],
        )
        .unwrap();
    assert_eq!(plan.items[1].status, "duplicate");
    let result = ingest
        .execute_remote_with_options(
            &plan.id,
            &writer,
            ExecuteOptions {
                selected_sources: Some(HashSet::from(["B.NEF".into()])),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(
        (result.copied, result.duplicates, result.skipped_unselected),
        (1, 0, 1)
    );
    assert_eq!(store.lock().unwrap()["/dav/photos/B.NEF"], b"same bytes");
    assert!(ingest.execute_remote(&plan.id, &writer, false).is_err());
}

#[test]
fn failed_first_upload_does_not_create_phantom_duplicates_or_hide_different_middles() {
    let (_state, mut ingest, writer, store) = remote_fixture();
    let card = tempfile::tempdir().unwrap();
    let rules = OrganizeRules::from_legacy_layout("preserve").unwrap();
    let mut payload = vec![0; 256 * 1024];
    for name in ["A.NEF", "B.NEF"] {
        fs::write(card.path().join(name), &payload).unwrap();
    }
    payload[128 * 1024] = 1;
    fs::write(card.path().join("C.NEF"), &payload).unwrap();
    let plan = ingest
        .plan_remote(
            card.path(),
            writer.location_id(),
            "photos",
            &rules,
            true,
            &[],
        )
        .unwrap();
    assert_eq!(plan.duplicate_count, 1);
    fs::write(card.path().join("A.NEF"), b"changed").unwrap();
    let result = ingest.execute_remote(&plan.id, &writer, false).unwrap();
    assert_eq!(result.status, "partial");
    assert_eq!((result.copied, result.duplicates, result.failed), (2, 0, 1));
    assert_eq!(
        store.lock().unwrap()["/dav/photos/B.NEF"],
        vec![0; 256 * 1024]
    );
    assert_eq!(store.lock().unwrap()["/dav/photos/C.NEF"], payload);
}

#[test]
fn remote_duplicates_are_revalidated_and_included_in_the_local_backup() {
    let (_state, mut ingest, writer, store) = remote_fixture();
    let card = tempfile::tempdir().unwrap();
    let backup = tempfile::tempdir().unwrap();
    let rules = OrganizeRules::from_legacy_layout("preserve").unwrap();
    let known = [KnownAsset {
        key: "photos/known.NEF".into(),
        size: 5,
        sha256: Some(sha(b"known")),
        filename: "known.NEF".into(),
        captured_at: String::new(),
    }];
    store
        .lock()
        .unwrap()
        .insert("/dav/photos/known.NEF".into(), b"known".to_vec());
    fs::write(card.path().join("A.NEF"), b"known").unwrap();
    fs::write(card.path().join("B.NEF"), b"copy").unwrap();
    fs::write(card.path().join("C.NEF"), b"copy").unwrap();
    let plan = ingest
        .plan_remote_with_options(
            card.path(),
            writer.location_id(),
            "photos",
            &rules,
            true,
            &known,
            Some(backup.path()),
        )
        .unwrap();
    assert_eq!(plan.duplicate_count, 2);
    let result = ingest.execute_remote(&plan.id, &writer, false).unwrap();
    assert_eq!(
        (result.copied, result.duplicates, result.backup_copied),
        (1, 2, 3)
    );
    for name in ["A.NEF", "B.NEF", "C.NEF"] {
        assert_eq!(
            fs::read(backup.path().join(name)).unwrap(),
            fs::read(card.path().join(name)).unwrap()
        );
    }
    assert_eq!(store.lock().unwrap().len(), 2);

    let plan = ingest
        .plan_remote(
            card.path(),
            writer.location_id(),
            "photos",
            &rules,
            true,
            &known,
        )
        .unwrap();
    fs::write(card.path().join("A.NEF"), b"changed after review").unwrap();
    let result = ingest
        .execute_remote_with_options(
            &plan.id,
            &writer,
            ExecuteOptions {
                selected_sources: Some(HashSet::from(["A.NEF".into()])),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!((result.failed, result.duplicates), (1, 0));
    assert_eq!(store.lock().unwrap().len(), 2);
}

#[test]
fn remote_sidecar_conflict_blocks_the_group_before_the_first_upload() {
    let (_state, mut ingest, writer, store) = remote_fixture();
    let card = tempfile::tempdir().unwrap();
    let rules = OrganizeRules::from_legacy_layout("preserve").unwrap();
    fs::write(card.path().join("A.NEF"), b"new photo").unwrap();
    fs::write(card.path().join("A.XMP"), b"new edits").unwrap();
    let plan = ingest
        .plan_remote(
            card.path(),
            writer.location_id(),
            "photos",
            &rules,
            false,
            &[],
        )
        .unwrap();
    store
        .lock()
        .unwrap()
        .insert("/dav/photos/A.XMP".into(), b"old edits".to_vec());
    let result = ingest.execute_remote(&plan.id, &writer, false).unwrap();
    assert_eq!((result.copied, result.failed), (0, 2));
    assert_eq!(store.lock().unwrap().len(), 1);
    assert_eq!(store.lock().unwrap()["/dav/photos/A.XMP"], b"old edits");
}

#[test]
fn remote_backup_retry_reuses_an_identical_unindexed_xmp_but_blocks_different_edits() {
    let (_state, mut ingest, writer, store) = remote_fixture();
    let card = tempfile::tempdir().unwrap();
    let backup = tempfile::tempdir().unwrap();
    let rules = OrganizeRules::from_legacy_layout("preserve").unwrap();
    let known = [KnownAsset {
        key: "photos/A.NEF".into(),
        size: 5,
        sha256: Some(sha(b"photo")),
        filename: "A.NEF".into(),
        captured_at: String::new(),
    }];
    fs::write(card.path().join("A.NEF"), b"photo").unwrap();
    fs::write(card.path().join("A.XMP"), b"edits").unwrap();
    for (key, payload) in [("A.NEF", b"photo"), ("A.XMP", b"edits")] {
        store
            .lock()
            .unwrap()
            .insert(format!("/dav/photos/{key}"), payload.to_vec());
    }
    let retry = |ingest: &mut IngestService| {
        let plan = ingest
            .plan_remote_with_options(
                card.path(),
                writer.location_id(),
                "photos",
                &rules,
                true,
                &known,
                Some(backup.path()),
            )
            .unwrap();
        assert_eq!(plan.duplicate_count, 1, "no XMP read during planning");
        ingest.execute_remote(&plan.id, &writer, false).unwrap()
    };
    let result = retry(&mut ingest);
    assert_eq!(
        (result.copied, result.duplicates, result.backup_copied),
        (0, 2, 2)
    );
    assert_eq!(fs::read(backup.path().join("A.XMP")).unwrap(), b"edits");
    assert_eq!(fs::read(backup.path().join("A.NEF")).unwrap(), b"photo");
    fs::write(card.path().join("A.XMP"), b"other").unwrap();
    let conflict = retry(&mut ingest);
    assert_eq!(
        (conflict.failed, conflict.copied, conflict.backup_copied),
        (2, 0, 0)
    );
    assert_eq!(store.lock().unwrap().len(), 2);
    assert_eq!(store.lock().unwrap()["/dav/photos/A.XMP"], b"edits");
    assert_eq!(fs::read(backup.path().join("A.XMP")).unwrap(), b"edits");
}

#[test]
fn remote_journal_failure_keeps_the_real_receipts_and_stops_additional_duplicates() {
    let (state, mut ingest, writer, store) = remote_fixture();
    let card = tempfile::tempdir().unwrap();
    let rules = OrganizeRules::from_legacy_layout("preserve").unwrap();
    for name in ["A.NEF", "B.NEF"] {
        fs::write(card.path().join(name), b"same photo").unwrap();
    }
    let plan = ingest
        .plan_remote(
            card.path(),
            writer.location_id(),
            "photos",
            &rules,
            true,
            &[],
        )
        .unwrap();
    let progress = |event: neb_ingest::ImportProgress| {
        if event.done_items == 0 && event.current_file.is_none() && event.status == "running" {
            fs::rename(state.path().join("imports"), state.path().join("saved")).unwrap();
            fs::write(state.path().join("imports"), b"not a directory").unwrap();
        }
    };
    let result = ingest
        .execute_remote_with_options(
            &plan.id,
            &writer,
            ExecuteOptions {
                progress: Some(&progress),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(result.status, "partial");
    assert!(result.journal_error.is_some());
    assert_eq!(
        (result.copied, result.duplicates, result.items.len()),
        (1, 0, 1)
    );
    assert_eq!(
        result.items[0].sha256.as_deref(),
        Some(sha(b"same photo").as_str())
    );
    assert_eq!(store.lock().unwrap()["/dav/photos/A.NEF"], b"same photo");
}

#[test]
fn remote_import_publishes_new_files_and_skips_known_content() {
    let (endpoint, store) = serve();
    let data = tempfile::tempdir().unwrap();
    let card = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    fs::create_dir_all(card.path().join("DCIM/100")).unwrap();
    fs::write(card.path().join("DCIM/100/new.NEF"), b"new raw").unwrap();
    fs::write(card.path().join("DCIM/100/old.NEF"), b"already on nas").unwrap();
    fs::write(card.path().join("DCIM/100/copy.NEF"), b"new raw").unwrap();
    let mut registry = StorageRegistry::open(data.path()).unwrap();
    let id = registry
        .add(
            serde_json::from_value(serde_json::json!({
                "name":"NAS","kind":"webdav","endpoint":endpoint,
                "username":"u","password":"p","remember_credentials":false
            }))
            .unwrap(),
        )
        .unwrap()
        .id;
    let known = [KnownAsset {
        key: "photos/archive/old.NEF".into(),
        size: 14,
        sha256: Some(sha(b"already on nas")),
        filename: "old.NEF".into(),
        captured_at: String::new(),
    }];
    let rules: OrganizeRules =
        serde_json::from_value(serde_json::json!({"date_basis":"import","subfolder":"Z8"}))
            .unwrap();
    let mut ingest = IngestService::open(state.path()).unwrap();
    let plan = ingest
        .plan_remote(card.path(), &id, "photos", &rules, true, &known)
        .unwrap();
    assert!(store.lock().unwrap().is_empty(), "planning never writes");
    store.lock().unwrap().insert(
        "/dav/photos/archive/old.NEF".into(),
        b"already on nas".to_vec(),
    );
    assert_eq!(plan.duplicate_count, 2, "known hash plus in-batch copy");
    assert_eq!(plan.destination_location.as_deref(), Some(id.as_str()));
    let writer = registry.open_writer(&id).unwrap();
    let result = ingest.execute_remote(&plan.id, &writer, false).unwrap();
    assert_eq!((result.copied, result.duplicates, result.failed), (1, 2, 0));
    let day = &plan.import_day;
    // new.NEF and copy.NEF share bytes: whichever is discovered first is published.
    assert_eq!(
        store
            .lock()
            .unwrap()
            .remove("/dav/photos/archive/old.NEF")
            .unwrap(),
        b"already on nas"
    );
    let stored: Vec<(String, Vec<u8>)> = store
        .lock()
        .unwrap()
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    assert_eq!(stored.len(), 1, "no temporary files left: {stored:?}");
    let (key, bytes) = &stored[0];
    assert_eq!(bytes, b"new raw");
    let name = key.rsplit('/').next().unwrap().to_owned();
    assert!(key.starts_with(&format!("/dav/photos/Z8/{day}/")), "{key}");
    // Originals stay on the card; a plan can run only once.
    assert!(card.path().join("DCIM/100/new.NEF").exists());
    assert!(ingest.execute_remote(&plan.id, &writer, false).is_err());

    // Same name, different content: renamed with a hash suffix, never overwritten.
    let other = tempfile::tempdir().unwrap();
    fs::write(other.path().join(&name), b"changed").unwrap();
    let plan = ingest
        .plan_remote(other.path(), &id, "photos", &rules, false, &[])
        .unwrap();
    let result = ingest.execute_remote(&plan.id, &writer, false).unwrap();
    assert_eq!((result.copied, result.failed), (1, 0));
    assert_ne!(result.items[0].destination, key.trim_start_matches("/dav/"));
    assert_eq!(
        &store.lock().unwrap()[key],
        b"new raw",
        "existing file untouched"
    );
    assert_eq!(store.lock().unwrap().len(), 2);
}

#[test]
fn unverified_name_matches_are_skipped_unless_included() {
    let (endpoint, store) = serve();
    let data = tempfile::tempdir().unwrap();
    let card = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    // Minimal TIFF with DateTimeOriginal 2026:10:22 so the capture day is known.
    fs::write(card.path().join("a.tif"), tiff("2026:10:22 08:00:00")).unwrap();
    let size = fs::metadata(card.path().join("a.tif")).unwrap().len();
    let mut registry = StorageRegistry::open(data.path()).unwrap();
    let id = registry
        .add(
            serde_json::from_value(serde_json::json!({
                "name":"NAS","kind":"webdav","endpoint":endpoint,"remember_credentials":false
            }))
            .unwrap(),
        )
        .unwrap()
        .id;
    let known = [KnownAsset {
        key: "old/a.tif".into(),
        size,
        sha256: None,
        filename: "A.TIF".into(),
        captured_at: "2026-10-22T08:00:00.000".into(),
    }];
    let mut ingest = IngestService::open(state.path()).unwrap();
    let rules = OrganizeRules::default();
    let plan = ingest
        .plan_remote(card.path(), &id, "", &rules, true, &known)
        .unwrap();
    assert_eq!(plan.likely_duplicate_count, 1);
    assert_eq!(plan.items[0].status, "likely_duplicate");
    let writer = registry.open_writer(&id).unwrap();
    let skipped = ingest.execute_remote(&plan.id, &writer, false).unwrap();
    assert_eq!(skipped.items[0].status, "likely_duplicate");
    assert!(store.lock().unwrap().is_empty());
    let plan = ingest
        .plan_remote(card.path(), &id, "", &rules, true, &known)
        .unwrap();
    let included = ingest.execute_remote(&plan.id, &writer, true).unwrap();
    assert_eq!(included.copied, 1);
}

#[test]
fn concurrent_remote_import_streams_without_get_readback_and_records_sha256() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let store: Store = Arc::default();
    let methods: Arc<Mutex<Vec<(String, String)>>> = Arc::default();
    let shared_store = store.clone();
    let shared_methods = methods.clone();
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let store = shared_store.clone();
            let methods = shared_methods.clone();
            thread::spawn(move || {
                let mut stream = stream;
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
                methods.lock().unwrap().push((method.clone(), path.clone()));
                if method == "GET" {
                    let _ = write!(
                        stream,
                        "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    );
                    return;
                }
                drop(lines);
                drop(head);
                // Re-dispatch is unnecessary: inline minimal WebDAV store handling.
                let head_str = String::from_utf8_lossy(&data[..end]).to_string();
                let headers: HashMap<String, String> = head_str
                    .lines()
                    .skip(1)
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
                let mut files = store.lock().unwrap();
                let status = match method.as_str() {
                    "MKCOL" => "201 Created",
                    "DELETE" => {
                        files.remove(&path);
                        "204 No Content"
                    }
                    "PUT" if files.contains_key(&path) => "412 Precondition Failed",
                    "PUT" => {
                        files.insert(path, body);
                        "201 Created"
                    }
                    "MOVE" => {
                        let dest = headers["destination"]
                            .splitn(4, '/')
                            .nth(3)
                            .map(|p| format!("/{p}"))
                            .unwrap();
                        if files.contains_key(&dest) {
                            "412 Precondition Failed"
                        } else {
                            let bytes = files.remove(&path).unwrap_or_default();
                            files.insert(dest, bytes);
                            "201 Created"
                        }
                    }
                    _ => "405 Method Not Allowed",
                };
                drop(files);
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
            });
        }
    });

    let endpoint = format!("http://127.0.0.1:{port}/dav/");
    let data = tempfile::tempdir().unwrap();
    let card = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    for idx in 0..20usize {
        let mut payload = vec![b'P'; 1024 + idx * 31];
        payload[0] = idx as u8;
        fs::write(card.path().join(format!("DSC_{idx:04}.NEF")), &payload).unwrap();
    }

    let mut registry = StorageRegistry::open(data.path()).unwrap();
    let id = registry
        .add(
            serde_json::from_value(serde_json::json!({
                "name":"NAS","kind":"webdav","endpoint":endpoint,"remember_credentials":false
            }))
            .unwrap(),
        )
        .unwrap()
        .id;
    let rules: OrganizeRules =
        serde_json::from_value(serde_json::json!({"date_basis":"import","subfolder":"Fast"}))
            .unwrap();
    let mut ingest = IngestService::open(state.path()).unwrap();
    let plan = ingest
        .plan_remote(card.path(), &id, "photos", &rules, true, &[])
        .unwrap();
    assert!(plan.items.iter().all(|i| i.sha256.is_empty()));

    let writer = registry.open_writer(&id).unwrap();
    let result = ingest.execute_remote(&plan.id, &writer, false).unwrap();
    assert_eq!((result.copied, result.failed), (20, 0));
    assert_eq!(store.lock().unwrap().len(), 20);
    for item in &result.items {
        let bytes = fs::read(&item.source).unwrap();
        assert_eq!(item.sha256.as_deref(), Some(sha(&bytes).as_str()));
    }
    let logged = methods.lock().unwrap().clone();
    assert!(
        logged.iter().all(|(m, _)| m != "GET"),
        "WebDAV import must never GET uploaded files back: {logged:?}"
    );
    let mkcol_count = logged.iter().filter(|(m, _)| m == "MKCOL").count();
    assert_eq!(
        mkcol_count, 3,
        "photos / Fast / import_day MKCOL must be cached across concurrent workers: {logged:?}"
    );
}

fn tiff(datetime: &str) -> Vec<u8> {
    // Little-endian TIFF: IFD0 with one ExifIFD pointer; Exif IFD with DateTimeOriginal.
    let mut value = datetime.as_bytes().to_vec();
    value.push(0);
    let mut out = b"II*\0".to_vec();
    out.extend(8u32.to_le_bytes());
    // IFD0 at 8: 1 entry, ExifIFD (0x8769) LONG -> 26
    out.extend(1u16.to_le_bytes());
    out.extend(0x8769u16.to_le_bytes());
    out.extend(4u16.to_le_bytes());
    out.extend(1u32.to_le_bytes());
    out.extend(26u32.to_le_bytes());
    out.extend(0u32.to_le_bytes());
    // Exif IFD at 26: 1 entry, DateTimeOriginal (0x9003) ASCII count 20 -> 44
    out.extend(1u16.to_le_bytes());
    out.extend(0x9003u16.to_le_bytes());
    out.extend(2u16.to_le_bytes());
    out.extend((value.len() as u32).to_le_bytes());
    out.extend(44u32.to_le_bytes());
    out.extend(0u32.to_le_bytes());
    out.extend(value);
    out
}

#[test]
fn stale_remote_catalog_matches_do_not_skip_originals_or_publish_orphan_sidecars() {
    for companion in [false, true] {
        for replacement in [None, Some(b"other size".to_vec())] {
            let (_state, mut ingest, writer, store) = remote_fixture();
            let card = tempfile::tempdir().unwrap();
            let rules = OrganizeRules::from_legacy_layout("preserve").unwrap();
            let known = [KnownAsset {
                key: "photos/A.NEF".into(),
                size: 5,
                sha256: Some(sha(b"photo")),
                filename: "A.NEF".into(),
                captured_at: String::new(),
            }];
            fs::write(card.path().join("A.NEF"), b"photo").unwrap();
            if companion {
                fs::write(card.path().join("A.XMP"), b"edits").unwrap();
            }
            let plan = ingest
                .plan_remote(
                    card.path(),
                    writer.location_id(),
                    "photos",
                    &rules,
                    true,
                    &known,
                )
                .unwrap();
            assert_eq!(plan.duplicate_count, 1);
            if let Some(bytes) = replacement {
                store
                    .lock()
                    .unwrap()
                    .insert("/dav/photos/A.NEF".into(), bytes);
            }
            let before = store.lock().unwrap().clone();
            let result = ingest.execute_remote(&plan.id, &writer, false).unwrap();
            assert_eq!((result.copied, result.duplicates), (0, 0));
            assert_eq!(result.failed, plan.items.len());
            assert!(result.items.iter().all(|it| it
                .error
                .as_deref()
                .unwrap()
                .contains("E_CONFLICT")));
            assert_eq!(*store.lock().unwrap(), before);
            assert_eq!(fs::read(card.path().join("A.NEF")).unwrap(), b"photo");
        }
    }
}
