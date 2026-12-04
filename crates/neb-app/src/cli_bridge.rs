//! Bundled `lumen-cli` discovery, safe user-level PATH registration, self-probe,
//! and embedded Agent `SKILL.md` export for desktop Lumen.

use neb_service::{CommandError, Service};
use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Instant;
use tauri::State;

const EMBEDDED_SKILL_MD: &str = include_str!("../../../docs/AI-EDITING-SKILL.md");

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, Serialize)]
pub struct CliStatus {
    pub bundled: bool,
    pub binary_path: Option<String>,
    pub bin_dir: Option<String>,
    pub on_path: bool,
    pub version: Option<String>,
    pub command_name: &'static str,
    pub data_dir: String,
    pub skill_markdown: String,
    pub agent_prompt: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct CliProbeResult {
    pub ok: bool,
    pub binary_path: String,
    pub latency_ms: u64,
    pub version: Option<String>,
    pub summary: String,
}

fn cli_binary_name() -> &'static str {
    if cfg!(target_os = "windows") {
        "lumen-cli.exe"
    } else {
        "lumen-cli"
    }
}

fn clean_display_path(path: &Path) -> String {
    let raw = dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    raw.to_string_lossy().into_owned()
}

fn find_bundled_cli() -> Option<(PathBuf, PathBuf)> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?.to_path_buf();
    let candidate = dir.join(cli_binary_name());
    if candidate.is_file() {
        return Some((candidate, dir));
    }
    None
}

fn build_agent_prompt(binary_path: Option<&str>, on_path: bool) -> String {
    let cmd = if on_path {
        "lumen-cli".to_owned()
    } else if let Some(path) = binary_path {
        format!("\"{path}\"")
    } else {
        "lumen-cli".to_owned()
    };
    format!(
        "请使用 Lumen 内置的无损修图 CLI（`{cmd}`）协助我管理、选片或无损调色。\n\
         开始前请先运行 `{cmd} skill` 读取完整命令规范与低体积 AI 视觉代理（`ai-triage` / `ai-edit` / `ai-detail` / `contact-sheet`）用法；\n\
         严格遵守原片只读原则，批量修改前先抽样 `--compare-before` 视觉自检，并通过 `edit.batch_apply` 或 `edit.batch_auto` 保留可原子回滚的 `batch_id`。"
    )
}

pub(crate) fn normalize_path_segment(segment: &str, case_insensitive: bool) -> String {
    let trimmed = segment.trim().trim_matches('"');
    let without_verbatim = trimmed.strip_prefix(r"\\?\").unwrap_or(trimmed);
    let stripped = without_verbatim.trim_end_matches(['\\', '/']);
    if case_insensitive {
        stripped.to_ascii_lowercase()
    } else {
        stripped.to_owned()
    }
}

pub(crate) fn path_contains_dir(
    path_env: &str,
    dir: &str,
    sep: char,
    case_insensitive: bool,
) -> bool {
    let target = normalize_path_segment(dir, case_insensitive);
    if target.is_empty() {
        return false;
    }
    path_env
        .split(sep)
        .any(|seg| normalize_path_segment(seg, case_insensitive) == target)
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn add_dir_to_path_str(
    path_env: &str,
    dir: &str,
    sep: char,
    case_insensitive: bool,
) -> (String, bool) {
    let clean_dir = dir.trim().trim_matches('"').trim_end_matches(['\\', '/']);
    if clean_dir.is_empty() || path_contains_dir(path_env, clean_dir, sep, case_insensitive) {
        return (path_env.to_owned(), false);
    }
    let mut parts: Vec<&str> = path_env
        .split(sep)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    parts.push(clean_dir);
    (parts.join(&sep.to_string()), true)
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn remove_dir_from_path_str(
    path_env: &str,
    dir: &str,
    sep: char,
    case_insensitive: bool,
) -> (String, bool) {
    let target = normalize_path_segment(dir, case_insensitive);
    if target.is_empty() {
        return (path_env.to_owned(), false);
    }
    let mut kept = Vec::new();
    let mut removed = false;
    for seg in path_env.split(sep).map(str::trim).filter(|s| !s.is_empty()) {
        if normalize_path_segment(seg, case_insensitive) == target {
            removed = true;
        } else {
            kept.push(seg);
        }
    }
    (kept.join(&sep.to_string()), removed)
}

#[cfg(target_os = "windows")]
fn run_hidden_powershell(script: &str, extra_env: Option<(&str, &str)>) -> Result<String, String> {
    use std::os::windows::process::CommandExt;
    let mut cmd = Command::new("powershell.exe");
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-WindowStyle",
        "Hidden",
        "-Command",
        script,
    ])
    .creation_flags(CREATE_NO_WINDOW);
    if let Some((k, v)) = extra_env {
        cmd.env(k, v);
    }
    let output = cmd
        .output()
        .map_err(|e| format!("无法启动 PowerShell：{e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(if stderr.is_empty() {
            format!("PowerShell 退出码 {:?}", output.status.code())
        } else {
            stderr
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

#[cfg(target_os = "windows")]
fn read_user_path() -> Result<String, String> {
    // Read raw unexpanded HKCU\Environment\Path directly so `%USERPROFILE%` tokens
    // are never flattened and we NEVER fall back to the merged Machine+User process PATH.
    run_hidden_powershell(
        "[Console]::OutputEncoding=[System.Text.Encoding]::UTF8; \
         $k=[Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment',$false); \
         if ($null -eq $k) { '' } else { \
           $v=$k.GetValue('Path','',[Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames); \
           $k.Close(); \
           if ($null -eq $v) { '' } else { [string]$v } \
         }",
        None,
    )
}

#[cfg(target_os = "windows")]
fn write_user_path(next: &str) -> Result<(), String> {
    // Preserve REG_EXPAND_SZ when writing back (handling empty string cleanly since
    // empty env vars evaluate to $null in Windows PowerShell 5.1) and best-effort
    // broadcast WM_SETTINGCHANGE without failing a completed registry write.
    run_hidden_powershell(
        "$k=[Microsoft.Win32.Registry]::CurrentUser.CreateSubKey('Environment'); \
         $v=if ($null -eq $env:LUMEN_NEXT_PATH) { '' } else { [string]$env:LUMEN_NEXT_PATH }; \
         $kind=[Microsoft.Win32.RegistryValueKind]::ExpandString; \
         $k.SetValue('Path',$v,$kind); \
         $k.Close(); \
         try { \
           Add-Type -Namespace Win32 -Name NativeMethods -MemberDefinition '[DllImport(\"user32.dll\",SetLastError=true,CharSet=CharSet.Auto)] public static extern IntPtr SendMessageTimeout(IntPtr hWnd,uint Msg,UIntPtr wParam,string lParam,uint fuFlags,uint uTimeout,out UIntPtr lpdwResult);'; \
           $res=[UIntPtr]::Zero; \
           [void][Win32.NativeMethods]::SendMessageTimeout([IntPtr]0xffff,0x001A,[UIntPtr]::Zero,'Environment',2,1000,[ref]$res) \
         } catch {}",
        Some(("LUMEN_NEXT_PATH", next)),
    )?;
    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn unix_symlink_path() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|h| {
        PathBuf::from(h)
            .join(".local")
            .join("bin")
            .join("lumen-cli")
    })
}

fn check_on_path(bin_dir: &Path) -> bool {
    let dir_str = clean_display_path(bin_dir);
    #[cfg(target_os = "windows")]
    {
        if let Ok(user_path) = read_user_path() {
            if path_contains_dir(&user_path, &dir_str, ';', true) {
                return true;
            }
        }
        let proc_path = std::env::var("PATH").unwrap_or_default();
        path_contains_dir(&proc_path, &dir_str, ';', true)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let proc_path = std::env::var("PATH").unwrap_or_default();
        if path_contains_dir(&proc_path, &dir_str, ':', false) {
            return true;
        }
        if let Some(link) = unix_symlink_path() {
            if link.exists() {
                if let Some(parent) = link.parent().and_then(|p| p.to_str()) {
                    return path_contains_dir(&proc_path, parent, ':', false);
                }
            }
        }
        false
    }
}

fn query_cli_version(binary: &Path) -> Option<String> {
    let mut cmd = Command::new(binary);
    cmd.arg("--version");
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let output = cmd.output().ok()?;
    if !output.status.success() {
        return None;
    }
    let raw = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if raw.is_empty() {
        None
    } else {
        Some(raw)
    }
}

fn build_status(data_dir: &Path) -> CliStatus {
    let found = find_bundled_cli();
    let (bundled, binary_path, bin_dir, on_path, version) = match found {
        Some((bin, dir)) => {
            let bin_str = clean_display_path(&bin);
            let dir_str = clean_display_path(&dir);
            let on_path = check_on_path(&dir);
            let version = query_cli_version(&bin);
            (true, Some(bin_str), Some(dir_str), on_path, version)
        }
        None => (false, None, None, false, None),
    };
    let agent_prompt = build_agent_prompt(binary_path.as_deref(), on_path);
    CliStatus {
        bundled,
        binary_path,
        bin_dir,
        on_path,
        version,
        command_name: "lumen-cli",
        data_dir: clean_display_path(data_dir),
        skill_markdown: EMBEDDED_SKILL_MD.to_owned(),
        agent_prompt,
    }
}

fn err(code: &'static str, message: impl Into<String>) -> CommandError {
    CommandError {
        code,
        message: message.into(),
    }
}

#[tauri::command]
pub async fn cli_status(service: State<'_, Arc<Service>>) -> Result<CliStatus, CommandError> {
    let data_dir = service.data_dir().to_path_buf();
    tauri::async_runtime::spawn_blocking(move || build_status(&data_dir))
        .await
        .map_err(|_| err("E_WORKER", "CLI 状态检测意外中断"))
}

#[tauri::command]
pub async fn cli_install_path(service: State<'_, Arc<Service>>) -> Result<CliStatus, CommandError> {
    let data_dir = service.data_dir().to_path_buf();
    tauri::async_runtime::spawn_blocking(move || -> Result<CliStatus, CommandError> {
        let Some((bin, dir)) = find_bundled_cli() else {
            return Err(err(
                "E_NOT_FOUND",
                "未在 Lumen 安装目录找到随附的 lumen-cli 命令行工具",
            ));
        };
        #[cfg(target_os = "windows")]
        {
            let _ = bin;
            let dir_str = clean_display_path(&dir);
            let current = read_user_path().map_err(|m| {
                err(
                    "E_OPERATION",
                    format!("读取用户 PATH 失败，已中止写入：{m}"),
                )
            })?;
            let (next, changed) = add_dir_to_path_str(&current, &dir_str, ';', true);
            if changed {
                write_user_path(&next).map_err(|m| err("E_OPERATION", m))?;
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = dir;
            let Some(link) = unix_symlink_path() else {
                return Err(err("E_OPERATION", "无法定位用户主目录"));
            };
            if let Some(parent) = link.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| err("E_IO", format!("无法创建目录：{e}")))?;
            }
            if link.exists() || link.symlink_metadata().is_ok() {
                let _ = fs::remove_file(&link);
            }
            std::os::unix::fs::symlink(&bin, &link)
                .map_err(|e| err("E_IO", format!("无法创建软链接：{e}")))?;
        }
        Ok(build_status(&data_dir))
    })
    .await
    .map_err(|_| err("E_WORKER", "注册 PATH 意外中断"))?
}

#[tauri::command]
pub async fn cli_uninstall_path(
    service: State<'_, Arc<Service>>,
) -> Result<CliStatus, CommandError> {
    let data_dir = service.data_dir().to_path_buf();
    tauri::async_runtime::spawn_blocking(move || -> Result<CliStatus, CommandError> {
        let Some((_bin, dir)) = find_bundled_cli() else {
            return Ok(build_status(&data_dir));
        };
        #[cfg(target_os = "windows")]
        {
            let dir_str = clean_display_path(&dir);
            let current = read_user_path().map_err(|m| {
                err(
                    "E_OPERATION",
                    format!("读取用户 PATH 失败，已中止移出：{m}"),
                )
            })?;
            let (next, changed) = remove_dir_from_path_str(&current, &dir_str, ';', true);
            if changed {
                write_user_path(&next).map_err(|m| err("E_OPERATION", m))?;
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = dir;
            if let Some(link) = unix_symlink_path() {
                if link.symlink_metadata().is_ok() {
                    let _ = fs::remove_file(&link);
                }
            }
        }
        Ok(build_status(&data_dir))
    })
    .await
    .map_err(|_| err("E_WORKER", "移出 PATH 意外中断"))?
}

#[tauri::command]
pub async fn cli_export_skill(path: String) -> Result<String, CommandError> {
    let trimmed = path.trim().to_owned();
    if trimmed.is_empty() {
        return Err(err("E_INVALID", "导出路径不能为空"));
    }
    tauri::async_runtime::spawn_blocking(move || -> Result<String, CommandError> {
        let target = PathBuf::from(&trimmed);
        if !target.is_absolute() {
            return Err(err("E_INVALID", "导出路径必须是绝对路径"));
        }
        if target
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return Err(err("E_INVALID", "导出路径不允许包含相对上级目录（..）"));
        }
        if let Ok(meta) = fs::symlink_metadata(&target) {
            if meta.file_type().is_symlink() || meta.is_dir() {
                return Err(err("E_INVALID", "目标路径不能是符号链接或目录"));
            }
        }
        if let Some(parent) = target.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)
                    .map_err(|e| err("E_IO", format!("无法创建目标目录：{e}")))?;
            }
        }
        fs::write(&target, EMBEDDED_SKILL_MD.as_bytes())
            .map_err(|e| err("E_IO", format!("写入 SKILL.md 失败：{e}")))?;
        Ok(clean_display_path(&target))
    })
    .await
    .map_err(|_| err("E_WORKER", "导出 SKILL.md 意外中断"))?
}

#[tauri::command]
pub async fn cli_probe(service: State<'_, Arc<Service>>) -> Result<CliProbeResult, CommandError> {
    let data_dir = service.data_dir().to_path_buf();
    tauri::async_runtime::spawn_blocking(move || -> Result<CliProbeResult, CommandError> {
        let Some((bin, _)) = find_bundled_cli() else {
            return Err(err(
                "E_NOT_FOUND",
                "未在 Lumen 安装目录找到随附的 lumen-cli 命令行工具",
            ));
        };
        let started = Instant::now();
        let mut cmd = Command::new(&bin);
        cmd.arg("--data-dir").arg(&data_dir).arg("info");
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let output = cmd
            .output()
            .map_err(|e| err("E_OPERATION", format!("启动 lumen-cli 失败：{e}")))?;
        let latency_ms = started.elapsed().as_millis() as u64;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            return Ok(CliProbeResult {
                ok: false,
                binary_path: clean_display_path(&bin),
                latency_ms,
                version: query_cli_version(&bin),
                summary: if stderr.is_empty() {
                    "lumen-cli 自检返回非零状态".to_owned()
                } else {
                    stderr
                },
            });
        }
        let version = query_cli_version(&bin);
        Ok(CliProbeResult {
            ok: true,
            binary_path: clean_display_path(&bin),
            latency_ms,
            version,
            summary: format!("CLI 通道正常（响应 {latency_ms} ms）"),
        })
    })
    .await
    .map_err(|_| err("E_WORKER", "CLI 通道检测意外中断"))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_path_helpers_add_dedup_and_remove_cleanly() {
        let orig = r"C:\Tools;C:\Users\me\AppData\Local\Lumen\;D:\Bin";
        assert!(path_contains_dir(
            orig,
            r"c:\users\me\appdata\local\lumen",
            ';',
            true
        ));
        let (unchanged, added) =
            add_dir_to_path_str(orig, r"C:\Users\me\AppData\Local\Lumen", ';', true);
        assert!(!added);
        assert_eq!(unchanged, orig);

        let (removed_str, removed) =
            remove_dir_from_path_str(orig, r"C:\Users\me\AppData\Local\Lumen", ';', true);
        assert!(removed);
        assert_eq!(removed_str, r"C:\Tools;D:\Bin");

        let (readded, added_again) =
            add_dir_to_path_str(&removed_str, r"C:\Users\me\AppData\Local\Lumen", ';', true);
        assert!(added_again);
        assert_eq!(readded, r"C:\Tools;D:\Bin;C:\Users\me\AppData\Local\Lumen");
    }

    #[test]
    fn embedded_skill_guide_is_nonempty_and_mentions_self_bootstrap() {
        assert!(EMBEDDED_SKILL_MD.contains("lumen-cli skill"));
        assert!(EMBEDDED_SKILL_MD.contains("edit.batch_undo"));
    }
}
