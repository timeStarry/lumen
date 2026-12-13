use super::*;
use sha2::{Digest, Sha256};

#[test]
fn attaching_storage_during_a_scan_fails_fast_and_can_be_retried() {
    let (tmp, svc, lib) = setup();
    let job = create(&svc, &lib, json!({"folder":FOLDER})).unwrap();
    let src = svc
        .execute(
            "storage.add",
            json!({"name":"Disk","kind":"local","endpoint":tmp.path()}),
        )
        .unwrap();
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(tmp.path().join("data/catalog/library-locks").join(format!(
            "{}.lock",
            hex::encode(Sha256::digest(lib.as_bytes()))
        )))
        .unwrap();
    lock.lock_shared().unwrap();
    let params = json!({"name":"Disk album","storage_id":src["id"],"prefix":"original"});
    assert_eq!(
        svc.execute("library.add", params.clone()).unwrap_err().code,
        "E_IN_USE"
    );
    assert_eq!(list(&svc), std::slice::from_ref(&job));
    drop(lock);
    let bound = svc.execute("library.add", params).unwrap();
    assert_eq!(bound["storage_id"], src["id"]);
    assert_eq!(list(&svc), [job]);
}

#[test]
fn attaching_the_same_local_directory_preserves_assets_edits_and_work() {
    for (source_root, prefix) in [("", ""), ("root", "trips/album")] {
        let tmp = tempfile::tempdir().unwrap();
        let endpoint = tmp.path().join("storage");
        let root = endpoint.join(source_root).join(prefix);
        photos(&root);
        let original = root.join(FOLDER).join("child/photo.ppm");
        let bytes = fs::read(&original).unwrap();
        let svc = Service::open(tmp.path().join("data")).unwrap();
        let library = svc
            .execute("library.add", json!({"name":"Direct","root":root}))
            .unwrap();
        let lib = library["id"].as_str().unwrap();
        svc.execute("library.scan", json!({"library_id":lib}))
            .unwrap();
        let job = create(&svc, lib, json!({"folder":FOLDER})).unwrap();
        let job = update(&svc, &job, json!({"completed":1})).unwrap();
        let scope = json!({"library_id":lib,"folder":FOLDER,"workflow_id":job["id"]});
        let before = svc.execute("asset.ids", scope.clone()).unwrap();
        assert_eq!(before["total"], 1);
        let id = &before["ids"][0];
        svc.execute("asset.rate", json!({"id":id,"rating":4}))
            .unwrap();
        let edited = svc
            .execute(
                "asset.crop",
                json!({"id":id,"x":0.0,"y":0.0,"width":0.5,"height":1.0}),
            )
            .unwrap();

        let src = svc
            .execute(
                "storage.add",
                json!({"name":"Disk","kind":"local","endpoint":endpoint,"root":source_root}),
            )
            .unwrap();
        let params = json!({"name":"Disk album","storage_id":src["id"],"prefix":prefix});
        let bound = svc.execute("library.add", params.clone()).unwrap();
        assert_eq!(bound["id"], lib);
        assert_eq!(bound["root"], library["root"]);
        assert_eq!(bound["storage_id"], src["id"]);
        assert_eq!(bound["source_prefix"], prefix);
        assert_eq!(list(&svc), std::slice::from_ref(&job));
        assert_eq!(svc.execute("asset.ids", scope.clone()).unwrap(), before);
        let after = svc.execute("asset.get", json!({"id":id})).unwrap();
        assert_eq!(after["rating"], 4);
        assert_eq!(after["crop"], edited["crop"]);
        assert_eq!(
            after["key"],
            format!("{prefix}/{FOLDER}/child/photo.ppm").trim_start_matches('/')
        );
        let folders = svc
            .execute("library.folders", json!({"library_id":lib}))
            .unwrap();
        assert_eq!(folders["folders"][0]["path"], FOLDER);
        svc.execute("library.add", params).unwrap();
        assert_eq!(svc.execute("asset.ids", scope.clone()).unwrap(), before);
        assert_eq!(list(&svc), std::slice::from_ref(&job));

        // The explicit update path must also preserve identity both ways.
        svc.execute("library.update", json!({"id":lib,"root":root}))
            .unwrap();
        assert_eq!(svc.execute("asset.ids", scope.clone()).unwrap(), before);
        svc.execute(
            "library.update",
            json!({"id":lib,"storage_id":src["id"],"source_prefix":prefix}),
        )
        .unwrap();
        assert_eq!(svc.execute("asset.ids", scope).unwrap(), before);
        assert_eq!(list(&svc), [job]);
        let round_trip = svc.execute("asset.get", json!({"id":id})).unwrap();
        assert_eq!(round_trip["rating"], 4);
        assert_eq!(round_trip["crop"], edited["crop"]);
        assert_eq!(round_trip["key"], after["key"]);
        assert_eq!(fs::read(&original).unwrap(), bytes);
    }
}

#[test]
fn a_failed_binding_rolls_back_file_keys_and_workflow_identity() {
    let (tmp, svc, lib) = setup();
    let job = create(&svc, &lib, json!({"folder":FOLDER})).unwrap();
    let src = svc
        .execute(
            "storage.add",
            json!({"name":"Disk","kind":"local","endpoint":tmp.path()}),
        )
        .unwrap();
    let db = catalog(&tmp);
    db.execute_batch(
        "CREATE TRIGGER fail_local_binding BEFORE UPDATE OF storage_id ON libraries
         BEGIN SELECT RAISE(ABORT,'test rollback'); END;",
    )
    .unwrap();
    let params = json!({"name":"Disk album","storage_id":src["id"],"prefix":"original"});
    assert!(svc.execute("library.add", params.clone()).is_err());
    assert_eq!(list(&svc), std::slice::from_ref(&job));
    let scope = json!({"library_id":lib,"folder":FOLDER,"workflow_id":job["id"]});
    assert_eq!(svc.execute("asset.ids", scope.clone()).unwrap()["total"], 1);
    db.execute_batch("DROP TRIGGER fail_local_binding").unwrap();
    svc.execute("library.add", params).unwrap();
    assert_eq!(list(&svc), [job]);
    assert_eq!(svc.execute("asset.ids", scope).unwrap()["total"], 1);
}

#[test]
fn a_different_local_directory_cannot_take_over_an_existing_catalog_by_id() {
    let (tmp, svc, lib) = setup();
    let job = create(&svc, &lib, json!({"folder":FOLDER})).unwrap();
    let another = tmp.path().join("other");
    photos(&another);
    let src = svc
        .execute(
            "storage.add",
            json!({"name":"Different","kind":"local","endpoint":another}),
        )
        .unwrap();
    let core = neb_core::Core::open(tmp.path().join("data/catalog")).unwrap();
    let error = core
        .bind_storage(&lib, src["id"].as_str().unwrap(), "")
        .unwrap_err();
    assert!(error.to_string().starts_with("E_CONFLICT"));
    assert!(core.library(&lib).unwrap().storage_id.is_none());
    assert_eq!(list(&svc), [job]);
}
