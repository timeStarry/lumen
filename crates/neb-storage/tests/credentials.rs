use neb_storage::{AddStorageRequest, CredentialStore, CredentialStoreError, StorageRegistry};
use std::{
    collections::HashMap,
    fs,
    io::{Read, Write},
    net::TcpListener,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Mutex,
    },
    thread::JoinHandle,
};
use zeroize::Zeroizing;

#[derive(Default)]
struct MockVault {
    records: Mutex<HashMap<String, Zeroizing<Vec<u8>>>>,
    loads: AtomicUsize,
    writes: AtomicUsize,
    deletes: AtomicUsize,
    fail_load: AtomicBool,
    fail_save: AtomicBool,
    fail_delete: AtomicBool,
    ignore_delete: AtomicBool,
    block_next_publish: Mutex<Option<std::path::PathBuf>>,
}

impl MockVault {
    fn fail_publication(&self, data: &std::path::Path) {
        *self.block_next_publish.lock().unwrap() = Some(data.to_owned());
    }

    fn after_vault_change(&self) {
        // The registry reloads under the process lock before touching the
        // vault. Fail after the write so rollback is exercised, not preflight.
        if let Some(dir) = self.block_next_publish.lock().unwrap().take() {
            fs::rename(dir.join("storage.json"), dir.join("previous.json")).unwrap();
            fs::create_dir(dir.join("storage.json")).unwrap();
        }
    }
}

impl CredentialStore for MockVault {
    fn load(&self, key: &str) -> Result<Option<Zeroizing<Vec<u8>>>, CredentialStoreError> {
        self.loads.fetch_add(1, Ordering::SeqCst);
        if self.fail_load.load(Ordering::SeqCst) {
            return Err(CredentialStoreError::Unavailable);
        }
        Ok(self.records.lock().unwrap().get(key).cloned())
    }
    fn save(&self, key: &str, secret: &[u8]) -> Result<(), CredentialStoreError> {
        self.writes.fetch_add(1, Ordering::SeqCst);
        if self.fail_save.load(Ordering::SeqCst) {
            return Err(CredentialStoreError::Unavailable);
        }
        self.records
            .lock()
            .unwrap()
            .insert(key.into(), Zeroizing::new(secret.to_vec()));
        self.after_vault_change();
        Ok(())
    }
    fn delete(&self, key: &str) -> Result<(), CredentialStoreError> {
        self.deletes.fetch_add(1, Ordering::SeqCst);
        if self.fail_delete.load(Ordering::SeqCst) {
            return Err(CredentialStoreError::Unavailable);
        }
        if !self.ignore_delete.load(Ordering::SeqCst) {
            self.records.lock().unwrap().remove(key);
            self.after_vault_change();
        }
        Ok(())
    }
}

fn request(endpoint: &str, remember: Option<bool>) -> AddStorageRequest {
    let mut value = serde_json::json!({"name":"Synthetic DAV", "kind":"webdav", "endpoint":endpoint,
        "username":"fixture-user", "password":"fixture-pass"});
    if let Some(remember) = remember {
        value["remember_credentials"] = remember.into();
    }
    serde_json::from_value(value).unwrap()
}

fn authenticated_server(statuses: Vec<u16>) -> (String, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let thread = std::thread::spawn(move || {
        for status in statuses {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                .unwrap();
            let mut request = Vec::new();
            let mut buffer = [0u8; 1024];
            while !request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                let size = socket.read(&mut buffer).unwrap();
                if size == 0 {
                    break;
                }
                request.extend_from_slice(&buffer[..size]);
            }
            let request = String::from_utf8(request).unwrap();
            assert!(request.starts_with("PROPFIND / HTTP/1.1"));
            assert!(
                request.contains("Basic Zml4dHVyZS11c2VyOmZpeHR1cmUtcGFzcw=="),
                "Expected synthetic Basic credentials"
            );
            let body = if status == 207 {
                "<d:multistatus xmlns:d=\"DAV:\"/>"
            } else {
                ""
            };
            write!(socket, "HTTP/1.1 {status} Fixture\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        }
    });
    (endpoint, thread)
}

#[test]
fn guarded_probe_and_save_reject_an_existing_or_changed_location_before_vault_access() {
    let data = tempfile::tempdir().unwrap();
    let vault = Arc::new(MockVault::default());
    let mut registry =
        StorageRegistry::open_with_credential_store(data.path(), vault.clone()).unwrap();
    let mut original = request("https://example.invalid/dav", None);
    original.bucket = Some(String::new()); // Legacy WebDAV profile.
    original.root = Some("photos".into());
    let config = registry.add(original).unwrap();
    drop(registry);
    let mut registry =
        StorageRegistry::open_with_credential_store(data.path(), vault.clone()).unwrap();
    let saved = fs::read(data.path().join("storage.json")).unwrap();
    let loads = vault.loads.load(Ordering::SeqCst);
    let writes = vault.writes.load(Ordering::SeqCst);
    let deletes = vault.deletes.load(Ordering::SeqCst);
    let candidate = |create_only: bool, expected_id: Option<&str>, root: &str| {
        serde_json::from_value(serde_json::json!({
            "name": "Duplicate", "kind": "webdav", "endpoint": "https://EXAMPLE.invalid:443/dav/",
            "root": root, "remember_credentials": false, "create_only": create_only,
            "expected_id": expected_id,
        }))
        .unwrap()
    };
    for (create_only, expected_id, root, code) in [
        (true, None, "/photos/", "E_CONFLICT"),
        (false, Some("another-source"), "photos", "E_CONFLICT"),
        (false, Some(config.id.as_str()), "other", "E_CONFLICT"),
        (true, Some(config.id.as_str()), "/photos/", "E_INVALID"),
        (false, Some(" "), "photos", "E_INVALID"),
    ] {
        let probe = registry.open_probe(candidate(create_only, expected_id, root));
        assert!(probe.err().unwrap().to_string().starts_with(code));
        let add = registry.add(candidate(create_only, expected_id, root));
        assert!(add.unwrap_err().to_string().starts_with(code));
    }
    assert_eq!(vault.loads.load(Ordering::SeqCst), loads);
    assert_eq!(vault.writes.load(Ordering::SeqCst), writes);
    assert_eq!(vault.deletes.load(Ordering::SeqCst), deletes);
    assert_eq!(vault.records.lock().unwrap().len(), 1);
    assert_eq!(fs::read(data.path().join("storage.json")).unwrap(), saved);
    assert_eq!(registry.list().len(), 1);

    let mut edit = candidate(false, Some(&config.id), "/photos/");
    edit.remember_credentials = true;
    let updated = registry.add(edit).unwrap();
    assert_eq!(updated.id, config.id);
    assert_eq!(updated.bucket, config.bucket);
    let new = registry.add(candidate(true, None, "other")).unwrap();
    assert_ne!(new.id, config.id);
    assert_eq!(registry.list().len(), 2);
}

#[test]
fn default_system_storage_restores_lazily_and_check_verifies_actual_authentication() {
    let (endpoint, server) = authenticated_server(vec![207, 401]);
    let data = tempfile::tempdir().unwrap();
    let vault = Arc::new(MockVault::default());
    let mut registry =
        StorageRegistry::open_with_credential_store(data.path(), vault.clone()).unwrap();
    let config = registry.add(request(&endpoint, None)).unwrap();
    assert!(config.remember_credentials);
    assert_eq!(config.credential_status, "system");
    assert!(!config.connected);
    let saved = fs::read_to_string(data.path().join("storage.json")).unwrap();
    let response = serde_json::to_string(&config).unwrap();
    for secret in ["fixture-user", "fixture-pass", "password", "secret_key"] {
        assert!(!saved.contains(secret));
        assert!(!response.contains(secret));
    }
    let loads = vault.loads.load(Ordering::SeqCst);
    drop(registry);
    let reopened = StorageRegistry::open_with_credential_store(data.path(), vault.clone()).unwrap();
    assert_eq!(
        vault.loads.load(Ordering::SeqCst),
        loads,
        "Opening must not touch the vault"
    );
    assert!(!reopened.list()[0].connected);
    let result = reopened.check(&config.id).unwrap();
    assert!(result.connected);
    assert_eq!(result.credential_status, "system");
    assert!(result.error.is_none());
    assert!(reopened.list()[0].connected);
    assert_eq!(vault.loads.load(Ordering::SeqCst), loads + 1);
    let failed = reopened.check(&config.id).unwrap();
    assert!(!failed.connected);
    assert!(failed.error.unwrap().contains("401"));
    assert!(!reopened.list()[0].connected);
    assert_eq!(
        vault.loads.load(Ordering::SeqCst),
        loads + 1,
        "Restored credentials are cached in memory"
    );
    server.join().unwrap();
}

#[test]
fn session_only_credentials_do_not_write_the_vault_and_are_missing_after_restart() {
    let data = tempfile::tempdir().unwrap();
    let vault = Arc::new(MockVault::default());
    vault.fail_load.store(true, Ordering::SeqCst);
    vault.fail_save.store(true, Ordering::SeqCst);
    let mut registry =
        StorageRegistry::open_with_credential_store(data.path(), vault.clone()).unwrap();
    let mut incomplete = request("https://example.invalid", Some(false));
    incomplete.username = None;
    assert!(registry
        .add(incomplete)
        .unwrap_err()
        .to_string()
        .contains("username is required"));
    let config = registry
        .add(request("https://example.invalid", Some(false)))
        .unwrap();
    assert_eq!(config.credential_status, "session");
    assert!(!config.remember_credentials);
    let reopened = StorageRegistry::open_with_credential_store(data.path(), vault.clone()).unwrap();
    let result = reopened.check(&config.id).unwrap();
    assert!(!result.connected);
    assert_eq!(result.credential_status, "missing");
    assert!(result.error.unwrap().contains("Credentials are missing"));
    assert_eq!(vault.loads.load(Ordering::SeqCst), 0);
    assert_eq!(vault.writes.load(Ordering::SeqCst), 0);
}

#[test]
fn empty_reconnect_fields_reuse_saved_s3_credentials_but_identity_changes_need_new_secrets() {
    let data = tempfile::tempdir().unwrap();
    let vault = Arc::new(MockVault::default());
    let mut registry =
        StorageRegistry::open_with_credential_store(data.path(), vault.clone()).unwrap();
    let json = serde_json::json!({"name":"S3 fixture", "kind":"s3", "endpoint":"https://example.invalid", "bucket":"photos",
        "access_key":"synthetic-access", "secret_key":"synthetic-secret", "session_token":"synthetic-token"});
    let config = registry
        .add(serde_json::from_value(json.clone()).unwrap())
        .unwrap();
    let old_payload = vault
        .records
        .lock()
        .unwrap()
        .values()
        .next()
        .unwrap()
        .clone();
    let mut reopened =
        StorageRegistry::open_with_credential_store(data.path(), vault.clone()).unwrap();
    let mut reconnect = json.clone();
    reconnect["access_key"] = "".into();
    reconnect["secret_key"] = "".into();
    reconnect["session_token"] = "".into();
    let new = reopened
        .add(serde_json::from_value(reconnect.clone()).unwrap())
        .unwrap();
    assert_eq!(config.id, new.id);
    assert!(vault
        .records
        .lock()
        .unwrap()
        .values()
        .all(|payload| **payload == *old_payload));
    reconnect["access_key"] = "different-access".into();
    assert!(reopened
        .add(serde_json::from_value(reconnect.clone()).unwrap())
        .unwrap_err()
        .to_string()
        .contains("requires its secret key"));
    reconnect["endpoint"] = "https://different.invalid".into();
    assert!(reopened
        .add(serde_json::from_value(reconnect).unwrap())
        .is_err());
    assert_eq!(reopened.list().len(), 1);
    // Re-entering the same key pair with an omitted token keeps its existing STS token.
    let mut same_pair = json.clone();
    same_pair["session_token"] = "".into();
    reopened
        .add(serde_json::from_value(same_pair.clone()).unwrap())
        .unwrap();
    assert!(vault
        .records
        .lock()
        .unwrap()
        .values()
        .all(|payload| **payload == *old_payload));
    // A token from the old access key must not be combined with a replacement identity.
    same_pair["access_key"] = "replacement-access".into();
    same_pair["secret_key"] = "replacement-secret".into();
    reopened
        .add(serde_json::from_value(same_pair).unwrap())
        .unwrap();
    let records = vault.records.lock().unwrap();
    let payload: serde_json::Value =
        serde_json::from_slice(records.values().next().unwrap()).unwrap();
    assert!(payload["credentials"]["session_token"].is_null());
}

#[test]
fn unavailable_missing_or_corrupt_vault_records_do_not_block_startup_or_expose_bytes() {
    for failure in ["unavailable", "missing", "corrupt"] {
        let data = tempfile::tempdir().unwrap();
        let vault = Arc::new(MockVault::default());
        let mut registry =
            StorageRegistry::open_with_credential_store(data.path(), vault.clone()).unwrap();
        let config = registry
            .add(request("https://example.invalid", None))
            .unwrap();
        match failure {
            "unavailable" => vault.fail_load.store(true, Ordering::SeqCst),
            "missing" => vault.records.lock().unwrap().clear(),
            _ => vault
                .records
                .lock()
                .unwrap()
                .values_mut()
                .for_each(|secret| {
                    *secret =
                        Zeroizing::new(b"{\"password\": \"SECRET-MUST-NOT-LEAK\", invalid".to_vec())
                }),
        }
        let loads = vault.loads.load(Ordering::SeqCst);
        let reopened =
            StorageRegistry::open_with_credential_store(data.path(), vault.clone()).unwrap();
        assert_eq!(vault.loads.load(Ordering::SeqCst), loads);
        let result = reopened.check(&config.id).unwrap();
        assert!(!result.connected);
        assert_eq!(
            result.credential_status,
            if failure == "missing" {
                "missing"
            } else {
                "unavailable"
            }
        );
        assert!(!result.error.unwrap().contains("SECRET-MUST-NOT-LEAK"));
        assert!(!reopened.list()[0].connected);
    }
}

#[test]
fn explicit_persistence_failure_is_not_silently_saved_as_session_only() {
    let data = tempfile::tempdir().unwrap();
    let vault = Arc::new(MockVault::default());
    vault.fail_save.store(true, Ordering::SeqCst);
    let mut registry =
        StorageRegistry::open_with_credential_store(data.path(), vault.clone()).unwrap();
    let error = registry
        .add(request("https://example.invalid", None))
        .unwrap_err();
    assert!(format!("{error:#}").contains("Cannot save credentials securely"));
    assert!(registry.list().is_empty());
    assert!(!data.path().join("storage.json").exists());
    assert!(vault.records.lock().unwrap().is_empty());
}

#[test]
fn failed_settings_publication_restores_the_previous_vault_record() {
    let data = tempfile::tempdir().unwrap();
    let vault = Arc::new(MockVault::default());
    let mut registry =
        StorageRegistry::open_with_credential_store(data.path(), vault.clone()).unwrap();
    let config = registry
        .add(request("https://example.invalid", None))
        .unwrap();
    let previous = vault
        .records
        .lock()
        .unwrap()
        .values()
        .next()
        .unwrap()
        .clone();
    vault.fail_publication(data.path());
    let mut update = request("https://example.invalid", None);
    update.password = Some("synthetic-new-secret".into());
    assert!(registry.add(update).is_err());
    assert_eq!(registry.list()[0].id, config.id);
    assert!(vault
        .records
        .lock()
        .unwrap()
        .values()
        .all(|secret| **secret == *previous));
}

#[test]
fn removing_a_source_forgets_its_vault_record_and_survives_restart() {
    let data = tempfile::tempdir().unwrap();
    let vault = Arc::new(MockVault::default());
    let mut registry =
        StorageRegistry::open_with_credential_store(data.path(), vault.clone()).unwrap();
    let removed = registry
        .add(request("https://removed.invalid", None))
        .unwrap();
    let retained = registry
        .add(request("https://retained.invalid", None))
        .unwrap();
    let original_records = vault.records.lock().unwrap().len();
    assert_eq!(registry.remove(&removed.id).unwrap().id, removed.id);
    assert_eq!(vault.records.lock().unwrap().len(), original_records - 1);
    assert_eq!(registry.list().len(), 1);
    assert_eq!(registry.list()[0].id, retained.id);
    assert!(registry.check(&removed.id).is_err());
    assert!(registry.remove(&removed.id).is_err());
    let reopened = StorageRegistry::open_with_credential_store(data.path(), vault).unwrap();
    assert_eq!(reopened.list().len(), 1);
    assert_eq!(reopened.list()[0].id, retained.id);
    let settings = fs::read_to_string(data.path().join("storage.json")).unwrap();
    assert!(!settings.contains(&removed.id));
    assert!(!settings.contains("fixture-pass"));
}

#[test]
fn removal_failure_keeps_source_and_restores_credentials() {
    for failure in ["load", "delete", "publish"] {
        let data = tempfile::tempdir().unwrap();
        let vault = Arc::new(MockVault::default());
        let mut registry =
            StorageRegistry::open_with_credential_store(data.path(), vault.clone()).unwrap();
        let config = registry
            .add(request("https://example.invalid", None))
            .unwrap();
        let prior = vault.records.lock().unwrap().clone();
        match failure {
            "load" => vault.fail_load.store(true, Ordering::SeqCst),
            "delete" => vault.fail_delete.store(true, Ordering::SeqCst),
            _ => {
                vault.fail_publication(data.path());
            }
        }
        assert!(registry.remove(&config.id).is_err(), "{failure}");
        assert_eq!(registry.list()[0].id, config.id);
        assert_eq!(*vault.records.lock().unwrap(), prior);
        if failure != "publish" {
            let reopened = StorageRegistry::open_with_credential_store(data.path(), vault).unwrap();
            assert_eq!(reopened.list()[0].id, config.id);
        }
    }
}

#[test]
fn removal_verifies_vault_deletion_and_reports_failed_rollback() {
    for failure in ["silent-delete", "rollback"] {
        let data = tempfile::tempdir().unwrap();
        let vault = Arc::new(MockVault::default());
        let mut registry =
            StorageRegistry::open_with_credential_store(data.path(), vault.clone()).unwrap();
        let config = registry
            .add(request("https://example.invalid", None))
            .unwrap();
        if failure == "silent-delete" {
            vault.ignore_delete.store(true, Ordering::SeqCst);
        } else {
            vault.fail_publication(data.path());
            vault.fail_save.store(true, Ordering::SeqCst);
        }
        let error = format!("{:#}", registry.remove(&config.id).unwrap_err());
        assert_eq!(registry.list()[0].id, config.id);
        if failure == "silent-delete" {
            assert!(error.contains("did not remove"));
            assert_eq!(vault.records.lock().unwrap().len(), 1);
        } else {
            assert!(error.contains("could not be restored; re-enter credentials"));
            assert!(vault.records.lock().unwrap().is_empty());
        }
        assert!(!error.contains("fixture-pass"));
    }
}

#[test]
fn removing_local_and_session_sources_never_contacts_vault_or_deletes_files() {
    let data = tempfile::tempdir().unwrap();
    let photos = tempfile::tempdir().unwrap();
    let original = photos.path().join("retained.jpg");
    fs::write(&original, b"immutable synthetic original").unwrap();
    let vault = Arc::new(MockVault::default());
    vault.fail_load.store(true, Ordering::SeqCst);
    vault.fail_delete.store(true, Ordering::SeqCst);
    let mut registry =
        StorageRegistry::open_with_credential_store(data.path(), vault.clone()).unwrap();
    let local = registry
        .add(
            serde_json::from_value(serde_json::json!({
                "name":"Local fixture", "kind":"local", "endpoint":photos.path()
            }))
            .unwrap(),
        )
        .unwrap();
    let session = registry
        .add(request("https://session.invalid", Some(false)))
        .unwrap();
    registry.remove(&local.id).unwrap();
    registry.remove(&session.id).unwrap();
    assert!(registry.list().is_empty());
    assert_eq!(fs::read(original).unwrap(), b"immutable synthetic original");
    assert_eq!(vault.loads.load(Ordering::SeqCst), 0);
    assert_eq!(vault.writes.load(Ordering::SeqCst), 0);
}

#[test]
fn disabling_remember_deletes_the_system_record_and_preserves_only_the_current_session() {
    let (endpoint, server) = authenticated_server(vec![207]);
    let data = tempfile::tempdir().unwrap();
    let vault = Arc::new(MockVault::default());
    let mut registry =
        StorageRegistry::open_with_credential_store(data.path(), vault.clone()).unwrap();
    registry.add(request(&endpoint, None)).unwrap();
    let mut update = request(&endpoint, Some(false));
    update.username = None;
    update.password = None;
    vault.fail_delete.store(true, Ordering::SeqCst);
    assert!(registry.add(serde_json::from_value(serde_json::json!({"name":"Fixture", "kind":"webdav", "endpoint":endpoint, "remember_credentials":false})).unwrap()).is_err());
    assert!(registry.list()[0].remember_credentials);
    vault.fail_delete.store(false, Ordering::SeqCst);
    let config = registry.add(update).unwrap();
    assert!(!config.remember_credentials);
    assert_eq!(config.credential_status, "session");
    assert!(vault.records.lock().unwrap().is_empty());
    assert!(registry.check(&config.id).unwrap().connected);
    server.join().unwrap();
    let reopened = StorageRegistry::open_with_credential_store(data.path(), vault).unwrap();
    assert_eq!(
        reopened.check(&config.id).unwrap().credential_status,
        "missing"
    );
}

#[test]
fn credential_identity_is_bound_to_profile_and_source_location() {
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let vault = Arc::new(MockVault::default());
    let mut registry =
        StorageRegistry::open_with_credential_store(first.path(), vault.clone()).unwrap();
    let config = registry
        .add(request("https://example.invalid", None))
        .unwrap();
    fs::copy(
        first.path().join("storage.json"),
        second.path().join("storage.json"),
    )
    .unwrap();
    let copied = StorageRegistry::open_with_credential_store(second.path(), vault.clone()).unwrap();
    assert_eq!(
        copied.check(&config.id).unwrap().credential_status,
        "missing"
    );
    let mut changed: serde_json::Value =
        serde_json::from_slice(&fs::read(first.path().join("storage.json")).unwrap()).unwrap();
    changed[0]["endpoint"] = "https://different.invalid".into();
    fs::write(
        first.path().join("storage.json"),
        serde_json::to_vec(&changed).unwrap(),
    )
    .unwrap();
    let tampered = StorageRegistry::open_with_credential_store(first.path(), vault).unwrap();
    assert_eq!(
        tampered.check(&config.id).unwrap().credential_status,
        "missing"
    );
}

#[test]
fn environment_credentials_override_a_locked_vault_without_being_saved() {
    let (endpoint, server) = authenticated_server(vec![207]);
    let data = tempfile::tempdir().unwrap();
    let vault = Arc::new(MockVault::default());
    let mut registry =
        StorageRegistry::open_with_credential_store(data.path(), vault.clone()).unwrap();
    let config = registry.add(request(&endpoint, None)).unwrap();
    vault.fail_load.store(true, Ordering::SeqCst);
    let prefix = format!(
        "NEBULUME_STORAGE_{}_",
        config.id.replace('-', "_").to_ascii_uppercase()
    );
    std::env::set_var(format!("{prefix}USERNAME"), "fixture-user");
    std::env::set_var(format!("{prefix}PASSWORD"), "fixture-pass");
    let reopened = StorageRegistry::open_with_credential_store(data.path(), vault.clone());
    std::env::remove_var(format!("{prefix}USERNAME"));
    std::env::remove_var(format!("{prefix}PASSWORD"));
    let reopened = reopened.unwrap();
    let writes = vault.writes.load(Ordering::SeqCst);
    let result = reopened.check(&config.id).unwrap();
    assert!(result.connected);
    assert_eq!(result.credential_status, "session");
    assert_eq!(vault.writes.load(Ordering::SeqCst), writes);
    server.join().unwrap();
}

#[test]
fn competing_registries_merge_independent_changes_and_do_not_resurrect_sources() {
    let data = tempfile::tempdir().unwrap();
    let vault = Arc::new(MockVault::default());
    let open = || StorageRegistry::open_with_credential_store(data.path(), vault.clone()).unwrap();
    let mut desktop = open();
    let mut cli = open();
    let barrier = std::sync::Barrier::new(2);
    let (first, second) = std::thread::scope(|scope| {
        let pending = scope.spawn(|| {
            barrier.wait();
            desktop
                .add(request("https://one.invalid/dav", None))
                .unwrap()
        });
        barrier.wait();
        let other = cli.add(request("https://two.invalid/dav", None)).unwrap();
        (pending.join().unwrap(), other)
    });
    assert_eq!(open().list().len(), 2);
    desktop.refresh().unwrap();
    assert_eq!(desktop.list().len(), 2);
    cli.remove_if_current(&first.id, Some(&first.revision))
        .unwrap();
    let third = desktop
        .add(request("https://three.invalid/dav", None))
        .unwrap();
    cli.refresh().unwrap();
    let ids: Vec<_> = cli.list().into_iter().map(|source| source.id).collect();
    assert_eq!(ids, [second.id, third.id]);
    assert_eq!(vault.records.lock().unwrap().len(), 2);
}

#[test]
fn another_process_rotating_only_the_secret_invalidates_stale_edits_and_probes() {
    let data = tempfile::tempdir().unwrap();
    let vault = Arc::new(MockVault::default());
    let open = || StorageRegistry::open_with_credential_store(data.path(), vault.clone()).unwrap();
    let mut desktop = open();
    let endpoint = "https://rotation.invalid/dav";
    let initial = desktop.add(request(endpoint, None)).unwrap();
    let mut cli = open();
    let guarded = || {
        let mut edit = request(endpoint, None);
        edit.expected_id = Some(initial.id.clone());
        edit.expected_revision = Some(initial.revision.clone());
        edit
    };
    let mut replacement = guarded();
    replacement.password = Some("synthetic-replacement".into());
    let changed = cli.add(replacement).unwrap();
    assert_eq!(changed.id, initial.id);
    assert_ne!(changed.revision, initial.revision);
    let counts = || {
        (
            vault.loads.load(Ordering::SeqCst),
            vault.writes.load(Ordering::SeqCst),
            vault.deletes.load(Ordering::SeqCst),
        )
    };
    let before = counts();
    assert!(desktop
        .open_probe(guarded())
        .err()
        .unwrap()
        .to_string()
        .starts_with("E_CONFLICT"));
    assert!(desktop
        .add(guarded())
        .unwrap_err()
        .to_string()
        .starts_with("E_CONFLICT"));
    assert!(desktop
        .remove_if_current(&initial.id, Some(&initial.revision))
        .unwrap_err()
        .to_string()
        .starts_with("E_CONFLICT"));
    let mut invalid = guarded();
    invalid.expected_id = None;
    assert!(desktop
        .add(invalid)
        .unwrap_err()
        .to_string()
        .starts_with("E_INVALID"));
    assert_eq!(counts(), before);
    assert_eq!(desktop.list()[0].revision, changed.revision);
    // The stale in-memory password must no longer satisfy a credentials lookup.
    let mut reuse = guarded();
    reuse.expected_revision = Some(changed.revision);
    reuse.password = None;
    desktop.open_probe(reuse).unwrap();
    assert_eq!(counts().0, before.0 + 1);
}

#[test]
fn unreadable_settings_abort_before_a_vault_change_and_can_be_retried() {
    let data = tempfile::tempdir().unwrap();
    let vault = Arc::new(MockVault::default());
    let mut registry =
        StorageRegistry::open_with_credential_store(data.path(), vault.clone()).unwrap();
    let first = registry.add(request("https://one.invalid", None)).unwrap();
    let settings = data.path().join("storage.json");
    let original = fs::read(&settings).unwrap();
    fs::write(&settings, b"[").unwrap();
    let loads = vault.loads.load(Ordering::SeqCst);
    assert!(registry.add(request("https://two.invalid", None)).is_err());
    assert!(registry.remove(&first.id).is_err());
    assert_eq!(vault.loads.load(Ordering::SeqCst), loads);
    assert_eq!(fs::read(&settings).unwrap(), b"[");
    fs::write(&settings, original).unwrap();
    registry.refresh().unwrap();
    assert_eq!(registry.list()[0].revision, first.revision);
    registry.remove(&first.id).unwrap();
    assert!(vault.records.lock().unwrap().is_empty());
}

#[test]
fn renaming_with_an_environment_override_never_writes_it_to_the_vault() {
    for runtime_user in ["fixture-user", "another-fixture-user"] {
        let data = tempfile::tempdir().unwrap();
        let vault = Arc::new(MockVault::default());
        let open =
            || StorageRegistry::open_with_credential_store(data.path(), vault.clone()).unwrap();
        let endpoint = "https://local-fixture.invalid/dav";
        let config = open().add(request(endpoint, None)).unwrap();
        let saved = vault.records.lock().unwrap().clone();
        let prefix = format!(
            "NEBULUME_STORAGE_{}_",
            config.id.replace('-', "_").to_ascii_uppercase()
        );
        std::env::set_var(format!("{prefix}USERNAME"), runtime_user);
        std::env::set_var(format!("{prefix}PASSWORD"), "only-in-process");
        let mut registry = open();
        std::env::remove_var(format!("{prefix}USERNAME"));
        std::env::remove_var(format!("{prefix}PASSWORD"));
        if runtime_user != "fixture-user" {
            let error = registry.open_browser(&config.id).err().unwrap();
            assert!(error.to_string().starts_with("E_CONFLICT"));
            assert!(!error.to_string().contains(runtime_user));
        }
        let edit = || {
            serde_json::from_value(serde_json::json!({
                "name":"Renamed", "kind":"webdav", "endpoint":endpoint,
                "expected_id":config.id, "expected_revision":config.revision,
                "remember_credentials":true
            }))
            .unwrap()
        };
        vault.fail_load.store(true, Ordering::SeqCst);
        assert!(registry.add(edit()).is_err());
        vault.fail_load.store(false, Ordering::SeqCst);
        let new = registry.add_for_catalog(edit(), |_| Ok(true)).unwrap();
        assert_eq!(config.id, new.id);
        assert_eq!(*vault.records.lock().unwrap(), saved);
        let settings = fs::read_to_string(data.path().join("storage.json")).unwrap();
        let api = serde_json::to_string(&registry.list()).unwrap();
        for secret in ["only-in-process", "fixture-user", "fixture-pass"] {
            assert!(!settings.contains(secret));
            assert!(!api.contains(secret));
        }
        assert!(!api.contains("account_binding"));
    }
}

#[test]
fn saving_or_snapshotting_an_offline_lan_hostname_never_requires_dns() {
    let data = tempfile::tempdir().unwrap();
    let mut registry =
        StorageRegistry::open_with_credential_store(data.path(), Arc::new(MockVault::default()))
            .unwrap();
    let config = registry
        .add(request("http://offline-nebulume.invalid", Some(false)))
        .unwrap();
    registry
        .capture(&config.id, Some(&config.revision), |s| {
            s.open_writer(&config.id)
        })
        .unwrap();
    registry.open_browser(&config.id).unwrap();
    assert_eq!(registry.list()[0].availability, "unchecked");
}
