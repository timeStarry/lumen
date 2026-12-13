//! Real process boundaries matter for pipes, catalog selection and exit codes.
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Output, Stdio},
};

use serde_json::{json, Value};

fn cli(catalog: &Path) -> Command {
    // A review build deliberately ignores inherited catalog paths. Always
    // scope commands that can write data to the test's temporary directory.
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_lumen-cli"));
    cmd.arg("--data-dir").arg(catalog);
    cmd
}

fn with_inherited_catalog(catalog: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_lumen-cli"));
    cmd.env("NEBULUME_DATA_DIR", catalog);
    cmd
}

fn pipe(cmd: &mut Command, bytes: &[u8]) -> Output {
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(bytes).unwrap();
    child.wait_with_output().unwrap()
}

fn success(output: Output) -> Value {
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

fn failure(output: Output) -> Value {
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    serde_json::from_slice(&output.stderr).unwrap()
}

#[test]
fn help_and_skill_are_offline_and_explicit_data_dir_wins() {
    let root = tempfile::tempdir().unwrap();
    let env = root.path().join("env");
    let explicit = root.path().join("explicit");
    let help = cli(&env).args(["run", "--help"]).output().unwrap();
    assert!(help.status.success());
    let text = String::from_utf8(help.stdout).unwrap();
    assert!(text.contains("@batch.json") && text.contains("stdin"));
    let guide = success(cli(&env).args(["skill", "--json"]).output().unwrap());
    assert_eq!(guide["binary"], "lumen-cli");
    assert!(guide["skill"].as_str().unwrap().contains("edit.batch_undo"));
    let output = with_inherited_catalog(&env)
        .args(["info", "--compact", "--data-dir"])
        .arg(&explicit)
        .output()
        .unwrap();
    assert_eq!(output.stdout.iter().filter(|&&ch| ch == b'\n').count(), 1);
    let info = success(output);
    assert_eq!(info["api_version"], 1);
    assert_eq!(info["data_dir"], json!(explicit));
    assert_eq!(
        info["review_identifier"].as_str(),
        option_env!("LUMEN_REVIEW_IDENTIFIER")
    );
    assert!(explicit.join("catalog/catalog.sqlite3").is_file());
    assert!(!env.exists());
    if option_env!("LUMEN_REVIEW_IDENTIFIER").is_none() {
        assert_eq!(
            success(with_inherited_catalog(&env).arg("info").output().unwrap())["data_dir"],
            json!(env)
        );
    }
}

#[test]
fn one_shot_cache_migration_outlives_its_worker_and_reopens_at_the_new_root() {
    let data = tempfile::tempdir().unwrap();
    let destination = tempfile::tempdir().unwrap();
    let run = |command: &str, params: Value| {
        success(pipe(
            cli(data.path()).args(["run", command, "--json", "-"]),
            params.to_string().as_bytes(),
        ))
    };
    success(cli(data.path()).arg("info").output().unwrap());
    let cache = neb_core::CacheManager::open(
        data.path().join("catalog/catalog.sqlite3"),
        data.path().join("remote-cache"),
    )
    .unwrap();
    let bytes = vec![91_u8; 256 * 1024];
    cache.preview_put("test-migration", &bytes).unwrap();
    drop(cache);
    let plan = run(
        "cache.migration.plan",
        json!({"path":destination.path(),"mode":"all"}),
    );
    assert_eq!(plan["can_start"], true);
    let result = run(
        "cache.migration.start",
        json!({"plan_id":plan["plan_id"],"allow_overage":false}),
    );
    assert_eq!(result["status"], "completed");
    assert_eq!(result["id"], plan["plan_id"]);
    assert_eq!(result["copied_bytes"], bytes.len());
    let reopened = run("cache.migration.get", json!({"id":plan["plan_id"]}));
    assert_eq!(reopened["status"], "completed");
    assert_eq!(reopened["copied_bytes"], bytes.len());
}

#[test]
fn malformed_json_fails_before_opening_the_catalog_without_echoing_secrets() {
    let root = tempfile::tempdir().unwrap();
    let catalog = root.path().join("catalog");
    let output = pipe(
        cli(&catalog).args(["run", "storage.add", "--json", "-"]),
        br#"{"secret":"private-marker","kind":}"#,
    );
    let err = failure(output);
    assert_eq!(err["code"], "E_INVALID_JSON");
    assert!(!err.to_string().contains("private-marker"));
    for (raw, code) in [
        ("[]", "E_INVALID_PARAMS"),
        ("@", "E_INVALID"),
        ("@missing.json", "E_IO"),
    ] {
        let output = cli(&catalog)
            .current_dir(root.path())
            .args(["run", "library.list", "--json", raw])
            .output()
            .unwrap();
        assert_eq!(failure(output)["code"], code);
    }
    assert!(!catalog.exists());
}

#[test]
fn file_and_stdin_allow_multiline_unicode_and_a_utf8_bom() {
    let root = tempfile::tempdir().unwrap();
    let catalog = root.path().join("catalog");
    let photos = root.path().join("照片");
    fs::create_dir(&photos).unwrap();
    let request = json!({"name":"秋日照片", "root":photos});
    let file = root.path().join("登记 图片库.json");
    fs::write(&file, format!("\u{feff}{request:#}\n")).unwrap();
    let added = success(
        cli(&catalog)
            .args(["run", "library.add", "--json"])
            .arg(format!("@{}", file.display()))
            .output()
            .unwrap(),
    );
    assert_eq!(added["name"], "秋日照片");
    let req = json!({"library_id":added["id"]});
    let response = success(pipe(
        cli(&catalog).args(["run", "asset.list", "--json", "-"]),
        format!("\u{feff}{req:#}\r\n").as_bytes(),
    ));
    assert_eq!(response["total"], 0);
}

#[test]
fn stdio_recovers_after_invalid_bytes_bad_json_and_service_errors() {
    let root = tempfile::tempdir().unwrap();
    let input = concat!(
        "\u{feff}{\"command\":\"library.list\",\"id\":\"first\"}\r\n\n",
        "   \n{malformed}\n",
        "{\"id\":2,\"params\":{}}\n",
        "{\"id\":3,\"command\":\"library.list\",\"params\":[]}\n",
        "{\"id\":4,\"command\":\"asset.get\",\"params\":{\"id\":\"absent\"}}\n",
    );
    let mut bytes = input.as_bytes().to_vec();
    bytes.extend_from_slice(b"\xff\xfe\n{\"id\":5,\"command\":\"library.list\"}");
    let output = pipe(cli(root.path()).arg("stdio"), &bytes);
    assert!(
        output.status.success() && output.stderr.is_empty(),
        "{output:?}"
    );
    let frames = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|s| serde_json::from_str::<Value>(s).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(frames.len(), 7);
    assert_eq!(frames[0], json!({"id":"first","result":[]}));
    assert_eq!(frames[1]["error"]["code"], "E_INVALID_JSON");
    assert_eq!(frames[2]["id"], 2);
    assert_eq!(frames[2]["error"]["code"], "E_INVALID_PARAMS");
    assert_eq!(frames[3]["error"]["code"], "E_INVALID_PARAMS");
    assert_eq!(frames[4]["error"]["code"], "E_NOT_FOUND");
    assert_eq!(frames[5]["error"]["code"], "E_INVALID_JSON");
    assert_eq!(frames[6], json!({"id":5,"result":[]}));
}

#[test]
fn unsupported_combinations_and_bad_auto_settings_fail_before_mutation() {
    let root = tempfile::tempdir().unwrap();
    let catalog = root.path().join("catalog");
    let cases: &[&[&str]] = &[
        &[
            "preview",
            "--id",
            "a",
            "--tier",
            "t256",
            "--profile",
            "ai-edit",
        ],
        &["preview", "--id", "a", "--uncropped", "--recipe", "{}"],
        &["preview", "--id", "a", "--compare-before"],
        &["auto", "--id", "a", "--actions", ","],
        &["auto", "--id", "a", "--actions", "tone,typo"],
        &["auto", "--id", "a", "--style", "typo"],
        &["auto", "--id", "a", "--strength", "NaN"],
        &["auto", "--id", "a", "--strength", "100.1"],
        &["upscale", "--id", "a", "--scale", "3"],
        &["upscale", "--id", "a", "--quality", "10"],
        &["upscale", "--id", "a", "--subfolder", "--output-dir", "."],
        &[
            "contact-sheet",
            "--ids",
            "a",
            "--tile",
            "0",
            "--out",
            "output.jpg",
        ],
    ];
    for args in cases {
        let output = cli(&catalog)
            .current_dir(root.path())
            .args(*args)
            .output()
            .unwrap();
        assert_eq!(
            output.status.code(),
            Some(2),
            "Expected a usage error for {args:?}: {output:?}"
        );
        assert!(output.stdout.is_empty() && !output.stderr.is_empty());
    }
    assert!(!catalog.exists());
}
