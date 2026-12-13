//! Exercise the installed command surface against a real temporary catalog,
//! including the previous in-process preview regression at the CLI boundary.
use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
    time::Duration,
};

use neb_core::PreviewTier;
use neb_service::Service;
use serde_json::{json, Value};
use tempfile::TempDir;

struct Library {
    root: TempDir,
    library_id: String,
    id: String,
    original: PathBuf,
}

impl Library {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let photos = root.path().join("photos");
        fs::create_dir(&photos).unwrap();
        let service = Service::open(root.path().join("catalog")).unwrap();
        let source = root.path().join("source.ppm");
        let mut ppm = b"P6\n600 300\n255\n".to_vec();
        for y in 0..300 {
            for x in 0..600 {
                ppm.extend_from_slice(&[(x % 256) as u8, (y % 256) as u8, 90]);
            }
        }
        fs::write(&source, ppm).unwrap();
        let opened = service
            .execute("file.open", json!({"path":source}))
            .unwrap();
        let image = service
            .preview_image(opened["id"].as_str().unwrap(), PreviewTier::T1024, false)
            .unwrap();
        let original = photos.join("photo.jpg");
        fs::write(&original, &image.jpeg).unwrap();
        let library = service
            .execute("library.add", json!({"name":"Local","root":photos}))
            .unwrap();
        let query = json!({"library_id":library["id"]});
        service.execute("library.scan", query.clone()).unwrap();
        let assets = service.execute("asset.list", query).unwrap();
        assert!(!service.quiesce(Duration::from_secs(5)).unwrap().timed_out);
        Self {
            root,
            original,
            library_id: library["id"].as_str().unwrap().to_owned(),
            id: assets["items"][0]["id"].as_str().unwrap().to_owned(),
        }
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_lumen-cli"));
        cmd.current_dir(self.root.path())
            .args(["--data-dir", "catalog"])
            .args(args);
        cmd
    }

    fn success(&self, args: &[&str]) -> Output {
        let output = self.command(args).output().unwrap();
        assert!(
            output.status.success() && output.stderr.is_empty(),
            "{args:?}: {output:?}"
        );
        output
    }

    fn json(&self, args: &[&str]) -> Value {
        serde_json::from_slice(&self.success(args).stdout).unwrap()
    }

    fn failure(&self, args: &[&str], code: &str) {
        let output = self.command(args).output().unwrap();
        assert_eq!(output.status.code(), Some(1), "{args:?}: {output:?}");
        assert!(output.stdout.is_empty());
        let err: Value = serde_json::from_slice(&output.stderr).unwrap();
        assert_eq!(err["code"], code, "{args:?}: {err}");
    }
}

#[test]
fn tier_flags_and_ai_previews_keep_the_original_and_recipe_unchanged() {
    let lib = Library::new();
    let id = &lib.id;
    let jpeg = fs::read(&lib.original).unwrap();
    let root = lib.root.path();
    let preview = lib.success(&[
        "preview",
        "--id",
        id,
        "--tier",
        "t512",
        "--out",
        "thumb.jpg",
    ]);
    assert!(preview.stdout.is_empty());
    assert!(fs::read(root.join("thumb.jpg"))
        .unwrap()
        .starts_with(&[0xFF, 0xD8]));
    let tier = lib.json(&[
        "preview",
        "--id",
        id,
        "--tier",
        "t256",
        "--prefer-raw",
        "--uncropped",
        "--base64",
    ]);
    assert_eq!(tier["tier"], "t256");
    assert_eq!(tier["width"], 256);
    assert!(tier["base64"].as_str().unwrap().starts_with("/9j/"));
    lib.failure(
        &["preview", "--id", id, "--tier", "t9999", "--out", "new.jpg"],
        "E_INVALID",
    );
    lib.failure(
        &[
            "preview", "--id", "absent", "--tier", "t512", "--out", "new.jpg",
        ],
        "E_NOT_FOUND",
    );
    assert!(!root.join("new.jpg").exists());

    fs::write(
        root.join("recipe.json"),
        "\u{feff}{\"tone\":{\"exposure\":0.8,\"contrast\":20}}",
    )
    .unwrap();
    let meta = lib.json(&[
        "preview",
        "--id",
        id,
        "--profile",
        "ai-edit",
        "--recipe",
        "@recipe.json",
        "--compare-before",
        "--out",
        "compare.jpg",
        "--base64",
    ]);
    assert!(fs::read(root.join("compare.jpg"))
        .unwrap()
        .starts_with(&[0xFF, 0xD8]));
    assert!(meta["base64"].as_str().unwrap().len() > 100);
    assert!(meta["source_kind"].is_string());
    assert_eq!(meta["compare_before"], true);
    let auto = lib.json(&["auto", "--id", id, "--actions", "tone, color", "--dry-run"]);
    assert_eq!(auto["applied"], false);
    let edit = lib.json(&["run", "edit.get", "--json", &json!({"id":id}).to_string()]);
    assert_eq!(edit["has_edits"], false);

    let context = lib.json(&[
        "ai-context",
        "--id",
        id,
        "--profile",
        "ai-detail",
        "--out-dir",
        "ctx",
    ]);
    assert!(context["proxy"]["source_kind"].is_string());
    for field in ["path", "detail_path"] {
        assert!(root
            .join(context["proxy"][field].as_str().unwrap())
            .is_file());
    }
    let sheet = lib.json(&[
        "contact-sheet",
        "--ids",
        id,
        "--tile",
        "256",
        "--out",
        "sheet.jpg",
    ]);
    assert_eq!(sheet["count"], 1);
    assert!(fs::read(root.join("sheet.jpg"))
        .unwrap()
        .starts_with(&[0xFF, 0xD8]));
    assert_eq!(fs::read(lib.original).unwrap(), jpeg);
}

#[test]
fn no_preview_route_can_overwrite_an_original_or_leave_a_partial_pair() {
    let lib = Library::new();
    let id = &lib.id;
    let jpeg = fs::read(&lib.original).unwrap();
    let original = lib.original.to_str().unwrap();
    lib.failure(&["preview", "--id", id, "--out", original], "E_EXISTS");
    lib.failure(
        &[
            "preview",
            "--id",
            id,
            "--profile",
            "ai-edit",
            "--out",
            original,
        ],
        "E_EXISTS",
    );
    lib.failure(
        &["contact-sheet", "--ids", id, "--out", original],
        "E_EXISTS",
    );
    lib.failure(
        &[
            "preview",
            "--id",
            id,
            "--profile",
            "ai-detail",
            "--out",
            "new.jpg",
            "--detail-out",
            original,
        ],
        "E_EXISTS",
    );
    lib.failure(
        &[
            "preview",
            "--id",
            id,
            "--profile",
            "ai-edit",
            "--out",
            "new.jpg",
            "--detail-out",
            "bad.jpg",
        ],
        "E_INVALID",
    );
    let root = lib.root.path();
    assert!(!root.join("new.jpg").exists() && !root.join("bad.jpg").exists());

    let detail = root.join(format!("{id}_detail_1to1.jpg"));
    fs::hard_link(original, &detail).unwrap();
    lib.failure(
        &[
            "ai-context",
            "--id",
            id,
            "--profile",
            "ai-detail",
            "--out-dir",
            ".",
        ],
        "E_EXISTS",
    );
    assert!(!root.join(format!("{id}_ai-detail.jpg")).exists());
    assert_eq!(fs::read(lib.original).unwrap(), jpeg);
    assert_eq!(fs::read(detail).unwrap(), jpeg);
}

#[test]
fn one_shot_job_waits_for_a_durable_result() {
    let lib = Library::new();
    let params = json!({"library_id": lib.library_id}).to_string();
    let job = lib.json(&["run", "library.fingerprint.start", "--json", &params]);
    assert_eq!(job["job"]["status"], "completed", "{job}");
    assert_eq!(job["job"]["hashed"], 1);
    let reopened = lib.json(&["run", "library.fingerprint.status", "--json", &params]);
    assert_eq!(reopened["pending"], 0);
    assert_eq!(reopened["known"], 1);
    let capture = lib.json(&["run", "library.capture_index.start", "--json", &params]);
    assert_eq!(capture["job"]["status"], "completed");
}
