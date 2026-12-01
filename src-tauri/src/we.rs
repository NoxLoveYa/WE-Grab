//! Wallpaper Engine: install location, `config.json`, wallpaper titles and playback settings. Read-only.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::Value;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

use crate::error::{AppError, ErrorKind};
use crate::win::monitors::Monitor;
use crate::win::{process_image_path, reg_string};

const WE_APP_ID: &str = "431960";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WeInstall {
    pub dir: PathBuf,
    pub config: PathBuf,
}

fn install_in(dir: &Path) -> Option<WeInstall> {
    let config = dir.join("config.json");
    config.is_file().then(|| WeInstall { dir: dir.to_path_buf(), config })
}

/// WE's install dir: the running process first, then every Steam library. Nothing is hardcoded.
pub fn find_install(we_pid: Option<u32>) -> Option<WeInstall> {
    if let Some(found) = we_pid
        .and_then(process_image_path)
        .and_then(|img| img.parent().and_then(install_in))
    {
        return Some(found);
    }

    let roots = [
        reg_string(HKEY_CURRENT_USER, r"Software\Valve\Steam", "SteamPath"),
        reg_string(HKEY_LOCAL_MACHINE, r"SOFTWARE\WOW6432Node\Valve\Steam", "InstallPath"),
    ];
    for root in roots.into_iter().flatten() {
        let root = PathBuf::from(root.replace('/', "\\"));
        let vdf = std::fs::read_to_string(root.join("steamapps").join("libraryfolders.vdf")).unwrap_or_default();
        let libs = std::iter::once(root.clone()).chain(parse_library_paths(&vdf));
        for lib in libs {
            if let Some(found) = install_in(&lib.join("steamapps").join("common").join("wallpaper_engine")) {
                return Some(found);
            }
        }
    }
    None
}

/// Library paths from `libraryfolders.vdf`, the one that lists Wallpaper Engine (app 431960) first.
pub fn parse_library_paths(vdf: &str) -> Vec<PathBuf> {
    let mut libs: Vec<(PathBuf, bool)> = Vec::new();
    for line in vdf.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("\"path\"") {
            let rest = rest.trim();
            if let Some(value) = rest.strip_prefix('"').and_then(|r| r.strip_suffix('"')) {
                libs.push((PathBuf::from(value.replace("\\\\", "\\")), false));
            }
        } else if line.starts_with(&format!("\"{WE_APP_ID}\"")) {
            if let Some(last) = libs.last_mut() {
                last.1 = true;
            }
        }
    }
    let (with_we, without): (Vec<_>, Vec<_>) = libs.into_iter().partition(|(_, has)| *has);
    with_we.into_iter().chain(without).map(|(p, _)| p).collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Playback {
    pub maximized: String,
    pub fullscreen: String,
    pub focus: String,
}

impl Default for Playback {
    fn default() -> Self {
        let run = || "run".to_string();
        Self { maximized: run(), fullscreen: run(), focus: run() }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WeConfig {
    pub user: String,
    /// `N` from `MonitorN` → wallpaper file.
    pub selected: BTreeMap<u32, PathBuf>,
    /// Normalized device path → `monitormap[..].location`.
    pub locations: HashMap<String, u32>,
    pub playback: Playback,
    pub fps: Option<u32>,
}

fn normalize(path: &str) -> String {
    path.to_lowercase().replace('\\', "/")
}

/// The config user: the top-level keys with a wallpaper selection; the Steam auto-login user wins a tie.
fn pick_user(candidates: &[String], auto_login: Option<&str>) -> Option<String> {
    auto_login
        .and_then(|a| candidates.iter().find(|c| c.eq_ignore_ascii_case(a)))
        .or_else(|| candidates.first())
        .cloned()
}

pub fn read_config(path: &Path) -> Result<WeConfig, AppError> {
    let text = std::fs::read_to_string(path)?;
    let root: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| {
        AppError::new(ErrorKind::Invalid, "Wallpaper Engine's config.json couldn't be read.").detail(e.to_string())
    })?;
    config_from_value(&root, reg_string(HKEY_CURRENT_USER, r"Software\Valve\Steam", "AutoLoginUser").as_deref())
}

fn config_from_value(root: &Value, auto_login: Option<&str>) -> Result<WeConfig, AppError> {
    let no_user = || AppError::new(ErrorKind::Invalid, "Wallpaper Engine's config.json has no wallpaper selection.");
    let obj = root.as_object().ok_or_else(no_user)?;
    let candidates: Vec<String> = obj
        .iter()
        .filter(|(k, v)| {
            !k.starts_with('?') && v.pointer("/general/wallpaperconfig/selectedwallpapers").is_some_and(Value::is_object)
        })
        .map(|(k, _)| k.clone())
        .collect();
    let user = pick_user(&candidates, auto_login).ok_or_else(no_user)?;
    let u = &obj[&user];

    let selected = u["general"]["wallpaperconfig"]["selectedwallpapers"]
        .as_object()
        .map(|m| {
            m.iter()
                .filter_map(|(k, v)| {
                    let n = k.strip_prefix("Monitor")?.parse::<u32>().ok()?;
                    Some((n, PathBuf::from(v["file"].as_str()?)))
                })
                .collect()
        })
        .unwrap_or_default();

    let settings = &u["general"]["user"];
    let locations = settings["monitormap"]
        .as_object()
        .map(|m| {
            m.iter()
                .filter_map(|(k, v)| Some((normalize(k), u32::try_from(v["location"].as_u64()?).ok()?)))
                .collect()
        })
        .unwrap_or_default();

    let mode = |key: &str| settings[key].as_str().unwrap_or("run").to_string();
    Ok(WeConfig {
        user,
        selected,
        locations,
        playback: Playback {
            maximized: mode("playbackmaximized"),
            fullscreen: mode("playbackfullscreen"),
            focus: mode("playbackfocus"),
        },
        fps: settings["fps"].as_u64().and_then(|f| u32::try_from(f).ok()),
    })
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WallpaperInfo {
    pub title: String,
    pub kind: Option<String>,
    pub file: String,
}

/// Title and type from the `project.json` next to the wallpaper file. The title falls back to the folder name.
pub fn wallpaper_info(file: &Path) -> Option<WallpaperInfo> {
    let dir = file.parent()?;
    let project: Option<Value> =
        std::fs::read_to_string(dir.join("project.json")).ok().and_then(|t| serde_json::from_str(t.trim_start_matches('\u{feff}')).ok());
    let from_project = |key: &str| {
        project
            .as_ref()
            .and_then(|p| p[key].as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    let title = from_project("title").or_else(|| dir.file_name().map(|n| n.to_string_lossy().into_owned()))?;
    Some(WallpaperInfo { title, kind: from_project("type"), file: file.to_string_lossy().into_owned() })
}

/// The wallpaper shown on `mon`. The device-path → `MonitorN` mapping is a heuristic (see the plan, §15).
pub fn wallpaper_for(cfg: &WeConfig, mon: &Monitor, all: &[Monitor]) -> Option<WallpaperInfo> {
    let n = cfg.locations.get(&normalize(&mon.id)).copied().unwrap_or_else(|| {
        if mon.primary {
            return 0;
        }
        let mut others: Vec<&Monitor> = all.iter().filter(|m| !m.primary).collect();
        others.sort_by_key(|m| m.index);
        1 + others.iter().position(|m| m.id == mon.id).unwrap_or(0) as u32
    });
    let file = cfg.selected.get(&n).or_else(|| (cfg.selected.len() == 1).then(|| cfg.selected.values().next()).flatten())?;
    wallpaper_info(file)
}

/// One line per playback setting that is not `run`: WE would freeze the wallpaper and the clip.
pub fn playback_warnings(p: &Playback) -> Vec<String> {
    let mut out = Vec::new();
    if p.focus != "run" {
        out.push(
            "Wallpaper Engine pauses when another app is focused, including WE-Grab. Click the desktop or another \
             monitor's empty area after pressing Record."
                .to_string(),
        );
    }
    for (value, what) in [(&p.maximized, "maximized"), (&p.fullscreen, "fullscreen")] {
        if value != "run" {
            out.push(format!(
                "Wallpaper Engine pauses while an app is {what}. Restore such windows or the clip will freeze."
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crop::Rect;

    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("fixtures").join(name)
    }

    fn load(name: &str) -> WeConfig {
        let text = std::fs::read_to_string(fixture(name)).unwrap();
        config_from_value(&serde_json::from_str(&text).unwrap(), None).unwrap()
    }

    fn mon(id: &str, x: i32, primary: bool, index: u32) -> Monitor {
        Monitor {
            id: id.to_string(),
            gdi_name: format!("\\\\.\\DISPLAY{index}"),
            friendly: None,
            rect: Rect::new(x, 0, 2560, 1440),
            primary,
            dpi: 96,
            index,
        }
    }

    const PRIMARY: &str = r"\\?\DISPLAY#DEF5678#1&1&0&UID2#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}";
    const SECONDARY: &str = r"\\?\DISPLAY#ABC1234#1&1&0&UID1#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}";

    #[test]
    fn parses_the_clone_layout_config() {
        let cfg = read_config(&fixture("we_config.json")).unwrap();
        assert_eq!(cfg.user, "Tester");
        assert_eq!(cfg.selected.len(), 1);
        assert!(cfg.selected[&0].to_string_lossy().ends_with("1234567890/scene.pkg"));
        assert_eq!(cfg.locations.len(), 2);
        assert_eq!(cfg.locations[&normalize(PRIMARY)], 0);
        assert_eq!(cfg.locations[&normalize(SECONDARY)], 1);
        assert_eq!(cfg.playback, Playback::default());
        assert_eq!(cfg.fps, Some(60));
    }

    #[test]
    fn missing_playback_keys_mean_run_and_other_keys_are_ignored() {
        let cfg = load("we_config_individual.json");
        assert_eq!(cfg.playback.maximized, "pause");
        assert_eq!(cfg.playback.fullscreen, "stop");
        assert_eq!(cfg.playback.focus, "run");
        assert_eq!(cfg.fps, None);
    }

    #[test]
    fn user_choice_prefers_the_steam_login() {
        let c = vec!["Alice".to_string(), "Bob".to_string()];
        assert_eq!(pick_user(&c, Some("bob")).as_deref(), Some("Bob"));
        assert_eq!(pick_user(&c, Some("carol")).as_deref(), Some("Alice"));
        assert_eq!(pick_user(&c, None).as_deref(), Some("Alice"));
        assert_eq!(pick_user(&[], Some("bob")), None);
    }

    #[test]
    fn config_without_a_selection_is_invalid() {
        let v: Value = serde_json::json!({ "?installdirectory": "C:/x", "Bob": { "general": {} } });
        assert_eq!(config_from_value(&v, None).unwrap_err().kind, ErrorKind::Invalid);
        let e = read_config(&fixture("libraryfolders.vdf")).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Invalid, "not JSON");
        let e = read_config(&fixture("nope.json")).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Io);
    }

    #[test]
    fn library_paths_put_the_wallpaper_engine_library_first() {
        let vdf = std::fs::read_to_string(fixture("libraryfolders.vdf")).unwrap();
        let libs = parse_library_paths(&vdf);
        assert_eq!(libs, vec![PathBuf::from(r"D:\SteamLibrary"), PathBuf::from(r"C:\Program Files (x86)\Steam")]);
        assert!(parse_library_paths("").is_empty());
    }

    #[test]
    fn clone_layout_gives_both_monitors_the_single_wallpaper() {
        let cfg = load("we_config.json");
        let all = [mon(SECONDARY, -2560, false, 1), mon(PRIMARY, 0, true, 2)];
        for m in &all {
            let w = wallpaper_for(&cfg, m, &all).expect("wallpaper");
            assert_eq!(w.title, "1234567890", "no project.json next to the fixture file: folder name");
        }
    }

    #[test]
    fn individual_layout_maps_by_location() {
        let cfg = load("we_config_individual.json");
        let all = [mon(SECONDARY, -2560, false, 1), mon(PRIMARY, 0, true, 2)];
        let title = |m: &Monitor| wallpaper_for(&cfg, m, &all).unwrap().title;
        assert_eq!(title(&all[1]), "zero");
        assert_eq!(title(&all[0]), "one");
    }

    #[test]
    fn unknown_device_path_falls_back_to_primary_then_index_order() {
        let cfg = load("we_config_individual.json");
        let all = [mon("GHOST-A", -2560, false, 1), mon("GHOST-B", 0, true, 2), mon("GHOST-C", 2560, false, 3)];
        let title = |m: &Monitor| wallpaper_for(&cfg, m, &all).unwrap().title;
        assert_eq!(title(&all[1]), "zero");
        assert_eq!(title(&all[0]), "one");
        // Monitor2 isn't selected and there are two entries: no guess
        assert!(wallpaper_for(&cfg, &all[2], &all).is_none());
    }

    #[test]
    fn wallpaper_info_reads_project_json() {
        let dir = std::env::temp_dir().join(format!("wegrab-we-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("scene.pkg");
        std::fs::write(dir.join("project.json"), "\u{feff}{ \"title\": \"Miku: Monitoring?\", \"type\": \"scene\" }").unwrap();
        let info = wallpaper_info(&file).unwrap();
        assert_eq!(info.title, "Miku: Monitoring?");
        assert_eq!(info.kind.as_deref(), Some("scene"));

        std::fs::write(dir.join("project.json"), "{ \"title\": \"  \" }").unwrap();
        let info = wallpaper_info(&file).unwrap();
        assert_eq!(info.title, dir.file_name().unwrap().to_string_lossy());
        assert_eq!(info.kind, None);

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn playback_warnings_list_only_non_run_settings() {
        assert!(playback_warnings(&Playback::default()).is_empty());
        let p = Playback { maximized: "pause".into(), fullscreen: "run".into(), focus: "pause".into() };
        let w = playback_warnings(&p);
        assert_eq!(w.len(), 2);
        assert!(w[0].contains("focused"));
        assert!(w[1].contains("maximized"));
        let all = Playback { maximized: "stop".into(), fullscreen: "stop".into(), focus: "stop".into() };
        assert_eq!(playback_warnings(&all).len(), 3);
    }

    #[test]
    fn find_install_finds_a_running_or_installed_we() {
        // Not asserting presence (CI may have no WE); only that it never panics and a hit holds a config.json.
        if let Some(i) = find_install(None) {
            assert!(i.config.is_file());
        }
    }
}
