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
        let message = if cfg!(debug_assertions) {
            "ffmpeg.exe is missing next to we-grab.exe. Reinstall or re-extract WE-Grab. (dev: npm run fetch-ffmpeg)"
        } else {
            "ffmpeg.exe is missing next to we-grab.exe. Reinstall or re-extract WE-Grab."
        };
        Self::new(ErrorKind::FfmpegMissing, message)
    }

    pub fn busy() -> Self {
        Self::new(ErrorKind::Busy, "A capture is already running.")
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Invalid, message)
    }

    /// `message` names the first stderr line; `detail` holds the last 20.
    pub fn ffmpeg_failed(stderr: &[String], exit_code: Option<i32>) -> Self {
        let first = stderr.first().map(|l| l.trim().to_string()).filter(|l| !l.is_empty());
        let message = match (first, exit_code) {
            (Some(line), _) => format!("ffmpeg failed: {line}"),
            (None, Some(code)) => format!("ffmpeg failed: exit code {code}"),
            (None, None) => "ffmpeg failed: it was terminated".to_string(),
        };
        let tail = &stderr[stderr.len().saturating_sub(20)..];
        let err = Self::new(ErrorKind::FfmpegFailed, message);
        if tail.is_empty() {
            err
        } else {
            err.detail(tail.join("\n"))
        }
    }

    /// `drive` is `C:` (or empty when the path has no drive letter).
    pub fn disk_full(drive: &str, need_bytes: u64, free_bytes: u64) -> Self {
        const GB: f64 = 1_000_000_000.0;
        let place = if drive.is_empty() { "the output drive".to_string() } else { format!("drive {drive}") };
        Self::new(
            ErrorKind::DiskFull,
            format!(
                "Not enough disk space on {place} (need about {:.1} GB, {:.1} GB free).",
                need_bytes as f64 / GB,
                free_bytes as f64 / GB
            ),
        )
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
    fn ffmpeg_failed_quotes_the_first_line_and_keeps_the_last_twenty() {
        let lines: Vec<String> = (1..=30).map(|i| format!("line {i}")).collect();
        let e = AppError::ffmpeg_failed(&lines, Some(1));
        assert_eq!(e.kind, ErrorKind::FfmpegFailed);
        assert_eq!(e.message, "ffmpeg failed: line 1");
        let detail = e.detail.unwrap();
        assert_eq!(detail.lines().count(), 20);
        assert!(detail.starts_with("line 11") && detail.ends_with("line 30"));
        assert_eq!(AppError::ffmpeg_failed(&[], Some(3)).message, "ffmpeg failed: exit code 3");
        assert!(AppError::ffmpeg_failed(&[], None).detail.is_none());
    }

    #[test]
    fn disk_full_names_the_drive_and_sizes() {
        let e = AppError::disk_full("C:", 2_500_000_000, 1_200_000_000);
        assert_eq!(e.kind, ErrorKind::DiskFull);
        assert_eq!(e.message, "Not enough disk space on drive C: (need about 2.5 GB, 1.2 GB free).");
        assert!(AppError::disk_full("", 1, 0).message.starts_with("Not enough disk space on the output drive"));
    }

    #[test]
    fn kind_serializes_camel_case() {
        assert_eq!(serde_json::to_string(&ErrorKind::WeNotRunning).unwrap(), "\"weNotRunning\"");
        let e = AppError::capture_failed("boom");
        assert_eq!(e.message, "Desktop capture failed: boom");
        assert_eq!(e.detail.as_deref(), Some("boom"));
    }
}
