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
use std::sync::Arc;
use tauri::{Manager, State};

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
    command: String,
    params: Value,
) -> Result<Value, CommandError> {
    let service = Arc::clone(service.inner());
    tauri::async_runtime::spawn_blocking(move || service.execute(&command, params))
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
    let startup_action = file_open::parse_launch_action(std::env::args_os().skip(1));
    let open_files_only = matches!(startup_action, file_open::LaunchAction::OpenFiles(_));
    let startup_import = match &startup_action {
        file_open::LaunchAction::ImportSource(path) => Some(path.clone()),
        _ => None,
    };
    preview_protocol::register(tauri::Builder::default())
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
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .setup(move |app| {
            let data_dir = std::env::var_os("NEBULUME_DATA_DIR")
                .map(std::path::PathBuf::from)
                .unwrap_or(app.path().app_local_data_dir()?);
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
            drop::classify_dropped,
            pregenerate::pregenerate_previews,
            watch::watch_libraries,
            cli_bridge::cli_status,
            cli_bridge::cli_install_path,
            cli_bridge::cli_uninstall_path,
            cli_bridge::cli_export_skill,
            cli_bridge::cli_probe,
            super_res::prepare_super_res_base,
            super_res::cancel_super_res
        ])
        .build(tauri::generate_context!())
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
