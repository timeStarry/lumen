//! Never let the installer take over in the middle of a file operation.
//! This is local to the desktop service. A separate CLI keeps its own lifetime.
use super::{CommandError, QuiesceReport, Service};
use anyhow::{ensure, Result};
use serde::Serialize;
use std::{
    sync::{Mutex, MutexGuard},
    time::{Duration, Instant},
};
use uuid::Uuid;

#[derive(Default)]
struct State {
    running: usize,
    reservation: Option<(String, Instant)>,
}

#[derive(Default)]
pub(super) struct UpdateGate(Mutex<State>);

pub(super) struct Operation<'a>(&'a UpdateGate);
impl Drop for Operation<'_> {
    fn drop(&mut self) {
        self.0.state().running -= 1;
    }
}

impl UpdateGate {
    fn state(&self) -> MutexGuard<'_, State> {
        let mut state = self.0.lock().unwrap_or_else(|error| error.into_inner());
        // A lost IPC reply or WebView reload must not leave the app read-only.
        if state
            .reservation
            .as_ref()
            .is_some_and(|(_, until)| Instant::now() >= *until)
        {
            state.reservation = None;
        }
        state
    }

    pub(super) fn enter(&self) -> Result<Operation<'_>> {
        let mut state = self.state();
        ensure!(
            state.reservation.is_none(),
            "E_IN_USE: 正在准备更新，请稍后重试。"
        );
        state.running += 1;
        Ok(Operation(self))
    }

    fn reserve(&self) -> Result<String> {
        let mut state = self.state();
        ensure!(
            state.running == 0 && state.reservation.is_none(),
            "E_IN_USE: 仍有操作正在进行，请等待完成后再安装更新。"
        );
        let ticket = Uuid::new_v4().to_string();
        state.reservation = Some((ticket.clone(), Instant::now() + Duration::from_secs(120)));
        Ok(ticket)
    }

    fn release(&self, ticket: &str) -> bool {
        let mut state = self.state();
        if state
            .reservation
            .as_ref()
            .is_some_and(|(id, _)| id == ticket)
        {
            state.reservation = None;
            true
        } else {
            false
        }
    }

    fn held(&self, ticket: &str) -> bool {
        self.state()
            .reservation
            .as_ref()
            .is_some_and(|(id, _)| id == ticket)
    }
}

#[derive(Debug, Serialize)]
pub struct UpdatePreparation {
    #[serde(flatten)]
    pub report: QuiesceReport,
    pub ticket: Option<String>,
}

impl Service {
    /// Admit at most one installer between the last catalog command and launch.
    /// Jobs that have already returned from their IPC call are checked separately.
    pub fn prepare_update(&self, timeout: Duration) -> Result<UpdatePreparation, CommandError> {
        let ticket = self.update_gate.reserve()?;
        let prepared = (|| -> Result<_, CommandError> {
            if self.cache.migration_in_progress()? {
                return Err(CommandError {
                    code: "E_IN_USE",
                    message: "正在迁移缓存，请等待迁移完成后再安装更新。".into(),
                });
            }
            let report = self.quiesce(timeout)?;
            if !self.update_gate.held(&ticket) {
                return Err(CommandError {
                    code: "E_CONFLICT",
                    message: "更新准备已过期，请重试。".into(),
                });
            }
            Ok(UpdatePreparation {
                ticket: (!report.timed_out).then(|| ticket.clone()),
                report,
            })
        })();
        if !matches!(&prepared, Ok(result) if result.ticket.is_some()) {
            self.resume_after_update(&ticket);
        }
        prepared
    }

    /// Only the caller that prepared the current installation can release it.
    pub fn resume_after_update(&self, ticket: &str) -> bool {
        self.update_gate.release(ticket)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_operation_must_finish_first_and_late_release_cannot_unlock_a_new_install() {
        let data = tempfile::tempdir().unwrap();
        let service = Service::open(data.path()).unwrap();
        let operation = service.update_gate.enter().unwrap();
        let busy = service.prepare_update(Duration::ZERO).unwrap_err();
        assert_eq!(busy.code, "E_IN_USE");
        drop(operation);
        let first = service
            .prepare_update(Duration::ZERO)
            .unwrap()
            .ticket
            .unwrap();
        assert!(service.resume_after_update(&first));
        let second = service
            .prepare_update(Duration::ZERO)
            .unwrap()
            .ticket
            .unwrap();
        assert!(!service.resume_after_update(&first));
        for cmd in [
            "import.execute",
            "asset.trash",
            "library.scan",
            "asset.export",
        ] {
            assert_eq!(
                service.execute(cmd, json!({})).unwrap_err().code,
                "E_IN_USE"
            );
        }
        assert!(service.resume_after_update(&second));
        assert!(service.execute("library.list", json!({})).is_ok());
    }

    #[test]
    fn abandoned_update_releases_the_service() {
        let gate = UpdateGate::default();
        let key = gate.reserve().unwrap();
        gate.state().reservation = Some((key.clone(), Instant::now()));
        assert!(gate.enter().is_ok());
        assert!(!gate.release(&key));
    }
}
