pub mod capture;
pub mod commands;
pub mod crop;
pub mod error;
pub mod ffmpeg;
pub mod job;
pub mod naming;
pub mod pacer;
pub mod portable;
pub mod preview;
pub mod settings;
pub mod we;
pub mod win;

use std::time::Duration;

use tauri::{AppHandle, Manager, RunEvent};

use commands::AppState;

/// How long exit waits for a cancelled job to clean up before giving up on it.
const EXIT_JOB_WAIT: Duration = Duration::from_secs(2);

fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

/// Deletes `%TEMP%\we-grab\job-*`. They only exist after a crash: a finished or cancelled job removes its own.
/// Release builds run a single instance, so no live job can be hit.
fn clean_stale_temp() {
    let Ok(entries) = std::fs::read_dir(commands::temp_root()) else { return };
    for e in entries.flatten() {
        if e.file_name().to_string_lossy().starts_with("job-") {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

pub fn run() {
    // The manifest sets this for the real app; calling it keeps every entry point (tests, tools) consistent.
    win::ensure_dpi_aware();
    clean_stale_temp();

    // Portable mode keeps WebView2's profile beside the exe. The variable overrides whatever folder Tauri passes, and
    // must be set before the first webview exists (still single-threaded here).
    if let Some(data) = portable::data_dir() {
        std::env::set_var("WEBVIEW2_USER_DATA_FOLDER", data.join("webview"));
    }

    let builder = tauri::Builder::default();
    // A second launch should surface the running window. Debug builds skip this so `tauri dev`
    // still works while an installed copy is running.
    #[cfg(not(debug_assertions))]
    let builder = builder.plugin(tauri_plugin_single_instance::init(|app, _, _| show_main(app)));

    builder
        .plugin(tauri_plugin_dialog::init())
        .manage(AppState::default())
        .setup(|app| {
            // The window starts hidden (tauri.conf.json) and is shown once the app is ready.
            show_main(app.handle());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_desktop,
            commands::preview_start,
            commands::preview_stop,
            commands::start_job,
            commands::cancel_job,
            commands::get_settings,
            commands::save_settings,
            commands::reveal,
            commands::open_dir,
            commands::open_licenses,
        ])
        .build(tauri::generate_context!())
        .expect("error while building WE-Grab")
        .run(|app, event| {
            // Cancel the job (which kills ffmpeg and deletes its temp files) and stop the sessions before exiting.
            // Both events are handled: either can be the one that arrives, and the shutdown is idempotent.
            if matches!(event, RunEvent::ExitRequested { .. } | RunEvent::Exit) {
                app.state::<AppState>().shutdown(EXIT_JOB_WAIT);
            }
        });
}
