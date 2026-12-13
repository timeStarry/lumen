use super::*;
use image::{Rgb, RgbImage};
use neb_core::LocalImportFile;
use rusqlite::Connection;
use sha2::{Digest, Sha256};
use std::{fs, path::PathBuf, time::Instant};
use tempfile::TempDir;

mod version;

struct Fixture {
    service: Service,
    library: Library,
    card: PathBuf,
    photos: PathBuf,
    db: Connection,
    _temp: TempDir,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let service = Service::open(temp.path().join("app")).unwrap();
        let card = temp.path().join("card");
        let photos = temp.path().join("destination");
        fs::create_dir_all(&card).unwrap();
        fs::create_dir_all(&photos).unwrap();
        // Ingest receipts use the canonical root, which can differ from the
        // Windows short-name spelling of the temporary directory.
        let photos = fs::canonicalize(photos).unwrap();
        let library = service.core.add_library("Photos", &photos).unwrap();
        let db = Connection::open(service.data_dir().join("catalog/catalog.sqlite3")).unwrap();
        Self {
            service,
            library,
            card,
            photos,
            db,
            _temp: temp,
        }
    }

    fn import(&self) -> Value {
        let plan = self
            .service
            .execute(
                "import.plan",
                json!({
                    "source":self.card,"destination":self.photos,"library_id":self.library.id,
                }),
            )
            .unwrap();
        let result = self
            .service
            .execute(
                "import.execute",
                json!({
                    "plan_id":plan["id"],"library_id":self.library.id,
                }),
            )
            .unwrap();
        assert!(result["indexing_error"].is_null(), "{result}");
        assert!(result["batch_error"].is_null(), "{result}");
        result
    }

    fn count(&self, sql: &str) -> usize {
        self.db.query_row(sql, [], |row| row.get(0)).unwrap()
    }
}

fn photo(path: &Path, value: u8) {
    RgbImage::from_pixel(8, 6, Rgb([value, 30, 40]))
        .save(path)
        .unwrap();
}

#[test]
fn large_catalog_indexes_only_the_import_receipts() {
    let f = Fixture::new();
    // These 40k catalog entries are deliberately absent from disk. Any
    // accidental reconciliation would mark them missing. A sibling file also
    // detects accidental directory enumeration, including a quick scan.
    f.db.execute(
        "WITH RECURSIVE seq(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM seq WHERE i<40000)
         INSERT INTO assets(id,library_id,path,path_key,filename,extension,kind,size,
                            modified_at,modified_stamp,rating,availability)
         SELECT 'old-'||i,?1,?2||i,?2||i,'old.jpg','jpg','raster',7,'','stamp',5,'available' FROM seq",
        rusqlite::params![f.library.id, f.photos.join("old").to_string_lossy()],
    ).unwrap();
    photo(&f.photos.join("external.jpg"), 201);
    photo(&f.card.join("new.jpg"), 12);
    let started = Instant::now();
    let result = f.import();
    eprintln!(
        "40k unrelated rows, one photo plan + copy + index + batch: {:?}",
        started.elapsed()
    );
    assert_eq!(result["indexing"]["indexed"], 1, "{result}");
    assert_eq!(result["indexing"]["skipped"], 0);
    assert_eq!(result["indexing"]["errors"], json!([]));
    assert_eq!(result["batch"]["asset_count"], 1);
    assert_eq!(
        f.count("SELECT count(*) FROM assets WHERE rating=5 AND availability='available'"),
        40000
    );
    assert_eq!(f.count("SELECT count(*) FROM assets"), 40001);
    assert_eq!(
        f.count("SELECT count(*) FROM assets WHERE filename='new.jpg' AND length(sha256)=64"),
        1
    );
    assert!(f.service.execute("import.status", json!({})).unwrap()["indexing"].is_null());
}

#[test]
fn duplicate_only_import_discovers_unindexed_images_and_preserves_prior_marks() {
    let f = Fixture::new();
    let jpg = f.card.join("frame.JPG");
    photo(&jpg, 120);
    fs::write(f.card.join("frame.NEF"), b"unsupported raw").unwrap();
    neb_core::xmp::write_sidecar_for_image(&jpg, 4, "none", None).unwrap();
    fs::copy(&jpg, f.photos.join("frame.JPG")).unwrap();
    let first = f.import();
    assert_eq!(first["duplicates"], 1, "{first}");
    assert_eq!(first["indexing"]["indexed"], 2, "{first}");
    assert_eq!(first["batch"]["asset_count"], 1);
    assert_eq!(f.count("SELECT count(*) FROM assets WHERE rating=4"), 2);
    assert_eq!(
        f.count("SELECT count(*) FROM assets WHERE extension='jpg' AND import_batch_id IS NULL"),
        1
    );
    f.db.execute("UPDATE assets SET rating=5", []).unwrap();
    photo(&f.photos.join("external.jpg"), 201);
    let next = f.import();
    assert_eq!(next["copied"], 0, "{next}");
    assert_eq!(next["indexing"]["indexed"], 0, "{next}");
    assert_eq!(next["indexing"]["skipped"], 2);
    assert_eq!(next["batch"]["asset_count"], 0);
    assert_eq!(f.count("SELECT count(*) FROM assets WHERE rating=5"), 2);
    assert_eq!(
        f.count("SELECT count(*) FROM assets WHERE import_batch_id IS NOT NULL"),
        1
    );
    assert_eq!(f.count("SELECT count(*) FROM assets"), 2);
    // A later explicit scan still sees unrelated external work.
    f.service
        .execute("library.scan", json!({"library_id":f.library.id}))
        .unwrap();
    assert_eq!(f.count("SELECT count(*) FROM assets"), 3);
}

#[test]
fn interrupted_transfer_indexes_only_successes_deduplicates_and_reports_changed_paths() {
    let f = Fixture::new();
    let good = f.photos.join("ok.jpg");
    let changed = f.photos.join("changed.jpg");
    let outside = f.card.join("outside.jpg");
    let failed = f.photos.join("failed.jpg");
    for file in [&good, &changed, &outside, &failed] {
        photo(file, 2);
    }
    let size = good.metadata().unwrap().len();
    let sha = hex::encode(Sha256::digest(fs::read(&good).unwrap()));
    let item = |path: &Path, status: &str, size: u64| {
        json!({
            "source":"source.jpg","destination":path,"status":status,"size":size,
            "sha256":sha,"error":null
        })
    };
    let mut result = json!({
        "id":"batch","plan_id":"partial","source":f.card,"destination":f.photos,
        "status":"cancelled","started_at":"2026-01-01T00:00:00Z","total":6,"copied":3,
        "duplicates":1,"failed":1,"originals_retained":true,
        "items":[item(&good,"duplicate",size), item(&good,"copied",size),
                 item(&changed,"copied",size+1),item(&outside,"copied",size),
                 item(&failed,"failed",size)]
    });
    let transfer = serde_json::from_value(result.clone()).unwrap();
    let _guard = f.service.import_progress.acquire("partial").unwrap();
    f.service
        .import_progress
        .request_cancel(Some("partial"))
        .unwrap();
    f.service
        .index_local_result(Some(f.library.clone()), &transfer, None, &mut result)
        .unwrap();
    assert_eq!(result["indexing"]["indexed"], 1, "{result}");
    assert_eq!(result["indexing"]["errors"].as_array().unwrap().len(), 2);
    assert_eq!(result["batch"]["asset_count"], 1);
    assert_eq!(result["batch"]["status"], "cancelled");
    assert_eq!(f.count("SELECT count(*) FROM assets"), 1);
    assert_eq!(
        f.count("SELECT count(*) FROM assets WHERE filename='ok.jpg'"),
        1
    );
    assert_eq!(
        f.service.import_progress.status().unwrap()["indexing"],
        json!({"done":3,"total":3})
    );
}

#[test]
fn changed_duplicate_refreshes_without_reapplying_xmp_or_reassigning_a_batch() {
    let f = Fixture::new();
    let source = f.card.join("photo.jpg");
    let target = f.photos.join("photo.jpg");
    photo(&source, 100);
    let first = f.import();
    assert_eq!(first["batch"]["asset_count"], 1);
    f.db.execute("UPDATE assets SET rating=5", []).unwrap();
    RgbImage::from_pixel(53, 22, Rgb([240, 10, 1]))
        .save(&target)
        .unwrap();
    fs::copy(&target, &source).unwrap();
    neb_core::xmp::write_sidecar_for_image(&target, 1, "none", None).unwrap();
    let result = f.import();
    assert_eq!(result["duplicates"], 1, "{result}");
    assert_eq!(result["indexing"]["indexed"], 1);
    assert_eq!(result["batch"]["asset_count"], 0);
    assert_eq!(f.count("SELECT count(*) FROM assets WHERE width=53 AND height=22 AND rating=5 AND import_batch_id IS NOT NULL AND sha256 IS NULL"), 1);
}

#[test]
fn malformed_existing_sidecar_is_reported_without_discarding_a_valid_photo() {
    let f = Fixture::new();
    let source = f.card.join("photo.jpg");
    photo(&source, 100);
    fs::write(f.photos.join("photo.XMP"), [0xff, 0xfe, 0xf0]).unwrap();
    let result = f.import();
    assert_eq!(result["batch"]["asset_count"], 1, "{result}");
    assert_eq!(result["indexing"]["indexed"], 1);
    assert!(
        result["indexing"]["errors"][0]["message"]
            .as_str()
            .is_some_and(|s| s.contains("XMP")),
        "{result}"
    );
}

#[test]
fn incremental_batches_report_only_committed_unique_media() {
    let f = Fixture::new();
    let paths = (0..65)
        .map(|i| f.photos.join(format!("photo-{i}.jpg")))
        .collect::<Vec<_>>();
    photo(&paths[0], 17);
    for path in &paths[1..] {
        fs::copy(&paths[0], path).unwrap();
    }
    let size = paths[0].metadata().unwrap().len();
    let sha = hex::encode(Sha256::digest(fs::read(&paths[0]).unwrap()));
    let mut entries = paths
        .iter()
        .map(|path| LocalImportFile::new(path, size, &sha, false))
        .collect::<Vec<_>>();
    entries.push(entries[0]);
    let mut totals = Vec::new();
    let indexed = f
        .service
        .core
        .index_import_files(&f.library.id, &f.photos, &entries, |done, total| {
            totals.push((done, total));
            assert_eq!(f.count("SELECT count(*) FROM assets"), done);
        })
        .unwrap();
    assert_eq!(indexed.report.indexed, 65);
    assert!(indexed.report.errors.is_empty());
    assert_eq!(totals, [(0, 65), (64, 65), (65, 65)]);
}

#[test]
fn no_published_items_leave_catalog_and_progress_unchanged() {
    let f = Fixture::new();
    photo(&f.photos.join("external.jpg"), 201);
    let no_photos = f
        .service
        .core
        .index_import_files(&f.library.id, &f.photos, &[], |_, _| panic!("no work"))
        .unwrap();
    assert_eq!(no_photos.report.indexed, 0);
    assert_eq!(f.count("SELECT count(*) FROM assets"), 0);
}
