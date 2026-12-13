use super::*;

impl Fixture {
    fn publish_only(&self) -> ImportResult {
        let plan = self
            .service
            .execute(
                "import.plan",
                json!({"source":self.card,"destination":self.photos,"library_id":self.library.id}),
            )
            .unwrap();
        self.service
            .ingest
            .lock()
            .unwrap()
            .execute(plan["id"].as_str().unwrap())
            .unwrap()
    }

    fn index_only(&self, transfer: &ImportResult) -> Value {
        let mut result = serde_json::to_value(transfer).unwrap();
        self.service
            .index_local_result(Some(self.library.clone()), transfer, None, &mut result)
            .unwrap();
        result
    }
}

fn replace_with_same_stamp(path: &Path, previous: &Path) {
    let stamp = fs::metadata(path).unwrap().modified().unwrap();
    let mut bytes = fs::read(path).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 0x10;
    fs::rename(path, previous).unwrap();
    fs::write(path, bytes).unwrap();
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(stamp)
        .unwrap();
}

#[test]
fn replacement_before_indexing_cannot_claim_a_copy_or_duplicate() {
    for duplicate in [false, true] {
        let f = Fixture::new();
        let source = f.card.join("frame.jpg");
        let target = f.photos.join("frame.jpg");
        photo(&source, 100);
        if duplicate {
            fs::copy(&source, &target).unwrap();
        }
        let transfer = f.publish_only();
        assert_eq!(transfer.duplicates, usize::from(duplicate));
        replace_with_same_stamp(&target, &f._temp.path().join("previous.jpg"));
        let result = f.index_only(&transfer);
        assert_eq!(result["indexing"]["indexed"], 0, "{result}");
        assert_eq!(result["indexing"]["errors"].as_array().unwrap().len(), 1);
        assert!(result["indexing"]["errors"][0]["message"]
            .as_str()
            .unwrap()
            .contains("E_CONFLICT"));
        assert_eq!(result["batch"]["asset_count"], 0);
        assert_eq!(f.count("SELECT count(*) FROM assets"), 0);
        assert!(source.is_file());
        assert!(target.is_file());
    }
}

#[test]
fn serialized_receipt_without_descriptor_evidence_must_verify_the_digest() {
    let f = Fixture::new();
    photo(&f.card.join("frame.jpg"), 12);
    let mut value = serde_json::to_value(f.publish_only()).unwrap();
    assert!(value.get("local_versions").is_none());
    value["items"][0]["sha256"] = json!("ab".repeat(32));
    let transfer = serde_json::from_value(value).unwrap();
    let result = f.index_only(&transfer);
    assert_eq!(result["indexing"]["indexed"], 0, "{result}");
    assert_eq!(result["batch"]["asset_count"], 0);
    assert_eq!(f.count("SELECT count(*) FROM assets"), 0);
}

#[test]
fn a_verified_duplicate_with_old_timestamp_refreshes_stale_hashes_but_keeps_marks() {
    let f = Fixture::new();
    let source = f.card.join("frame.JPG");
    let target = f.photos.join("frame.JPG");
    photo(&source, 100);
    let mut bytes = fs::read(&source).unwrap();
    bytes.push(1);
    fs::write(&source, &bytes).unwrap();
    let first = f.import();
    let previous =
        f.db.query_row("SELECT quick_hash FROM assets", [], |row| {
            row.get::<_, String>(0)
        })
        .unwrap();
    f.db.execute("UPDATE assets SET rating=4", []).unwrap();
    let stamp = target.metadata().unwrap().modified().unwrap();
    *bytes.last_mut().unwrap() = 2;
    fs::write(&target, &bytes).unwrap();
    fs::File::options()
        .write(true)
        .open(&target)
        .unwrap()
        .set_modified(stamp)
        .unwrap();
    fs::write(&source, &bytes).unwrap();
    let second = f.import();
    assert_eq!(second["duplicates"], 1);
    assert_eq!(second["indexing"]["indexed"], 1);
    assert_eq!(second["batch"]["asset_count"], 0);
    let (hash, batch) =
        f.db.query_row(
            "SELECT quick_hash,import_batch_id FROM assets WHERE rating=4 AND sha256 IS NULL",
            [],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .unwrap();
    assert_ne!(previous, hash);
    assert_eq!(first["batch"]["id"], batch);
}

#[test]
fn replacement_after_indexing_cannot_receive_a_stale_batch_or_sha() {
    let f = Fixture::new();
    photo(&f.card.join("frame.jpg"), 21);
    let outcome = f.publish_only();
    let receipts = outcome.local_import_files().unwrap();
    let index = f
        .service
        .core
        .index_import_files(&f.library.id, &f.photos, &receipts, |_, _| {})
        .unwrap();
    assert_eq!(index.report.indexed, 1);
    let value = serde_json::to_value(&outcome).unwrap();
    let batch = f.service.batch_metadata(&f.library, &value, None).unwrap();
    replace_with_same_stamp(&f.photos.join("frame.jpg"), &f._temp.path().join("old.jpg"));
    let error = f
        .service
        .core
        .record_local_import_batch(&batch, &index)
        .unwrap_err();
    assert!(error.to_string().contains("E_CONFLICT"));
    assert_eq!(
        f.count(
            "SELECT count(*) FROM assets WHERE import_batch_id IS NOT NULL OR sha256 IS NOT NULL"
        ),
        0
    );
    assert_eq!(f.count("SELECT count(*) FROM import_batches"), 0);
}
