use super::*;

#[test]
fn review_only_moves_current_rejects_and_preserves_a_pair_with_a_keeper() {
    let f = Fixture::new();
    let selection = [f.raw.clone(), f.jpeg.clone()];
    f.core
        .dispatch("asset.mark_batch", json!({"ids":selection,"flag":"reject"}))
        .unwrap();
    f.core
        .dispatch("asset.flag", json!({"id":f.jpeg,"flag":"pick"}))
        .unwrap();
    f.pair();
    let stale = f
        .core
        .trash_with(&selection[..1], &BIN, true, None)
        .unwrap();
    assert_eq!(stale["trashed"], json!([]));
    assert_eq!(stale["failed"].as_array().unwrap().len(), 2);
    assert!(stale["failed"][0]["message"]
        .as_str()
        .unwrap()
        .starts_with("E_CONFLICT:"));
    assert!(f.path().exists() && f.path().with_extension("nef").exists());
    f.core
        .dispatch("asset.flag", json!({"id":f.raw,"flag":"reject"}))
        .unwrap();
    let reviewed = f
        .core
        .trash_with(&selection[..1], &BIN, true, None)
        .unwrap();
    assert_eq!(reviewed["trashed"], json!(selection));
}

#[test]
fn review_rechecks_flags_under_the_writer_lock_and_keeps_partial_receipts() {
    let f = Fixture::new();
    let ids = [f.raw.clone(), f.jpeg.clone()];
    f.core
        .dispatch("asset.mark_batch", json!({"ids":ids,"flag":"reject"}))
        .unwrap();
    // Simulate a change after the selection snapshot, before the next move.
    f.core
        .db()
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER keep_next AFTER UPDATE OF trashed_at ON assets
         WHEN new.filename='a.nef' AND new.trashed_at IS NOT NULL
         BEGIN UPDATE assets SET flag='pick' WHERE filename='a.jpg'; END;",
        )
        .unwrap();
    let result = f.core.trash_with(&ids, &BIN, true, None).unwrap();
    assert_eq!(result["trashed"], json!([f.raw]));
    assert_eq!(result["failed"][0]["id"], f.jpeg);
    assert!(f.path().exists());
    assert_eq!(f.trash_jpeg()["trashed"], json!([f.jpeg]));
}

#[test]
fn malformed_review_guard_never_downgrades_to_a_move() {
    let f = Fixture::new();
    // Invalid requests name a nonexistent ID, never an operating-system target.
    for flag in [json!(null), json!("pick"), json!(false)] {
        let error = f
            .core
            .dispatch(
                "asset.trash",
                json!({"ids":["not-an-asset"],"expected_flag":flag}),
            )
            .unwrap_err();
        assert!(error.to_string().starts_with("E_INVALID:"), "{error:#}");
    }
}

#[test]
fn changed_companions_are_never_added_to_reviewed_rejects() {
    let f = Fixture::new();
    let files = vec![f.jpeg.clone(), f.raw.clone()];
    f.core
        .dispatch("asset.mark_batch", json!({"ids":files,"flag":"reject"}))
        .unwrap();
    let single = HashMap::from([(f.jpeg.clone(), vec![f.jpeg.clone()])]);
    let both = HashMap::from([(f.jpeg.clone(), files.clone())]);
    let move_reviewed = |expected| {
        f.core
            .trash_with(&files[..1], &BIN, true, Some(expected))
            .unwrap()
    };
    // The user reviewed two files but pairing was disabled elsewhere.
    let smaller = move_reviewed(&both);
    assert_eq!(smaller["trashed"], json!([]));
    assert!(smaller["failed"][0]["message"]
        .as_str()
        .unwrap()
        .starts_with("E_CONFLICT:"));
    f.pair();
    // Both are rejects. The confirmation named only the JPEG.
    let larger = move_reviewed(&single);
    assert_eq!(larger["trashed"], json!([]));
    assert_eq!(larger["failed"][0]["id"], f.jpeg);
    assert!(f.path().exists() && f.path().with_extension("nef").exists());
    let list = f.core.dispatch("asset.get", json!({"id":f.jpeg})).unwrap();
    assert_eq!(list["variants"][0]["size"], b"indexed raw".len());
    assert_eq!(list["variants"][1]["size"], b"indexed jpeg".len());
    assert_eq!(list["variants"][0]["missing"], false);
    let replaced = HashMap::from([(f.jpeg.clone(), vec![f.jpeg.clone(), "old-raw".to_owned()])]);
    assert_eq!(move_reviewed(&replaced)["trashed"], json!([]));
    assert_eq!(move_reviewed(&both)["trashed"], json!(files));
}

#[test]
fn malformed_member_guards_fail_before_any_move() {
    let f = Fixture::new();
    for members in [
        json!(null),
        json!({}),
        json!({"invalid":[]}),
        json!({"invalid":["other"]}),
        json!({"invalid":["invalid","invalid"]}),
        json!({"invalid":["invalid",""]}),
        json!({"invalid":["invalid","other","extra"]}),
    ] {
        let error = f
            .core
            .dispatch(
                "asset.trash",
                json!({"ids":["invalid"], "expected_members":members}),
            )
            .unwrap_err();
        assert!(error.to_string().starts_with("E_INVALID:"), "{error:#}");
    }
    let wrong_command = f
        .core
        .dispatch(
            "asset.restore",
            json!({"ids":["invalid"], "expected_members":{"invalid":["invalid"]}}),
        )
        .unwrap_err();
    assert!(wrong_command.to_string().starts_with("E_INVALID:"));
}

#[test]
fn ordinary_trash_honors_the_selection_pair_snapshot_without_requiring_rejects() {
    let f = Fixture::new();
    let files = vec![f.jpeg.clone(), f.raw.clone()];
    let matching = || {
        f.core
            .dispatch(
                "asset.ids",
                json!({
                    "format":"jpeg", "include_companions":true
                }),
            )
            .unwrap()
    };
    assert!(f
        .core
        .dispatch("asset.ids", json!({}))
        .unwrap()
        .get("companions")
        .is_none());
    assert_eq!(matching()["companions"], json!({}));
    let single = HashMap::from([(f.jpeg.clone(), vec![f.jpeg.clone()])]);
    f.pair();
    let expanded = matching();
    assert_eq!(expanded["ids"], json!([f.jpeg]));
    assert_eq!(expanded["companions"][f.jpeg.as_str()], f.raw);
    let stale = f
        .core
        .trash_with(&files[..1], &BIN, false, Some(&single))
        .unwrap();
    assert_eq!(stale["trashed"], json!([]));
    assert!(stale["failed"][0]["message"]
        .as_str()
        .unwrap()
        .starts_with("E_CONFLICT:"));
    assert!(f.path().exists() && f.path().with_extension("nef").exists());
    let both = HashMap::from([(f.jpeg.clone(), files.clone())]);
    assert_eq!(
        f.core
            .trash_with(&files[..1], &BIN, false, Some(&both))
            .unwrap()["trashed"],
        json!(files)
    );
}
