//! End-to-end remote `.xmp` sidecar sync tests over loopback WebDAV and S3 servers.
use neb_core::xmp;
use neb_service::Service;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc, Arc, Mutex,
    },
    thread,
    time::Duration,
};

type Store = Arc<Mutex<HashMap<String, Vec<u8>>>>;

struct MockServer {
    endpoint: String,
    store: Store,
    read_only: Arc<AtomicBool>,
    listings: Arc<Listings>,
}

struct Pause {
    method: &'static str,
    entered: mpsc::Sender<()>,
    release: mpsc::Receiver<()>,
}

#[derive(Default)]
struct Listings {
    count: AtomicUsize,
    denied: AtomicBool,
    repeated_cursor: AtomicBool,
    requests: AtomicUsize,
    pause: Mutex<Option<Pause>>,
}

impl Listings {
    fn pause_once(&self, method: &'static str) -> (mpsc::Receiver<()>, mpsc::Sender<()>) {
        let (entered, waiting) = mpsc::channel();
        let (resume, release) = mpsc::channel();
        *self.pause.lock().unwrap() = Some(Pause {
            method,
            entered,
            release,
        });
        (waiting, resume)
    }

    fn before_request(&self, method: &str) {
        self.requests.fetch_add(1, Ordering::SeqCst);
        let paused = {
            let mut guard = self.pause.lock().unwrap();
            if guard.as_ref().is_some_and(|pause| pause.method == method) {
                guard.take()
            } else {
                None
            }
        };
        if let Some(pause) = paused {
            let _ = pause.entered.send(());
            let _ = pause.release.recv_timeout(Duration::from_secs(20));
        }
    }
}

fn hex_sha(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn serve(kind: &'static str) -> MockServer {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let store: Store = Arc::default();
    let read_only = Arc::new(AtomicBool::new(false));
    let shared_store = store.clone();
    let shared_ro = read_only.clone();
    let listings = Arc::new(Listings::default());
    let shared_listings = listings.clone();
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let store = shared_store.clone();
            let ro = shared_ro.clone();
            let listings = shared_listings.clone();
            thread::spawn(move || handle(stream, &store, &ro, kind, &listings));
        }
    });
    MockServer {
        endpoint: format!("http://127.0.0.1:{port}"),
        store,
        read_only,
        listings,
    }
}

fn xml_escape(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn handle(
    mut stream: TcpStream,
    store: &Store,
    read_only: &AtomicBool,
    kind: &str,
    listings: &Listings,
) {
    let mut data = Vec::new();
    let mut buffer = [0u8; 8192];
    let header_end = loop {
        let count = match stream.read(&mut buffer) {
            Ok(0) | Err(_) => return,
            Ok(n) => n,
        };
        data.extend_from_slice(&buffer[..count]);
        if let Some(i) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
    };
    let head = String::from_utf8_lossy(&data[..header_end]).to_string();
    let mut lines = head.lines();
    let mut first = lines.next().unwrap().split(' ');
    let method = first.next().unwrap().to_owned();
    let raw_target = first.next().unwrap().to_owned();
    let (path, query) = match raw_target.split_once('?') {
        Some((p, q)) => (p.to_owned(), q.to_owned()),
        None => (raw_target, String::new()),
    };
    let headers: HashMap<String, String> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_owned()))
        .collect();
    let length: usize = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let mut body = data[header_end..].to_vec();
    while body.len() < length {
        let count = stream.read(&mut buffer).unwrap_or(0);
        if count == 0 {
            break;
        }
        body.extend_from_slice(&buffer[..count]);
    }

    listings.before_request(&method);
    let files = store.lock().unwrap();
    let mut etag_out: Option<String> = None;
    let mut content_type = "application/octet-stream";

    let listing = method == "PROPFIND" || (kind == "s3" && query.contains("list-type=2"));
    if listing {
        listings.count.fetch_add(1, Ordering::SeqCst);
    }
    let (status, reply): (&str, Vec<u8>) = match method.as_str() {
        _ if listing && listings.denied.load(Ordering::SeqCst) => ("403 Forbidden", vec![]),
        "PROPFIND" => {
            content_type = "application/xml";
            let prefix = path.trim_end_matches('/');
            let mut responses = String::new();
            let mut keys: Vec<_> = files.keys().cloned().collect();
            keys.sort();
            for key in keys {
                let rel = if prefix.is_empty() {
                    key.trim_start_matches('/')
                } else if let Some(rest) = key.strip_prefix(&format!("{prefix}/")) {
                    rest
                } else {
                    continue;
                };
                if rel.is_empty() || rel.contains('/') {
                    continue;
                }
                let size = files[&key].len();
                responses.push_str(&format!(
                    "<d:response><d:href>{}</d:href><d:propstat><d:prop><d:getcontentlength>{size}</d:getcontentlength><d:resourcetype/></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>",
                    xml_escape(&key)
                ));
            }
            let xml = format!("<d:multistatus xmlns:d=\"DAV:\">{responses}</d:multistatus>");
            ("207 Multi-Status", xml.into_bytes())
        }
        "GET" if kind == "s3" && query.contains("list-type=2") => {
            content_type = "application/xml";
            let bucket_prefix = "/bucket/";
            let list_prefix = query
                .split('&')
                .find_map(|pair| pair.strip_prefix("prefix="))
                .unwrap_or("")
                .replace("%2F", "/")
                .replace("%2f", "/");
            let mut contents = String::new();
            let mut keys: Vec<_> = files.keys().cloned().collect();
            keys.sort();
            for key in keys {
                let Some(obj_key) = key.strip_prefix(bucket_prefix) else {
                    continue;
                };
                if !list_prefix.is_empty() && !obj_key.starts_with(&list_prefix) {
                    continue;
                }
                let size = files[&key].len();
                contents.push_str(&format!(
                    "<Contents><Key>{}</Key><Size>{size}</Size></Contents>",
                    xml_escape(obj_key)
                ));
            }
            let pagination = if listings.repeated_cursor.load(Ordering::SeqCst) {
                "<IsTruncated>true</IsTruncated><NextContinuationToken>again</NextContinuationToken>"
            } else {
                "<IsTruncated>false</IsTruncated>"
            };
            let xml = format!("<ListBucketResult>{pagination}{contents}</ListBucketResult>");
            ("200 OK", xml.into_bytes())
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
            Some(bytes) => {
                etag_out = Some(format!("\"{}\"", hex_sha(bytes)));
                ("200 OK", bytes.clone())
            }
            None => ("404 Not Found", vec![]),
        },
        _ if read_only.load(Ordering::Relaxed) => ("403 Forbidden", vec![]),
        "MKCOL" => ("201 Created", vec![]),
        "DELETE" => {
            drop(files);
            store.lock().unwrap().remove(&path);
            ("204 No Content", vec![])
        }
        "PUT" => {
            drop(files);
            let mut files = store.lock().unwrap();
            let if_none_match = headers.get("if-none-match").map(String::as_str) == Some("*");
            let if_match = headers.get("if-match").cloned();
            if kind == "s3" && headers.get("x-amz-content-sha256") != Some(&hex_sha(&body)) {
                (
                    "400 Bad Request",
                    b"<Error><Code>XAmzContentSHA256Mismatch</Code></Error>".to_vec(),
                )
            } else if if_none_match && files.contains_key(&path) {
                ("412 Precondition Failed", vec![])
            } else if let Some(expected) = if_match {
                let current = files.get(&path).map(|b| format!("\"{}\"", hex_sha(b)));
                if current.as_deref() != Some(expected.as_str()) {
                    ("412 Precondition Failed", vec![])
                } else {
                    files.insert(path, body);
                    ("201 Created", vec![])
                }
            } else {
                files.insert(path, body);
                ("201 Created", vec![])
            }
        }
        "MOVE" => {
            drop(files);
            let mut files = store.lock().unwrap();
            let destination = headers["destination"]
                .splitn(4, '/')
                .nth(3)
                .map(|p| format!("/{p}"))
                .unwrap();
            let no_overwrite = headers.get("overwrite").map(String::as_str) == Some("F");
            if no_overwrite && files.contains_key(&destination) {
                ("412 Precondition Failed", vec![])
            } else if let Some(bytes) = files.remove(&path) {
                files.insert(destination, bytes);
                ("201 Created", vec![])
            } else {
                ("404 Not Found", vec![])
            }
        }
        _ => ("405 Method Not Allowed", vec![]),
    };

    let etag_header = etag_out
        .map(|t| format!("ETag: {t}\r\n"))
        .unwrap_or_default();
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\n{etag_header}Content-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        reply.len()
    );
    let _ = stream.write_all(&reply);
}

fn register_photo(svc: &Service, server: &MockServer, name: &str) -> (serde_json::Value, String) {
    server
        .store
        .lock()
        .unwrap()
        .insert("/album/shot.NEF".into(), b"photo".to_vec());
    let source = svc
        .execute(
            "storage.add",
            json!({
                "kind":"webdav", "name":name, "endpoint":server.endpoint,
                "username":"first", "password":"initial", "remember_credentials":false
            }),
        )
        .unwrap();
    let library = svc
        .execute(
            "library.add",
            json!({
                "name":name, "storage_id":source["id"], "prefix":"album"
            }),
        )
        .unwrap();
    let params = json!({"library_id":library["id"]});
    let scan = svc.execute("library.scan", params.clone()).unwrap();
    assert_eq!(scan["indexed"], 1, "{scan}");
    let assets = svc.execute("asset.list", params).unwrap();
    let id = assets["items"][0]["id"].as_str().unwrap().to_owned();
    (source, id)
}

fn reconnect_request(source: &serde_json::Value, user: &str) -> serde_json::Value {
    json!({
        "kind":"webdav", "name":source["name"], "endpoint":source["endpoint"],
        "expected_id":source["id"], "expected_revision":source["revision"],
        "username":user, "password":"replacement", "remember_credentials":false
    })
}

// An independent registry models a settings writer without a catalog lease
// (including older clients). Only ephemeral loopback credentials are used.
fn reconnect_elsewhere(
    data: &std::path::Path,
    source: &serde_json::Value,
    user: &str,
) -> serde_json::Value {
    let mut other = neb_storage::StorageRegistry::open(data.join("storage")).unwrap();
    let changed = other
        .add(serde_json::from_value(reconnect_request(source, user)).unwrap())
        .unwrap();
    let changed = serde_json::to_value(changed).unwrap();
    assert_eq!(source["id"], changed["id"]);
    assert_ne!(source["revision"], changed["revision"]);
    changed
}

#[test]
fn auto_queue_does_not_retarget_after_reconnect() {
    let data = tempfile::tempdir().unwrap();
    let svc = Service::open(data.path()).unwrap();
    let busy = serve("webdav");
    let target = serve("webdav");
    let (busy_source, first) = register_photo(&svc, &busy, "Busy");
    let (source, id) = register_photo(&svc, &target, "Target");
    svc.execute(
        "xmp.policy.set",
        json!({"auto_write":true, "remote_auto_write":true}),
    )
    .unwrap();

    // Occupy the single worker on a different connection, so it cannot have
    // opened a writer for the target by the time that account changes.
    let (waiting, resume) = busy.listings.pause_once("PROPFIND");
    svc.execute("asset.rate", json!({"id":first,"rating":5}))
        .unwrap();
    waiting.recv_timeout(Duration::from_secs(10)).unwrap();
    let before = target.listings.requests.load(Ordering::SeqCst);
    svc.execute("asset.rate", json!({"id":id,"rating":4}))
        .unwrap();
    let changed = reconnect_elsewhere(data.path(), &source, "second");
    svc.execute("storage.list", json!({})).unwrap();
    svc.execute("storage.add", reconnect_request(&changed, "second"))
        .unwrap();
    // The already-open writer on the first connection must also stop:
    // no PUT may follow that in-flight listing after a password rotation.
    let listed = busy.listings.requests.load(Ordering::SeqCst);
    svc.execute("storage.add", reconnect_request(&busy_source, "first"))
        .unwrap();
    resume.send(()).unwrap();
    assert!(svc.flush_remote_xmp(Duration::from_secs(10)));
    assert_eq!(listed, busy.listings.requests.load(Ordering::SeqCst));
    assert!(!busy.store.lock().unwrap().contains_key("/album/shot.xmp"));

    assert_eq!(before, target.listings.requests.load(Ordering::SeqCst));
    assert!(!target.store.lock().unwrap().contains_key("/album/shot.xmp"));
    assert_eq!(
        svc.execute("asset.get", json!({"id":id})).unwrap()["rating"],
        4
    );
    // A new edit after reconnect can sync normally.
    svc.execute("asset.rate", json!({"id":id,"rating":3}))
        .unwrap();
    assert!(svc.flush_remote_xmp(Duration::from_secs(10)));
    let store = target.store.lock().unwrap();
    assert_eq!(
        xmp::parse_xmp_bytes(&store["/album/shot.xmp"])
            .unwrap()
            .rating,
        Some(3)
    );
    assert_eq!(&store["/album/shot.NEF"], b"photo");
}

#[test]
fn manual_xmp_rejects_stale_storage_snapshots() {
    for command in ["asset.xmp.read", "asset.xmp.write"] {
        for during_get in [false, true] {
            let data = tempfile::tempdir().unwrap();
            let svc = Service::open(data.path()).unwrap();
            let server = serve("webdav");
            let (source, id) = register_photo(&svc, &server, "Target");
            let sidecar = xmp::prepare_sidecar_bytes(None, 2, "none", None, None, None)
                .unwrap()
                .unwrap();
            server
                .store
                .lock()
                .unwrap()
                .insert("/album/shot.xmp".into(), sidecar.clone());
            svc.execute("asset.rate", json!({"id":id, "rating":5}))
                .unwrap();
            let before = server.listings.requests.load(Ordering::SeqCst);
            let sync = || svc.execute(command, json!({"ids":[id]})).unwrap();
            let result = if during_get {
                // Rotating the password must not wait on the GET. Its response
                // belongs to the old revision and cannot authorize a PUT or a
                // local metadata commit against the replacement connection.
                let (waiting, resume) = server.listings.pause_once("GET");
                thread::scope(|scope| {
                    let handle = scope.spawn(sync);
                    waiting.recv_timeout(Duration::from_secs(10)).unwrap();
                    reconnect_elsewhere(data.path(), &source, "first");
                    resume.send(()).unwrap();
                    handle.join().unwrap()
                })
            } else {
                reconnect_elsewhere(data.path(), &source, "first");
                let result = sync();
                assert_eq!(before, server.listings.requests.load(Ordering::SeqCst));
                result
            };
            assert_eq!(result["errors"].as_array().unwrap().len(), 1, "{result}");
            assert!(
                result["errors"][0]["message"]
                    .as_str()
                    .unwrap()
                    .contains("E_CONFLICT"),
                "{result}"
            );
            assert_eq!(
                svc.execute("asset.get", json!({"id":id})).unwrap()["rating"],
                5
            );
            assert_eq!(server.store.lock().unwrap()["/album/shot.xmp"], sidecar);
        }
    }
}

#[test]
fn remote_sidecars_respect_case_ambiguity_and_listing_permissions() {
    for kind in ["webdav", "s3"] {
        let server = serve(kind);
        let root = if kind == "s3" {
            "/bucket/case"
        } else {
            "/case"
        };
        let key = |name: &str| format!("{root}/{name}");
        let sidecar = |rating| {
            xmp::prepare_sidecar_bytes(None, rating, "none", None, None, None)
                .unwrap()
                .unwrap()
        };
        let other = sidecar(2);
        let ambiguous = [sidecar(5), sidecar(4)];
        {
            let mut store = server.store.lock().unwrap();
            for name in ["A.NEF", "a.NEF", "B.NEF", "C.NEF"] {
                store.insert(key(name), name.as_bytes().to_vec());
            }
            store.insert(key("a.XmP"), other.clone());
            store.insert(key("B.xmp"), ambiguous[0].clone());
            store.insert(key("B.XMP"), ambiguous[1].clone());
        }
        let data = tempfile::tempdir().unwrap();
        let svc = Service::open(data.path()).unwrap();
        let source = svc
            .execute(
                "storage.add",
                json!({
                    "name":"Test", "kind":kind, "endpoint":server.endpoint,
                    "bucket":if kind == "s3" {Some("bucket")} else {None},
                    "access_key":"ak", "secret_key":"sk","username":"u","password":"p",
                    "remember_credentials":false
                }),
            )
            .unwrap();
        let library = svc
            .execute(
                "library.add",
                json!({
                    "name":"Case", "storage_id":source["id"], "prefix":"case", "pair_raw_jpeg":true
                }),
            )
            .unwrap();
        let params = json!({"library_id":library["id"]});
        let scan = svc.execute("library.scan", params.clone()).unwrap();
        assert_eq!(scan["indexed"], 4, "{scan}");
        assert_eq!(scan["errors"].as_array().unwrap().len(), 1, "{scan}");
        assert_eq!(scan["errors"][0]["path"], "case/B.NEF");
        let list = svc.execute("asset.list", params).unwrap();
        let id = |name: &str| {
            list["items"]
                .as_array()
                .unwrap()
                .iter()
                .find(|asset| asset["filename"] == name)
                .unwrap()["id"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        let (upper, lower, conflict, third) = (id("A.NEF"), id("a.NEF"), id("B.NEF"), id("C.NEF"));
        let rating =
            |asset: &str| svc.execute("asset.get", json!({"id":asset})).unwrap()["rating"].clone();
        assert_eq!(rating(&upper), 0);
        assert_eq!(rating(&lower), 2);
        assert_eq!(rating(&conflict), 0);

        svc.execute("asset.mark_batch", json!({"ids":[upper,third],"rating":5}))
            .unwrap();
        let before = server.listings.count.load(Ordering::SeqCst);
        let write = svc
            .execute("asset.xmp.write", json!({"ids":[upper,third]}))
            .unwrap();
        assert_eq!(write["written"], 2, "{write}");
        assert_eq!(server.listings.count.load(Ordering::SeqCst), before + 1);
        {
            let mut store = server.store.lock().unwrap();
            assert_eq!(store[&key("a.XmP")], other);
            assert_eq!(
                xmp::parse_xmp_bytes(&store[&key("A.xmp")]).unwrap().rating,
                Some(5)
            );
            store.insert(key("A.xmp"), sidecar(1));
            store.insert(key("a.XmP"), sidecar(4));
        }
        let read = svc
            .execute("asset.xmp.read", json!({"ids":[upper,lower]}))
            .unwrap();
        assert_eq!(read["updated"], 2, "{read}");
        assert_eq!(rating(&upper), 1);
        assert_eq!(rating(&lower), 4);
        for command in ["asset.xmp.read", "asset.xmp.write"] {
            let result = svc.execute(command, json!({"ids":[conflict]})).unwrap();
            assert!(
                result["errors"][0]["message"]
                    .as_str()
                    .unwrap()
                    .starts_with("E_CONFLICT"),
                "{result}"
            );
        }
        svc.execute(
            "xmp.policy.set",
            json!({"auto_write":true,"remote_auto_write":true}),
        )
        .unwrap();
        svc.execute(
            "asset.mark_batch",
            json!({"ids":[upper,lower,conflict],"rating":3}),
        )
        .unwrap();
        assert!(svc.flush_remote_xmp(Duration::from_secs(10)));
        {
            let store = server.store.lock().unwrap();
            for name in ["A.xmp", "a.XmP"] {
                assert_eq!(
                    xmp::parse_xmp_bytes(&store[&key(name)]).unwrap().rating,
                    Some(3)
                );
            }
            assert!(!store.contains_key(&key("a.xmp")));
            assert_eq!(store[&key("B.xmp")], ambiguous[0]);
            assert_eq!(store[&key("B.XMP")], ambiguous[1]);
        }

        svc.execute("xmp.policy.set", json!({"auto_write":false}))
            .unwrap();
        svc.execute("asset.rate", json!({"id":upper,"rating":5}))
            .unwrap();
        let before = server.store.lock().unwrap().clone();
        server.listings.denied.store(true, Ordering::SeqCst);
        for command in ["asset.xmp.read", "asset.xmp.write"] {
            let result = svc.execute(command, json!({"ids":[upper]})).unwrap();
            assert!(
                result["errors"][0]["message"]
                    .as_str()
                    .unwrap()
                    .starts_with("E_REMOTE"),
                "{result}"
            );
        }
        if kind == "s3" {
            server.listings.denied.store(false, Ordering::SeqCst);
            server
                .listings
                .repeated_cursor
                .store(true, Ordering::SeqCst);
            let write = svc
                .execute("asset.xmp.write", json!({"ids":[upper]}))
                .unwrap();
            assert_eq!(write["written"], 0, "{write}");
            assert_eq!(write["errors"].as_array().unwrap().len(), 1);
        }
        assert_eq!(rating(&upper), 5);
        assert_eq!(*server.store.lock().unwrap(), before);
    }
}

#[test]
fn remote_webdav_and_s3_libraries_sync_xmp_on_scan_auto_write_and_manual_commands() {
    for kind in ["webdav", "s3"] {
        let server = serve(kind);
        let prefix_root = if kind == "s3" { "/bucket" } else { "" };
        let key_with_xmp = format!("{prefix_root}/album/DSC_0100.NEF");
        let key_sidecar = format!("{prefix_root}/album/DSC_0100.xmp");
        let key_plain = format!("{prefix_root}/album/DSC_0200.NEF");
        let key_plain_sidecar = format!("{prefix_root}/album/DSC_0200.xmp");
        let key_untouched = format!("{prefix_root}/album/DSC_0300.NEF");
        let key_untouched_sidecar = format!("{prefix_root}/album/DSC_0300.xmp");

        let adobe_xmp = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/" x:xmptk="Adobe XMP Core 7.0-c000">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:xmp="http://ns.adobe.com/xap/1.0/"
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
    xmp:Rating="3"
    xmp:Label="Red"
    crs:Exposure2012="+0.55"
    crs:Contrast2012="+12"/>
 </rdf:RDF>
</x:xmpmeta>"#;

        {
            let mut store = server.store.lock().unwrap();
            store.insert(key_with_xmp.clone(), b"raw-100".to_vec());
            store.insert(key_sidecar.clone(), adobe_xmp.as_bytes().to_vec());
            store.insert(key_plain.clone(), b"raw-200".to_vec());
            store.insert(key_untouched.clone(), b"raw-300".to_vec());
        }

        let data = tempfile::tempdir().unwrap();
        let svc = Service::open(data.path()).unwrap();
        let source = svc
            .execute(
                "storage.add",
                json!({
                    "name": format!("Remote {kind}"),
                    "kind": kind,
                    "endpoint": server.endpoint,
                    "bucket": if kind == "s3" { Some("bucket") } else { None },
                    "access_key": "ak",
                    "secret_key": "sk",
                    "username": "u",
                    "password": "p",
                    "remember_credentials": false
                }),
            )
            .unwrap();
        let library = svc
            .execute(
                "library.add",
                json!({"name": "NAS", "storage_id": source["id"], "prefix": "album"}),
            )
            .unwrap();
        let lib_id = library["id"].as_str().unwrap();

        // 1. Remote scan imports existing `.xmp` marks onto newly discovered remote assets.
        let scan = svc
            .execute("library.scan", json!({"library_id": lib_id}))
            .unwrap();
        assert_eq!(scan["indexed"], 3, "{scan}");

        let list = svc
            .execute("asset.list", json!({"library_id": lib_id}))
            .unwrap();
        let items = list["items"].as_array().unwrap();
        let find_id = |name: &str| {
            items.iter().find(|a| a["filename"] == name).unwrap()["id"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        let id_100 = find_id("DSC_0100.NEF");
        let id_200 = find_id("DSC_0200.NEF");
        let _id_300 = find_id("DSC_0300.NEF");

        let a100 = svc.execute("asset.get", json!({"id": id_100})).unwrap();
        assert_eq!(a100["rating"], 3);
        assert_eq!(a100["color_label"], "red");

        // A new catalog is local-only until the user explicitly opts in.
        let policy = || svc.execute("xmp.policy.get", json!({})).unwrap();
        assert_eq!(
            policy(),
            json!({"auto_write":true,"remote_auto_write":false})
        );
        svc.execute("asset.rate", json!({"id":id_200, "rating":1}))
            .unwrap();
        assert!(svc.flush_remote_xmp(Duration::from_secs(5)));
        assert!(!server
            .store
            .lock()
            .unwrap()
            .contains_key(&key_plain_sidecar));
        for enabled in [false, true] {
            svc.execute("xmp.policy.set", json!({"auto_write":enabled}))
                .unwrap();
            assert_eq!(policy()["remote_auto_write"], false);
        }
        svc.execute(
            "xmp.policy.set",
            json!({"auto_write":true, "remote_auto_write":true}),
        )
        .unwrap();
        assert_eq!(policy()["remote_auto_write"], true);

        // 2. Automatic `.xmp` sync on rating, flag, crop, keywords, and batch mark.
        svc.execute("asset.rate", json!({"id": id_100, "rating": 5}))
            .unwrap();
        svc.execute("asset.flag", json!({"id": id_100, "flag": "pick"}))
            .unwrap();
        svc.execute(
            "asset.crop",
            json!({"id": id_100, "x": 0.1, "y": 0.2, "width": 0.5, "height": 0.6}),
        )
        .unwrap();
        svc.execute(
            "asset.keywords.set",
            json!({"ids": [id_100], "add": ["人像 > 客片"]}),
        )
        .unwrap();
        svc.execute(
            "asset.mark_batch",
            json!({"ids": [id_200], "rating": 4, "flag": "reject", "color_label": "blue"}),
        )
        .unwrap();

        assert!(svc.flush_remote_xmp(Duration::from_secs(10)));

        // Verify original NEFs were never modified and sidecars were updated/created properly.
        {
            let store = server.store.lock().unwrap();
            assert_eq!(store[&key_with_xmp], b"raw-100");
            assert_eq!(store[&key_plain], b"raw-200");
            assert_eq!(store[&key_untouched], b"raw-300");
            assert!(!store.contains_key(&key_untouched_sidecar));

            let xml_100 = std::str::from_utf8(&store[&key_sidecar]).unwrap();
            assert!(
                xml_100.contains(r#"crs:Exposure2012="+0.55""#),
                "foreign Camera Raw settings must be preserved: {xml_100}"
            );
            let parsed_100 = xmp::parse_xmp_str(xml_100).unwrap();
            assert_eq!(parsed_100.rating, Some(5));
            assert_eq!(parsed_100.flag.as_deref(), Some("pick"));
            assert_eq!(parsed_100.color_label.as_deref(), Some("red"));
            assert!(parsed_100.crop.flatten().is_some());
            assert_eq!(parsed_100.keywords, vec!["人像 > 客片".to_owned()]);

            let parsed_200 =
                xmp::parse_xmp_str(std::str::from_utf8(&store[&key_plain_sidecar]).unwrap())
                    .unwrap();
            assert_eq!(parsed_200.rating, Some(4));
            assert_eq!(parsed_200.flag.as_deref(), Some("reject"));
            assert_eq!(parsed_200.color_label.as_deref(), Some("blue"));
        }

        // Restore queues the exact remote members too. Both operations must
        // flush before inspecting the test server's sidecar.
        let changes = svc
            .execute(
                "asset.mark_batch",
                json!({"ids":[id_200],"rating_delta":1,"return_changes":true}),
            )
            .unwrap();
        for expected in [5, 4] {
            if expected == 4 {
                svc.execute(
                    "asset.mark_batch",
                    json!({"ids":[id_200],"restore":changes["changes"]}),
                )
                .unwrap();
            }
            assert!(svc.flush_remote_xmp(Duration::from_secs(10)));
            let store = server.store.lock().unwrap();
            let parsed =
                xmp::parse_xmp_str(std::str::from_utf8(&store[&key_plain_sidecar]).unwrap())
                    .unwrap();
            assert_eq!(parsed.rating, Some(expected));
            assert_eq!(parsed.flag.as_deref(), Some("reject"));
            assert_eq!(&store[&key_plain], b"raw-200");
        }

        // 3. Auto-write OFF + manual `asset.xmp.read` & `asset.xmp.write` on remote library.
        svc.execute("xmp.policy.set", json!({"auto_write": false}))
            .unwrap();
        svc.execute("asset.rate", json!({"id": id_200, "rating": 1}))
            .unwrap();
        assert!(svc.flush_remote_xmp(Duration::from_secs(2)));
        // Remote sidecar for DSC_0200 still has 4 stars because auto_write is OFF.
        let read_report = svc
            .execute("asset.xmp.read", json!({"ids": [id_200]}))
            .unwrap();
        assert_eq!(read_report["updated"], 1, "{read_report}");
        assert_eq!(
            svc.execute("asset.get", json!({"id": id_200})).unwrap()["rating"],
            4
        );

        // Now clear DSC_0100's keywords while auto-write is OFF, change DSC_0200 to 2 stars,
        // and write whole library manually — removed keywords must be stripped from DSC_0100.xmp.
        svc.execute(
            "asset.keywords.set",
            json!({"ids": [id_100], "remove": ["人像 > 客片"]}),
        )
        .unwrap();
        svc.execute("asset.rate", json!({"id": id_200, "rating": 2}))
            .unwrap();
        let write_report = svc
            .execute("asset.xmp.write", json!({"library_id": lib_id}))
            .unwrap();
        assert_eq!(write_report["written"], 2, "{write_report}");
        assert_eq!(write_report["skipped"], 1, "{write_report}");
        assert_eq!(write_report["errors"].as_array().unwrap().len(), 0);
        {
            let store = server.store.lock().unwrap();
            let parsed_100 =
                xmp::parse_xmp_str(std::str::from_utf8(&store[&key_sidecar]).unwrap()).unwrap();
            assert!(
                parsed_100.keywords.is_empty(),
                "deleted keywords must be stripped on manual asset.xmp.write: {:?}",
                parsed_100.keywords
            );
            let parsed_200 =
                xmp::parse_xmp_str(std::str::from_utf8(&store[&key_plain_sidecar]).unwrap())
                    .unwrap();
            assert_eq!(parsed_200.rating, Some(2));
        }

        // 4. Read-only server (403): auto-write never breaks catalog mutations or poisons read availability!
        server.read_only.store(true, Ordering::Relaxed);
        svc.execute("xmp.policy.set", json!({"auto_write": true}))
            .unwrap();
        svc.execute("asset.rate", json!({"id": id_200, "rating": 5}))
            .unwrap();
        assert!(svc.flush_remote_xmp(Duration::from_secs(5)));
        let err_report = svc
            .execute("asset.xmp.write", json!({"ids": [id_200]}))
            .unwrap();
        assert_eq!(err_report["written"], 0);
        assert_eq!(err_report["errors"].as_array().unwrap().len(), 1);
        let libs = svc.execute("library.list", json!({})).unwrap();
        assert_eq!(
            libs[0]["availability"], "online",
            "read-only 403 on sidecar write must not poison library availability to auth_required ({kind}): {libs}"
        );
        assert_eq!(libs[0]["connected"], true);

        // 5. Remote RAW + JPEG paired library (`pair_raw_jpeg: true`) + mixed-case sidecar sync.
        server.read_only.store(false, Ordering::Relaxed);
        let pair_nef = format!("{prefix_root}/paired/DSC_0888.NEF");
        let pair_jpg = format!("{prefix_root}/paired/DSC_0888.JPG");
        let pair_xmp = format!("{prefix_root}/paired/DSC_0888.xmp");
        let mixed_nef = format!("{prefix_root}/paired/DSC_0900.NEF");
        let mixed_xmp = format!("{prefix_root}/paired/DSC_0900.Xmp");
        {
            let mut store = server.store.lock().unwrap();
            store.insert(pair_nef.clone(), b"pair-raw".to_vec());
            store.insert(pair_jpg.clone(), b"pair-jpg".to_vec());
            store.insert(mixed_nef.clone(), b"mixed-raw".to_vec());
            store.insert(mixed_xmp.clone(), adobe_xmp.as_bytes().to_vec());
        }
        let paired_lib = svc
            .execute(
                "library.add",
                json!({
                    "name": "Paired NAS",
                    "storage_id": source["id"],
                    "prefix": "paired",
                    "pair_raw_jpeg": true
                }),
            )
            .unwrap();
        let paired_lib_id = paired_lib["id"].as_str().unwrap();
        let paired_scan = svc
            .execute("library.scan", json!({"library_id": paired_lib_id}))
            .unwrap();
        assert_eq!(paired_scan["indexed"], 3, "{paired_scan}");

        let paired_list = svc
            .execute("asset.list", json!({"library_id": paired_lib_id}))
            .unwrap();
        let paired_items = paired_list["items"].as_array().unwrap();
        assert_eq!(paired_items.len(), 2, "RAW+JPEG must collapse to 1 card");
        let pair_rep = paired_items
            .iter()
            .find(|a| a["filename"].as_str().unwrap().starts_with("DSC_0888"))
            .unwrap();
        let rep_id = pair_rep["id"].as_str().unwrap().to_owned();
        let rep_detail = svc.execute("asset.get", json!({"id": rep_id})).unwrap();
        let variants = rep_detail["variants"].as_array().unwrap();
        let raw_id = variants[0]["id"].as_str().unwrap().to_owned();
        let jpg_id = variants[1]["id"].as_str().unwrap().to_owned();

        // Rating and cropping the grid representative writes shared `DSC_0888.xmp` and is never clobbered by unmarked RAW on library write.
        svc.execute("asset.rate", json!({"id": jpg_id, "rating": 5}))
            .unwrap();
        svc.execute(
            "asset.crop",
            json!({"id": jpg_id, "x": 0.05, "y": 0.1, "width": 0.8, "height": 0.7}),
        )
        .unwrap();
        assert!(svc.flush_remote_xmp(Duration::from_secs(5)));

        let paired_write = svc
            .execute("asset.xmp.write", json!({"library_id": paired_lib_id}))
            .unwrap();
        assert_eq!(paired_write["written"], 2, "{paired_write}");
        assert_eq!(paired_write["skipped"], 1, "{paired_write}");
        {
            let store = server.store.lock().unwrap();
            let parsed_pair =
                xmp::parse_xmp_str(std::str::from_utf8(&store[&pair_xmp]).unwrap()).unwrap();
            assert_eq!(parsed_pair.rating, Some(5));
            assert!(parsed_pair.crop.flatten().is_some());
            // A mixed-case suffix with the exact stem must be updated in place.
            assert!(store.contains_key(&mixed_xmp));
            assert!(!store.contains_key(&format!("{prefix_root}/paired/DSC_0900.xmp")));
        }

        // External update to `DSC_0888.xmp` read via `[jpg_id]` must update both JPEG and RAW halves.
        {
            let mut store = server.store.lock().unwrap();
            let prev_xml = std::str::from_utf8(&store[&pair_xmp]).unwrap().to_owned();
            let updated_bytes =
                xmp::prepare_sidecar_bytes(Some(&prev_xml), 2, "pick", Some("green"), None, None)
                    .unwrap()
                    .unwrap();
            store.insert(pair_xmp, updated_bytes);
        }
        let paired_read = svc
            .execute("asset.xmp.read", json!({"ids": [jpg_id]}))
            .unwrap();
        assert_eq!(paired_read["updated"], 2, "{paired_read}");
        for member_id in [&raw_id, &jpg_id] {
            let member = svc.execute("asset.get", json!({"id": member_id})).unwrap();
            assert_eq!(member["rating"], 2);
            assert_eq!(member["flag"], "pick");
            assert_eq!(member["color_label"], "green");
            assert!(member["crop"].is_null());
        }
    }
}
