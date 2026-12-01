//! The app's persisted settings: `%APPDATA%\io.github.noxloveya.wegrab\settings.json`, written by Rust.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};

use crate::error::{AppError, ErrorKind};
use crate::job::{Dither, Format, Kind, Scale};

const FILE_NAME: &str = "settings.json";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    /// `None` means `<Videos>\WE-Grab`; `get_settings` fills it in.
    pub out_dir: Option<String>,
    pub monitor_id: Option<String>,
    pub kind: Kind,
    pub still_format: Format,
    pub clip_format: Format,
    pub jpg_quality: u8,
    pub webp_quality: u8,
    pub webp_lossless: bool,
    pub mp4_crf: u8,
    pub webm_crf: u8,
    pub gif_colors: u16,
    pub gif_dither: Dither,
    pub gif_fps: u32,
    pub duration_s: f32,
    pub fps: u32,
    pub scale: Scale,
    pub custom_width: u32,
    pub loop_enabled: bool,
    pub fade_s: f32,
    pub crop_icons: bool,
    pub open_when_done: bool,
    pub live_preview: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            out_dir: None,
            monitor_id: None,
            kind: Kind::Clip,
            still_format: Format::Png,
            clip_format: Format::Mp4,
            jpg_quality: 92,
            webp_quality: 90,
            webp_lossless: false,
            mp4_crf: 18,
            webm_crf: 28,
            gif_colors: 256,
            gif_dither: Dither::Sierra,
            gif_fps: 20,
            duration_s: 10.0,
            fps: 30,
            scale: Scale::Native,
            custom_width: 1280,
            loop_enabled: false,
            fade_s: 1.0,
            crop_icons: true,
            open_when_done: true,
            live_preview: true,
        }
    }
}

impl Settings {
    /// Pulls every value back into what the UI offers, so a hand-edited or old file can't produce a request the job
    /// would reject. A format of the wrong kind falls back to the default for that kind.
    pub fn normalized(mut self) -> Self {
        let d = Settings::default();
        if self.still_format.kind() != Kind::Still {
            self.still_format = d.still_format;
        }
        if self.clip_format.kind() != Kind::Clip {
            self.clip_format = d.clip_format;
        }
        self.jpg_quality = self.jpg_quality.clamp(50, 100);
        self.webp_quality = self.webp_quality.clamp(50, 100);
        self.mp4_crf = self.mp4_crf.clamp(12, 30);
        self.webm_crf = self.webm_crf.clamp(15, 50);
        self.gif_colors = self.gif_colors.clamp(32, 256);
        if ![10, 20, 25, 50].contains(&self.gif_fps) {
            self.gif_fps = d.gif_fps;
        }
        if ![24, 30, 60].contains(&self.fps) {
            self.fps = d.fps;
        }
        self.duration_s = if self.duration_s.is_finite() { self.duration_s.clamp(1.0, 60.0) } else { d.duration_s };
        self.fade_s = if self.fade_s.is_finite() { self.fade_s.clamp(0.2, 3.0) } else { d.fade_s };
        self.custom_width = self.custom_width.clamp(320, 7680);
        self.scale = match self.scale {
            Scale::Height { value } if value != 720 && value != 1080 => Scale::Native,
            Scale::Width { value } => Scale::Width { value: value.clamp(320, 7680) },
            s => s,
        };
        self.out_dir = self.out_dir.filter(|p| !p.trim().is_empty());
        self.monitor_id = self.monitor_id.filter(|p| !p.is_empty());
        self
    }
}

/// `<Videos>\WE-Grab`, the default output folder.
pub fn default_out_dir(app: &AppHandle) -> Option<String> {
    let videos = app.path().video_dir().ok()?;
    Some(videos.join("WE-Grab").to_string_lossy().into_owned())
}

fn file_path(app: &AppHandle) -> Result<PathBuf, AppError> {
    let dir = app
        .path()
        .app_config_dir()
        .map_err(|e| AppError::new(ErrorKind::Io, "Couldn't find the settings folder.").detail(e.to_string()))?;
    Ok(dir.join(FILE_NAME))
}

/// Reads `path`; a missing or corrupt file gives the defaults.
pub fn load_from(path: &Path) -> Settings {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str::<Settings>(t.trim_start_matches('\u{feff}')).ok())
        .unwrap_or_default()
        .normalized()
}

/// Writes `settings.json.tmp` next to `path`, then renames it over `path`, so a crash never leaves half a file.
pub fn save_to(path: &Path, s: &Settings) -> Result<(), AppError> {
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let json = serde_json::to_string_pretty(&s.clone().normalized())
        .map_err(|e| AppError::new(ErrorKind::Io, "Couldn't encode the settings.").detail(e.to_string()))?;
    let tmp = dir.join(format!("{FILE_NAME}.tmp"));
    std::fs::write(&tmp, json)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })?;
    Ok(())
}

pub fn load(app: &AppHandle) -> Settings {
    file_path(app).map(|p| load_from(&p)).unwrap_or_default()
}

pub fn save(app: &AppHandle, s: &Settings) -> Result<(), AppError> {
    save_to(&file_path(app)?, s)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("wegrab-settings-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn empty_json_gives_the_defaults_and_unknown_fields_are_ignored() {
        let s: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(s, Settings::default());
        let s: Settings = serde_json::from_str(r#"{"mp4Crf":20,"somethingNew":true}"#).unwrap();
        assert_eq!(s.mp4_crf, 20);
        assert_eq!(s.fps, 30, "other fields keep their defaults");
    }

    #[test]
    fn defaults_follow_the_plan() {
        let s = Settings::default();
        assert_eq!((s.kind, s.still_format, s.clip_format), (Kind::Clip, Format::Png, Format::Mp4));
        assert_eq!((s.jpg_quality, s.webp_quality, s.mp4_crf, s.webm_crf), (92, 90, 18, 28));
        assert_eq!((s.gif_colors, s.gif_fps, s.fps), (256, 20, 30));
        assert_eq!((s.duration_s, s.fade_s, s.custom_width), (10.0, 1.0, 1280));
        assert!(s.crop_icons && s.open_when_done && s.live_preview && !s.loop_enabled && !s.webp_lossless);
        assert_eq!((s.scale, s.gif_dither), (Scale::Native, Dither::Sierra));
    }

    #[test]
    fn the_ui_json_shape_round_trips() {
        let json = r#"{"outDir":"C:\\v","monitorId":"m1","kind":"still","stillFormat":"webp","clipFormat":"gif",
            "scale":{"mode":"width","value":1280},"gifDither":"bayer","loopEnabled":true}"#;
        let s: Settings = serde_json::from_str(json).unwrap();
        assert_eq!((s.kind, s.still_format, s.clip_format), (Kind::Still, Format::Webp, Format::Gif));
        assert_eq!(s.scale, Scale::Width { value: 1280 });
        let back = serde_json::to_value(&s).unwrap();
        assert_eq!(back["scale"]["mode"], "width");
        assert_eq!(back["outDir"], "C:\\v");
        assert_eq!(back["gifDither"], "bayer");
    }

    #[test]
    fn normalizing_pulls_values_into_range() {
        let s = Settings {
            still_format: Format::Mp4,
            clip_format: Format::Png,
            jpg_quality: 10,
            mp4_crf: 99,
            webm_crf: 1,
            gif_colors: 4,
            gif_fps: 30,
            fps: 25,
            duration_s: 500.0,
            fade_s: f32::NAN,
            custom_width: 99_999,
            scale: Scale::Height { value: 900 },
            out_dir: Some("  ".into()),
            ..Settings::default()
        }
        .normalized();
        assert_eq!((s.still_format, s.clip_format), (Format::Png, Format::Mp4));
        assert_eq!((s.jpg_quality, s.mp4_crf, s.webm_crf, s.gif_colors), (50, 30, 15, 32));
        assert_eq!((s.gif_fps, s.fps, s.duration_s, s.fade_s, s.custom_width), (20, 30, 60.0, 1.0, 7680));
        assert_eq!((s.scale, s.out_dir), (Scale::Native, None));
        let w = Settings { scale: Scale::Width { value: 10 }, ..Settings::default() }.normalized();
        assert_eq!(w.scale, Scale::Width { value: 320 });
        assert_eq!(Settings::default().normalized(), Settings::default());
    }

    #[test]
    fn save_then_load_survives_and_leaves_no_temp_file() {
        let dir = temp("roundtrip");
        let path = dir.join("nested").join("settings.json");
        let s = Settings { mp4_crf: 22, monitor_id: Some("abc".into()), out_dir: Some(r"D:\clips".into()), ..Settings::default() };
        save_to(&path, &s).unwrap();
        assert_eq!(load_from(&path), s);
        assert!(!path.with_file_name("settings.json.tmp").exists());
        // overwriting replaces the file
        save_to(&path, &Settings { mp4_crf: 14, ..s.clone() }).unwrap();
        assert_eq!(load_from(&path).mp4_crf, 14);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_missing_or_corrupt_file_gives_the_defaults() {
        let dir = temp("corrupt");
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(load_from(&dir.join("nope.json")), Settings::default());
        let bad = dir.join("settings.json");
        std::fs::write(&bad, "{ not json").unwrap();
        assert_eq!(load_from(&bad), Settings::default());
        std::fs::write(&bad, r#"{"kind":"banana"}"#).unwrap();
        assert_eq!(load_from(&bad), Settings::default());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
