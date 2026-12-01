//! Portable mode: a file named `portable` (or a folder named `data`) next to `we-grab.exe` keeps everything the app
//! stores beside the exe: settings in `data\settings.json` and WebView2's user data in `data\webview`. Nothing is
//! written to `%APPDATA%` then. If `data\` can't be written (a read-only drive), the app falls back to the normal
//! locations and tells the user.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mode {
    /// No marker: the usual `%APPDATA%` / WebView2 default folders.
    Installed,
    /// Everything lives in this folder (`<exe dir>\data`).
    Portable { data: PathBuf },
    /// Portable was asked for but `data\` isn't writable. Same storage as `Installed`, plus a warning for the UI.
    Fallback { warning: String },
}

/// Checks the marker next to the exe and, when portable is on, that `data\webview` exists and can be written to.
pub fn resolve(exe_dir: &Path) -> Mode {
    let data = exe_dir.join("data");
    if !exe_dir.join("portable").is_file() && !data.is_dir() {
        return Mode::Installed;
    }
    match prepare(&data) {
        Ok(()) => Mode::Portable { data },
        Err(e) => Mode::Fallback {
            warning: format!(
                "Portable mode: {} isn't writable ({e}). Settings and browser data are stored in %APPDATA% instead.",
                data.display()
            ),
        },
    }
}

fn prepare(data: &Path) -> io::Result<()> {
    std::fs::create_dir_all(data.join("webview"))?;
    let probe = data.join(format!(".write-test-{}", std::process::id()));
    std::fs::write(&probe, b"")?;
    std::fs::remove_file(&probe)
}

static MODE: OnceLock<Mode> = OnceLock::new();

/// Decides the mode once, from the folder of the running exe.
pub fn init() -> &'static Mode {
    MODE.get_or_init(|| match std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)) {
        Some(dir) => resolve(&dir),
        None => Mode::Installed,
    })
}

/// `<exe dir>\data` in portable mode.
pub fn data_dir() -> Option<&'static Path> {
    match init() {
        Mode::Portable { data } => Some(data),
        _ => None,
    }
}

/// Why portable mode was asked for but isn't active.
pub fn warning() -> Option<&'static str> {
    match init() {
        Mode::Fallback { warning } => Some(warning),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("wegrab-portable-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn no_marker_means_installed() {
        let dir = temp("none");
        assert_eq!(resolve(&dir), Mode::Installed);
        assert!(!dir.join("data").exists(), "nothing is created without a marker");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_portable_file_turns_it_on_and_creates_the_data_folder() {
        let dir = temp("file");
        std::fs::write(dir.join("portable"), b"").unwrap();
        assert_eq!(resolve(&dir), Mode::Portable { data: dir.join("data") });
        assert!(dir.join("data").join("webview").is_dir());
        assert!(std::fs::read_dir(dir.join("data")).unwrap().all(|e| e.unwrap().file_name() == "webview"), "the probe file is gone");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_existing_data_folder_turns_it_on_without_a_marker() {
        let dir = temp("folder");
        std::fs::create_dir(dir.join("data")).unwrap();
        assert_eq!(resolve(&dir), Mode::Portable { data: dir.join("data") });
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_unwritable_data_folder_falls_back_with_a_warning() {
        let dir = temp("blocked");
        std::fs::write(dir.join("portable"), b"").unwrap();
        std::fs::write(dir.join("data"), b"a file where the folder should be").unwrap();
        match resolve(&dir) {
            Mode::Fallback { warning } => assert!(warning.starts_with("Portable mode:") && warning.contains("%APPDATA%"), "{warning}"),
            other => panic!("expected a fallback, got {other:?}"),
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
