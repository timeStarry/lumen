use neb_service::Service;
use serde_json::json;
use std::fs;

#[test]
fn local_library_mismatch_and_bad_backup_do_not_write_or_consume_a_plan() {
    let data = tempfile::tempdir().unwrap();
    let card = tempfile::tempdir().unwrap();
    let target = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let service = Service::open(data.path()).unwrap();
    fs::write(card.path().join("A.JPG"), b"photo").unwrap();
    let library = service
        .execute("library.add", json!({"name":"Photos","root":target.path()}))
        .unwrap();
    let wrong = service
        .execute("library.add", json!({"name":"Other","root":other.path()}))
        .unwrap();
    for backup in [json!(" "), json!(false), json!([])] {
        let error = service
            .execute(
                "import.plan",
                json!({
                    "source":card.path(),"destination":target.path(),"backup_destination":backup
                }),
            )
            .unwrap_err();
        assert_eq!(error.code, "E_INVALID");
    }
    let plan = service
        .execute(
            "import.plan",
            json!({"source":card.path(),"destination":target.path()}),
        )
        .unwrap();
    for request in [
        json!({"plan_id":plan["id"],"library_id":wrong["id"]}),
        json!({"plan_id":plan["id"],"library_id":false}),
        json!({"plan_id":plan["id"],"library_id":" "}),
        json!({"plan_id":plan["id"],"backup_destination":other.path()}),
        json!({"plan_id":plan["id"],"selected_sources":[]}),
    ] {
        let error = service.execute("import.execute", request).unwrap_err();
        assert_eq!(error.code, "E_INVALID");
        assert!(!target.path().join("A.JPG").exists());
        assert!(!other.path().join("A.JPG").exists());
        assert_eq!(
            service.execute("import.history", json!({})).unwrap(),
            json!([])
        );
    }
    let result = service
        .execute(
            "import.execute",
            json!({"plan_id":plan["id"],"library_id":library["id"]}),
        )
        .unwrap();
    assert_eq!(result["copied"], 1);
    assert_eq!(result["library_id"], library["id"]);
    assert_eq!(fs::read(target.path().join("A.JPG")).unwrap(), b"photo");
    assert_eq!(fs::read(card.path().join("A.JPG")).unwrap(), b"photo");
    let status = service.execute("import.status", json!({})).unwrap();
    assert_eq!(status["active"], false);
    assert_eq!(status["plan_id"], json!(null));
    assert_eq!(status["progress"]["plan_id"], plan["id"]);
    assert_eq!(status["progress"]["processed_bytes"], 5);
    assert_eq!(status["progress"]["copied_bytes"], 5);
    assert_eq!(
        service
            .execute("import.cancel", json!({"plan_id":null}))
            .unwrap_err()
            .code,
        "E_INVALID"
    );
    assert_eq!(
        service
            .execute("import.cancel", json!({"plan_id":plan["id"]}))
            .unwrap(),
        json!({"active":false,"cancelling":false})
    );
}
