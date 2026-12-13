use neb_service::{CommandError, Service};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::fs;
use tempfile::TempDir;

#[path = "workflows/attach.rs"]
mod attach;
#[path = "workflows/guards.rs"]
mod guards;
#[path = "workflows/sources.rs"]
mod sources;

const FOLDER: &str = "Group_100%";

fn photos(root: &std::path::Path) {
    let nested = root.join(FOLDER).join("child");
    fs::create_dir_all(&nested).unwrap();
    fs::write(
        nested.join("photo.ppm"),
        b"P6\n2 1\n255\n\xff\x00\x00\x00\xff\x00",
    )
    .unwrap();
}

fn setup() -> (TempDir, Service, String) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("original");
    photos(&root);
    let svc = Service::open(tmp.path().join("data")).unwrap();
    let library = svc
        .execute("library.add", json!({"root":root,"name":"A"}))
        .unwrap();
    let id = library["id"].as_str().unwrap().to_owned();
    svc.execute("library.scan", json!({"library_id":id}))
        .unwrap();
    (tmp, svc, id)
}

fn catalog(tmp: &TempDir) -> Connection {
    Connection::open(tmp.path().join("data/catalog/catalog.sqlite3")).unwrap()
}

fn create(svc: &Service, library: &str, extra: Value) -> Result<Value, CommandError> {
    let mut params = json!({"library_id":library, "name":" 任务 ", "stages":["初筛","精修"]});
    params
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    svc.execute("workflow.create", params)
}

fn update(svc: &Service, job: &Value, mut fields: Value) -> Result<Value, CommandError> {
    fields["id"] = job["id"].clone();
    fields["expected_revision"] = job["revision"].clone();
    svc.execute("workflow.update", fields)
}

fn list(svc: &Service) -> Vec<Value> {
    svc.execute("workflow.list", json!({})).unwrap()["items"]
        .as_array()
        .unwrap()
        .clone()
}

#[test]
fn same_source_has_independent_manual_progress_and_shared_marks() {
    let (tmp, svc, lib) = setup();
    let other = Service::open(tmp.path().join("data")).unwrap();
    assert!(list(&svc).is_empty());
    let a = create(&svc, &lib, json!({"folder":FOLDER})).unwrap();
    let b = create(&other, &lib, json!({"folder":FOLDER})).unwrap();
    assert_ne!(a["id"], b["id"]);
    assert_eq!(a["name"], "任务");
    assert_eq!(a["revision"], 1);
    assert_eq!(a["source_unavailable"], false);
    assert!(a.get("bound_source").is_none());
    let scope = json!({"library_id":lib,"folder":FOLDER});
    let assets = svc.execute("asset.list", scope.clone()).unwrap();
    svc.execute(
        "asset.rate",
        json!({"id":assets["items"][0]["id"], "rating":5}),
    )
    .unwrap();
    assert_eq!(other.execute("asset.stats", scope).unwrap()["rated"], 1);
    assert!(list(&other).iter().all(|job| job["completed"] == 0));
    let first = update(&svc, &a, json!({"completed":1})).unwrap();
    assert_eq!(first["revision"], 2);
    assert_eq!(
        update(&other, &a, json!({"completed":1})).unwrap_err().code,
        "E_CONFLICT"
    );
    assert_eq!(
        update(&other, &first, json!({"completed":1})).unwrap(),
        first
    );
    let done = update(&other, &first, json!({"completed":2})).unwrap();
    assert_eq!(list(&svc), [done.clone(), b.clone()]);
    assert!(!done["archived"].as_bool().unwrap());
    let reopened = update(&svc, &done, json!({"completed":1})).unwrap();
    let archived = update(&svc, &reopened, json!({"archived":true})).unwrap();
    assert_eq!(
        update(&svc, &archived, json!({"completed":2}))
            .unwrap_err()
            .code,
        "E_CONFLICT"
    );
    let restored = update(&svc, &archived, json!({"archived":false})).unwrap();
    assert_eq!(restored["completed"], 1);
    drop(svc);
    drop(other);
    let again = Service::open(tmp.path().join("data")).unwrap();
    assert_eq!(list(&again), [restored, b]);
    assert_eq!(
        catalog(&tmp)
            .query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        15
    );
}

#[test]
fn rejects_invalid_names_and_skips_and_only_edits_pending_stages() {
    let (_tmp, svc, lib) = setup();
    for bad in [
        json!({"name":"  "}),
        json!({"name":"🔆".repeat(101)}),
        json!({"name":"a\nb"}),
        json!({"stages":[]}),
        json!({"stages":vec!["s";13]}),
        json!({"stages":["\t"]}),
        json!({"stages":["图".repeat(33)]}),
        json!({"completed":1}),
    ] {
        assert_eq!(create(&svc, &lib, bad).unwrap_err().code, "E_INVALID");
    }
    let long = create(
        &svc,
        &lib,
        json!({"name":"📸".repeat(100),"stages":vec!["图".repeat(32);12]}),
    )
    .unwrap();
    assert_eq!(long["stages"].as_array().unwrap().len(), 12);
    let job = create(&svc, &lib, json!({"folder":""})).unwrap();
    assert!(job.get("folder").is_none());
    for bad in [
        json!({}),
        json!({"completed":2}),
        json!({"completed":-1}),
        json!({"stages":["新阶段"],"completed":1}),
        json!({"library_id":"other"}),
        json!({"archived":true,"completed":1}),
        json!({"name":""}),
    ] {
        assert_eq!(update(&svc, &job, bad).unwrap_err().code, "E_INVALID");
    }
    let first = update(&svc, &job, json!({"completed":1})).unwrap();
    for stages in [json!(["初筛"]), json!(["改写", "精修"])] {
        assert_eq!(
            update(&svc, &first, json!({"name":"冲突","stages":stages}))
                .unwrap_err()
                .code,
            "E_INVALID"
        );
    }
    assert_eq!(list(&svc)[0], first);
    let edit = update(
        &svc,
        &first,
        json!({"name":" 改名 ","stages":["初筛"," 打分 "]}),
    )
    .unwrap();
    assert_eq!(edit["name"], "改名");
    assert_eq!(edit["stages"], json!(["初筛", "打分"]));
    let done = update(&svc, &edit, json!({"completed":2})).unwrap();
    for bad in [
        json!({"completed":0}),
        json!({"completed":3}),
        json!({"stages":["初筛","打分","重开"]}),
    ] {
        assert_eq!(update(&svc, &done, bad).unwrap_err().code, "E_INVALID");
    }
    assert_eq!(
        update(&svc, &done, json!({"name":"完成"})).unwrap()["completed"],
        2
    );
}

#[test]
fn simultaneous_clients_cannot_overwrite_the_same_revision() {
    let (tmp, svc, lib) = setup();
    let second = Service::open(tmp.path().join("data")).unwrap();
    let job = create(&svc, &lib, json!({})).unwrap();
    let ready = std::sync::Barrier::new(2);
    let writes = std::thread::scope(|scope| {
        let first = scope.spawn(|| {
            ready.wait();
            update(&svc, &job, json!({"completed":1}))
        });
        ready.wait();
        let other = update(&second, &job, json!({"name":"Changed"}));
        [first.join().unwrap(), other]
    });
    let successes: Vec<_> = writes.iter().filter_map(|r| r.as_ref().ok()).collect();
    let errors: Vec<_> = writes.iter().filter_map(|r| r.as_ref().err()).collect();
    assert_eq!(successes.len(), 1);
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0].code, "E_CONFLICT");
    assert_eq!(successes[0]["revision"], 2);
    assert_eq!(&list(&svc)[0], successes[0]);
}

#[test]
fn multiple_jobs_on_a_ten_thousand_file_batch_only_return_its_summary() {
    let (tmp, svc, lib) = setup();
    let db = catalog(&tmp);
    db.execute(
        "INSERT INTO import_batches(id,library_id,source,rules_json,started_at,status,copied)
         VALUES('many',?1,'camera','{}','2026-01-01T00:00:00Z','completed',10000)",
        [&lib],
    )
    .unwrap();
    db.execute(
        "WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM seq WHERE n<10000)
         INSERT INTO assets(id,library_id,path,path_key,filename,extension,kind,size,
             modified_at,modified_stamp,availability,import_batch_id)
         SELECT 'id-'||n,?1,n||'.jpg',n||'.jpg',n||'.jpg','jpg','raster',1,'','1','available','many' FROM seq",
        [&lib],
    ).unwrap();
    for _ in 0..32 {
        create(&svc, &lib, json!({"import_batch_id":"many"})).unwrap();
    }
    // Force a timestamp tie to check stable ordering even with a coarse clock.
    db.execute(
        "UPDATE workflow_jobs SET updated_at='2026-01-02T00:00:00Z'",
        [],
    )
    .unwrap();
    let start = std::time::Instant::now();
    let jobs = list(&svc);
    eprintln!(
        "workflow.list, 32 jobs on one 10,000-file batch: {:?}",
        start.elapsed()
    );
    assert_eq!(jobs.len(), 32);
    assert!(jobs
        .windows(2)
        .all(|w| w[0]["id"].as_str() < w[1]["id"].as_str()));
    assert!(jobs
        .iter()
        .all(|j| j["batch"]["asset_count"] == 10_000 && j.get("assets").is_none()));
}
