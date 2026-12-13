//! No test here lists, moves to, or restores from the system recycle bin.
use neb_core::Core;
use rusqlite::{params, Connection};
use serde_json::json;
use std::{fs, path::PathBuf};

#[path = "support/recycle_receipt.rs"]
mod recycle_receipt;

const ORIGINAL: &[u8] = b"P6\n2 1\n255\n\xff\x00\x00\x00\xff\x00";
const REPLACEMENT: &[u8] = b"P6\n1 1\n255\n\x00\x00\xff";

struct Fixture {
    core: Core,
    db: Connection,
    library: String,
    id: String,
    path: PathBuf,
    moved: PathBuf,
    receipt: String,
    _temp: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("album");
        let path = root.join("photo.ppm");
        let moved = temp.path().join("recycled.ppm");
        fs::create_dir(&root).unwrap();
        fs::write(&path, ORIGINAL).unwrap();
        let core = Core::open(temp.path()).unwrap();
        core.set_xmp_auto_write(false).unwrap();
        let library = core.add_library("photos", &root).unwrap().id;
        core.scan(&library).unwrap();
        let id = core.open_file(&path).unwrap().id;
        core.dispatch(
            "asset.mark_batch",
            json!({"ids":[id],"flag":"reject","rating":5}),
        )
        .unwrap();
        core.dispatch(
            "asset.crop",
            json!({"id":id,"x":0.0,"y":0.0,"width":0.5,"height":1.0}),
        )
        .unwrap();
        let receipt = recycle_receipt::for_file(&path);
        fs::rename(&path, &moved).unwrap();
        let db = Connection::open(temp.path().join("catalog.sqlite3")).unwrap();
        db.execute(
            "UPDATE assets SET availability='missing',trashed_at=datetime('now'),trash_path=?2 WHERE id=?1",
            params![id, receipt],
        ).unwrap();
        Self {
            core,
            db,
            library,
            id,
            path,
            moved,
            receipt,
            _temp: temp,
        }
    }

    fn assert_hidden(&self) {
        assert!(self.core.asset(&self.id).is_err());
        let intact: bool = self
            .db
            .query_row(
                "SELECT trashed_at IS NOT NULL AND availability='missing' AND trash_path=?2
             AND flag='reject' AND rating=5 AND crop_json IS NOT NULL AND size=?3
             FROM assets WHERE id=?1",
                params![self.id, self.receipt, ORIGINAL.len() as u64],
                |row| row.get(0),
            )
            .unwrap();
        assert!(intact);
    }

    fn assert_restored(&self) {
        let item = self.core.asset(&self.id).unwrap();
        assert_eq!(item.flag, "reject");
        assert_eq!(item.rating, 5);
        assert_eq!(item.crop.unwrap().width, 0.5);
        let cleared: bool = self
            .db
            .query_row(
                "SELECT trashed_at IS NULL AND trash_path IS NULL FROM assets WHERE id=?1",
                [&self.id],
                |row| row.get(0),
            )
            .unwrap();
        assert!(cleared);
    }
}

#[test]
fn namesake_does_not_inherit_marks_and_the_original_can_still_return() {
    let f = Fixture::new();
    fs::write(&f.path, REPLACEMENT).unwrap();
    fs::write(f.path.with_file_name("unrelated.ppm"), REPLACEMENT).unwrap();
    let result = f.core.scan(&f.library).unwrap();
    assert_eq!(result.indexed, 1);
    assert_eq!(result.errors.len(), 1);
    assert!(result.errors[0].message.starts_with("E_CONFLICT"));
    f.assert_hidden();
    let retry = f.core.scan_changed_dirs(&f.library, None, |_| {}).unwrap();
    assert_eq!(retry.errors.len(), 1);
    f.assert_hidden();

    let new_name = f.path.with_file_name("new.ppm");
    fs::rename(&f.path, &new_name).unwrap();
    fs::rename(&f.moved, &f.path).unwrap();
    assert!(f.core.scan(&f.library).unwrap().errors.is_empty());
    f.assert_restored();
    let other = f.core.open_file(&new_name).unwrap();
    assert_ne!(other.id, f.id);
    assert_eq!(other.rating, 0);
    assert_eq!(other.flag, "none");
    assert!(other.crop.is_none());
    assert_eq!(fs::read(f.path).unwrap(), ORIGINAL);
    assert_eq!(fs::read(new_name).unwrap(), REPLACEMENT);
}

#[test]
fn identical_copy_with_matching_timestamp_is_not_the_recycled_file() {
    let f = Fixture::new();
    fs::copy(&f.moved, &f.path).unwrap();
    let modified = fs::metadata(&f.moved).unwrap().modified().unwrap();
    fs::File::options()
        .write(true)
        .open(&f.path)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    for error in [
        f.core.open_file(&f.path).unwrap_err(),
        f.core
            .index_single_file(&f.library, &f.path, None)
            .unwrap_err(),
    ] {
        assert!(error.to_string().starts_with("E_CONFLICT"), "{error:#}");
    }
    assert_eq!(f.core.scan(&f.library).unwrap().errors.len(), 1);
    f.assert_hidden();
    fs::remove_file(&f.path).unwrap();
    fs::rename(&f.moved, &f.path).unwrap();
    assert_eq!(f.core.open_file(&f.path).unwrap().id, f.id);
    f.assert_restored();
}

#[test]
fn absent_or_pre_receipt_records_are_not_proof_of_a_restore() {
    let f = Fixture::new();
    fs::rename(&f.moved, &f.path).unwrap();
    for legacy in [None, Some("legacy/path.ppm"), Some("{}")] {
        f.db.execute(
            "UPDATE assets SET trash_path=?1 WHERE id=?2",
            params![legacy, f.id],
        )
        .unwrap();
        let error = f.core.open_file(&f.path).unwrap_err();
        assert!(error.to_string().starts_with("E_CONFLICT"));
        assert_eq!(f.core.scan(&f.library).unwrap().errors.len(), 1);
        let preserved: bool =
            f.db.query_row(
                "SELECT trash_path IS ?1 AND trashed_at IS NOT NULL FROM assets WHERE id=?2",
                params![legacy, f.id],
                |row| row.get(0),
            )
            .unwrap();
        assert!(preserved);
    }
    assert_eq!(fs::read(f.path).unwrap(), ORIGINAL);
}

#[test]
fn file_replaced_between_discovery_and_publication_is_not_restored() {
    let f = Fixture::new();
    fs::rename(&f.moved, &f.path).unwrap();
    let result = f.core.scan_with_progress(&f.library, None, |progress| {
        if progress.phase == "indexing" && progress.processed == 0 {
            fs::rename(&f.path, &f.moved).unwrap();
            fs::write(&f.path, REPLACEMENT).unwrap();
        }
    });
    assert!(result.unwrap_err().to_string().starts_with("E_CONFLICT"));
    f.assert_hidden();
}

#[test]
fn relocating_the_library_does_not_detach_a_returned_original() {
    let f = Fixture::new();
    let root = f.path.parent().unwrap();
    let relocated = root.with_file_name("new-album");
    fs::rename(root, &relocated).unwrap();
    f.core
        .relocate_local_library(&f.library, &relocated)
        .unwrap();
    let new_path = relocated.join("photo.ppm");
    fs::write(&new_path, REPLACEMENT).unwrap();
    assert!(f.core.open_file(&new_path).is_err());
    f.assert_hidden();
    fs::remove_file(&new_path).unwrap();
    fs::rename(&f.moved, &new_path).unwrap();
    assert!(f.core.scan(&f.library).unwrap().errors.is_empty());
    f.assert_restored();
}

#[test]
fn hidden_originals_do_not_count_as_index_work_or_accept_late_results() {
    let f = Fixture::new();
    f.db.execute(
        "UPDATE assets SET captured_at_checked=0,sha256=NULL WHERE id=?1",
        [&f.id],
    )
    .unwrap();
    let stamp: String =
        f.db.query_row(
            "SELECT modified_stamp FROM assets WHERE id=?1",
            [&f.id],
            |row| row.get(0),
        )
        .unwrap();
    let stats = f.core.capture_index_stats(&f.library).unwrap();
    assert_eq!(stats, json!({"total":0,"known":0,"missing":0,"pending":0}));
    let stats = f.core.fingerprint_stats(&f.library).unwrap();
    assert_eq!(stats["total"], 0);
    assert_eq!(stats["remote"], false);
    for kind in [
        neb_core::IndexKind::CaptureTime,
        neb_core::IndexKind::Fingerprint,
    ] {
        assert!(f.core.index_queue(&f.library, kind).unwrap().is_empty());
    }
    let capture = neb_core::capture_time::from_metadata(&Default::default());
    assert!(!f.core.record_capture_time(&f.id, &stamp, &capture).unwrap());
    assert!(!f
        .core
        .record_asset_sha256(&f.id, &stamp, ORIGINAL.len() as u64, &"a".repeat(64))
        .unwrap());
    f.assert_hidden();
}
