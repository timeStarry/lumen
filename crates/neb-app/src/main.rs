#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod cli_bridge;
mod drop;
mod file_open;
mod media_server;
mod pregenerate;
mod preview_protocol;
mod shell;
mod super_res;
mod updates;
mod viewer;
mod volumes;
mod watch;
use neb_service::{CommandError, Service};
use serde_json::Value;
use std::path::PathBuf;
use std::sync::Arc;
use tauri::{Manager, State};

const REVIEW_IDENTIFIER: Option<&str> = option_env!("LUMEN_REVIEW_IDENTIFIER");

fn verify_build_identifier(configured: &str, review: Option<&str>) -> Result<(), &'static str> {
    const PREFIX: &str = "app.nebulume.review.";
    match review {
        None if !configured.starts_with(PREFIX) => Ok(()),
        Some(id)
            if configured == id
                && id.strip_prefix(PREFIX).is_some_and(|suffix| {
                    !suffix.is_empty() && suffix.bytes().all(|c| c.is_ascii_digit())
                }) =>
        {
            Ok(())
        }
        _ => Err("LUMEN_REVIEW_IDENTIFIER and the Tauri review identifier must match"),
    }
}

fn catalog_dir(
    default: PathBuf,
    inherited: Option<PathBuf>,
    expected_review_dir: Option<PathBuf>,
) -> Result<PathBuf, &'static str> {
    match expected_review_dir {
        Some(expected) if expected != default => Err("Unexpected review catalog directory"),
        Some(_) => Ok(default),
        None => Ok(inherited.unwrap_or(default)),
    }
}

#[tauri::command]
async fn list_volumes() -> Result<Vec<volumes::Volume>, CommandError> {
    tauri::async_runtime::spawn_blocking(volumes::enumerate)
        .await
        .map_err(|_| viewer::error("E_WORKER", "Volume discovery stopped unexpectedly"))?
        .map_err(|message| viewer::error("E_VOLUMES", message))
}

#[tauri::command]
async fn execute(
    service: State<'_, Arc<Service>>,
    watch: State<'_, watch::LibraryWatch>,
    command: String,
    params: Value,
) -> Result<Value, CommandError> {
    let service = Arc::clone(service.inner());
    let mut watching = if command == "import.execute" {
        watch.begin_import(&params)
    } else {
        None
    };
    tauri::async_runtime::spawn_blocking(move || {
        let result = service.execute(&command, params);
        if let (Some(watch), Ok(receipt)) = (&mut watching, &result) {
            watch.complete(receipt);
        }
        result
    })
    .await
    .map_err(|_| CommandError {
        code: "E_WORKER",
        message: "Background operation stopped unexpectedly".into(),
    })?
}

#[tauri::command]
fn media_stream_base(server: State<'_, Option<media_server::MediaServer>>) -> Option<String> {
    server.inner().as_ref().map(|s| s.base_url().to_owned())
}

fn main() {
    // Reject a misconfigured review build before single-instance forwarding
    // can deliver launch arguments to an existing production application.
    let context = tauri::generate_context!();
    verify_build_identifier(&context.config().identifier, REVIEW_IDENTIFIER)
        .expect("Lumen refused an unsafe review configuration");
    let startup_action = file_open::parse_launch_action(std::env::args_os().skip(1));
    let open_files_only = matches!(startup_action, file_open::LaunchAction::OpenFiles(_));
    let startup_import = match &startup_action {
        file_open::LaunchAction::ImportSource(path) => Some(path.clone()),
        _ => None,
    };
    let desktop = preview_protocol::register(tauri::Builder::default())
        .manage(viewer::ViewerSessions::default())
        .manage(file_open::OpenRequests::default())
        .manage(file_open::PendingImport::default())
        .manage(pregenerate::Pregeneration::default())
        .manage(super_res::SuperResJobs::default())
        .manage(watch::LibraryWatch::default())
        // Register first: a secondary instance must exit before opening shared state.
        .plugin(tauri_plugin_single_instance::init(|app, arguments, cwd| {
            let action = file_open::forwarded_action(arguments, &cwd);
            file_open::request_action(app, action);
        }))
        .plugin(tauri_plugin_dialog::init());
    // The review app must not download or run a production installer.
    let desktop = if REVIEW_IDENTIFIER.is_some() {
        desktop
    } else {
        desktop.plugin(tauri_plugin_updater::Builder::new().build())
    };
    desktop
        .plugin(tauri_plugin_process::init())
        .setup(move |app| {
            let expected_review_dir = REVIEW_IDENTIFIER
                .map(|id| app.path().local_data_dir().map(|root| root.join(id)))
                .transpose()?;
            let data_dir = catalog_dir(
                app.path().app_local_data_dir()?,
                std::env::var_os("NEBULUME_DATA_DIR").map(PathBuf::from),
                expected_review_dir,
            )?;
            let service = Arc::new(Service::open(data_dir)?);
            let media_server = media_server::MediaServer::start(Arc::clone(&service)).ok();
            app.manage(media_server);
            app.manage(service);
            if let Some(import_path) = &startup_import {
                file_open::record_startup_import(app.handle(), import_path);
            }
            if !open_files_only {
                viewer::show_manager_window(app.handle())
                    .map_err(|error| std::io::Error::other(error.message))?;
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            execute,
            media_stream_base,
            file_open::take_pending_import,
            viewer::open_viewer,
            viewer::viewer_context,
            viewer::show_manager,
            list_volumes,
            shell::open_url,
            shell::open_data_dir,
            shell::reveal_in_folder,
            shell::open_external,
            shell::eject_volume,
            updates::update_support,
            updates::prepare_for_update,
            updates::resume_after_update,
            drop::classify_dropped,
            pregenerate::pregenerate_previews,
            pregenerate::cancel_pregeneration,
            watch::watch_libraries,
            cli_bridge::cli_status,
            cli_bridge::cli_install_path,
            cli_bridge::cli_uninstall_path,
            cli_bridge::cli_export_skill,
            cli_bridge::cli_probe,
            super_res::prepare_super_res_base,
            super_res::cancel_super_res
        ])
        .build(context)
        .expect("Lumen failed to start")
        .run(move |app, event| match event {
            tauri::RunEvent::Ready => {
                file_open::ready(app);
                match &startup_action {
                    file_open::LaunchAction::OpenFiles(paths) => {
                        file_open::open_paths(app.clone(), paths.clone());
                    }
                    file_open::LaunchAction::ImportSource(_) => {
                        file_open::emit_pending_import(app);
                    }
                    file_open::LaunchAction::ShowManager => {}
                }
            }
            #[cfg(target_os = "macos")]
            tauri::RunEvent::Opened { urls } => {
                let paths = urls
                    .into_iter()
                    .filter_map(|url| url.to_file_path().ok())
                    .collect();
                file_open::request(app, paths);
            }
            tauri::RunEvent::WindowEvent {
                label,
                event: tauri::WindowEvent::Destroyed,
                ..
            } => {
                viewer::destroyed(app, &label);
            }
            _ => {}
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn review_requires_a_matching_non_production_tauri_identifier() {
        let review = "app.nebulume.review.20261212";
        let production = "app.nebulume.desktop";
        assert!(verify_build_identifier(production, None).is_ok());
        assert!(verify_build_identifier(review, Some(review)).is_ok());
        assert!(verify_build_identifier(review, None).is_err());
        assert!(verify_build_identifier(production, Some(review)).is_err());
        assert!(verify_build_identifier(production, Some(production)).is_err());
        assert!(verify_build_identifier(review, Some("app.nebulume.review.1")).is_err());
        assert!(verify_build_identifier("", Some("")).is_err());
    }

    #[test]
    fn review_ignores_inherited_catalog_and_rejects_directory_overrides() {
        let default = PathBuf::from("review");
        let inherited = || Some(PathBuf::from("real-catalog"));
        assert_eq!(
            catalog_dir(default.clone(), inherited(), Some(default.clone())).unwrap(),
            default
        );
        assert!(catalog_dir("real-catalog".into(), inherited(), Some(default.clone())).is_err());
        assert_eq!(
            catalog_dir(default, inherited(), None).unwrap(),
            PathBuf::from("real-catalog")
        );
    }
}
