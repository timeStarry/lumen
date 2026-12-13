use neb_service::Service;
use serde_json::{json, Value};
use std::fs;

fn setup() -> (tempfile::TempDir, Service, Value, Vec<Value>) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("photos");
    fs::create_dir(&root).unwrap();
    for name in ["a.jpg", "a.nef", "b.ppm"] {
        fs::write(root.join(name), b"P6\n2 1\n255\n\xff\x00\x00\x00\xff\x00").unwrap();
    }
    let svc = Service::open(dir.path().join("db")).unwrap();
    let library = svc
        .execute("library.add", json!({"name":"marks","root":root}))
        .unwrap()["id"]
        .clone();
    svc.execute("library.scan", json!({"library_id":library}))
        .unwrap();
    svc.execute("xmp.policy.set", json!({"auto_write":false}))
        .unwrap();
    let ids = svc
        .execute(
            "asset.ids",
            json!({"library_id":library,"sort_by":"filename","sort_direction":"asc"}),
        )
        .unwrap()["ids"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(ids.len(), 3);
    (dir, svc, library, ids)
}

fn get(svc: &Service, id: &Value) -> Value {
    svc.execute("asset.get", json!({"id":id})).unwrap()
}

fn mark(svc: &Service, params: Value) -> Value {
    svc.execute("asset.mark_batch", params).unwrap()
}

#[test]
fn receipts_include_filtered_pair_members_and_restore_their_own_values() {
    let (_dir, svc, library, ids) = setup();
    let (jpeg, raw, other) = (&ids[0], &ids[1], &ids[2]);
    assert_eq!(
        mark(&svc, json!({"ids":[jpeg],"rating":5,"flag":"pick"})),
        json!({"updated":1})
    );
    mark(&svc, json!({"ids":[raw],"rating":1}));
    svc.execute("library.update", json!({"id":library,"pair_raw_jpeg":true}))
        .unwrap();
    let filtered = svc
        .execute("asset.ids", json!({"library_id":library,"format":"jpeg"}))
        .unwrap();
    assert_eq!(filtered["ids"], json!([jpeg]));
    let result = mark(
        &svc,
        json!({
            "ids":[jpeg,jpeg],"rating_delta":1,"flag":"pick","return_changes":true
        }),
    );
    assert_eq!(
        result,
        json!({"updated":2,"changes":[
            {"id":raw, "before":{"rating":1,"flag":"none"},"after":{"rating":2,"flag":"pick"}}
        ]})
    );
    assert_eq!(get(&svc, jpeg)["rating"], 5);
    let both = mark(
        &svc,
        json!({"ids":[raw],"rating_delta":-1,"return_changes":true}),
    );
    assert_eq!(
        both["changes"],
        json!([
            {"id":raw,"before":{"rating":2},"after":{"rating":1}},
            {"id":jpeg,"before":{"rating":5},"after":{"rating":4}}
        ])
    );
    mark(&svc, json!({"ids":[raw],"restore":both["changes"]}));
    mark(&svc, json!({"ids":[jpeg],"color_label":"green"}));
    let restore = json!({"ids":[jpeg,jpeg],"restore":result["changes"]});
    assert_eq!(mark(&svc, restore.clone()), json!({"updated":1}));
    assert_eq!(get(&svc, raw)["rating"], 1);
    assert_eq!(get(&svc, raw)["flag"], "none");
    assert_eq!(get(&svc, jpeg)["flag"], "pick");
    for id in [jpeg, raw] {
        assert_eq!(get(&svc, id)["color_label"], "green");
    }
    assert_eq!(
        svc.execute("asset.mark_batch", restore).unwrap_err().code,
        "E_CONFLICT"
    );
    assert_eq!(
        mark(
            &svc,
            json!({"ids":[other],"rating_delta":-1,"return_changes":true})
        ),
        json!({"updated":1,"changes":[]})
    );
}

#[test]
fn a_later_write_in_another_connection_blocks_the_whole_receipt_and_sidecars() {
    let (dir, svc, library, ids) = setup();
    let other = Service::open(dir.path().join("db")).unwrap();
    let selected = [&ids[0], &ids[2]];
    svc.execute("xmp.policy.set", json!({"auto_write":true}))
        .unwrap();
    let change = mark(
        &svc,
        json!({"ids":selected,"rating":4,"return_changes":true}),
    );
    let undo = json!({"ids":selected,"restore":change["changes"]});
    let shown = || {
        svc.execute("asset.ids", json!({"library_id":library,"rating":4}))
            .unwrap()["total"]
            .clone()
    };
    assert_eq!(shown(), 2);
    let path = dir.path().join("photos").join("a.xmp");
    let before = fs::read(&path).unwrap();
    mark(&other, json!({"ids":[ids[2]],"rating":2}));
    assert_eq!(shown(), 1);
    assert_eq!(
        svc.execute("asset.mark_batch", undo.clone())
            .unwrap_err()
            .code,
        "E_CONFLICT"
    );
    assert_eq!(get(&svc, &ids[0])["rating"], 4);
    assert_eq!(fs::read(&path).unwrap(), before);
    mark(&other, json!({"ids":[ids[2]],"rating":4,"flag":"reject"}));
    assert_eq!(mark(&svc, undo), json!({"updated":2}));
    assert_eq!(shown(), 0);
    assert_eq!(get(&other, &ids[2])["flag"], "reject");
    assert_ne!(fs::read(&path).unwrap(), before);
}

#[test]
fn malformed_out_of_scope_and_stale_pair_receipts_are_rejected() {
    let (_dir, svc, library, ids) = setup();
    let (jpeg, raw, other) = (&ids[0], &ids[1], &ids[2]);
    svc.execute("library.update", json!({"id":library,"pair_raw_jpeg":true}))
        .unwrap();
    let result = mark(&svc, json!({"ids":[jpeg],"rating":3,"return_changes":true}));
    let one = &result["changes"][0];
    for params in [
        json!({"ids":[jpeg],"restore":[]}),
        json!({"ids":[jpeg],"restore":null,"flag":"pick"}),
        json!({"ids":[jpeg],"restore":[one,one]}),
        json!({"ids":[other],"restore":[one]}),
        json!({"ids":[jpeg],"restore":[one],"rating_delta":1}),
        json!({"ids":[jpeg],"restore":[one],"color_label":"none"}),
        json!({"ids":[jpeg],"restore":[one],"rating":null}),
        json!({"ids":[jpeg],"rating_delta":0}),
        json!({"ids":[jpeg],"rating_delta":-2}),
        json!({"ids":[jpeg],"rating_delta":1,"rating":2}),
        json!({"ids":vec![jpeg;1001],"rating":3}),
    ] {
        assert_eq!(
            svc.execute("asset.mark_batch", params).unwrap_err().code,
            "E_INVALID"
        );
    }
    for before in [
        json!({}),
        json!({"rating":3}),
        json!({"rating":null}),
        json!({"rating":6}),
        json!({"flag":"pick"}),
        json!({"rating":1,"bogus":true}),
        json!({"rating":1,"flag":"none"}),
    ] {
        let params =
            json!({"ids":[jpeg],"restore":[{"id":jpeg,"before":before,"after":{"rating":3}}]});
        assert_eq!(
            svc.execute("asset.mark_batch", params).unwrap_err().code,
            "E_INVALID"
        );
    }
    svc.execute(
        "library.update",
        json!({"id":library,"pair_raw_jpeg":false}),
    )
    .unwrap();
    let undo = json!({"ids":[jpeg],"restore":result["changes"]});
    assert_eq!(
        svc.execute("asset.mark_batch", undo).unwrap_err().code,
        "E_INVALID"
    );
    assert_eq!(get(&svc, jpeg)["rating"], 3);
    assert_eq!(get(&svc, raw)["rating"], 3);
}
