//! A persistent user registration and the desktop process's inherited PATH
//! are different facts. A terminal opened later can see another environment.

use super::err;
use neb_service::CommandError;
use std::path::Path;

#[cfg(windows)]
use super::{clean_display_path, CREATE_NO_WINDOW};
#[cfg(windows)]
use std::process::Command;
#[cfg(not(windows))]
use std::{fs, path::PathBuf};

#[cfg(any(windows, test))]
fn normalize(segment: &str) -> String {
    let trimmed = segment.trim().trim_matches('"');
    trimmed
        .strip_prefix(r"\\?\")
        .unwrap_or(trimmed)
        .trim_end_matches(['\\', '/'])
        .replace('/', "\\")
        .to_lowercase()
}

#[cfg(any(windows, test))]
fn segments(path: &str) -> impl Iterator<Item = &str> {
    let mut quoted = false;
    path.split(move |character| {
        if character == '"' {
            quoted = !quoted;
        }
        !quoted && character == ';'
    })
}

#[cfg(any(windows, test))]
fn contains(path: &str, dir: &str) -> bool {
    let target = normalize(dir);
    !target.is_empty() && segments(path).any(|item| normalize(item) == target)
}

#[cfg(any(windows, test))]
fn update_windows_path(path: &str, dir: &str, install: bool) -> Result<String, CommandError> {
    let target = normalize(dir);
    if target.is_empty()
        || dir.contains([';', '%', '\r', '\n', '"'])
        || !path.matches('"').count().is_multiple_of(2)
    {
        return Err(err(
            "E_INVALID",
            "无法将此目录安全写入用户 PATH，请使用完整程序路径。",
        ));
    }
    if install {
        if contains(path, dir) {
            return Ok(path.to_owned());
        }
        let separator = if path.is_empty() { "" } else { ";" };
        return Ok(format!("{path}{separator}{dir}"));
    }
    // Keep other entries byte for byte, including quotes, empty entries,
    // environment references and significant whitespace.
    Ok(segments(path)
        .filter(|item| normalize(item) != target)
        .collect::<Vec<_>>()
        .join(";"))
}

#[cfg(windows)]
fn run_hidden_powershell(script: &str, extra_env: &[(&str, &str)]) -> Result<String, String> {
    use std::os::windows::process::CommandExt;
    let system_root = std::env::var_os("SystemRoot").ok_or("无法定位系统 PowerShell")?;
    let exe = Path::new(&system_root).join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let mut cmd = Command::new(exe);
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-WindowStyle",
        "Hidden",
        "-Command",
        &format!("$ErrorActionPreference='Stop'; {script}"),
    ])
    .creation_flags(CREATE_NO_WINDOW);
    for (key, value) in extra_env {
        cmd.env(key, value);
    }
    let output = cmd
        .output()
        .map_err(|e| format!("无法启动 PowerShell：{e}"))?;
    if !output.status.success() {
        return Err(if output.status.code() == Some(3) {
            "用户 PATH 已被其他程序修改，请刷新后重试。".to_owned()
        } else {
            "无法访问用户 PATH，请检查注册表权限。".to_owned()
        });
    }
    String::from_utf8(output.stdout).map_err(|_| "无法读取用户 PATH 的文本编码".to_owned())
}

#[cfg(windows)]
fn read_user_path() -> Result<String, String> {
    // Read the raw HKCU value, never the merged process PATH. Console.Write
    // preserves whitespace without appending an output record separator.
    run_hidden_powershell(
        "[Console]::OutputEncoding=[System.Text.UTF8Encoding]::new($false); \
         $k=[Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment',$false); \
         if ($null -ne $k) { \
           $v=$k.GetValue('Path','',[Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames); \
           $k.Close(); \
           if ($v -isnot [string]) { exit 4 }; \
           [Console]::Write($v) \
         }",
        &[],
    )
}

#[cfg(windows)]
fn write_user_path(expected: &str, next: &str) -> Result<(), String> {
    // Check for intervening changes, preserve REG_SZ / REG_EXPAND_SZ and
    // broadcast WM_SETTINGCHANGE after the registry write has succeeded.
    run_hidden_powershell(
        "$k=[Microsoft.Win32.Registry]::CurrentUser.CreateSubKey('Environment'); \
         $old=$k.GetValue('Path',$null,[Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames); \
         if (-not [string]::Equals([string]$old,[string]$env:LUMEN_EXPECTED_PATH,[StringComparison]::Ordinal)) { $k.Close(); exit 3 }; \
         $kind=if ($null -eq $old) { [Microsoft.Win32.RegistryValueKind]::ExpandString } else { $k.GetValueKind('Path') }; \
         $k.SetValue('Path',[string]$env:LUMEN_NEXT_PATH,$kind); \
         $k.Close(); \
         try { \
           Add-Type -Namespace Win32 -Name NativeMethods -MemberDefinition '[DllImport(\"user32.dll\",SetLastError=true,CharSet=CharSet.Auto)] public static extern IntPtr SendMessageTimeout(IntPtr hWnd,uint Msg,UIntPtr wParam,string lParam,uint fuFlags,uint uTimeout,out UIntPtr lpdwResult);'; \
           $res=[UIntPtr]::Zero; \
           [void][Win32.NativeMethods]::SendMessageTimeout([IntPtr]0xffff,0x001A,[UIntPtr]::Zero,'Environment',2,1000,[ref]$res) \
         } catch {}",
        &[("LUMEN_EXPECTED_PATH", expected), ("LUMEN_NEXT_PATH", next)],
    )?;
    Ok(())
}

#[cfg(windows)]
pub(super) fn status(_binary: &Path, dir: &Path) -> (bool, bool) {
    let dir = clean_display_path(dir);
    let registered = read_user_path().is_ok_and(|path| contains(&path, &dir));
    let inherited = std::env::var("PATH").is_ok_and(|path| contains(&path, &dir));
    (registered, inherited)
}

#[cfg(windows)]
pub(super) fn set_registered(
    _binary: &Path,
    dir: &Path,
    install: bool,
) -> Result<(), CommandError> {
    let current = read_user_path().map_err(|message| err("E_OPERATION", message))?;
    let next = update_windows_path(&current, &clean_display_path(dir), install)?;
    if current != next {
        write_user_path(&current, &next).map_err(|message| err("E_OPERATION", message))?;
    }
    Ok(())
}

#[cfg(not(windows))]
fn link_path() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|home| home.is_absolute())
        .map(|home| home.join(".local/bin/lumen-cli"))
}

#[cfg(not(windows))]
fn owned_link(link: &Path, binary: &Path) -> Result<bool, CommandError> {
    match fs::read_link(link) {
        Ok(target) if target == binary => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) if e.kind() != std::io::ErrorKind::InvalidInput => {
            Err(err("E_IO", format!("无法检查用户程序链接：{e}")))
        }
        // Never follow an unrelated link or treat a regular file as ours.
        _ => Err(err(
            "E_EXISTS",
            format!(
                "{} 已存在且不指向本次安装的 Lumen，未作修改。请使用随附程序的完整路径。",
                link.display()
            ),
        )),
    }
}

#[cfg(not(windows))]
fn update_link(link: &Path, binary: &Path, install: bool) -> Result<(), CommandError> {
    let current = owned_link(link, binary)?;
    if current == install {
        return Ok(());
    }
    if install {
        let parent = link
            .parent()
            .ok_or_else(|| err("E_INVALID", "无法定位用户程序目录"))?;
        fs::create_dir_all(parent).map_err(|e| err("E_IO", format!("无法创建目录：{e}")))?;
        // symlink() refuses to replace a file created since the check.
        std::os::unix::fs::symlink(binary, link)
            .map_err(|e| err("E_IO", format!("无法创建链接：{e}")))?;
    } else {
        fs::remove_file(link).map_err(|e| err("E_IO", format!("无法移除链接：{e}")))?;
    }
    Ok(())
}

#[cfg(not(windows))]
pub(super) fn status(binary: &Path, dir: &Path) -> (bool, bool) {
    let managed = link_path().filter(|link| owned_link(link, binary).unwrap_or(false));
    let link_dir = managed.as_deref().and_then(Path::parent);
    let inherited = std::env::var_os("PATH").is_some_and(|path| {
        std::env::split_paths(&path).any(|part| part == dir || Some(part.as_path()) == link_dir)
    });
    (managed.is_some(), inherited)
}

#[cfg(not(windows))]
pub(super) fn set_registered(
    binary: &Path,
    _dir: &Path,
    install: bool,
) -> Result<(), CommandError> {
    let link = link_path().ok_or_else(|| err("E_OPERATION", "无法定位用户主目录"))?;
    update_link(&link, binary, install)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_path_helpers_add_dedup_and_remove_cleanly() {
        let old = r#"C:\Other;; %LOCALAPPDATA%\Bin ;"C:\Tools\Studio Suite";"#;
        let dir = r"C:\Users\me\AppData\Local\Lumen";
        let registered = update_windows_path(old, dir, true).unwrap();
        let alternate = r"\\?\c:\users\me\AppData\LOCAL\LUMEN\";
        assert!(contains(&registered, alternate));
        assert_eq!(
            update_windows_path(&registered, alternate, true).unwrap(),
            registered
        );
        assert_eq!(
            update_windows_path(&registered, alternate, false).unwrap(),
            old
        );
        assert_eq!(update_windows_path(&registered, dir, false).unwrap(), old);
        assert_eq!(update_windows_path("", dir, true).unwrap(), dir);
        assert_eq!(update_windows_path(dir, dir, false).unwrap(), "");
        assert_eq!(update_windows_path(old, dir, false).unwrap(), old);
        assert!(!contains(old, dir));
        let quoted = r#""C:\Other;C:\Lumen";C:\Bin"#;
        assert_eq!(
            update_windows_path(quoted, r"C:\Lumen", false).unwrap(),
            quoted
        );
        assert!(update_windows_path(r#""C:\Other"#, dir, true).is_err());
        assert!(update_windows_path(old, r"C:\Lumen;C:\Other", true).is_err());
        assert!(update_windows_path(old, r"C:\%VAR%\Lumen", true).is_err());
    }

    #[cfg(not(windows))]
    #[test]
    fn manages_only_a_direct_link_to_the_bundled_cli() {
        let root = tempfile::tempdir().unwrap();
        let link = root.path().join("bin/lumen-cli");
        let binary = root.path().join("Lumen.app/lumen-cli");
        update_link(&link, &binary, true).unwrap();
        update_link(&link, &binary, true).unwrap();
        assert_eq!(fs::read_link(&link).unwrap(), binary);
        update_link(&link, &binary, false).unwrap();
        update_link(&link, &binary, false).unwrap();
        assert!(link.symlink_metadata().is_err());
        fs::write(&link, b"unrelated CLI").unwrap();
        for install in [false, true] {
            assert_eq!(
                update_link(&link, &binary, install).unwrap_err().code,
                "E_EXISTS"
            );
            assert_eq!(fs::read(&link).unwrap(), b"unrelated CLI");
        }
        let other = root.path().join("other");
        let dangling = root.path().join("bin/other-link");
        std::os::unix::fs::symlink(&other, &dangling).unwrap();
        for install in [true, false] {
            assert!(update_link(&dangling, &binary, install).is_err());
            assert_eq!(fs::read_link(&dangling).unwrap(), other);
        }
    }
}
