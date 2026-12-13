//! Bundled `lumen-cli` discovery, safe user-level PATH registration, self-probe,
//! and embedded Agent `SKILL.md` export for desktop Lumen.

mod binary;
mod path;

use binary::{clean_display_path, find_bundled_cli, query_cli_version, validate_probe};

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
    pub path_registered: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review_identifier: Option<&'static str>,
    pub version: Option<String>,
    pub command_name: &'static str,
    pub command_prefix: Option<String>,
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

fn shell_literal(value: &str) -> String {
    #[cfg(windows)]
    let escaped = {
        // PowerShell treats typographic single quotes as string delimiters too.
        let mut escaped = String::with_capacity(value.len());
        for character in value.chars() {
            if matches!(character, '\'' | '\u{2018}'..='\u{201b}') {
                escaped.push(character);
            }
            escaped.push(character);
        }
        escaped
    };
    #[cfg(not(windows))]
    let escaped = value.replace('\'', "'\\''");
    format!("'{escaped}'")
}

fn command_prefix(binary: &str, data_dir: &str) -> String {
    let prefix = if cfg!(windows) { "& " } else { "" };
    format!(
        "{prefix}{} --data-dir {}",
        shell_literal(binary),
        shell_literal(data_dir)
    )
}

fn build_agent_prompt(command_prefix: Option<&str>) -> String {
    let Some(cmd) = command_prefix else {
        return "请先在 Lumen 设置中检查随附的 lumen-cli 程序。".to_owned();
    };
    let shell = if cfg!(windows) {
        "PowerShell"
    } else {
        "终端"
    };
    format!(
        "请使用 Lumen 随附的命令行工具处理当前图片库。每次调用都保留以下程序路径和数据目录。\n\
         请先在 {shell} 中运行 `{cmd} skill` 阅读操作指南，然后用 `{cmd} info` 核对图片库位置。\n\
         请保留原片，批量调色前先抽样预览，执行 edit.batch_apply 或 edit.batch_auto 后记录 batch_id 以便撤销。"
    )
}

impl CliStatus {
    fn for_catalog(data_dir: &Path, binary: Option<&Path>) -> Self {
        let data_dir = clean_display_path(data_dir);
        let binary_path = binary.map(clean_display_path);
        let command_prefix = binary_path
            .as_deref()
            .map(|bin| command_prefix(bin, &data_dir));
        let agent_prompt = build_agent_prompt(command_prefix.as_deref());
        Self {
            bundled: binary.is_some(),
            binary_path,
            bin_dir: binary.and_then(Path::parent).map(clean_display_path),
            on_path: false,
            path_registered: false,
            review_identifier: crate::REVIEW_IDENTIFIER,
            version: None,
            command_name: "lumen-cli",
            command_prefix,
            data_dir,
            skill_markdown: EMBEDDED_SKILL_MD.to_owned(),
            agent_prompt,
        }
    }
}

fn build_status(data_dir: &Path) -> CliStatus {
    let found = find_bundled_cli();
    let mut status = CliStatus::for_catalog(data_dir, found.as_ref().map(|(bin, _)| bin.as_path()));
    if let Some((bin, dir)) = found {
        (status.path_registered, status.on_path) = path::status(&bin, &dir);
        status.version = query_cli_version(&bin);
    }
    status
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

fn check_registration_allowed(review: Option<&str>) -> Result<(), CommandError> {
    if review.is_some() {
        return Err(err(
            "E_UNSUPPORTED",
            "独立预览版不修改用户 PATH 或命令行链接。请复制完整命令。",
        ));
    }
    Ok(())
}

async fn update_registration(data_dir: PathBuf, install: bool) -> Result<CliStatus, CommandError> {
    check_registration_allowed(crate::REVIEW_IDENTIFIER)?;
    tauri::async_runtime::spawn_blocking(move || {
        let (binary, dir) = find_bundled_cli().ok_or_else(|| {
            err(
                "E_NOT_FOUND",
                "未在 Lumen 安装目录找到随附的 lumen-cli 命令行工具",
            )
        })?;
        path::set_registered(&binary, &dir, install)?;
        let status = build_status(&data_dir);
        if status.path_registered != install {
            return Err(err(
                "E_OPERATION",
                "未能确认用户 PATH 注册状态，请刷新后重试。",
            ));
        }
        Ok(status)
    })
    .await
    .map_err(|_| err("E_WORKER", "更新用户 PATH 意外中断"))?
}

#[tauri::command]
pub async fn cli_install_path(service: State<'_, Arc<Service>>) -> Result<CliStatus, CommandError> {
    update_registration(service.data_dir().to_owned(), true).await
}

#[tauri::command]
pub async fn cli_uninstall_path(
    service: State<'_, Arc<Service>>,
) -> Result<CliStatus, CommandError> {
    update_registration(service.data_dir().to_owned(), false).await
}

fn save_skill(target: &Path) -> Result<String, CommandError> {
    if !target.is_absolute()
        || target
            .components()
            .any(|c| c == std::path::Component::ParentDir)
    {
        return Err(err(
            "E_INVALID",
            "导出路径必须是完整路径，且不能包含上级目录。",
        ));
    }
    if let Ok(meta) = fs::symlink_metadata(target) {
        if meta.is_file()
            && meta.len() == EMBEDDED_SKILL_MD.len() as u64
            && fs::read(target).is_ok_and(|bytes| bytes == EMBEDDED_SKILL_MD.as_bytes())
        {
            return Ok(clean_display_path(target));
        }
        return Err(err(
            "E_EXISTS",
            "目标已存在，未覆盖任何文件。请换一个文件名导出指南。",
        ));
    }
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(|e| err("E_IO", format!("无法创建目标目录：{e}")))?;
    }
    let bytes = EMBEDDED_SKILL_MD.as_bytes();
    neb_core::export_original_from_reader(bytes, Some(bytes.len() as u64), target)
        .map_err(|e| err("E_IO", format!("导出指南失败，未覆盖已有文件：{e}")))?;
    Ok(clean_display_path(target))
}

#[tauri::command]
pub async fn cli_export_skill(path: String) -> Result<String, CommandError> {
    tauri::async_runtime::spawn_blocking(move || save_skill(Path::new(&path)))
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
        let probe = if output.status.success() {
            validate_probe(&output.stdout, &data_dir, crate::REVIEW_IDENTIFIER)
        } else {
            Err("命令行工具自检失败，请确认当前数据目录可访问。")
        };
        Ok(CliProbeResult {
            ok: probe.is_ok(),
            binary_path: clean_display_path(&bin),
            latency_ms,
            summary: match &probe {
                Ok(_) => format!("CLI 通道正常（响应 {latency_ms} ms）"),
                Err(message) => message.to_string(),
            },
            version: probe.ok(),
        })
    })
    .await
    .map_err(|_| err("E_WORKER", "CLI 通道检测意外中断"))?
}

#[cfg(test)]
mod tests;
