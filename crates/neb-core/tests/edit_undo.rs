//! A batch undo is a compare-and-restore operation across the entire batch.
//! Simulate concurrent writers using a second catalog connection, and failure
//! during the second write using a SQLite trigger in a disposable catalog.
use std::fs;

use neb_core::Core;
use rusqlite::Connection;
use serde_json::{json, Value};

struct Fixture {
    core: Core,
    a: String,
    b: String,
    batch: Value,
    temp: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let photos = temp.path().join("photos");
        fs::create_dir(&photos).unwrap();
        for name in ["a.ppm", "b.ppm"] {
            fs::write(photos.join(name), b"P6\n1 1\n255\n\x10\x20\x30").unwrap();
        }
        let core = Core::open(temp.path()).unwrap();
        let library = core.add_library("Undo", &photos).unwrap();
        core.scan(&library.id).unwrap();
        let ids = core
            .dispatch(
                "asset.ids",
                json!({"library_id":library.id, "sort_by":"filename", "sort_direction":"asc"}),
            )
            .unwrap();
        let a = ids["ids"][0].as_str().unwrap().to_owned();
        let b = ids["ids"][1].as_str().unwrap().to_owned();
        core.dispatch(
            "edit.set",
            json!({"id": a, "patch":{"tone":{"exposure":-0.5}}}),
        )
        .unwrap();
        let applied = core
            .dispatch(
                "edit.batch_apply",
                json!({
                    "items": [
                        {"id": a, "patch":{"tone":{"exposure":0.5}}},
                        {"id": b, "patch":{"tone":{"exposure":1.0}}}
                    ],
                }),
            )
            .unwrap();
        let batch = json!({"batch_id":applied["batch_id"]});
        Self {
            core,
            a,
            b,
            batch,
            temp,
        }
    }

    fn db(&self) -> Connection {
        Connection::open(self.temp.path().join("catalog.sqlite3")).unwrap()
    }

    fn assert_undone(&self, expected: bool) {
        let batches = self.core.dispatch("edit.batch_list", json!({})).unwrap();
        let row = batches
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == self.batch["batch_id"])
            .unwrap();
        assert_eq!(row["undone"], expected);
    }

    fn exposure(&self, id: &str) -> f64 {
        self.core.asset(id).unwrap().edit.unwrap().tone.exposure
    }

    fn assert_retryable_failure(&self, message: &str) {
        let before = fs::read(self.temp.path().join("photos/a.xmp")).unwrap();
        let error = self
            .core
            .dispatch("edit.batch_undo", self.batch.clone())
            .unwrap_err();
        assert!(format!("{error:#}").contains(message), "{error:#}");
        self.assert_undone(false);
        assert_eq!(self.exposure(&self.a), 0.5);
        assert_eq!(
            fs::read(self.temp.path().join("photos/a.xmp")).unwrap(),
            before
        );
    }

    fn assert_success(&self) {
        let result = self
            .core
            .dispatch("edit.batch_undo", self.batch.clone())
            .unwrap();
        assert_eq!(result["restored"], 2);
        self.assert_undone(true);
        assert_eq!(self.exposure(&self.a), -0.5);
        assert!(self.core.asset(&self.b).unwrap().edit.is_none());
    }
}

#[test]
fn undo_protects_later_edits_and_can_be_retried_in_reverse_order() {
    let f = Fixture::new();
    let other = Core::open(f.temp.path()).unwrap();
    let later = other
        .dispatch(
            "edit.batch_apply",
            json!({"ids":[f.b], "patch":{"tone":{"exposure":2.0}}}),
        )
        .unwrap();
    f.assert_retryable_failure("E_CONFLICT");
    assert_eq!(f.exposure(&f.b), 2.0);
    other
        .dispatch("edit.batch_undo", json!({"batch_id":later["batch_id"]}))
        .unwrap();
    other
        .dispatch("asset.rate", json!({"id":f.a, "rating":4}))
        .unwrap();
    f.assert_success();
    assert_eq!(f.core.asset(&f.a).unwrap().rating, 4);
    let repeated = other
        .dispatch("edit.batch_undo", f.batch.clone())
        .unwrap_err();
    assert!(repeated.to_string().contains("E_CONFLICT"));
    f.assert_undone(true);
}

#[test]
fn missing_asset_does_not_consume_the_batch() {
    let f = Fixture::new();
    f.db()
        .execute("DELETE FROM assets WHERE id=?1", [&f.b])
        .unwrap();
    f.assert_retryable_failure("E_NOT_FOUND");
}

#[test]
fn undo_rolls_back_all_writes_if_the_second_asset_fails() {
    let f = Fixture::new();
    let db = f.db();
    db.execute_batch(
        "CREATE TRIGGER fail_second BEFORE UPDATE OF edit_json ON assets WHEN OLD.filename='b.ppm'
         BEGIN SELECT RAISE(ABORT, 'injected write failure'); END;",
    )
    .unwrap();
    f.assert_retryable_failure("injected write failure");
    assert_eq!(f.exposure(&f.b), 1.0);
    db.execute_batch("DROP TRIGGER fail_second;").unwrap();
    f.assert_success();
}

#[test]
fn undo_rolls_back_if_the_history_entry_cannot_be_marked() {
    let f = Fixture::new();
    let db = f.db();
    db.execute_batch(
        "CREATE TRIGGER ignore_history BEFORE UPDATE OF undone ON edit_batches
         BEGIN SELECT RAISE(IGNORE); END;",
    )
    .unwrap();
    f.assert_retryable_failure("E_CONFLICT");
    assert_eq!(f.exposure(&f.b), 1.0);
    db.execute_batch("DROP TRIGGER ignore_history;").unwrap();
    f.assert_success();
}

#[test]
fn future_recipe_versions_cannot_silently_reset_or_partially_update_photos() {
    let f = Fixture::new();
    for (command, params) in [
        (
            "edit.set",
            json!({"id": f.a, "recipe": {"version": 2, "new_feature": 3}}),
        ),
        ("edit.set", json!({"id": f.a, "patch": {"version": 99}})),
        (
            "edit.batch_apply",
            json!({"items":[
                {"id": f.a, "recipe": null},
                {"id": f.b, "patch": {"version": 2, "tone":{"exposure": 2.0}}}
            ]}),
        ),
        (
            "edit.batch_apply",
            json!({"ids":[f.a,f.b], "recipe":{"version":0}}),
        ),
    ] {
        let error = f.core.dispatch(command, params).unwrap_err();
        assert!(error
            .to_string()
            .starts_with("E_INVALID: Unsupported EditRecipe version"));
        assert_eq!(f.exposure(&f.a), 0.5);
        assert_eq!(f.exposure(&f.b), 1.0);
    }
    assert_eq!(
        f.core
            .dispatch("edit.batch_list", json!({}))
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        1
    );
    f.assert_success();
    // Sparse pre-versioned recipes remain compatible.
    f.core
        .dispatch(
            "edit.set",
            json!({"id": f.a, "recipe":{"tone":{"exposure":0.25}}}),
        )
        .unwrap();
    assert_eq!(f.exposure(&f.a), 0.25);
}

#[test]
fn wrapped_recipe_or_response_cannot_silently_clear_an_edit() {
    let f = Fixture::new();
    let wrapped = json!({"recipe":{"tone":{"exposure":1.25}}});
    for (command, params) in [
        ("edit.set", json!({"id":f.a, "recipe":wrapped})),
        ("edit.set", json!({"id":f.a, "patch":wrapped})),
        (
            "edit.batch_apply",
            json!({"ids":[f.a,f.b], "recipe":wrapped}),
        ),
        ("edit.preset.save", json!({"name":"Test", "recipe":wrapped})),
    ] {
        let error = f.core.dispatch(command, params).unwrap_err();
        assert!(error
            .to_string()
            .starts_with("E_INVALID: Unknown EditRecipe field"));
    }
    assert_eq!(f.exposure(&f.a), 0.5);
    assert_eq!(f.exposure(&f.b), 1.0);
    f.assert_success();
    // The stricter input path does not change deserialization of old rows.
    let old: neb_core::EditRecipe = serde_json::from_value(
        json!({"version":1,"legacy_info":"ignored","tone":{"exposure":1.25}}),
    )
    .unwrap();
    assert_eq!(old.tone.exposure, 1.25);
}
