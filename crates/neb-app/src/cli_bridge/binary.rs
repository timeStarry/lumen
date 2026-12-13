//! Resolve the bundled executable and check its CLI protocol and catalog identity.
#[cfg(windows)]
use super::CREATE_NO_WINDOW;
use std::path::{Path, PathBuf};
use std::process::Command;

pub(super) fn cli_binary_name() -> &'static str {
    if cfg!(target_os = "windows") {
        "lumen-cli.exe"
    } else {
        "lumen-cli"
    }
}

pub(super) fn clean_display_path(path: &Path) -> String {
    let raw = dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    raw.to_string_lossy().into_owned()
}

pub(super) fn find_bundled_cli() -> Option<(PathBuf, PathBuf)> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?.to_path_buf();
    let candidate = dir.join(cli_binary_name());
    if candidate.is_file() {
        return Some((candidate, dir));
    }
    None
}

pub(super) fn query_cli_version(binary: &Path) -> Option<String> {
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

pub(super) fn validate_probe(
    stdout: &[u8],
    data_dir: &Path,
    review: Option<&str>,
) -> Result<String, &'static str> {
    let info: serde_json::Value =
        serde_json::from_slice(stdout).map_err(|_| "命令行工具未返回有效的运行信息。")?;
    if info["name"] != "Lumen" || info["api_version"] != 1 {
        return Err("随附命令行工具的接口版本不兼容，请检查安装文件。");
    }
    if info["version"] != env!("CARGO_PKG_VERSION") {
        return Err("命令行工具和桌面端的版本不同，请检查安装文件。");
    }
    match (review, info.get("review_identifier")) {
        (None, None) => {}
        (Some(id), Some(actual)) if actual.as_str() == Some(id) => {}
        _ => return Err("命令行工具与桌面端的构建标识不一致，请使用同一程序包中的文件。"),
    }
    let reported = info["data_dir"]
        .as_str()
        .filter(|path| Path::new(path).is_absolute())
        .ok_or("命令行工具未返回当前数据目录，无法确认通道。")?;
    if clean_display_path(Path::new(reported)) != clean_display_path(data_dir) {
        return Err("命令行工具使用的数据目录与桌面端不同。");
    }
    Ok(format!("lumen-cli {}", env!("CARGO_PKG_VERSION")))
}
