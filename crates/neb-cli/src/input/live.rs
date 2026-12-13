//! One import, at most one concurrent journal read, and a foreground control
//! reader. A large import.history response must not queue cancellation behind
//! either the storage device or the history parser.

use super::{error, records, respond, write_frame, Service};
use serde_json::{json, Value};
use std::{
    io::{self, BufRead, Write},
    panic::{catch_unwind, AssertUnwindSafe},
    sync::Mutex,
    thread::{self, ScopedJoinHandle},
    time::Duration,
};

struct Replies<W> {
    writer: W,
    pending: [Option<Value>; 2],
}

fn valid_id(id: &Value) -> bool {
    id.is_i64()
        || id.is_u64()
        || id
            .as_str()
            .is_some_and(|s| !s.trim().is_empty() && s.len() <= 128)
}

fn control(command: &str) -> bool {
    matches!(
        command,
        "import.plan.status" | "import.plan.cancel" | "import.status" | "import.cancel"
    )
}

struct Job<'a> {
    transfer: bool,
    handle: ScopedJoinHandle<'a, io::Result<()>>,
}

impl Job<'_> {
    fn finish(self) -> io::Result<()> {
        self.handle
            .join()
            .map_err(|_| io::Error::other("Import worker terminated unexpectedly"))?
    }

    fn wait_for_transfer(&self, service: &Service) {
        // A second line can arrive before the new worker has entered the
        // service. An immediate cancel must not be lost in that small window.
        // Planning already supports cancellation before the scan starts.
        while self.transfer && !self.handle.is_finished() {
            match service.execute("import.status", json!({})) {
                Ok(status) if status["active"] == false => thread::sleep(Duration::from_millis(2)),
                _ => break,
            }
        }
    }
}

pub(super) fn serve(
    service: &Service,
    input: impl BufRead,
    output: impl Write + Send,
    limit: usize,
) -> io::Result<()> {
    serve_with_jobs(service, input, output, limit, &|job| {
        respond(service, Ok(job))
    })
}

fn serve_with_jobs(
    service: &Service,
    input: impl BufRead,
    output: impl Write + Send,
    limit: usize,
    run: &(impl Fn(Value) -> Value + Sync),
) -> io::Result<()> {
    let replies = Mutex::new(Replies {
        writer: output,
        pending: [None, None],
    });
    let output = || {
        replies
            .lock()
            .map_err(|_| io::Error::other("Response stream unavailable"))
    };
    let reject = |cause| write_frame(&mut output()?.writer, &respond(service, Err(cause)));
    thread::scope(|scope| {
        let mut active: Option<Job<'_>> = None;
        let mut history: Option<Job<'_>> = None;
        let read = records(input, limit, |request| {
            let request = match request {
                Ok(request) => request,
                Err(cause) => return reject(cause),
            };
            let id = &request["id"];
            if !valid_id(id) {
                return reject(error(
                    "E_INVALID_PARAMS",
                    "Expected an integer or nonblank string id (maximum 128 bytes)",
                ));
            }
            let command = request["command"].as_str().unwrap_or_default();
            let reading = command == "import.history";
            let slot = usize::from(reading);
            let (duplicate, busy_reader) = {
                let sink = output()?;
                (
                    sink.pending.iter().flatten().any(|v| v == id),
                    reading && sink.pending[slot].is_some(),
                )
            };
            if duplicate {
                return reject(error("E_IN_USE", "Request id is already in use"));
            }
            if busy_reader {
                return write_frame(
                    &mut output()?.writer,
                    &json!({"id":id, "error":error("E_IN_USE", "Import history is already being read")}),
                );
            }
            if control(command) {
                if let Some(job) = &active {
                    if matches!(command, "import.status" | "import.cancel") {
                        job.wait_for_transfer(service);
                    }
                }
            } else {
                // A regular request is a barrier, including a second import.
                if !reading {
                    if let Some(job) = active.take() {
                        job.finish()?;
                    }
                }
                if let Some(reader) = history.take() {
                    reader.finish()?;
                }
            }

            if reading || matches!(command, "import.plan" | "import.execute") {
                let transfer = command == "import.execute";
                let id = id.clone();
                output()?.pending[slot] = Some(id.clone());
                let task = if reading { "history" } else { "import" };
                let handle = thread::Builder::new()
                    .name(format!("lumen-live-{task}"))
                    .stack_size(8 * 1024 * 1024)
                    .spawn_scoped(scope, move || {
                        let response = catch_unwind(AssertUnwindSafe(|| run(request)))
                            .unwrap_or_else(|_| {
                                json!({
                                    "id": id,
                                    "error": error("E_CLI", "Import worker terminated unexpectedly")
                                })
                            });
                        let mut sink = output()?;
                        write_frame(&mut sink.writer, &response)?;
                        sink.pending[slot] = None;
                        Ok(())
                    })?;
                let job = Some(Job { transfer, handle });
                if reading {
                    history = job;
                } else {
                    active = job;
                }
                Ok(())
            } else {
                let response = respond(service, Ok(request));
                write_frame(&mut output()?.writer, &response)
            }
        });
        let import_done = active.map(Job::finish).transpose();
        let history_done = history.map(Job::finish).transpose();
        read?;
        import_done?;
        history_done?;
        Ok(())
    })
}

#[cfg(test)]
mod scheduling;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bad_records_and_ids_do_not_echo_input_or_swallow_the_next_request() {
        let temp = tempfile::tempdir().unwrap();
        let service = Service::open(temp.path()).unwrap();
        let valid = r#"{"id":"ok","command":"library.list"}"#;
        let mut input = format!("  \r\n{}{}\npassword=do-not-echo\n", "x".repeat(260), valid);
        for id in [
            Value::Null,
            json!(true),
            json!(1.5),
            json!("  "),
            json!("x".repeat(129)),
            json!({"password":"do-not-echo"}),
        ] {
            input.push_str(&format!("{}\n", json!({"id":id,"command":"library.list"})));
        }
        input.push_str(&format!(
            "{{\"command\":\"library.list\"}}\n\u{feff}{valid}\r\n{valid}"
        ));
        let mut output = Vec::new();
        serve(&service, input.as_bytes(), &mut output, 256).unwrap();
        let text = String::from_utf8(output).unwrap();
        assert!(!text.contains("do-not-echo"));
        let replies: Vec<Value> = text
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(replies.len(), 11);
        assert_eq!(replies[0]["error"]["code"], "E_LIMIT");
        assert_eq!(replies[1]["error"]["code"], "E_INVALID_JSON");
        for rejected in &replies[2..9] {
            assert!(rejected["id"].is_null());
            assert_eq!(rejected["error"]["code"], "E_INVALID_PARAMS");
        }
        assert_eq!(replies[9], json!({"id":"ok","result":[]}));
        assert_eq!(replies[10], replies[9]);
    }
}
