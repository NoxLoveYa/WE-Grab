pub mod capture;
pub mod crop;
pub mod error;
pub mod ffmpeg;
pub mod job;
pub mod naming;
pub mod pacer;
pub mod we;
pub mod win;

use tauri::{AppHandle, Manager};

fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

pub fn run() {
    // The manifest sets this for the real app; calling it keeps every entry point (tests, tools) consistent.
    win::ensure_dpi_aware();

    let builder = tauri::Builder::default();
    // A second launch should surface the running window. Debug builds skip this so `tauri dev`
    // still works while an installed copy is running.
    #[cfg(not(debug_assertions))]
    let builder = builder.plugin(tauri_plugin_single_instance::init(|app, _, _| show_main(app)));

    builder
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            // The window starts hidden (tauri.conf.json) and is shown once the app is ready.
            show_main(app.handle());
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running WE-Grab");
}
