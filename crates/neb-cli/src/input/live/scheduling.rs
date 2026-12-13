use super::*;
use std::sync::mpsc;

struct Lines {
    pending: Vec<u8>,
    sent: mpsc::Sender<Value>,
}

impl Write for Lines {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.pending.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        let line = serde_json::from_slice(&self.pending)?;
        self.pending.clear();
        self.sent.send(line).unwrap();
        Ok(())
    }
}

#[test]
fn blocked_history_does_not_starve_controls_or_create_a_read_queue() {
    let root = tempfile::tempdir().unwrap();
    let service = Service::open(root.path()).unwrap();
    let (release, wait) = mpsc::channel();
    let wait = Mutex::new(wait);
    let (sent, replies) = mpsc::channel();
    let output = Lines {
        pending: vec![],
        sent,
    };
    let input = br#"{"id":"history","command":"import.history"}
{"id":"history","command":"import.status"}
{"id":2,"command":"import.history"}
{"id":"cancel","command":"import.plan.cancel","params":{"scan_id":"blocked"}}
{"id":"next","command":"library.list"}
"#;
    let timeout = Duration::from_secs(10);
    let next = || replies.recv_timeout(timeout).unwrap();
    thread::scope(|scope| {
        let session = scope.spawn(|| {
            serve_with_jobs(&service, input.as_slice(), output, 512, &|job| {
                assert_eq!(job["command"], "import.history");
                wait.lock().unwrap().recv_timeout(timeout).unwrap();
                respond(&service, Ok(job))
            })
        });
        let duplicate = next();
        assert!(duplicate["id"].is_null());
        assert_eq!(duplicate["error"]["code"], "E_IN_USE");
        let busy = next();
        assert_eq!(busy["id"], 2);
        assert_eq!(busy["error"]["code"], "E_IN_USE");
        let stopped = next();
        assert_eq!(stopped["id"], "cancel");
        assert_eq!(stopped["result"]["status"], "cancelled");
        release.send(()).unwrap();
        assert_eq!(next(), json!({"id":"history","result":[]}));
        assert_eq!(next(), json!({"id":"next","result":[]}));
        session.join().unwrap().unwrap();
    });
}
