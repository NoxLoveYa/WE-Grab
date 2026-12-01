//! One error type for every command and job. `kind` drives the UI, `message` is shown to the user.

use serde::Serialize;

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ErrorKind {
    WeNotRunning,
    NoDesktopWindow,
    CaptureUnsupported,
    CaptureFailed,
    NoFrames,
    DisplayChanged,
    FfmpegMissing,
    FfmpegFailed,
    DiskFull,
    Busy,
    Invalid,
    Io,
}

#[derive(Debug, Clone, Serialize, thiserror::Error)]
#[error("{message}")]
pub struct AppError {
    pub kind: ErrorKind,
    pub message: String,
    pub detail: Option<String>,
}

impl AppError {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self { kind, message: message.into(), detail: None }
    }

    pub fn detail(mut self, d: impl Into<String>) -> Self {
        self.detail = Some(d.into());
        self
    }

    pub fn we_not_running() -> Self {
        Self::new(ErrorKind::WeNotRunning, "Wallpaper Engine isn't running. Start it, then press Refresh.")
    }

    pub fn no_desktop_window() -> Self {
        Self::new(ErrorKind::NoDesktopWindow, "Couldn't find the desktop window (Progman). Is Explorer running?")
    }

    pub fn capture_unsupported() -> Self {
        Self::new(
            ErrorKind::CaptureUnsupported,
            "Windows refused to capture the desktop. WE-Grab needs Windows 11 24H2 or newer.",
        )
    }

    pub fn capture_failed(detail: impl Into<String>) -> Self {
        let detail = detail.into();
        Self::new(ErrorKind::CaptureFailed, format!("Desktop capture failed: {detail}")).detail(detail)
    }

    pub fn no_frames() -> Self {
        Self::new(ErrorKind::NoFrames, "No frames came from the desktop for 3 s. Is the screen off or locked?")
    }

    pub fn display_changed() -> Self {
        Self::new(
            ErrorKind::DisplayChanged,
            "The display layout changed during capture. Press Refresh and try again.",
        )
    }

    pub fn ffmpeg_missing() -> Self {
        Self::new(
            ErrorKind::FfmpegMissing,
            "The bundled ffmpeg is missing. Reinstall WE-Grab (dev: npm run fetch-ffmpeg).",
        )
    }

    pub fn busy() -> Self {
        Self::new(ErrorKind::Busy, "A capture is already running.")
    }
}

const ERROR_HANDLE_DISK_FULL: i32 = 39;
const ERROR_DISK_FULL: i32 = 112;

impl From<std::io::Error> for AppError {
    fn from(e: std::io::Error) -> Self {
        match e.raw_os_error() {
            Some(ERROR_DISK_FULL | ERROR_HANDLE_DISK_FULL) => {
                Self::new(ErrorKind::DiskFull, "The disk is full.").detail(e.to_string())
            }
            _ => Self::new(ErrorKind::Io, e.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disk_full_errors_map_to_disk_full() {
        for code in [112, 39] {
            let e: AppError = std::io::Error::from_raw_os_error(code).into();
            assert_eq!(e.kind, ErrorKind::DiskFull);
        }
        let e: AppError = std::io::Error::from_raw_os_error(5).into();
        assert_eq!(e.kind, ErrorKind::Io);
    }

    #[test]
    fn kind_serializes_camel_case() {
        assert_eq!(serde_json::to_string(&ErrorKind::WeNotRunning).unwrap(), "\"weNotRunning\"");
        let e = AppError::capture_failed("boom");
        assert_eq!(e.message, "Desktop capture failed: boom");
        assert_eq!(e.detail.as_deref(), Some("boom"));
    }
}
