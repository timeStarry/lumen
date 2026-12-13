use super::*;

fn atom(name: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let size = u32::try_from(8 + data.len()).unwrap();
    [&size.to_be_bytes()[..], &name[..], data].concat()
}

fn heif_with_exif(offset: usize) -> Vec<u8> {
    let mut bytes = atom(b"ftyp", b"heic\0\0\0\0heic");
    let entry = atom(b"infe", b"\x02\0\0\0\0\x01\0\0Exif\0");
    let info = atom(b"iinf", &[&b"\0\0\0\0\0\x01"[..], &entry].concat());
    let mut locations = b"\0\0\0\0\x44\0\0\x01\0\x01\0\0\0\x01".to_vec();
    locations.extend_from_slice(&(offset as u32).to_be_bytes());
    locations.extend_from_slice(&68_u32.to_be_bytes());
    let iloc = atom(b"iloc", &locations);
    bytes.extend(atom(b"meta", &[&[0; 4][..], &info, &iloc].concat()));
    let rest = DECLARED_SIZE - bytes.len();
    bytes.extend_from_slice(&(rest as u32).to_be_bytes());
    bytes.extend_from_slice(b"mdat");
    bytes.resize(DECLARED_SIZE, 0);
    bytes[offset + 4..offset + 68].copy_from_slice(&exif_prefix()[..64]);
    bytes
}

#[test]
fn heif_exif_in_a_later_prefix_chunk_is_found_without_downloading_a_preview() {
    let data = tempfile::tempdir().unwrap();
    let server = MetadataServer::with_extension(1, "heic");
    *server.body_override.lock().unwrap() = Some(heif_with_exif(PREFIX_SIZE + 32));
    let service = Service::open(data.path()).unwrap();
    let library = remote_library(&service, &server);
    start(&service, &library);
    let done = terminal(&service, &library);
    assert_eq!(done["known"], 1, "{done}");
    assert_eq!(done["missing"], 0);
    assert_eq!(server.full_gets().len(), 1);
    originals_remain_uncached(&service);
}

#[test]
fn video_metadata_beyond_an_unseekable_prefix_remains_retryable() {
    let data = tempfile::tempdir().unwrap();
    let server = MetadataServer::with_extension(1, "mov");
    let mut movie = atom(b"ftyp", b"qt  \0\0\0\0qt  ");
    let tail = atom(b"moov", &atom(b"mvhd", &[0; 100]));
    let mdat_len = DECLARED_SIZE - movie.len() - tail.len();
    movie.extend_from_slice(&(mdat_len as u32).to_be_bytes());
    movie.extend_from_slice(b"mdat");
    movie.resize(DECLARED_SIZE - tail.len(), 0);
    movie.extend(tail);
    *server.body_override.lock().unwrap() = Some(movie);
    let service = Service::open(data.path()).unwrap();
    let library = remote_library(&service, &server);
    start(&service, &library);
    let done = terminal(&service, &library);
    assert_eq!(done["pending"], 1, "{done}");
    assert_eq!(done["missing"], 0);
    assert_eq!(done["job"]["status"], "failed");
    assert!(done["job"]["error"]
        .as_str()
        .unwrap()
        .contains("视频元数据"));
    assert_eq!(server.full_gets().len(), 1);
    originals_remain_uncached(&service);
}

#[test]
fn failed_reads_waiting_for_the_registry_do_not_block_progress_or_update_cancellation() {
    for kind in ["capture_index", "fingerprint"] {
        let data = tempfile::tempdir().unwrap();
        let server = MetadataServer::new(2);
        // Deliberately shorter than the listing. The worker must recheck the
        // stored connection after this error and before starting another file.
        *server.body_override.lock().unwrap() = Some(vec![0; 17]);
        let service = Service::open(data.path()).unwrap();
        let library = remote_library(&service, &server);
        let params = json!({"library_id":library["id"]});
        server.pause();
        service
            .execute(&format!("library.{kind}.start"), params.clone())
            .unwrap();
        server.wait_for_prefix_get();
        let registry = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(data.path().join("storage/storage.lock"))
            .unwrap();
        registry.lock().unwrap();
        server.resume();
        let result = thread::scope(|scope| {
            let (send, receive) = mpsc::channel();
            let service = &service;
            scope.spawn(move || {
                let deadline = Instant::now() + Duration::from_secs(5);
                loop {
                    let state = service
                        .execute(&format!("library.{kind}.status"), params.clone())
                        .unwrap();
                    if state["job"]["failed"] == 1 {
                        if kind == "fingerprint" {
                            assert_eq!(state["remote"], true);
                        }
                        let report = service.prepare_update(Duration::ZERO).unwrap();
                        let _ = send.send(report);
                        return;
                    }
                    assert!(Instant::now() < deadline, "{state}");
                    thread::sleep(Duration::from_millis(10));
                }
            });
            let received = receive.recv_timeout(Duration::from_secs(4));
            registry.unlock().unwrap();
            received
        });
        let prepared = result.expect("index progress blocked on a connection change");
        assert_eq!(prepared.report.cancelled_jobs, 1);
        assert!(prepared.report.timed_out);
        assert!(prepared.ticket.is_none());
        assert!(!service.quiesce(Duration::from_secs(5)).unwrap().timed_out);
        assert_eq!(server.full_gets().len(), 1);
    }
}
