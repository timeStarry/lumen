use crate::viewer;
use neb_service::Service;
use serde::Serialize;
use serde_json::json;
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_dialog::{DialogExt, MessageDialogKind};

pub const IMPORT_SOURCE_EVENT: &str = "lumen:import-source";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchAction {
    ShowManager,
    OpenFiles(Vec<PathBuf>),
    ImportSource(PathBuf),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ImportSourceRequest {
    pub seq: u64,
    pub path: String,
}

#[derive(Default)]
pub struct PendingImport {
    next_seq: AtomicU64,
    latest: Mutex<Option<ImportSourceRequest>>,
}

impl PendingImport {
    pub fn record(&self, path: String) -> ImportSourceRequest {
        let seq = self.next_seq.fetch_add(1, Ordering::Relaxed) + 1;
        let req = ImportSourceRequest { seq, path };
        if let Ok(mut guard) = self.latest.lock() {
            *guard = Some(req.clone());
        }
        req
    }

    pub fn peek(&self) -> Option<ImportSourceRequest> {
        self.latest.lock().ok().and_then(|guard| guard.clone())
    }

    pub fn take(&self) -> Option<ImportSourceRequest> {
        self.latest.lock().ok().and_then(|mut guard| guard.take())
    }
}

#[tauri::command]
pub fn take_pending_import(pending: State<'_, PendingImport>) -> Option<ImportSourceRequest> {
    pending.take()
}

#[derive(Default)]
struct PendingRequests {
    ready: bool,
    actions: Vec<LaunchAction>,
}

impl PendingRequests {
    fn enqueue(&mut self, action: LaunchAction) -> Option<LaunchAction> {
        if self.ready {
            Some(action)
        } else {
            self.actions.push(action);
            None
        }
    }
    fn ready(&mut self) -> Vec<LaunchAction> {
        self.ready = true;
        std::mem::take(&mut self.actions)
    }
}

#[derive(Default)]
pub struct OpenRequests(Mutex<PendingRequests>);

/// The single-instance / macOS file-open callback can arrive before setup manages Service.
#[cfg(target_os = "macos")]
pub fn request(app: &AppHandle, paths: Vec<PathBuf>) {
    let action = if paths.is_empty() {
        LaunchAction::ShowManager
    } else {
        LaunchAction::OpenFiles(paths)
    };
    request_action(app, action);
}

pub fn request_action(app: &AppHandle, action: LaunchAction) {
    let queued = app.state::<OpenRequests>();
    let ready = queued
        .0
        .lock()
        .ok()
        .and_then(|mut queue| queue.enqueue(action));
    if let Some(action) = ready {
        dispatch(app.clone(), action);
    }
}

pub fn ready(app: &AppHandle) {
    let queued = app.state::<OpenRequests>();
    let actions = queued
        .0
        .lock()
        .map(|mut queue| queue.ready())
        .unwrap_or_default();
    for action in actions {
        dispatch(app.clone(), action);
    }
}

fn dispatch(app: AppHandle, action: LaunchAction) {
    match action {
        LaunchAction::ShowManager => {
            // Recreating a webview from a Windows event callback must not block that event thread.
            tauri::async_runtime::spawn(async move {
                if let Err(error) = viewer::show_manager_window(&app) {
                    app.dialog()
                        .message(error.message)
                        .kind(MessageDialogKind::Error)
                        .show(|_| {});
                }
            });
        }
        LaunchAction::OpenFiles(paths) => open_paths(app, paths),
        LaunchAction::ImportSource(path) => open_import_source(app, path),
    }
}

#[cfg(any(windows, test))]
fn normalize_windows_import_arg(raw: &str) -> String {
    let mut trimmed = raw.trim();
    if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
        trimmed = &trimmed[1..trimmed.len() - 1];
    }
    let trimmed = trimmed.strip_prefix(r"\\?\").unwrap_or(trimmed);
    // Windows AutoPlay invokes `--import "%L"`. When `%L` is a drive root like `F:\`,
    // `CommandLineToArgvW` interprets `\"` as a literal trailing quote (`F:"`).
    let mut normalized = if let Some(prefix) = trimmed.strip_suffix('"') {
        if prefix.ends_with(['\\', '/']) {
            prefix.to_owned()
        } else {
            format!("{prefix}\\")
        }
    } else {
        trimmed.to_owned()
    };
    let bytes = normalized.as_bytes();
    if bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        normalized.push('\\');
    }
    normalized
}

fn parse_import_target(argument: &OsString) -> Option<PathBuf> {
    let raw = argument.to_string_lossy();
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return None;
    }
    if trimmed.starts_with("file://") {
        return tauri::Url::parse(trimmed).ok()?.to_file_path().ok();
    }
    #[cfg(windows)]
    let cleaned = normalize_windows_import_arg(trimmed);
    #[cfg(not(windows))]
    let cleaned = trimmed.to_owned();
    if cleaned.is_empty() || cleaned.chars().any(char::is_control) {
        return None;
    }
    Some(PathBuf::from(cleaned))
}

fn parse_file_arg(argument: OsString) -> Option<PathBuf> {
    let raw = argument.to_string_lossy();
    if raw.starts_with("file://") {
        return tauri::Url::parse(&raw).ok()?.to_file_path().ok();
    }
    Some(PathBuf::from(argument))
}

pub fn parse_launch_action(arguments: impl IntoIterator<Item = OsString>) -> LaunchAction {
    let mut positional = false;
    let mut iter = arguments.into_iter();
    let mut import_source: Option<PathBuf> = None;
    let mut files = Vec::new();
    while let Some(argument) = iter.next() {
        if !positional {
            if argument == "--" {
                positional = true;
                continue;
            }
            let text = argument.to_string_lossy();
            if text == "--import" {
                if let Some(next) = iter.next() {
                    if let Some(target) = parse_import_target(&next) {
                        import_source = Some(target);
                    }
                }
                continue;
            }
            if let Some(inline) = text.strip_prefix("--import=") {
                if let Some(target) = parse_import_target(&OsString::from(inline)) {
                    import_source = Some(target);
                }
                continue;
            }
            if text.starts_with('-') {
                continue;
            }
        }
        if let Some(path) = parse_file_arg(argument) {
            files.push(path);
        }
    }
    if let Some(path) = import_source {
        LaunchAction::ImportSource(path)
    } else if !files.is_empty() {
        LaunchAction::OpenFiles(files)
    } else {
        LaunchAction::ShowManager
    }
}

pub fn forwarded_action(arguments: Vec<String>, cwd: &str) -> LaunchAction {
    let resolve = |path: PathBuf| {
        if path.is_absolute() {
            path
        } else {
            Path::new(cwd).join(path)
        }
    };
    match parse_launch_action(arguments.into_iter().skip(1).map(OsString::from)) {
        LaunchAction::ShowManager => LaunchAction::ShowManager,
        LaunchAction::OpenFiles(paths) => {
            LaunchAction::OpenFiles(paths.into_iter().map(resolve).collect())
        }
        LaunchAction::ImportSource(path) => LaunchAction::ImportSource(resolve(path)),
    }
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn forwarded_paths(arguments: Vec<String>, cwd: &str) -> Vec<PathBuf> {
    match forwarded_action(arguments, cwd) {
        LaunchAction::OpenFiles(paths) => paths,
        LaunchAction::ShowManager | LaunchAction::ImportSource(_) => Vec::new(),
    }
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn startup_paths(arguments: impl IntoIterator<Item = OsString>) -> Vec<PathBuf> {
    match parse_launch_action(arguments) {
        LaunchAction::OpenFiles(paths) => paths,
        LaunchAction::ShowManager | LaunchAction::ImportSource(_) => Vec::new(),
    }
}

pub fn record_startup_import(app: &AppHandle, path: &Path) -> Option<ImportSourceRequest> {
    let raw = path.to_string_lossy();
    let trimmed = raw.strip_prefix(r"\\?\").unwrap_or(&raw).trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return None;
    }
    Some(app.state::<PendingImport>().record(trimmed.to_owned()))
}

pub fn emit_pending_import(app: &AppHandle) {
    if let Some(req) = app.state::<PendingImport>().peek() {
        let _ = app.emit_to("main", IMPORT_SOURCE_EVENT, &req);
    }
}

pub fn open_import_source(app: AppHandle, path: PathBuf) {
    let Some(req) = record_startup_import(&app, &path) else {
        return;
    };
    tauri::async_runtime::spawn(async move {
        if let Err(error) = viewer::show_manager_window(&app) {
            app.dialog()
                .message(error.message)
                .kind(MessageDialogKind::Error)
                .show(|_| {});
            return;
        }
        let _ = app.emit_to("main", IMPORT_SOURCE_EVENT, &req);
    });
}

pub fn open_paths(app: AppHandle, paths: Vec<PathBuf>) {
    if paths.is_empty() {
        return;
    }
    tauri::async_runtime::spawn(async move {
        let service = Arc::clone(app.state::<Arc<Service>>().inner());
        let result = tauri::async_runtime::spawn_blocking(move || {
            if paths.len() > 100 {
                return (
                    Vec::new(),
                    vec!["Open at most 100 image files at a time".to_string()],
                );
            }
            let mut ids = Vec::new();
            let mut errors = Vec::new();
            for path in paths {
                let Some(path_text) = path.to_str() else {
                    errors
                        .push("The selected filename cannot be represented as Unicode".to_string());
                    continue;
                };
                match service.execute("file.open", json!({"path":path_text})) {
                    Ok(asset) => match asset.get("id").and_then(|value| value.as_str()) {
                        Some(id) => ids.push(id.to_string()),
                        None => errors
                            .push("File indexing did not return an image identifier".to_string()),
                    },
                    Err(error) => errors.push(format!("{}: {}", path.display(), error.message)),
                }
            }
            (ids, errors)
        })
        .await;
        let (ids, mut errors) =
            result.unwrap_or_else(|_| (vec![], vec!["File opening stopped unexpectedly".into()]));
        let opened = if let Some(id) = ids.first() {
            match viewer::open(app.clone(), id.clone(), ids).await {
                Ok(_) => true,
                Err(error) => {
                    errors.push(error.message);
                    false
                }
            }
        } else {
            false
        };
        if !opened {
            let _ = viewer::show_manager_window(&app);
        }
        if !errors.is_empty() {
            let extra = errors.len().saturating_sub(5);
            let mut message = errors.into_iter().take(5).collect::<Vec<_>>().join("\n\n");
            if extra > 0 {
                message.push_str(&format!("\n\n…and {extra} more errors"));
            }
            app.dialog()
                .message(message)
                .title("Lumen · Cannot open image")
                .kind(MessageDialogKind::Error)
                .show(|_| {});
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn arguments_preserve_paths_and_honor_option_separator() {
        let values = ["--unrelated-flag", "photo one.jpg", "--", "-photo.png"];
        assert_eq!(
            startup_paths(values.map(OsString::from)),
            [PathBuf::from("photo one.jpg"), PathBuf::from("-photo.png")]
        );
    }
    #[test]
    fn file_urls_decode_without_accepting_remote_urls_as_files() {
        #[cfg(windows)]
        let local = "file:///C:/Pictures/photo%20one.jpg";
        #[cfg(not(windows))]
        let local = "file:///tmp/photo%20one.jpg";
        let values = [local, "file://remote.invalid/photo.jpg"];
        let paths = startup_paths(values.map(OsString::from));
        assert!(paths
            .iter()
            .any(|path| path.to_string_lossy().ends_with("photo one.jpg")));
        #[cfg(not(windows))]
        assert_eq!(paths.len(), 1);
    }

    #[test]
    fn bundle_associations_do_not_advertise_unsupported_codecs() {
        let collect_extensions = |raw: &str| -> Vec<String> {
            let config: serde_json::Value = serde_json::from_str(raw).unwrap();
            config["bundle"]["fileAssociations"]
                .as_array()
                .unwrap()
                .iter()
                .flat_map(|association| {
                    association["ext"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .filter_map(|value| value.as_str().map(str::to_owned))
                })
                .collect()
        };
        let base = collect_extensions(include_str!("../tauri.conf.json"));
        assert!(
            base.iter().any(|ext| ext == "jpg")
                && base.iter().any(|ext| ext == "dng")
                && base.iter().any(|ext| ext == "cr3")
                && base.iter().any(|ext| ext == "mp4")
                && base.iter().any(|ext| ext == "mov")
        );
        for macos_only in ["heic", "heif", "avif"] {
            assert!(!base.iter().any(|ext| ext == macos_only));
        }

        let macos = collect_extensions(include_str!("../tauri.macos.conf.json"));
        for modern in ["cr3", "heic", "heif", "avif", "mp4", "mov"] {
            assert!(macos.iter().any(|ext| ext == modern));
        }
    }

    #[test]
    fn secondary_instance_resolves_relative_paths_from_its_own_working_directory() {
        let cwd = std::env::temp_dir().join("second-launch-directory");
        let result = forwarded_paths(
            vec!["lumen".into(), "nested/photo.jpg".into()],
            cwd.to_str().unwrap(),
        );
        assert_eq!(result, [cwd.join("nested/photo.jpg")]);
        assert!(forwarded_paths(vec!["lumen".into()], cwd.to_str().unwrap()).is_empty());
    }

    #[test]
    fn file_open_requests_arriving_before_service_setup_are_delivered_after_ready() {
        let mut pending = PendingRequests::default();
        assert!(pending
            .enqueue(LaunchAction::OpenFiles(vec![PathBuf::from("first.jpg")]))
            .is_none());
        assert!(pending.enqueue(LaunchAction::ShowManager).is_none());
        assert!(pending
            .enqueue(LaunchAction::ImportSource(PathBuf::from("F:\\")))
            .is_none());
        assert_eq!(
            pending.ready(),
            [
                LaunchAction::OpenFiles(vec![PathBuf::from("first.jpg")]),
                LaunchAction::ShowManager,
                LaunchAction::ImportSource(PathBuf::from("F:\\")),
            ]
        );
        assert_eq!(
            pending.enqueue(LaunchAction::OpenFiles(vec![PathBuf::from("next.jpg")])),
            Some(LaunchAction::OpenFiles(vec![PathBuf::from("next.jpg")]))
        );
        assert!(pending.ready().is_empty());
    }

    #[test]
    fn import_flag_parses_separate_inline_and_windows_autoplay_escaped_drive_roots() {
        assert_eq!(
            parse_launch_action(["--import", "/Volumes/NIKON Z 30"].map(OsString::from)),
            LaunchAction::ImportSource(PathBuf::from("/Volumes/NIKON Z 30"))
        );
        assert_eq!(
            parse_launch_action(["--import=/Volumes/NIKON Z 30"].map(OsString::from)),
            LaunchAction::ImportSource(PathBuf::from("/Volumes/NIKON Z 30"))
        );
        // Option separator stops `--import` flag parsing.
        assert_eq!(
            parse_launch_action(["--", "--import"].map(OsString::from)),
            LaunchAction::OpenFiles(vec![PathBuf::from("--import")])
        );
        // Windows AutoPlay `%L` inside `"%L"` turns `"F:\"` into `F:"` via CommandLineToArgvW.
        assert_eq!(normalize_windows_import_arg(r#"F:""#), r"F:\");
        assert_eq!(
            normalize_windows_import_arg(r#"C:\Mount Points\NIKON Z 30""#),
            r"C:\Mount Points\NIKON Z 30\"
        );
        assert_eq!(normalize_windows_import_arg("F:"), r"F:\");
        assert_eq!(normalize_windows_import_arg(r"\\?\F:\"), r"F:\");
        assert_eq!(normalize_windows_import_arg(r"F:\DCIM"), r"F:\DCIM");

        #[cfg(windows)]
        assert_eq!(
            parse_launch_action(["--import", r#"F:""#].map(OsString::from)),
            LaunchAction::ImportSource(PathBuf::from(r"F:\"))
        );
    }

    #[test]
    fn pending_import_increments_sequence_and_consumes_atomically() {
        let pending = PendingImport::default();
        assert!(pending.take().is_none());
        let first = pending.record(r"F:\".into());
        assert_eq!(first.seq, 1);
        assert_eq!(first.path, r"F:\");
        assert_eq!(pending.peek(), Some(first.clone()));
        assert_eq!(pending.take(), Some(first));
        assert!(pending.take().is_none());
        let second = pending.record(r"G:\".into());
        assert_eq!(second.seq, 2);
        assert_eq!(pending.take(), Some(second));
    }

    #[test]
    fn windows_nsis_autoplay_hooks_are_wired_and_utf8_bom_encoded() {
        let config: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        assert_eq!(
            config["bundle"]["windows"]["nsis"]["installerHooks"],
            "nsis/autoplay.nsh"
        );
        let bytes = include_bytes!("../nsis/autoplay.nsh");
        assert!(
            bytes.starts_with(&[0xEF, 0xBB, 0xBF]),
            "autoplay.nsh must include a UTF-8 BOM so makensis preserves Chinese labels on all locales"
        );
        let text = std::str::from_utf8(&bytes[3..]).unwrap();
        for required in [
            "!macro NSIS_HOOK_POSTINSTALL",
            "!macro NSIS_HOOK_POSTUNINSTALL",
            "LumenImportAutoPlayHandler",
            "Lumen.ImportDrive",
            r#"'"$INSTDIR\${MAINBINARYNAME}.exe" --import "%L"'"#,
            "ShowPicturesOnArrival",
            "MixedContentOnArrival",
            "PlayVideoFilesOnArrival",
            "UnknownContentOnArrival",
            "导入照片",
        ] {
            assert!(
                text.contains(required),
                "missing {required} in autoplay.nsh"
            );
        }
    }
}
