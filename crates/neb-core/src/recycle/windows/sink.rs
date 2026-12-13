//! PreDeleteItem can veto the operation, but its recycle flag is conditional.
//! Only PostDeleteItem can supply a receipt for the actual OS operation.
use super::{display_name, file_key};
use std::{
    path::{Path, PathBuf},
    sync::Mutex,
};
use windows::core::{implement, Ref, Result as ComResult, HRESULT, PCWSTR};
use windows::Win32::{
    Foundation::E_ABORT,
    UI::Shell::{
        IFileOperationProgressSink, IFileOperationProgressSink_Impl, IShellItem,
        SIGDN_DESKTOPABSOLUTEPARSING, SIGDN_FILESYSPATH, TSF_DELETE_RECYCLE_IF_POSSIBLE,
    },
};

enum State {
    Pending,
    Approved,
    Recycled(PathBuf),
    Rejected(&'static str),
}

#[implement(IFileOperationProgressSink)]
pub(super) struct DeleteSink {
    original: PathBuf,
    recovery: PathBuf,
    key: String,
    state: Mutex<State>,
}

impl DeleteSink {
    pub(super) fn new(original: &Path, recovery: &Path, key: &str) -> Self {
        Self {
            original: original.to_owned(),
            recovery: recovery.to_owned(),
            key: key.to_owned(),
            state: Mutex::new(State::Pending),
        }
    }

    fn reject(&self, reason: &'static str) -> ComResult<()> {
        if let Ok(mut state) = self.state.lock() {
            if !matches!(*state, State::Rejected(_)) {
                *state = State::Rejected(reason);
            }
        }
        Err(E_ABORT.into())
    }

    pub(super) fn receipt(&self) -> anyhow::Result<PathBuf> {
        match self.state.lock().as_deref() {
            Ok(State::Recycled(path)) => Ok(path.clone()),
            Ok(State::Rejected(message)) => anyhow::bail!("E_TRASH: {message}"),
            _ => anyhow::bail!("E_TRASH: 系统未提供可核实的回收记录。"),
        }
    }
}

#[allow(non_snake_case)]
impl IFileOperationProgressSink_Impl for DeleteSink_Impl {
    fn PreDeleteItem(&self, flags: u32, item: Ref<'_, IShellItem>) -> ComResult<()> {
        if flags & TSF_DELETE_RECYCLE_IF_POSSIBLE.0 as u32 == 0 {
            return self.reject("系统未提供回收选项，已取消移除。");
        }
        let path = item
            .as_ref()
            .and_then(|item| display_name(item, SIGDN_FILESYSPATH).ok());
        let Some(path) = path else {
            return self.reject("无法确认回收目标。");
        };
        if !dunce::canonicalize(&path)
            .is_ok_and(|p| dunce::canonicalize(&self.original).is_ok_and(|original| p == original))
            || !file_key(&path).is_ok_and(|key| key == self.key)
            || !file_key(&self.recovery).is_ok_and(|key| key == self.key)
        {
            return self.reject("原片或保护链接已变化，已取消移除。");
        }
        let mut state = self.state.lock().map_err(|_| E_ABORT)?;
        if !matches!(*state, State::Pending) {
            *state = State::Rejected("系统请求了多次移除，已取消。");
            return Err(E_ABORT.into());
        }
        *state = State::Approved;
        Ok(())
    }

    fn PostDeleteItem(
        &self,
        _: u32,
        _: Ref<'_, IShellItem>,
        result: HRESULT,
        recycled: Ref<'_, IShellItem>,
    ) -> ComResult<()> {
        if result.is_err() {
            return self.reject("系统未能将原片移入回收站。");
        }
        let token = recycled
            .as_ref()
            .and_then(|item| display_name(item, SIGDN_DESKTOPABSOLUTEPARSING).ok());
        let Some(token) = token.filter(|p| p.to_str().is_some_and(|s| !s.is_empty())) else {
            return self.reject("系统未返回有效回收项。");
        };
        let mut state = self.state.lock().map_err(|_| E_ABORT)?;
        if !matches!(*state, State::Approved) {
            *state = State::Rejected("回收操作未经核实。");
            return Err(E_ABORT.into());
        }
        *state = State::Recycled(token);
        Ok(())
    }

    // A sink belongs to exactly one DeleteItem. No rename, move, copy or
    // creation is authorized by this operation.
    fn PreRenameItem(&self, _: u32, _: Ref<'_, IShellItem>, _: &PCWSTR) -> ComResult<()> {
        Err(E_ABORT.into())
    }
    fn PostRenameItem(
        &self,
        _: u32,
        _: Ref<'_, IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<'_, IShellItem>,
    ) -> ComResult<()> {
        Ok(())
    }
    fn PreMoveItem(
        &self,
        _: u32,
        _: Ref<'_, IShellItem>,
        _: Ref<'_, IShellItem>,
        _: &PCWSTR,
    ) -> ComResult<()> {
        Err(E_ABORT.into())
    }
    fn PostMoveItem(
        &self,
        _: u32,
        _: Ref<'_, IShellItem>,
        _: Ref<'_, IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<'_, IShellItem>,
    ) -> ComResult<()> {
        Ok(())
    }
    fn PreCopyItem(
        &self,
        _: u32,
        _: Ref<'_, IShellItem>,
        _: Ref<'_, IShellItem>,
        _: &PCWSTR,
    ) -> ComResult<()> {
        Err(E_ABORT.into())
    }
    fn PostCopyItem(
        &self,
        _: u32,
        _: Ref<'_, IShellItem>,
        _: Ref<'_, IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<'_, IShellItem>,
    ) -> ComResult<()> {
        Ok(())
    }
    fn PreNewItem(&self, _: u32, _: Ref<'_, IShellItem>, _: &PCWSTR) -> ComResult<()> {
        Err(E_ABORT.into())
    }
    fn PostNewItem(
        &self,
        _: u32,
        _: Ref<'_, IShellItem>,
        _: &PCWSTR,
        _: &PCWSTR,
        _: u32,
        _: HRESULT,
        _: Ref<'_, IShellItem>,
    ) -> ComResult<()> {
        Ok(())
    }
    fn StartOperations(&self) -> ComResult<()> {
        Ok(())
    }
    fn FinishOperations(&self, _: HRESULT) -> ComResult<()> {
        Ok(())
    }
    fn UpdateProgress(&self, _: u32, _: u32) -> ComResult<()> {
        Ok(())
    }
    fn ResetTimer(&self) -> ComResult<()> {
        Ok(())
    }
    fn PauseTimer(&self) -> ComResult<()> {
        Ok(())
    }
    fn ResumeTimer(&self) -> ComResult<()> {
        Ok(())
    }
}
