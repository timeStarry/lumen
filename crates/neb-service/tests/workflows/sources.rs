use super::*;

#[test]
fn relative_folders_match_the_library_index_even_when_storage_is_disconnected() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("storage");
    photos(&root.join("prefix"));
    let svc = Service::open(tmp.path().join("data")).unwrap();
    let src = svc
        .execute(
            "storage.add",
            json!({"kind":"local","name":"Drive","endpoint":root}),
        )
        .unwrap();
    let library = svc
        .execute(
            "library.add",
            json!({"storage_id":src["id"],"name":"Offline","prefix":"prefix"}),
        )
        .unwrap();
    let lib = library["id"].as_str().unwrap();
    assert_eq!(
        create(&svc, lib, json!({})).unwrap_err().code,
        "E_NOT_FOUND"
    );
    svc.execute("library.scan", json!({"library_id":lib}))
        .unwrap();
    fs::rename(&root, tmp.path().join("disconnected")).unwrap();
    let folder = svc
        .execute("library.folders", json!({"library_id":lib}))
        .unwrap()["folders"][0]["path"]
        .clone();
    assert_eq!(folder, FOLDER);
    let job = create(&svc, lib, json!({"folder":folder})).unwrap();
    assert_eq!(job["folder"], FOLDER);
    assert_eq!(job["source_unavailable"], false);
    assert_eq!(
        svc.execute("asset.stats", json!({"library_id":lib,"folder":folder}))
            .unwrap()["photos"],
        1
    );
    for missing in [
        "group_100%",
        "Group_1%",
        "Group_100",
        "prefix/Group_100%",
        "child",
    ] {
        assert_eq!(
            create(&svc, lib, json!({"folder":missing}))
                .unwrap_err()
                .code,
            "E_NOT_FOUND"
        );
    }
    for invalid in [
        "/absolute",
        "C:/photos",
        r"C:\photos",
        "a//b",
        "a/../b",
        "./a",
        "a\0b",
    ] {
        assert_eq!(
            create(&svc, lib, json!({"folder":invalid}))
                .unwrap_err()
                .code,
            "E_INVALID"
        );
    }
    let db = catalog(&tmp);
    db.execute("UPDATE assets SET trashed_at='2026-01-01'", [])
        .unwrap();
    assert_eq!(
        create(&svc, lib, json!({"folder":folder}))
            .unwrap_err()
            .code,
        "E_NOT_FOUND"
    );
    assert_eq!(list(&svc), [job]);
}

#[test]
fn relocate_preserves_identity_but_rebind_and_remove_permanently_detach() {
    let (tmp, svc, lib) = setup();
    let job = create(&svc, &lib, json!({"folder":FOLDER})).unwrap();
    let moved = tmp.path().join("moved");
    fs::rename(tmp.path().join("original"), &moved).unwrap();
    svc.execute("library.relocate", json!({"id":lib,"root":moved}))
        .unwrap();
    svc.execute("library.update", json!({"id":lib,"name":"Renamed"}))
        .unwrap();
    let active = list(&svc).remove(0);
    assert_eq!(active["source_unavailable"], false);
    assert_eq!(active["library_name"], "Renamed");
    assert_eq!(active["revision"], job["revision"]);
    let replacement = tmp.path().join("replacement");
    photos(&replacement);
    for root in [&replacement, &moved] {
        svc.execute(
            "library.update",
            json!({"id":lib,"root":root,"name":"Replacement"}),
        )
        .unwrap();
        svc.execute("library.scan", json!({"library_id":lib}))
            .unwrap();
        let stale = list(&svc).remove(0);
        assert_eq!(stale["source_unavailable"], true);
        assert_eq!(stale["library_name"], "Renamed");
        assert_eq!(stale["revision"], 2);
        assert_eq!(
            update(&svc, &stale, json!({"completed":1}))
                .unwrap_err()
                .code,
            "E_CONFLICT"
        );
    }
    assert_eq!(
        update(&svc, &job, json!({"archived":true}))
            .unwrap_err()
            .code,
        "E_CONFLICT"
    );
    let archived = update(&svc, &list(&svc)[0], json!({"archived":true})).unwrap();
    assert_eq!(archived["source_unavailable"], true);
    let fresh = create(&svc, &lib, json!({"folder":FOLDER})).unwrap();
    assert_eq!(fresh["source_unavailable"], false);
    svc.execute("library.remove", json!({"id":lib})).unwrap();
    let jobs = list(&svc);
    assert_eq!(jobs.len(), 2);
    assert!(jobs.iter().all(|j| j["source_unavailable"] == true));
    assert_eq!(
        create(&svc, &lib, json!({})).unwrap_err().code,
        "E_NOT_FOUND"
    );
    assert!(moved.join(FOLDER).join("child/photo.ppm").is_file());
}

#[test]
fn exact_batch_links_outlive_the_recent_list_and_never_reconnect_after_delete() {
    let (tmp, svc, lib) = setup();
    let db = catalog(&tmp);
    let batch =
        "INSERT INTO import_batches(id,library_id,source,rules_json,started_at,status,copied)
        VALUES('original',?1,'camera','{}','2020-01-01T00:00:00Z','completed',1)";
    db.execute(batch, [&lib]).unwrap();
    let params = json!({"import_batch_id":"original"});
    assert_eq!(
        create(&svc, &lib, params.clone()).unwrap_err().code,
        "E_NOT_FOUND"
    );
    db.execute("UPDATE assets SET import_batch_id='original'", [])
        .unwrap();
    assert_eq!(
        create(
            &svc,
            &lib,
            json!({"folder":FOLDER,"import_batch_id":"original"})
        )
        .unwrap_err()
        .code,
        "E_INVALID"
    );
    let before = svc
        .execute("import.batches", json!({"library_id":lib}))
        .unwrap()[0]
        .clone();
    assert_eq!(before["asset_count"], 1);
    db.execute(
        "WITH RECURSIVE nums(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM nums WHERE n<205)
         INSERT INTO import_batches(id,library_id,source,rules_json,started_at,status)
         SELECT n,?1,'camera','{}','2026-01-01T00:00:00Z','completed' FROM nums",
        [&lib],
    )
    .unwrap();
    let recent = svc
        .execute("import.batches", json!({"library_id":lib}))
        .unwrap();
    assert!(!recent.as_array().unwrap().contains(&before));
    for _ in 0..2 {
        let job = create(&svc, &lib, params.clone()).unwrap();
        assert_eq!(job["batch"], before);
        assert_eq!(job["import_batch_id"], before["id"]);
        assert!(job.get("folder").is_none());
    }
    assert!(list(&svc).iter().all(|j| j["batch"] == before));
    db.execute("DELETE FROM import_batches WHERE id='original'", [])
        .unwrap();
    db.execute(batch, [&lib]).unwrap();
    for j in list(&svc) {
        assert_eq!(j["source_unavailable"], true);
        assert!(j.get("batch").is_none());
        assert_eq!(j["revision"], 2);
    }
}

#[test]
fn a_batch_id_cannot_open_another_library_even_if_a_stale_asset_points_to_it() {
    let (tmp, svc, lib) = setup();
    let root = tmp.path().join("other");
    photos(&root);
    let other = svc
        .execute("library.add", json!({"name":"B","root":root}))
        .unwrap();
    let db = catalog(&tmp);
    db.execute(
        "INSERT INTO import_batches(id,library_id,source,rules_json,started_at,status,copied)
         VALUES('foreign',?1,'camera','{}','2026-01-01T00:00:00Z','completed',1)",
        [other["id"].as_str().unwrap()],
    )
    .unwrap();
    db.execute(
        "UPDATE assets SET import_batch_id='foreign' WHERE library_id=?1",
        [&lib],
    )
    .unwrap();
    assert_eq!(
        create(&svc, &lib, json!({"import_batch_id":"foreign"}))
            .unwrap_err()
            .code,
        "E_NOT_FOUND"
    );
    db.execute("UPDATE libraries SET hidden=1 WHERE id=?1", [&lib])
        .unwrap();
    assert_eq!(
        create(&svc, &lib, json!({})).unwrap_err().code,
        "E_NOT_FOUND"
    );
    assert!(list(&svc).is_empty());
}
