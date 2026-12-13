//! Reconcile native notifications with the *completed* local import receipt.
//! Never mute another library, previous changes or edits to the same images.
use notify::{
    event::{ModifyKind, RenameMode},
    EventKind,
};
use serde_json::Value;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::time::Instant;

pub(super) type Notice = (String, Change);
pub(super) enum Change {
    Start,
    Published(Option<Vec<PathBuf>>),
    Added(PathBuf),
    DirectoryUpdated(PathBuf),
    Other,
}

impl Change {
    pub(super) fn classify(event: &EventKind, path: &Path) -> Self {
        match event {
            EventKind::Create(_) | EventKind::Modify(ModifyKind::Name(RenameMode::To)) => {
                Self::Added(dunce::simplified(path).to_owned())
            }
            // Windows can report directory metadata writes alongside file additions.
            EventKind::Modify(ModifyKind::Any | ModifyKind::Metadata(_))
                if path.extension().is_none() =>
            {
                Self::DirectoryUpdated(dunce::simplified(path).to_owned())
            }
            _ => Self::Other,
        }
    }
}

/// Sending a fence from the command thread keeps ordering with the callback
/// without holding an IPC or watcher lock across a file transfer.
pub struct ImportWatch {
    id: String,
    sender: Sender<Notice>,
    files: Option<Vec<PathBuf>>,
}

impl ImportWatch {
    pub(super) fn begin(sender: Sender<Notice>, id: &str) -> Option<Self> {
        sender.send((id.to_owned(), Change::Start)).ok()?;
        Some(Self {
            id: id.to_owned(),
            sender,
            files: None,
        })
    }

    pub fn complete(&mut self, result: &Value) {
        if result["library_id"].as_str() != Some(self.id.as_str())
            || !result["indexing_error"].is_null()
            || !result["indexing"]["errors"]
                .as_array()
                .is_some_and(Vec::is_empty)
        {
            return;
        }
        if let Some(items) = result["items"].as_array() {
            self.files = Some(
                items
                    .iter()
                    .filter(|item| item["status"] == "copied")
                    .filter_map(|item| item["destination"].as_str())
                    .map(|path| dunce::simplified(Path::new(path)).to_owned())
                    .collect(),
            );
        }
    }
}

impl Drop for ImportWatch {
    fn drop(&mut self) {
        // Errors, cancellation without receipts and unwinding keep any changes.
        let _ = self
            .sender
            .send((self.id.clone(), Change::Published(self.files.take())));
    }
}

#[derive(Default)]
pub(super) struct Changes {
    active: usize,
    dirty: bool,
    additions: HashSet<PathBuf>,
    folders: HashSet<PathBuf>,
    last: Option<Instant>,
}

impl Changes {
    pub(super) fn due(&self) -> Option<Instant> {
        self.last
            .filter(|_| self.active == 0)
            .map(|last| last + super::SETTLE)
    }

    /// Return true while there is something to watch or reconcile.
    pub(super) fn observe(&mut self, change: Change) -> bool {
        self.last = Some(Instant::now());
        match change {
            Change::Start => {
                // A concurrent, rejected attempt must not acknowledge another
                // import's work. Fall back to one scan if they overlap.
                self.dirty |= self.active > 0;
                self.active += 1;
            }
            Change::Published(files) => {
                self.active = self.active.saturating_sub(1);
                if !self.dirty {
                    for path in files.into_iter().flatten() {
                        self.additions.remove(&path);
                        for parent in path.ancestors().skip(1) {
                            self.additions.remove(parent);
                            self.folders.remove(parent);
                        }
                        if self.additions.is_empty() && self.folders.is_empty() {
                            break;
                        }
                    }
                    self.dirty = !self.additions.is_empty() || !self.folders.is_empty();
                }
            }
            // Bound retained paths even under a storm of unrelated additions.
            _ if self.active == 0
                || self.dirty
                || self.additions.len() + self.folders.len() >= 100_000 =>
            {
                self.dirty = true;
            }
            Change::Added(path) => {
                self.additions.insert(path);
            }
            Change::DirectoryUpdated(path) => {
                self.folders.insert(path);
            }
            Change::Other => self.dirty = true,
        }
        if self.dirty {
            self.additions.clear();
            self.folders.clear();
        }
        self.active > 0 || self.dirty
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify::event::{CreateKind, DataChange, RemoveKind};
    use serde_json::json;
    use std::sync::mpsc::channel;

    #[test]
    fn only_new_outputs_and_their_directories_are_covered() {
        let mut events = Changes::default();
        assert!(events.observe(Change::Start));
        for path in ["a", "a/2026", "a/2026/new.nef", "a/2026/new.jpg"] {
            events.observe(Change::classify(
                &EventKind::Create(CreateKind::Any),
                Path::new(path),
            ));
        }
        events.observe(Change::DirectoryUpdated("a/2026".into()));
        assert!(events.due().is_none());
        assert!(!events.observe(Change::Published(Some(vec![
            "a/2026/new.nef".into(),
            "a/2026/new.jpg".into()
        ]))));
    }

    #[test]
    fn earlier_changes_failure_external_files_and_modifications_still_scan() {
        for other in [
            Change::Added("a/not-in-receipt.jpg".into()),
            Change::classify(
                &EventKind::Modify(ModifyKind::Data(DataChange::Any)),
                Path::new("a/in.jpg"),
            ),
            Change::classify(&EventKind::Remove(RemoveKind::File), Path::new("a/in.jpg")),
            Change::DirectoryUpdated("b".into()),
        ] {
            let mut events = Changes::default();
            events.observe(Change::Start);
            events.observe(other);
            assert!(events.observe(Change::Published(Some(vec!["a/in.jpg".into()]))));
            assert!(events.due().is_some());
        }
        let mut events = Changes::default();
        events.observe(Change::Added("a/in.jpg".into()));
        events.observe(Change::Start);
        assert!(events.observe(Change::Published(Some(vec!["a/in.jpg".into()]))));
        let mut events = Changes::default();
        events.observe(Change::Start);
        events.observe(Change::Added("a/in.jpg".into()));
        assert!(events.observe(Change::Published(None)));
    }

    #[test]
    fn paired_fences_require_matching_index_success_and_actual_publication() {
        for (id, status, errors, needs_scan) in [
            ("a", "copied", json!([]), false),
            ("a", "duplicate", json!([]), true),
            ("a", "copied", json!([{"message":"changed"}]), true),
            ("b", "copied", json!([]), true),
        ] {
            let (tx, rx) = channel();
            let mut watch = ImportWatch::begin(tx.clone(), "a").unwrap();
            tx.send(("a".into(), Change::Added("new.jpg".into())))
                .unwrap();
            watch.complete(&json!({"library_id":id, "items":[{"destination":"new.jpg","status":status}], "indexing":{"errors":errors}}));
            drop(watch);
            drop(tx);
            let mut events = Changes::default();
            assert_eq!(
                rx.into_iter().map(|(_, e)| events.observe(e)).last(),
                Some(needs_scan)
            );
        }
    }
}
