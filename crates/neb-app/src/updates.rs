//! Update eligibility and pre-install quiescing. Windows NSIS installers and
//! installed macOS `.app` bundles can self-update; portable, read-only disk
//! images, AppTranslocation, Linux, and debug builds report why not.
use neb_service::{CommandError, Service, UpdatePreparation};
use serde::Serialize;
use std::{
    path::{Component, Path},
    sync::Arc,
    time::Duration,
};
use tauri::{Manager, State, WebviewWindow};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Windows,
    MacOs,
    Other,
}

impl Platform {
    const fn current() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::MacOs
        } else {
            Self::Other
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallKind {
    Installer,
    Portable,
    Development,
    UnsupportedPlatform,
}

#[derive(Debug, Serialize)]
pub struct UpdateSupport {
    /// True only when this installation can download and apply in-app updates.
    supported: bool,
    /// True when this build may perform read-only update checks against latest.json.
    can_check: bool,
    kind: InstallKind,
}

fn macos_bundle_is_updatable(executable: &Path) -> bool {
    let Some(macos_dir) = executable.parent() else {
        return false;
    };
    if macos_dir.file_name().and_then(|name| name.to_str()) != Some("MacOS") {
        return false;
    }
    let Some(contents_dir) = macos_dir.parent() else {
        return false;
    };
    if contents_dir.file_name().and_then(|name| name.to_str()) != Some("Contents") {
        return false;
    }
    let Some(bundle_dir) = contents_dir.parent() else {
        return false;
    };
    if bundle_dir.extension().and_then(|ext| ext.to_str()) != Some("app")
        || bundle_dir.file_stem().is_none()
    {
        return false;
    }
    // Apps opened directly from a mounted DMG (/Volumes/...) or Gatekeeper
    // AppTranslocation sit on read-only filesystems and cannot self-update.
    let mut components = bundle_dir.components();
    if matches!(
        (components.next(), components.next()),
        (Some(Component::RootDir), Some(Component::Normal(first))) if first == "Volumes"
    ) {
        return false;
    }
    !bundle_dir
        .components()
        .any(|part| part.as_os_str() == "AppTranslocation")
}

pub fn install_kind(executable: &Path, debug: bool, platform: Platform) -> InstallKind {
    if debug {
        return InstallKind::Development;
    }
    match platform {
        Platform::Windows => {
            if executable.with_file_name("uninstall.exe").is_file() {
                InstallKind::Installer
            } else {
                InstallKind::Portable
            }
        }
        Platform::MacOs => {
            if macos_bundle_is_updatable(executable) {
                InstallKind::Installer
            } else {
                InstallKind::Portable
            }
        }
        Platform::Other => InstallKind::UnsupportedPlatform,
    }
}

fn support(kind: InstallKind, review: bool) -> UpdateSupport {
    // An unrelated uninstall.exe beside an unpackaged review must not make
    // that copy eligible for updates from the normal distribution channel.
    if review {
        return UpdateSupport {
            supported: false,
            can_check: false,
            kind: InstallKind::Portable,
        };
    }
    UpdateSupport {
        supported: kind == InstallKind::Installer,
        can_check: matches!(kind, InstallKind::Installer | InstallKind::Portable),
        kind,
    }
}

#[tauri::command]
pub fn update_support() -> UpdateSupport {
    // An unknown executable path cannot prove an installer layout.
    let platform = Platform::current();
    let kind = match std::env::current_exe() {
        Ok(executable) => install_kind(&executable, cfg!(debug_assertions), platform),
        Err(_) if cfg!(debug_assertions) => InstallKind::Development,
        Err(_) if platform == Platform::Other => InstallKind::UnsupportedPlatform,
        Err(_) => InstallKind::Portable,
    };
    support(kind, crate::REVIEW_IDENTIFIER.is_some())
}

#[tauri::command]
pub async fn prepare_for_update(
    window: WebviewWindow,
    service: State<'_, Arc<Service>>,
    pregeneration: State<'_, crate::pregenerate::Pregeneration>,
) -> Result<UpdatePreparation, CommandError> {
    if window.label() != "main" || !update_support().supported {
        return Err(crate::viewer::error(
            "E_UNSUPPORTED",
            "此窗口无法安装更新。",
        ));
    }
    if window
        .webview_windows()
        .keys()
        .any(|label| label.starts_with("viewer-"))
    {
        return Err(crate::viewer::error(
            "E_IN_USE",
            "请先在独立查看器中保存编辑并关闭窗口，再安装更新。",
        ));
    }
    // Background rendering must not hold an asset lock while the installer runs.
    pregeneration.cancel();
    let service = Arc::clone(service.inner());
    tauri::async_runtime::spawn_blocking(move || service.prepare_update(Duration::from_secs(5)))
        .await
        .map_err(|_| CommandError {
            code: "E_WORKER",
            message: "Background operation stopped unexpectedly".into(),
        })?
}

#[tauri::command]
pub fn resume_after_update(
    window: WebviewWindow,
    service: State<'_, Arc<Service>>,
    ticket: String,
) -> bool {
    window.label() == "main" && service.resume_after_update(&ticket)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_review_copy_never_uses_installer_updates() {
        let status = support(InstallKind::Installer, true);
        assert!(!status.supported);
        assert!(!status.can_check);
        assert_eq!(status.kind, InstallKind::Portable);
    }

    #[test]
    fn portable_builds_can_check_but_cannot_self_install() {
        let portable = support(InstallKind::Portable, false);
        assert!(!portable.supported);
        assert!(portable.can_check);
        assert_eq!(portable.kind, InstallKind::Portable);

        let installer = support(InstallKind::Installer, false);
        assert!(installer.supported);
        assert!(installer.can_check);

        let dev = support(InstallKind::Development, false);
        assert!(!dev.supported);
        assert!(!dev.can_check);
    }

    #[test]
    fn install_kind_uses_uninstaller_beside_executable_on_windows() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("lumen.exe");
        std::fs::write(&exe, b"MZ").unwrap();
        assert_eq!(
            install_kind(&exe, false, Platform::Windows),
            InstallKind::Portable
        );
        std::fs::write(dir.path().join("uninstall.exe"), b"MZ").unwrap();
        assert_eq!(
            install_kind(&exe, false, Platform::Windows),
            InstallKind::Installer
        );
        assert_eq!(
            install_kind(&exe, true, Platform::Windows),
            InstallKind::Development
        );
        assert_eq!(
            install_kind(&exe, false, Platform::Other),
            InstallKind::UnsupportedPlatform
        );
    }

    #[test]
    fn macos_app_bundle_supports_updates_except_volumes_and_translocation() {
        let installed = Path::new("/Applications/Lumen.app/Contents/MacOS/lumen");
        assert_eq!(
            install_kind(installed, false, Platform::MacOs),
            InstallKind::Installer
        );
        assert_eq!(
            install_kind(installed, true, Platform::MacOs),
            InstallKind::Development
        );
        let user_apps = Path::new("/Users/demo/Applications/Lumen.app/Contents/MacOS/lumen");
        assert_eq!(
            install_kind(user_apps, false, Platform::MacOs),
            InstallKind::Installer
        );
        let dmg_mount = Path::new("/Volumes/Lumen 0.2.2/Lumen.app/Contents/MacOS/lumen");
        assert_eq!(
            install_kind(dmg_mount, false, Platform::MacOs),
            InstallKind::Portable
        );
        let translocated = Path::new(
            "/private/var/folders/xx/yy/T/AppTranslocation/1234/d/Lumen.app/Contents/MacOS/lumen",
        );
        assert_eq!(
            install_kind(translocated, false, Platform::MacOs),
            InstallKind::Portable
        );
        let bare_binary = Path::new("/usr/local/bin/lumen");
        assert_eq!(
            install_kind(bare_binary, false, Platform::MacOs),
            InstallKind::Portable
        );
    }

    #[test]
    fn uninstaller_directory_is_not_an_installer() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("lumen.exe");
        std::fs::create_dir(dir.path().join("uninstall.exe")).unwrap();
        assert_eq!(
            install_kind(&exe, false, Platform::Windows),
            InstallKind::Portable
        );
    }

    #[test]
    fn support_serializes_snake_case_and_only_installer_is_supported() {
        assert_eq!(
            serde_json::to_value(support(InstallKind::UnsupportedPlatform, false)).unwrap(),
            serde_json::json!({"supported": false, "can_check": false, "kind": "unsupported_platform"})
        );
        assert_eq!(
            serde_json::to_value(support(InstallKind::Installer, false)).unwrap(),
            serde_json::json!({"supported": true, "can_check": true, "kind": "installer"})
        );
        assert_eq!(
            serde_json::to_value(support(InstallKind::Portable, false)).unwrap(),
            serde_json::json!({"supported": false, "can_check": true, "kind": "portable"})
        );
        for kind in [InstallKind::Portable, InstallKind::Development] {
            assert!(!support(kind, false).supported);
        }
    }
}
