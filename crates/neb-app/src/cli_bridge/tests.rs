use super::binary::cli_binary_name;
use super::*;

#[test]
fn skill_export_is_idempotent_and_never_overwrites_a_photo_or_its_alias() {
    let root = tempfile::tempdir().unwrap();
    let guide = root.path().join("agents/LUMEN-SKILL.md");
    let saved = save_skill(&guide).unwrap();
    assert_eq!(save_skill(&guide).unwrap(), saved);
    assert_eq!(fs::read_to_string(&guide).unwrap(), EMBEDDED_SKILL_MD);
    let original = root.path().join("original.jpg");
    fs::write(&original, b"original").unwrap();
    let alias = root.path().join("linked.md");
    fs::hard_link(&original, &alias).unwrap();
    for file in [original.as_path(), alias.as_path(), root.path()] {
        assert_eq!(save_skill(file).unwrap_err().code, "E_EXISTS");
    }
    assert_eq!(fs::read(original).unwrap(), b"original");
    assert_eq!(
        save_skill(Path::new("relative.md")).unwrap_err().code,
        "E_INVALID"
    );
}

#[test]
fn command_prefix_quotes_paths_and_keeps_the_desktop_catalog_explicit() {
    let prefix = command_prefix("Sam's CLI", "Sam's catalog");
    assert_eq!(
        prefix,
        if cfg!(windows) {
            "& 'Sam''s CLI' --data-dir 'Sam''s catalog'"
        } else {
            "'Sam'\\''s CLI' --data-dir 'Sam'\\''s catalog'"
        }
    );
    assert_eq!(
        shell_literal("O’Brien ‘夏’"),
        if cfg!(windows) {
            "'O’’Brien ‘‘夏’’'"
        } else {
            "'O’Brien ‘夏’'"
        }
    );
}

#[test]
fn status_serializes_the_same_prefix_for_quick_commands_and_agent_prompt() {
    let root = tempfile::tempdir().unwrap();
    let catalog = root.path().join("review catalog");
    let binary = root.path().join("Lumen CLI").join(cli_binary_name());
    let status = serde_json::to_value(CliStatus::for_catalog(&catalog, Some(&binary))).unwrap();
    assert_eq!(
        status.get("review_identifier").and_then(|id| id.as_str()),
        crate::REVIEW_IDENTIFIER
    );
    let prefix = status["command_prefix"].as_str().unwrap();
    assert!(prefix.contains(&shell_literal(status["binary_path"].as_str().unwrap())));
    assert!(prefix.contains(&shell_literal(status["data_dir"].as_str().unwrap())));
    let prompt = status["agent_prompt"].as_str().unwrap();
    assert!(prompt.contains(&format!("{prefix} skill")));
    assert!(prompt.contains(&format!("{prefix} info")));
    let missing = serde_json::to_value(CliStatus::for_catalog(&catalog, None)).unwrap();
    assert_eq!(missing["bundled"], false);
    assert_eq!(
        missing.get("command_prefix"),
        Some(&serde_json::Value::Null)
    );
}

#[test]
fn probe_checks_response_identity_version_and_catalog() {
    let root = tempfile::tempdir().unwrap();
    let mut info = serde_json::json!({
        "name":"Lumen", "api_version":1,
        "version":env!("CARGO_PKG_VERSION"), "data_dir":root.path()
    });
    let check = |info: &serde_json::Value| {
        validate_probe(&serde_json::to_vec(info).unwrap(), root.path(), None)
    };
    assert!(check(&info).is_ok());
    info["review_identifier"] = "app.nebulume.review.20261212".into();
    assert!(check(&info).is_err());
    info.as_object_mut().unwrap().remove("review_identifier");
    info.as_object_mut().unwrap().remove("data_dir");
    assert!(check(&info).is_err());
    info["data_dir"] = ".".into();
    assert!(check(&info).is_err());
    info["data_dir"] = serde_json::json!(root.path().join("different"));
    assert!(check(&info).is_err());
    info["data_dir"] = serde_json::json!(root.path());
    info["version"] = "0.0.1".into();
    assert!(check(&info).is_err());
    assert!(validate_probe(b"not JSON", root.path(), None).is_err());
}

#[test]
fn review_blocks_path_changes_and_rejects_a_production_sidecar() {
    let review = "app.nebulume.review.20261212";
    assert!(check_registration_allowed(None).is_ok());
    assert_eq!(
        check_registration_allowed(Some(review)).unwrap_err().code,
        "E_UNSUPPORTED"
    );
    let root = tempfile::tempdir().unwrap();
    let mut info = serde_json::json!({
        "name":"Lumen", "api_version":1,
        "version":env!("CARGO_PKG_VERSION"), "data_dir":root.path()
    });
    let check = |info: &serde_json::Value| {
        validate_probe(
            &serde_json::to_vec(info).unwrap(),
            root.path(),
            Some(review),
        )
    };
    assert!(check(&info).is_err());
    info["review_identifier"] = "app.nebulume.review.1".into();
    assert!(check(&info).is_err());
    info["review_identifier"] = review.into();
    assert!(check(&info).is_ok());
    info["data_dir"] = serde_json::Value::Null;
    assert!(check(&info).is_err());
}

#[test]
fn embedded_skill_guide_is_nonempty_and_mentions_self_bootstrap() {
    assert!(EMBEDDED_SKILL_MD.contains("lumen-cli skill"));
    assert!(EMBEDDED_SKILL_MD.contains("edit.batch_undo"));
}
