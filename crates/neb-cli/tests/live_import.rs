//! Exercise the shipped pipe, including replies sent while stdin is still open.
use serde_json::{json, Value};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc::{channel, Receiver},
    time::Duration,
};

struct Session {
    process: Child,
    replies: Receiver<String>,
}

impl Session {
    fn new(root: &Path, live: bool) -> Self {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_lumen-cli"));
        cmd.arg("--data-dir").arg(root.join("state")).arg("stdio");
        if live {
            cmd.arg("--live-import");
        }
        let mut process = cmd
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let pipe = process.stdout.take().unwrap();
        let (tx, replies) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(pipe).lines() {
                if tx.send(line.unwrap()).is_err() {
                    return;
                }
            }
        });
        Self { process, replies }
    }

    fn send(&mut self, requests: &[Value]) {
        let mut frames = Vec::new();
        for request in requests {
            serde_json::to_writer(&mut frames, request).unwrap();
            frames.push(b'\n');
        }
        self.process
            .stdin
            .as_mut()
            .unwrap()
            .write_all(&frames)
            .unwrap();
    }

    fn reply(&self) -> Value {
        let line = self.replies.recv_timeout(Duration::from_secs(30)).unwrap();
        serde_json::from_str(&line).unwrap()
    }

    fn close(mut self) {
        drop(self.process.stdin.take());
        assert!(matches!(
            self.replies.recv_timeout(Duration::from_secs(30)),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
        ));
        assert!(self.process.wait().unwrap().success());
        assert_eq!(
            BufReader::new(self.process.stderr.take().unwrap())
                .lines()
                .count(),
            0
        );
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if self.process.try_wait().is_ok_and(|status| status.is_none()) {
            let _ = self.process.kill();
            let _ = self.process.wait();
        }
    }
}

fn fixture(root: &Path, count: usize) -> Value {
    let card = root.join("card");
    fs::create_dir(&card).unwrap();
    for n in 0..count {
        fs::write(card.join(format!("{n}.JPG")), n.to_le_bytes()).unwrap();
    }
    json!({"id":"scan","command":"import.plan","params":{
        "source":card,"destination":root.join("photos"),"scan_id":"arrival_1",
        "deduplicate":false,"rules":{"date_basis":"none"}
    }})
}

#[test]
fn live_control_overtakes_scan_and_ordinary_requests_wait_for_it() {
    let temp = tempfile::tempdir().unwrap();
    let mut cli = Session::new(temp.path(), true);
    cli.send(&[
        fixture(temp.path(), 512),
        json!({"id":"scan", "command":"import.plan.cancel", "params":{"scan_id":"arrival_1"}}),
        json!({"id":1,"command":"import.plan.status","params":{"scan_id":"arrival_1"}}),
        json!({"id":2,"command":"import.plan.cancel","params":{"scan_id":"arrival_1"}}),
        json!({"id":3,"command":"library.list"}),
    ]);
    let duplicate = cli.reply();
    assert!(duplicate["id"].is_null());
    assert_eq!(duplicate["error"]["code"], "E_IN_USE");
    let status = cli.reply();
    assert_eq!(status["id"], 1);
    assert_eq!(status["result"]["scan_id"], "arrival_1");
    let mut last = [cli.reply(), cli.reply()];
    last.sort_by_key(|v| v["id"].is_string());
    assert_eq!(last[0]["id"], 2);
    assert!(matches!(
        last[0]["result"]["status"].as_str(),
        Some("stopping" | "cancelled")
    ));
    assert_eq!(last[1]["id"], "scan");
    assert_eq!(last[1]["error"]["code"], "E_CANCELLED");
    assert_eq!(cli.reply(), json!({"id":3,"result":[]}));
    cli.close();
    assert!(!temp.path().join("photos").exists());
}

#[test]
fn a_history_request_during_planning_does_not_delay_cancellation() {
    let temp = tempfile::tempdir().unwrap();
    let mut cli = Session::new(temp.path(), true);
    cli.send(&[
        fixture(temp.path(), 512),
        json!({"id":"read","command":"import.history","params":{"summary":true}}),
        json!({"id":"stop","command":"import.plan.cancel","params":{"scan_id":"arrival_1"}}),
        json!({"id":"barrier","command":"library.list"}),
    ]);
    let mut replies = [cli.reply(), cli.reply(), cli.reply()];
    replies.sort_by_key(|v| v["id"].as_str().unwrap().to_owned());
    assert_eq!(replies[0], json!({"id":"read","result":[]}));
    assert_eq!(replies[1]["error"]["code"], "E_CANCELLED");
    assert!(matches!(
        replies[2]["result"]["status"].as_str(),
        Some("cancelled" | "stopping")
    ));
    assert_eq!(cli.reply(), json!({"id":"barrier","result":[]}));
    cli.send(&[json!({"id":"read","command":"import.history","params":{"summary":"wrong"}})]);
    drop(cli.process.stdin.take());
    let error = cli.reply();
    assert_eq!(error["id"], "read");
    assert_eq!(error["error"]["code"], "E_INVALID");
    cli.close();
    assert!(!temp.path().join("photos").exists());
}

#[test]
fn immediate_transfer_status_and_cancel_share_the_session_and_eof_joins() {
    let temp = tempfile::tempdir().unwrap();
    let mut cli = Session::new(temp.path(), true);
    cli.send(&[fixture(temp.path(), 128)]);
    let plan = cli.reply();
    let id = plan["result"]["id"].as_str().unwrap();
    cli.send(&[
        json!({"id":1,"command":"import.execute","params":{"plan_id":id}}),
        json!({"id":2,"command":"import.status"}),
        json!({"id":3,"command":"import.cancel","params":{"plan_id":"different"}}),
        json!({"id":4,"command":"import.cancel","params":{"plan_id":id}}),
    ]);
    drop(cli.process.stdin.take());
    let status = cli.reply();
    assert_eq!(status["id"], 2);
    assert_eq!(status["result"]["active"], true);
    assert_eq!(status["result"]["plan_id"], id);
    let wrong = cli.reply();
    assert_eq!(wrong["id"], 3);
    assert_eq!(wrong["result"]["cancelling"], false);
    let mut last = [cli.reply(), cli.reply()];
    last.sort_by_key(|v| v["id"].as_u64().unwrap());
    assert_eq!(last[1]["id"], 4);
    assert_eq!(last[1]["result"]["cancelling"], true);
    assert_eq!(last[0]["id"], 1);
    assert_eq!(last[0]["result"]["status"], "cancelled");
    assert_eq!(last[0]["result"]["originals_retained"], true);
    cli.close();
    assert_eq!(fs::read_dir(temp.path().join("card")).unwrap().count(), 128);
}

#[test]
fn invalid_jobs_keep_service_validation_and_release_ids_after_a_reply() {
    let temp = tempfile::tempdir().unwrap();
    let mut cli = Session::new(temp.path(), true);
    let plan = fixture(temp.path(), 2);
    let mut invalid = plan.clone();
    invalid["params"]["scan_id"] = json!("invalid/scan");
    cli.send(&[invalid]);
    let rejected = cli.reply();
    assert_eq!(rejected["id"], "scan");
    assert_eq!(rejected["error"]["code"], "E_INVALID");
    cli.send(&[plan]);
    let valid = cli.reply();
    assert_eq!(valid["id"], "scan");
    assert_eq!(valid["result"]["items"].as_array().unwrap().len(), 2);
    cli.send(&[
        json!({"id":-1,"command":"import.execute","params":["do-not-echo"]}),
        json!({"id":0,"command":"library.list"}),
    ]);
    let rejected = cli.reply();
    assert_eq!(rejected["id"], -1);
    assert_eq!(rejected["error"]["code"], "E_INVALID_PARAMS");
    assert!(!rejected.to_string().contains("do-not-echo"));
    assert_eq!(cli.reply(), json!({"id":0,"result":[]}));
    cli.close();
    assert!(!temp.path().join("photos").exists());
}

#[test]
fn plain_stdio_keeps_order_even_for_tagged_scans_and_allows_missing_ids() {
    let temp = tempfile::tempdir().unwrap();
    let mut cli = Session::new(temp.path(), false);
    cli.send(&[
        fixture(temp.path(), 12),
        json!({"command":"import.plan.status","params":{"scan_id":"arrival_1"}}),
        json!({"command":"import.history","params":{"summary":true}}),
        json!({"id":3,"command":"library.list"}),
    ]);
    assert_eq!(cli.reply()["id"], "scan");
    let status = cli.reply();
    assert!(status["id"].is_null());
    assert_eq!(status["result"]["status"], "completed");
    assert_eq!(cli.reply(), json!({"id":null,"result":[]}));
    assert_eq!(cli.reply(), json!({"id":3,"result":[]}));
    cli.close();
}
