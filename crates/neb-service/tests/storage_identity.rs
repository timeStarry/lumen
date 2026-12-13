//! Exercise multiple long-lived clients without contacting a remote or a system keychain.
use neb_service::Service;
use serde_json::{json, Value};
use std::{fs, path::Path};

fn account(kind: &str, name: &str) -> Value {
    let mut request = json!({
        "name": "Folder", "kind":kind, "endpoint":"https://account.invalid",
        "remember_credentials":false
    });
    if kind == "s3" {
        request["bucket"] = json!("photos");
        request["access_key"] = json!(name);
        request["secret_key"] = json!("synthetic");
    } else {
        request["username"] = json!(name);
        request["password"] = json!("synthetic");
    }
    request
}

fn bind(service: &Service, source: &Value) -> Value {
    service
        .execute(
            "library.add",
            json!({"name":"Linked","storage_id":source["id"],"prefix":"photos"}),
        )
        .unwrap()
}

#[test]
fn a_library_cannot_inherit_another_accounts_keys_or_cache_on_reconnect() {
    for kind in ["webdav", "s3"] {
        let data = tempfile::tempdir().unwrap();
        let first = Service::open(data.path()).unwrap();
        let source = first
            .execute("storage.add", account(kind, "first-fixture"))
            .unwrap();
        let library = bind(&first, &source);
        let other = Service::open(data.path()).unwrap();
        let settings = data.path().join("storage/storage.json");
        let saved = fs::read(&settings).unwrap();
        for guarded in [true, false] {
            let mut update = account(kind, "other-fixture");
            if guarded {
                update["expected_id"] = source["id"].clone();
                update["expected_revision"] = source["revision"].clone();
                update["confirm_same_account"] = json!(true); // does not override a known mismatch
            }
            let error = other.execute("storage.add", update).unwrap_err();
            assert_eq!(error.code, "E_CONFLICT", "{error:?}");
            assert!(!error.message.contains("fixture"));
            assert_eq!(fs::read(&settings).unwrap(), saved);
        }
        let mut same = account(kind, "first-fixture");
        same[if kind == "s3" {
            "secret_key"
        } else {
            "password"
        }] = json!("rotated");
        let updated = other.execute("storage.add", same).unwrap();
        assert_ne!(updated["revision"], source["revision"]);
        assert_eq!(updated["id"], source["id"]);
        let current = first.execute("library.list", json!({})).unwrap();
        assert_eq!(current[0]["id"], library["id"]);
        assert_eq!(current[0]["source_revision"], updated["revision"]);
        assert!(!current.to_string().contains("account_binding"));
        assert!(!fs::read_to_string(&settings)
            .unwrap()
            .contains("first-fixture"));
        other
            .execute("library.remove", json!({"id":library["id"]}))
            .unwrap();
        other
            .execute("storage.add", account(kind, "other-fixture"))
            .unwrap();
    }
}

fn legacy_settings(root: &Path) {
    fs::create_dir_all(root.join("storage")).unwrap();
    let configs = ["alpha", "beta"].map(|id| {
        json!({
            "id":id, "kind":"webdav", "name":id, "endpoint":format!("https://{id}.invalid"),
            "root":"", "remember_credentials":false
        })
    });
    fs::write(
        root.join("storage/storage.json"),
        serde_json::to_vec(&configs).unwrap(),
    )
    .unwrap();
}

#[test]
fn legacy_session_only_library_requires_an_explicit_one_time_account_confirmation() {
    let data = tempfile::tempdir().unwrap();
    legacy_settings(data.path());
    let app = Service::open(data.path()).unwrap();
    let source = app.execute("storage.list", json!({})).unwrap()[0].clone();
    bind(&app, &source);
    let mut update = account("webdav", "old-fixture");
    update["endpoint"] = source["endpoint"].clone();
    update["expected_id"] = source["id"].clone();
    update["expected_revision"] = source["revision"].clone();
    assert_eq!(
        app.execute("storage.add", update.clone()).unwrap_err().code,
        "E_CONFIRM_ACCOUNT"
    );
    update["confirm_same_account"] = json!(true);
    let saved = app.execute("storage.add", update.clone()).unwrap();
    update["expected_revision"] = saved["revision"].clone();
    update["confirm_same_account"] = json!(false);
    app.execute("storage.add", update).unwrap();
}

#[test]
fn matching_empty_legacy_revisions_and_prefixes_do_not_authorize_a_different_location() {
    let data = tempfile::tempdir().unwrap();
    legacy_settings(data.path());
    let app = Service::open(data.path()).unwrap();
    let sources = app.execute("storage.list", json!({})).unwrap();
    let library = bind(&app, &sources[0]);
    let card = tempfile::tempdir().unwrap();
    fs::write(card.path().join("A.jpg"), b"fixture").unwrap();
    assert_eq!(sources[0]["revision"], sources[1]["revision"]);
    let error=app.execute("import.plan", json!({
        "source":card.path(),"library_id":library["id"],"expected_storage_id":sources[1]["id"],
        "expected_revision":sources[1]["revision"],"expected_prefix":"photos"
    })).unwrap_err();
    assert_eq!(error.code, "E_CONFLICT");
    assert_eq!(app.execute("import.history", json!({})).unwrap(), json!([]));
}
