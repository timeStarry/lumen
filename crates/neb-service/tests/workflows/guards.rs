use super::*;

const READS: [&str; 3] = ["asset.list", "asset.ids", "asset.stats"];

fn get(svc: &Service, job: &Value) -> Value {
    svc.execute("workflow.get", json!({"id":job["id"]}))
        .unwrap()
}

fn expect_conflict(svc: &Service, scope: &Value) {
    for command in READS {
        assert_eq!(
            svc.execute(command, scope.clone()).unwrap_err().code,
            "E_CONFLICT"
        );
    }
}

#[test]
fn a_second_client_cannot_retarget_a_stale_dialog_or_photo_view() {
    let (tmp, svc, lib) = setup();
    let other = Service::open(tmp.path().join("data")).unwrap();
    let libraries = svc.execute("library.list", json!({})).unwrap();
    let root = &libraries[0]["root"];
    let form = json!({"folder":FOLDER,"expected_binding":{"root":root}});
    let job = create(&svc, &lib, form.clone()).unwrap();
    assert_eq!(get(&svc, &job), job);
    assert!(job.get("expected_binding").is_none());
    let scope = json!({"workflow_id":job["id"],"library_id":lib,"folder":FOLDER});
    for command in READS {
        svc.execute(command, scope.clone()).unwrap();
    }
    let new_root = tmp.path().join("replacement");
    photos(&new_root);
    other
        .execute("library.update", json!({"id":lib,"root":new_root}))
        .unwrap();
    other
        .execute("library.scan", json!({"library_id":lib}))
        .unwrap();
    let conflict = create(&svc, &lib, form).unwrap_err();
    assert_eq!(conflict.code, "E_CONFLICT");
    assert!(!conflict.message.contains(root.as_str().unwrap()));
    let stale = get(&svc, &job);
    assert_eq!(stale["source_unavailable"], true);
    assert_eq!(stale, list(&svc)[0]);
    // Warm the ordinary shared query cache with the new photos. This must
    // not let stale workflow requests return even an otherwise valid hit.
    let normal = json!({"library_id":lib,"folder":FOLDER});
    assert_eq!(svc.execute("asset.ids", normal).unwrap()["total"], 1);
    expect_conflict(&svc, &scope);
    expect_conflict(
        &svc,
        &json!({"workflow_id":job["id"],"library_id":lib,"folder":FOLDER,"sort_by":"created_at"}),
    );
}

#[test]
fn workflow_guard_cannot_broaden_the_scope_or_be_saved_as_a_smart_rule() {
    let (_tmp, svc, lib) = setup();
    let job = create(&svc, &lib, json!({"folder":FOLDER})).unwrap();
    let id = &job["id"];
    for request in [
        json!({"workflow_id":id}),
        json!({"workflow_id":id,"library_id":lib}),
        json!({"workflow_id":id,"library_id":lib,"folder":"elsewhere"}),
        json!({"workflow_id":id,"library_id":lib,"folder":FOLDER,"import_batch_id":"x"}),
        json!({"workflow_id":"unknown","library_id":lib,"folder":FOLDER}),
    ] {
        expect_conflict(&svc, &request);
    }
    let filtered = json!({"workflow_id":id,"library_id":lib,"folder":FOLDER,"rating":5});
    assert_eq!(svc.execute("asset.stats", filtered).unwrap()["photos"], 0);
    let invalid_rules =
        json!({"name":"Smart","library_id":lib,"kind":"smart","rules":{"workflow_id":id}});
    assert_eq!(
        svc.execute("collection.create", invalid_rules)
            .unwrap_err()
            .code,
        "E_INVALID"
    );
    assert_eq!(
        svc.execute("workflow.get", json!({"id":"absent"}))
            .unwrap_err()
            .code,
        "E_NOT_FOUND"
    );
    assert_eq!(
        svc.execute("workflow.get", json!({})).unwrap_err().code,
        "E_INVALID"
    );
}

#[test]
fn original_local_source_can_be_detached_without_losing_work_or_folder_scope() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("photos");
    let sub = root.join("nested");
    photos(&sub);
    let svc = Service::open(tmp.path().join("data")).unwrap();
    let source = svc
        .execute(
            "storage.add",
            json!({"kind":"local","name":"Local","endpoint":root}),
        )
        .unwrap();
    let library = svc
        .execute(
            "library.add",
            json!({"name":"Album","storage_id":source["id"],"prefix":"nested"}),
        )
        .unwrap();
    let lib = library["id"].as_str().unwrap();
    svc.execute("library.scan", json!({"library_id":lib}))
        .unwrap();
    let binding =
        json!({"root":library["root"],"source_prefix":"nested","storage_id":source["id"]});
    for wrong in [
        json!({"root":library["root"],"source_prefix":"other","storage_id":source["id"]}),
        json!({"root":library["root"],"source_prefix":"nested","storage_id":null}),
    ] {
        assert_eq!(
            create(&svc, lib, json!({"expected_binding":wrong}))
                .unwrap_err()
                .code,
            "E_CONFLICT"
        );
    }
    let job = create(
        &svc,
        lib,
        json!({"folder":FOLDER,"expected_binding":binding}),
    )
    .unwrap();
    let query = json!({"library_id":lib,"folder":FOLDER,"workflow_id":job["id"]});
    let before = svc.execute("asset.ids", query.clone()).unwrap();
    assert_eq!(before["total"], 1);
    svc.execute("library.update", json!({"id":lib,"root":sub}))
        .unwrap();
    assert_eq!(get(&svc, &job), job);
    assert_eq!(svc.execute("asset.ids", query).unwrap(), before);
    assert_eq!(
        create(&svc, lib, json!({"expected_binding":binding}))
            .unwrap_err()
            .code,
        "E_CONFLICT"
    );
}

#[test]
fn a_batch_guard_requires_the_exact_batch_and_checks_it_on_every_read() {
    let (tmp, svc, lib) = setup();
    let db = catalog(&tmp);
    db.execute(
        "INSERT INTO import_batches(id,library_id,source,rules_json,started_at,status)
                VALUES('b',?1,'camera','{}','2026-02-01T00:00:00Z','completed')",
        [&lib],
    )
    .unwrap();
    db.execute("UPDATE assets SET import_batch_id='b'", [])
        .unwrap();
    let job = create(&svc, &lib, json!({"import_batch_id":"b"})).unwrap();
    let scope = json!({"library_id":lib,"import_batch_id":"b","workflow_id":job["id"]});
    assert_eq!(job, get(&svc, &job));
    for command in READS {
        svc.execute(command, scope.clone()).unwrap();
    }
    expect_conflict(&svc, &json!({"library_id":lib,"workflow_id":job["id"]}));
    db.execute("DELETE FROM import_batches WHERE id='b'", [])
        .unwrap();
    expect_conflict(&svc, &scope);
}
