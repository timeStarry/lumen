//! Use an exact recycle item on an STA. Never look up deleted photos by name.
use super::*;
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    os::windows::{ffi::OsStringExt, fs::OpenOptionsExt, io::AsRawHandle},
};
use windows::core::{ComObject, HSTRING, PCWSTR};
use windows::Win32::{
    Foundation::{HANDLE, RPC_E_CHANGED_MODE},
    Storage::FileSystem::{
        GetDriveTypeW, GetFileInformationByHandle, GetVolumeInformationW, GetVolumePathNameW,
        BY_HANDLE_FILE_INFORMATION, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
    },
    System::{
        Com::{
            CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
            COINIT_APARTMENTTHREADED,
        },
        WindowsProgramming::{DRIVE_FIXED, DRIVE_NO_ROOT_DIR, DRIVE_REMOVABLE},
    },
    UI::Shell::{
        FOLDERID_RecycleBinFolder, FileOperation, IFileOperation, IFileOperationProgressSink,
        IShellItem, SHCreateItemFromParsingName, SHGetKnownFolderItem, FOFX_EARLYFAILURE,
        FOFX_RECYCLEONDELETE, FOF_NO_UI, FOF_RENAMEONCOLLISION, KF_FLAG_DEFAULT, SICHINT_CANONICAL,
        SIGDN, SIGDN_DESKTOPABSOLUTEPARSING, SIGDN_FILESYSPATH,
    },
};

#[path = "windows/guard.rs"]
mod guard;
#[path = "windows/sink.rs"]
mod sink;
#[cfg(test)]
#[path = "windows/tests.rs"]
mod tests;

fn file_info(file: &File) -> Result<BY_HANDLE_FILE_INFORMATION> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: file owns the live handle and the output is writable.
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info)? };
    Ok(info)
}

fn key_for_handle(file: &File, info: &BY_HANDLE_FILE_INFORMATION) -> Result<String> {
    let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    ensure!(index != 0, "E_TRASH: 当前磁盘无法提供可靠的文件标识。");
    super::metadata_key(
        &file.metadata()?,
        u64::from(info.dwVolumeSerialNumber),
        index,
    )
}

pub(super) fn identity(path: &Path) -> Result<String> {
    let file = File::options()
        .access_mode(FILE_READ_ATTRIBUTES.0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(path)?;
    key_for_handle(&file, &file_info(&file)?)
}

fn require_fixed_volume(path: &Path) -> Result<()> {
    super::require_local(path)?;
    let name = HSTRING::from(path.as_os_str());
    let mut volume = vec![0u16; 32768];
    // SAFETY: the path and output slice are live, and the API returns a
    // null-terminated volume root on success.
    unsafe {
        GetVolumePathNameW(&name, &mut volume)?;
        let drive_type = GetDriveTypeW(PCWSTR(volume.as_ptr()));
        ensure!(
            drive_type == DRIVE_FIXED,
            if drive_type == DRIVE_REMOVABLE {
                "E_REMOVABLE_TRASH: 此文件位于移动磁盘（无系统回收站），原片未移动。"
            } else {
                "E_REMOVABLE_TRASH: 当前磁盘不支持系统回收站，原片未移动。"
            }
        );
    }
    Ok(())
}

fn drive_letter_and_relative(path: &Path) -> Option<(u8, PathBuf)> {
    let raw = path.to_string_lossy();
    let trimmed = raw
        .strip_prefix(r"\\?\")
        .or_else(|| raw.strip_prefix("//?/"))
        .unwrap_or(&raw);
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        let drive = bytes[0].to_ascii_uppercase();
        let rest = trimmed[2..].trim_start_matches(['\\', '/']);
        return Some((drive, PathBuf::from(rest)));
    }
    None
}

fn volume_label_for_drive(drive: u8) -> Option<String> {
    let root = [drive as u16, b':' as u16, b'\\' as u16, 0];
    let mut name = [0u16; 261];
    // SAFETY: root is NUL-terminated and name is a writable UTF-16 buffer.
    let ok = unsafe {
        GetVolumeInformationW(
            PCWSTR(root.as_ptr()),
            Some(&mut name),
            None,
            None,
            None,
            None,
        )
        .is_ok()
    };
    if !ok {
        return None;
    }
    let len = name.iter().position(|&c| c == 0).unwrap_or(name.len());
    let label = String::from_utf16_lossy(&name[..len]).trim().to_owned();
    (!label.is_empty()).then_some(label)
}

fn format_drive_label(drive: u8, label: Option<String>) -> String {
    let letter = drive as char;
    match label {
        Some(name) if !name.is_empty() => format!("{name} ({letter}:)"),
        _ => format!("{letter}:"),
    }
}

pub(super) fn detect_removable_mount_windows(
    root: &Path,
    online: bool,
) -> (bool, Option<String>, Option<String>) {
    if crate::is_network_path(&root.to_string_lossy()) {
        return (false, None, None);
    }
    let Some((drive, relative)) = drive_letter_and_relative(root) else {
        return (false, None, None);
    };
    let drive_root = [drive as u16, b':' as u16, b'\\' as u16, 0];
    // SAFETY: drive_root is a valid NUL-terminated drive root path.
    let drive_type = unsafe { GetDriveTypeW(PCWSTR(drive_root.as_ptr())) };
    if drive_type == DRIVE_REMOVABLE {
        let label = format_drive_label(drive, volume_label_for_drive(drive));
        return (true, Some(label), None);
    }
    if !online && drive_type == DRIVE_NO_ROOT_DIR {
        let relocatable = if !relative.as_os_str().is_empty() {
            (b'A'..=b'Z').find_map(|candidate_drive| {
                if candidate_drive == drive {
                    return None;
                }
                let cand_root = [candidate_drive as u16, b':' as u16, b'\\' as u16, 0];
                // SAFETY: cand_root is a valid NUL-terminated drive root path.
                let kind = unsafe { GetDriveTypeW(PCWSTR(cand_root.as_ptr())) };
                if kind != DRIVE_REMOVABLE {
                    return None;
                }
                let cand_path =
                    PathBuf::from(format!("{}:\\", candidate_drive as char)).join(&relative);
                cand_path
                    .is_dir()
                    .then(|| cand_path.to_string_lossy().into_owned())
            })
        } else {
            None
        };
        if relocatable.is_some() {
            return (true, Some(format!("{}:", drive as char)), relocatable);
        }
    }
    (false, None, None)
}

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: exactly one successful CoInitializeEx on this thread.
        unsafe { CoUninitialize() }
    }
}

fn with_shell<T: Send>(action: impl FnOnce() -> Result<T> + Send) -> Result<T> {
    // SAFETY: no reserved pointer, and both S_OK and S_FALSE are balanced.
    let result = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    if result == RPC_E_CHANGED_MODE {
        // A Tauri worker may already be initialized as an MTA. Shell
        // interfaces stay entirely on the fresh STA, never across threads.
        return std::thread::scope(|scope| {
            std::thread::Builder::new()
                .name("lumen-recycle".into())
                .spawn_scoped(scope, move || with_shell(action))?
                .join()
                .map_err(|_| anyhow::anyhow!("E_TRASH: 回收站线程异常退出。"))?
        });
    }
    result.ok()?;
    let _apartment = Apartment;
    action()
}

fn shell_item(path: &OsStr) -> Result<IShellItem> {
    let name = HSTRING::from(path);
    // SAFETY: COM is initialized and name remains live during parsing.
    Ok(unsafe { SHCreateItemFromParsingName(&name, None)? })
}

fn display_name(shell: &IShellItem, kind: SIGDN) -> Result<PathBuf> {
    // SAFETY: copy the Shell's null-terminated string before releasing it.
    let path = unsafe {
        let pointer = shell.GetDisplayName(kind)?;
        let path = OsString::from_wide(pointer.as_wide());
        CoTaskMemFree(Some(pointer.as_ptr().cast()));
        path
    };
    Ok(path.into())
}

fn recycle_location(path: &Path) -> bool {
    use std::path::{Component, Prefix};
    let mut parts = path.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return false;
    };
    if !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
        || !matches!(parts.next(), Some(Component::RootDir))
    {
        return false;
    }
    let (
        Some(Component::Normal(bin)),
        Some(Component::Normal(sid)),
        Some(Component::Normal(file)),
        None,
    ) = (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    let sid = sid.to_string_lossy();
    let file = file.to_string_lossy();
    bin.eq_ignore_ascii_case("$Recycle.Bin")
        && sid.starts_with("S-1-")
        && sid[2..].bytes().all(|c| c.is_ascii_digit() || c == b'-')
        && file.starts_with("$R")
        && !file.contains(':')
}

fn verified_item(name: &Path, key: &str) -> Result<IShellItem> {
    ensure!(recycle_location(name), "E_TRASH: 无法核实回收项的位置。");
    require_fixed_volume(name)?;
    // PostDeleteItem supplies a physical path. Resolve that *one* entry under
    // the virtual Recycle Bin for MoveItem. The OS owns its internal metadata.
    // Never enumerate the user's other deleted files or parse arbitrary URLs.
    unsafe {
        // SAFETY: this STA owns the Shell interfaces and their input strings.
        let bin: IShellItem =
            SHGetKnownFolderItem(&FOLDERID_RecycleBinFolder, KF_FLAG_DEFAULT, None)?;
        let mut id = display_name(&bin, SIGDN_DESKTOPABSOLUTEPARSING)?.into_os_string();
        id.push("\\");
        id.push(name);
        let source = shell_item(&id)?;
        ensure!(
            source
                .GetParent()?
                .Compare(&bin, SICHINT_CANONICAL.0 as u32)?
                == 0,
            "E_TRASH: 无法确认系统回收站中的文件。"
        );
        let physical = display_name(&source, SIGDN_FILESYSPATH)?;
        ensure!(
            physical == name && file_key(&physical)? == key,
            "E_TRASH: 系统回收项与原片身份不符。"
        );
        Ok(source)
    }
}

pub(super) fn recycle(original: &Path, key: &str) -> Result<PathBuf> {
    require_fixed_volume(original)?;
    let recovery = guard::recovery_path(original)?;
    guard::protect(original, key, &recovery, || {
        with_shell(|| {
            let source = shell_item(dunce::simplified(original).as_os_str())?;
            let sink = ComObject::new(sink::DeleteSink::new(original, &recovery, key));
            let callback: IFileOperationProgressSink = sink.to_interface();
            // SAFETY: all COM objects live on this STA through PerformOperations.
            unsafe {
                let op: IFileOperation =
                    CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)?;
                op.SetOperationFlags(FOF_NO_UI | FOFX_EARLYFAILURE | FOFX_RECYCLEONDELETE)?;
                op.DeleteItem(&source, &callback)?;
                let result = op.PerformOperations();
                let receipt = sink.receipt()?;
                result?;
                ensure!(
                    !op.GetAnyOperationsAborted()?.as_bool(),
                    "E_TRASH: 系统取消了回收操作。"
                );
                verified_item(&receipt, key)?;
                Ok(receipt)
            }
        })
    })
}

pub(super) fn restore(original: &Path, receipt: &Receipt) -> Result<()> {
    let token = receipt
        .landed
        .as_deref()
        .context("E_TRASH: 请在系统回收站手动核实并还原原片。")?;
    with_shell(|| {
        let source = verified_item(token, &receipt.key)?;
        let parent = original.parent().context("E_PATH: Missing parent folder")?;
        // The receipt identifies the recycled file, not the volume currently
        // assigned to its old drive letter. Recheck before resolving the target.
        require_fixed_volume(parent)?;
        let target = shell_item(dunce::simplified(parent).as_os_str())?;
        let name = HSTRING::from(original.file_name().context("E_PATH: Missing file name")?);
        // SAFETY: all COM interfaces remain on this initialized STA.
        unsafe {
            let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)?;
            // Even if a competing writer wins after our existence check, never
            // overwrite it. The shared postcondition checks the actual file ID.
            op.SetOperationFlags(FOF_NO_UI | FOFX_EARLYFAILURE | FOF_RENAMEONCOLLISION)?;
            op.MoveItem(&source, &target, &name, None)?;
            op.PerformOperations()?;
            ensure!(
                !op.GetAnyOperationsAborted()?.as_bool(),
                "E_TRASH: The system did not finish restoring the photo"
            );
        }
        Ok(())
    })
}
