//! The fake bin stays under a private temporary directory. No operation here
//! lists, modifies or restores anything from the system Trash.
use super::*;
use std::fs;

const BIN: Recycle = Recycle {
    move_file: |path| {
        let target = path.with_file_name(format!(
            "{}.recycled",
            path.file_name().unwrap().to_string_lossy()
        ));
        fs::rename(path, &target)?;
        Ok(Some(target))
    },
    restore: |path, token| {
        let token = token.unwrap();
        fs::hard_link(token, path)?;
        fs::remove_file(token)?;
        Ok(())
    },
};

struct Fixture {
    core: Core,
    _dir: tempfile::TempDir,
    root: PathBuf,
    library: String,
    jpeg: String,
    raw: String,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("photos");
        fs::create_dir_all(root.join("nested")).unwrap();
        fs::write(root.join("nested/a.jpg"), b"indexed jpeg").unwrap();
        fs::write(root.join("nested/a.nef"), b"indexed raw").unwrap();
        let core = Core::open(dir.path().join("catalog")).unwrap();
        let library = core
            .dispatch("library.add", json!({"name":"test","root":root}))
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();
        core.dispatch("library.scan", json!({"library_id":library}))
            .unwrap();
        let find = |name: &str| -> String {
            core.db()
                .unwrap()
                .query_row("SELECT id FROM assets WHERE filename=?1", [name], |row| {
                    row.get(0)
                })
                .unwrap()
        };
        let (jpeg, raw) = (find("a.jpg"), find("a.nef"));
        Self {
            core,
            _dir: dir,
            root,
            library,
            jpeg,
            raw,
        }
    }

    fn pair(&self) {
        self.core
            .dispatch(
                "library.update",
                json!({"id":self.library,"pair_raw_jpeg":true}),
            )
            .unwrap();
    }

    fn trash_jpeg(&self) -> Value {
        self.core
            .trash_with(std::slice::from_ref(&self.jpeg), &BIN, false, None)
            .unwrap()
    }

    fn restore_jpeg(&self) -> Value {
        self.core
            .restore_with(std::slice::from_ref(&self.jpeg), &BIN, None)
            .unwrap()
    }

    fn path(&self) -> PathBuf {
        self.root.join("nested/a.jpg")
    }
}

#[test]
fn pairing_off_keeps_the_other_original_and_filtered_pairing_on_moves_both_once() {
    let f = Fixture::new();
    assert_eq!(f.trash_jpeg()["trashed"], json!([f.jpeg]));
    assert!(f.path().with_extension("nef").exists());
    assert_eq!(f.restore_jpeg()["restored"], json!([f.jpeg]));
    f.pair();
    let filtered = f
        .core
        .dispatch("asset.ids", json!({"library_id":f.library,"format":"raw"}))
        .unwrap();
    assert_eq!(filtered["ids"], json!([f.raw]));
    let selected = vec![f.raw.clone(), f.raw.clone()];
    let result = f.core.trash_with(&selected, &BIN, false, None).unwrap();
    assert_eq!(result["trashed"], json!([f.raw, f.jpeg]));
    assert!(!f.path().exists() && !f.path().with_extension("nef").exists());
}

mod rejects;

#[test]
fn an_ambiguous_trio_does_not_expand() {
    let f = Fixture::new();
    f.pair();
    fs::write(f.path().with_extension("jpeg"), b"second jpeg").unwrap();
    f.core
        .dispatch("library.scan", json!({"library_id":f.library}))
        .unwrap();
    assert_eq!(f.trash_jpeg()["trashed"], json!([f.jpeg]));
    assert!(f.path().with_extension("nef").exists());
    assert!(f.path().with_extension("jpeg").exists());
}

#[test]
fn same_size_and_time_replacement_does_not_remove_either_photo() {
    let f = Fixture::new();
    f.pair();
    let mtime = fs::metadata(f.path()).unwrap().modified().unwrap();
    fs::write(f.path(), b"changed jpeg").unwrap();
    fs::File::options()
        .write(true)
        .open(f.path())
        .unwrap()
        .set_modified(mtime)
        .unwrap();
    let result = f.trash_jpeg();
    assert_eq!(result["trashed"], json!([]));
    assert!(
        result["failed"][0]["message"]
            .as_str()
            .unwrap()
            .contains("内容已变化"),
        "{result}"
    );
    assert_eq!(fs::read(f.path()).unwrap(), b"changed jpeg");
    assert!(f.path().with_extension("nef").exists());
}

#[test]
fn stage_failures_leave_files_alone_and_post_move_sql_failure_puts_the_original_back() {
    let f = Fixture::new();
    f.core
        .db()
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER fail_move BEFORE UPDATE OF trash_path ON assets
         WHEN new.trash_path IS NOT NULL BEGIN SELECT RAISE(ABORT,'simulated token failure'); END;",
        )
        .unwrap();
    let result = f.trash_jpeg();
    assert_eq!(result["trashed"], json!([]));
    assert!(
        result["failed"][0]["message"]
            .as_str()
            .unwrap()
            .starts_with("E_IO:"),
        "{result}"
    );
    assert_eq!(fs::read(f.path()).unwrap(), b"indexed jpeg");
    assert!(f
        .core
        .local_asset_ids(&f.library)
        .unwrap()
        .contains(&f.jpeg));
    f.core
        .db()
        .unwrap()
        .execute_batch(
            "DROP TRIGGER fail_move;
         CREATE TRIGGER fail_restore BEFORE UPDATE OF trashed_at ON assets
         WHEN new.trashed_at IS NULL BEGIN SELECT RAISE(ABORT,'simulated restore failure'); END;",
        )
        .unwrap();
    assert_eq!(f.trash_jpeg()["trashed"], json!([f.jpeg]));
    assert_eq!(f.restore_jpeg()["restored"], json!([]));
    assert!(!f.path().exists());
    f.core
        .db()
        .unwrap()
        .execute_batch("DROP TRIGGER fail_restore")
        .unwrap();
    fs::write(f.path(), b"new file").unwrap();
    assert_eq!(f.restore_jpeg()["restored"], json!([]));
    assert_eq!(fs::read(f.path()).unwrap(), b"new file");
    fs::remove_file(f.path()).unwrap();
    assert_eq!(f.restore_jpeg()["restored"], json!([f.jpeg]));
}

#[cfg(unix)]
fn redirect(link: &Path, target: &Path) {
    std::os::unix::fs::symlink(target, link).unwrap();
}

#[cfg(windows)]
fn redirect(link: &Path, target: &Path) {
    use std::os::windows::process::CommandExt;
    let status = std::process::Command::new("powershell.exe")
        .creation_flags(0x08000000)
        .args(["-NoProfile","-NonInteractive","-Command",
            "New-Item -ItemType Junction -Path $env:LUMEN_TEST_LINK -Target $env:LUMEN_TEST_TARGET -ErrorAction Stop | Out-Null"])
        .env("LUMEN_TEST_LINK", link)
        .env("LUMEN_TEST_TARGET", target)
        .status().unwrap();
    assert!(status.success());
}

#[cfg(any(unix, windows))]
#[test]
fn a_redirected_parent_blocks_trash_inside_the_library_and_restore_outside_it() {
    let f = Fixture::new();
    let nested = f.root.join("nested");
    let target = f.root.join("other");
    fs::rename(&nested, &target).unwrap();
    redirect(&nested, &target);
    let result = f.trash_jpeg();
    assert_eq!(result["trashed"], json!([]));
    assert!(
        result["failed"][0]["message"]
            .as_str()
            .unwrap()
            .contains("E_PATH"),
        "{result}"
    );
    assert!(target.join("a.jpg").exists());

    let f = Fixture::new();
    assert_eq!(f.trash_jpeg()["trashed"], json!([f.jpeg]));
    let nested = f.root.join("nested");
    let outside = f.root.parent().unwrap().join("outside");
    fs::rename(&nested, &outside).unwrap();
    redirect(&nested, &outside);
    let result = f.restore_jpeg();
    assert_eq!(result["restored"], json!([]));
    assert!(
        result["failed"][0]["message"]
            .as_str()
            .unwrap()
            .contains("E_PATH"),
        "{result}"
    );
    assert!(!outside.join("a.jpg").exists());
}

#[cfg(unix)]
#[test]
fn a_leaf_link_to_a_different_original_in_the_library_is_refused() {
    let f = Fixture::new();
    let other = f.path().with_extension("nef");
    fs::remove_file(f.path()).unwrap();
    std::os::unix::fs::symlink(&other, f.path()).unwrap();
    assert_eq!(f.trash_jpeg()["trashed"], json!([]));
    assert_eq!(fs::read(other).unwrap(), b"indexed raw");
}
