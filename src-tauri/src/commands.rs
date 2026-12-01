//! The commands the UI calls. All are `async` and run their blocking work off the main thread: a sync Tauri
//! command would freeze the window.

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use windows_capture::graphics_capture_api::GraphicsCaptureApi;

use crate::crop::{icon_free_rect, icons_local, IconCrop, Rect};
use crate::error::{AppError, ErrorKind};
use crate::ffmpeg;
use crate::job::{self, JobEnv, JobEvent, JobHandle, JobRequest};
use crate::portable;
use crate::win;
use crate::preview::{self, PreviewFlags, PreviewHandle};
use crate::settings::{self, Settings};
use crate::we::{self, WallpaperInfo};
use crate::win::desktop::{self, TargetKind};
use crate::win::icons;
use crate::win::monitors::{self, Monitor};

/// Preview cadence: 4 fps.
const PREVIEW_INTERVAL: Duration = Duration::from_millis(250);
const ICON_SCAN_TIMEOUT_MS: u32 = 2000;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Lock order: `job` before `preview`. Anything that touches both takes them in that order.
#[derive(Default)]
pub struct AppState {
    pub preview: Mutex<Option<PreviewHandle>>,
    pub job: Mutex<Option<JobHandle>>,
    /// The located ffmpeg and its version line. Only a success is cached, so installing ffmpeg and pressing
    /// Refresh works without a restart.
    pub ffmpeg: Mutex<Option<Result<(PathBuf, String), AppError>>>,
    /// The file the last finished job wrote. `reveal` shows this one: the UI never supplies a path to open.
    pub last_output: Mutex<Option<PathBuf>>,
}

impl AppState {
    /// Locates ffmpeg (once) and reads its version.
    pub fn ffmpeg(&self) -> Result<(PathBuf, String), AppError> {
        let mut cached = lock(&self.ffmpeg);
        if let Some(Ok(found)) = cached.as_ref() {
            if found.0.is_file() {
                return Ok(found.clone());
            }
        }
        let found = ffmpeg::locate().and_then(|p| ffmpeg::version(&p).map(|v| (p, v)));
        *cached = Some(found.clone());
        found
    }

    /// Starts the preview unless one is already running. Refused while a job runs: the job owns the desktop capture.
    ///
    /// Takes `job` then `preview` (the order `start_job_with` uses) and keeps both until the handle is stored, so
    /// a job can't start in between. A preview whose capture ended by itself (Explorer restarted, resolution
    /// changed) counts as no preview: it is reaped and replaced.
    pub fn start_preview_with(&self, start: impl FnOnce() -> Result<PreviewHandle, AppError>) -> Result<(), AppError> {
        let job = lock(&self.job);
        if job.as_ref().is_some_and(|h| !h.is_finished()) {
            return Err(AppError::busy());
        }
        let mut slot = lock(&self.preview);
        if slot.as_ref().is_some_and(|p| !p.is_finished()) {
            return Ok(());
        }
        if let Some(dead) = slot.take() {
            preview::stop(dead);
        }
        *slot = Some(start()?);
        Ok(())
    }

    /// Starts a job exclusively. The job lock is held from the busy check until the new handle is stored, so two
    /// racing calls can't both pass the check; the preview is stopped inside that window (it shares the desktop
    /// capture) and `spawn` runs last, so a refused start never disturbs the preview.
    pub fn start_job_with(&self, spawn: impl FnOnce() -> JobHandle) -> Result<(), AppError> {
        let mut job = lock(&self.job);
        match job.take() {
            Some(h) if !h.is_finished() => {
                *job = Some(h);
                return Err(AppError::busy());
            }
            Some(h) => h.join(),
            None => {}
        }
        if let Some(p) = lock(&self.preview).take() {
            preview::stop(p);
        }
        *job = Some(spawn());
        Ok(())
    }

    /// Cancels the running job and waits up to `wait` for it to end, then stops the preview. Used on exit.
    pub fn shutdown(&self, wait: Duration) {
        if let Some(h) = lock(&self.job).take() {
            h.cancel();
            let end = Instant::now() + wait;
            while !h.is_finished() && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(20));
            }
            if h.is_finished() {
                h.join();
            }
        }
        if let Some(p) = lock(&self.preview).take() {
            preview::stop(p);
        }
    }
}

/// `%TEMP%\we-grab`, where clip jobs keep their scratch files.
pub fn temp_root() -> PathBuf {
    std::env::temp_dir().join("we-grab")
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T, AppError> + Send + 'static) -> Result<T, AppError> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| AppError::new(ErrorKind::Io, "A background task failed.").detail(e.to_string()))?
}

// ---------------------------------------------------------------------------------------------------------------
// Desktop state
// ---------------------------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum IconCropView {
    Clean,
    Unknown,
    /// `rect` is monitor-local; `icons` counts the desktop icons on this monitor.
    Crop { rect: Rect, fraction: f32, icons: u32 },
    /// Icons leave no free area: a capture falls back to the whole monitor.
    Covered { icons: u32 },
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MonitorView {
    pub id: String,
    pub index: u32,
    /// `M1 · Monitor-A`
    pub label: String,
    pub rect: Rect,
    pub primary: bool,
    pub dpi: u32,
    /// A Wallpaper Engine window sits on this monitor.
    pub we_active: bool,
    pub wallpaper: Option<WallpaperInfo>,
    pub icon_crop: IconCropView,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopState {
    pub monitors: Vec<MonitorView>,
    pub virtual_rect: Rect,
    pub we_running: bool,
    pub warnings: Vec<String>,
    pub capture_supported: bool,
    pub ffmpeg: Option<String>,
    pub ffmpeg_error: Option<AppError>,
    pub we_fps: Option<u32>,
}

fn union(mons: &[Monitor]) -> Rect {
    let Some(first) = mons.first() else { return Rect::default() };
    mons.iter().skip(1).fold(first.rect, |u, m| {
        let (x, y) = (u.x.min(m.rect.x), u.y.min(m.rect.y));
        Rect::new(x, y, u.right().max(m.rect.right()) - x, u.bottom().max(m.rect.bottom()) - y)
    })
}

fn label(m: &Monitor) -> String {
    format!("M{} · {}", m.index, m.friendly.as_deref().unwrap_or(&m.gdi_name))
}

/// Everything the UI needs to draw the monitor panel. Nothing here fails the call: a missing piece degrades to a
/// warning or an empty field, so the window always has something to show.
fn build_desktop(state: &AppState) -> DesktopState {
    let mut warnings: Vec<String> = Vec::new();
    let mut push = |w: String| {
        if !warnings.contains(&w) {
            warnings.push(w);
        }
    };

    if let Some(w) = portable::warning() {
        push(w.to_string());
    }

    let (ffmpeg_version, ffmpeg_error) = match state.ffmpeg() {
        Ok((_, v)) => (Some(v), None),
        Err(e) => (None, Some(e)),
    };
    let mons = monitors::enumerate();
    let desk = match desktop::discover() {
        Ok(d) => Some(d),
        Err(e) => {
            push(e.message);
            None
        }
    };

    let cfg = desk
        .as_ref()
        .and_then(|d| we::find_install(d.we_pid))
        .or_else(|| we::find_install(None))
        .and_then(|i| we::read_config(&i.config).ok());
    if let Some(cfg) = &cfg {
        if desk.as_ref().is_some_and(|d| !d.wpe.is_empty()) {
            for w in we::playback_warnings(&cfg.playback) {
                push(w);
            }
        }
    }

    // One UIA scan serves every monitor.
    let mut scan = None;
    let mut crops_known = false;
    if let Some(d) = &desk {
        if d.target.kind == TargetKind::WorkerW {
            push("Legacy desktop layout: capturing the wallpaper window directly (untested).".to_string());
            crops_known = true; // a WorkerW target never shows icons
        } else if !d.icons_visible {
            crops_known = true;
        } else if let Some(lv) = d.listview {
            let s = icons::icon_rects(lv, ICON_SCAN_TIMEOUT_MS);
            if let Some(w) = &s.warning {
                push(w.clone());
            } else {
                crops_known = true;
            }
            scan = Some(s);
        }
    }

    let views: Vec<MonitorView> = mons
        .iter()
        .map(|m| {
            let icon_crop = match (&desk, &scan) {
                _ if !crops_known => IconCropView::Unknown,
                (Some(_), Some(s)) => {
                    let local = icons_local(m.rect, &s.rects);
                    let pad = (6.0 * m.dpi as f64 / 96.0).round() as i32;
                    match icon_free_rect(m.rect.w, m.rect.h, &local, pad) {
                        IconCrop::Clean => IconCropView::Clean,
                        IconCrop::Crop { rect, fraction } => IconCropView::Crop { rect, fraction, icons: local.len() as u32 },
                        IconCrop::Covered => IconCropView::Covered { icons: local.len() as u32 },
                    }
                }
                _ => IconCropView::Clean,
            };
            MonitorView {
                id: m.id.clone(),
                index: m.index,
                label: label(m),
                rect: m.rect,
                primary: m.primary,
                dpi: m.dpi,
                we_active: desk.as_ref().is_some_and(|d| d.wpe.iter().any(|w| w.rect.intersects(&m.rect))),
                wallpaper: cfg.as_ref().and_then(|c| we::wallpaper_for(c, m, &mons)),
                icon_crop,
            }
        })
        .collect();

    DesktopState {
        virtual_rect: union(&mons),
        monitors: views,
        we_running: desk.as_ref().is_some_and(|d| !d.wpe.is_empty()),
        warnings,
        capture_supported: GraphicsCaptureApi::is_supported().unwrap_or(false),
        ffmpeg: ffmpeg_version,
        ffmpeg_error,
        we_fps: cfg.as_ref().and_then(|c| c.fps),
    }
}

#[tauri::command]
pub async fn get_desktop(app: AppHandle) -> Result<DesktopState, AppError> {
    blocking(move || Ok(build_desktop(&app.state::<AppState>()))).await
}

// ---------------------------------------------------------------------------------------------------------------
// Preview
// ---------------------------------------------------------------------------------------------------------------

/// Idempotent while a preview is running; restarts one that ended by itself. Refused (`Busy`) while a job runs.
#[tauri::command]
pub async fn preview_start(app: AppHandle, max_width: u32) -> Result<(), AppError> {
    blocking(move || {
        let state = app.state::<AppState>();
        state.start_preview_with(|| {
            let d = desktop::discover()?;
            let mons = monitors::enumerate();
            let flags = PreviewFlags {
                app: app.clone(),
                monitors: mons.iter().map(|m| (m.id.clone(), m.rect)).collect(),
                target_rect: d.target.rect,
                max_w: max_width.clamp(64, 1024),
                interval: PREVIEW_INTERVAL,
                stopping: Default::default(),
            };
            preview::start(&d.target, flags)
        })
    })
    .await
}

#[tauri::command]
pub async fn preview_stop(app: AppHandle) -> Result<(), AppError> {
    blocking(move || {
        let taken = lock(&app.state::<AppState>().preview).take();
        if let Some(p) = taken {
            preview::stop(p);
        }
        Ok(())
    })
    .await
}

// ---------------------------------------------------------------------------------------------------------------
// Jobs
// ---------------------------------------------------------------------------------------------------------------

#[tauri::command]
pub async fn start_job(app: AppHandle, req: JobRequest) -> Result<(), AppError> {
    blocking(move || {
        let state = app.state::<AppState>();
        job::validate(&req)?;
        let (ffmpeg, _) = state.ffmpeg()?;
        let sink_app = app.clone();
        // The job takes over the desktop capture: `start_job_with` stops the preview.
        state.start_job_with(move || {
            job::spawn(req, JobEnv { ffmpeg, temp_root: temp_root() }, move |e| {
                // Remember the file before the UI hears about it, so "Show in folder" has something to show.
                if let JobEvent::Done { path, .. } = &e {
                    *lock(&sink_app.state::<AppState>().last_output) = Some(PathBuf::from(path));
                }
                let _ = sink_app.emit("job", &e);
            })
        })
    })
    .await
}

#[tauri::command]
pub async fn cancel_job(app: AppHandle) -> Result<(), AppError> {
    blocking(move || {
        if let Some(h) = lock(&app.state::<AppState>().job).as_ref() {
            h.cancel();
        }
        Ok(())
    })
    .await
}

// ---------------------------------------------------------------------------------------------------------------
// Settings and files
// ---------------------------------------------------------------------------------------------------------------

/// The saved settings with the default output folder filled in.
#[tauri::command]
pub async fn get_settings(app: AppHandle) -> Result<Settings, AppError> {
    blocking(move || {
        let mut s = settings::load(&app);
        if s.out_dir.is_none() {
            s.out_dir = settings::default_out_dir(&app);
        }
        Ok(s)
    })
    .await
}

#[tauri::command]
pub async fn save_settings(app: AppHandle, settings: Settings) -> Result<(), AppError> {
    blocking(move || settings::save(&app, &settings)).await
}

/// Shows the last finished job's output file in Explorer. The path is never taken from the UI.
#[tauri::command]
pub async fn reveal(app: AppHandle) -> Result<(), AppError> {
    blocking(move || {
        let path = lock(&app.state::<AppState>().last_output).clone();
        match path {
            Some(p) if p.is_file() => Ok(win::reveal_in_explorer(&p)?),
            Some(p) => Err(AppError::new(ErrorKind::Io, format!("{} no longer exists.", p.display()))),
            None => Err(AppError::new(ErrorKind::Invalid, "Nothing has been saved yet.")),
        }
    })
    .await
}

/// Opens the saved output folder (the default one when none is saved), creating it first.
#[tauri::command]
pub async fn open_dir(app: AppHandle) -> Result<(), AppError> {
    blocking(move || {
        let mut s = settings::load(&app);
        let out = s.out_dir.take().or_else(|| settings::default_out_dir(&app)).unwrap_or_default();
        let dir = job::validate_out_dir(&out)?;
        std::fs::create_dir_all(&dir)?;
        Ok(win::open_dir(&dir)?)
    })
    .await
}

#[tauri::command]
pub async fn open_licenses(app: AppHandle) -> Result<(), AppError> {
    blocking(move || {
        let dir = app
            .path()
            .resource_dir()
            .map_err(|e| AppError::new(ErrorKind::Io, "Couldn't find the license folder.").detail(e.to_string()))?
            .join("licenses");
        Ok(win::open_dir(&dir)?)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Barrier};

    fn mon(id: &str, x: i32, y: i32, w: i32, h: i32, friendly: Option<&str>) -> Monitor {
        Monitor {
            id: id.into(),
            gdi_name: r"\\.\DISPLAY1".into(),
            friendly: friendly.map(str::to_string),
            rect: Rect::new(x, y, w, h),
            primary: x == 0 && y == 0,
            dpi: 96,
            index: 1,
        }
    }

    #[test]
    fn the_virtual_rect_spans_every_monitor_including_negative_ones() {
        assert_eq!(union(&[]), Rect::default());
        let m = [mon("a", -2560, 0, 2560, 1440, None), mon("b", 0, 0, 2560, 1440, None)];
        assert_eq!(union(&m), Rect::new(-2560, 0, 5120, 1440));
        let stacked = [mon("a", 0, 0, 1920, 1080, None), mon("b", 100, -1080, 2560, 1080, None)];
        assert_eq!(union(&stacked), Rect::new(0, -1080, 2660, 2160));
    }

    #[test]
    fn labels_prefer_the_friendly_name() {
        assert_eq!(label(&mon("a", 0, 0, 1, 1, Some("Monitor-A"))), "M1 · Monitor-A");
        assert_eq!(label(&mon("a", 0, 0, 1, 1, None)), r"M1 · \\.\DISPLAY1");
    }

    #[test]
    fn views_use_the_ui_json_shape() {
        let clean = serde_json::to_value(IconCropView::Clean).unwrap();
        assert_eq!(clean["state"], "clean");
        let crop = serde_json::to_value(IconCropView::Crop { rect: Rect::new(1, 2, 3, 4), fraction: 0.5, icons: 7 }).unwrap();
        assert_eq!((crop["state"].as_str(), crop["icons"].as_u64()), (Some("crop"), Some(7)));
        assert_eq!(crop["rect"]["w"], 3);
        assert_eq!(serde_json::to_value(IconCropView::Unknown).unwrap()["state"], "unknown");
        let covered = serde_json::to_value(IconCropView::Covered { icons: 4 }).unwrap();
        assert_eq!((covered["state"].as_str(), covered["icons"].as_u64()), (Some("covered"), Some(4)));
    }

    #[test]
    fn shutdown_with_nothing_running_returns_at_once() {
        let state = AppState::default();
        let t = Instant::now();
        state.shutdown(Duration::from_secs(2));
        assert!(t.elapsed() < Duration::from_millis(500));
        assert!(lock(&state.job).is_none());
    }

    /// A job thread that runs until `release` is set.
    fn parked_job(release: &Arc<AtomicBool>) -> JobHandle {
        let release = release.clone();
        JobHandle::from_thread(std::thread::spawn(move || {
            while !release.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(5));
            }
        }))
    }

    #[test]
    fn racing_start_jobs_start_exactly_one_job() {
        let state = Arc::new(AppState::default());
        let release = Arc::new(AtomicBool::new(false));
        let spawned = Arc::new(AtomicUsize::new(0));
        let gate = Arc::new(Barrier::new(8));
        let threads: Vec<_> = (0..8)
            .map(|_| {
                let (state, release, spawned, gate) = (state.clone(), release.clone(), spawned.clone(), gate.clone());
                std::thread::spawn(move || {
                    gate.wait();
                    state.start_job_with(|| {
                        spawned.fetch_add(1, Ordering::SeqCst);
                        // Widen the window between "check" and "store" that the old code left open.
                        std::thread::sleep(Duration::from_millis(30));
                        parked_job(&release)
                    })
                })
            })
            .collect();
        let results: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
        assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1, "exactly one start wins");
        assert_eq!(spawned.load(Ordering::SeqCst), 1, "only the winner spawns a job");
        assert!(results.iter().filter_map(|r| r.as_ref().err()).all(|e| e.kind == ErrorKind::Busy));

        // Once the job has ended, the next start is accepted (and reaps the old handle).
        release.store(true, Ordering::Relaxed);
        let h = lock(&state.job).take().expect("the winner's handle is stored");
        h.join();
        let again = Arc::new(AtomicBool::new(true));
        state.start_job_with(|| parked_job(&again)).expect("a finished job doesn't block a new one");
        state.shutdown(Duration::from_secs(2));
    }

    #[test]
    fn preview_start_is_refused_while_a_job_runs() {
        let state = AppState::default();
        let release = Arc::new(AtomicBool::new(false));
        state.start_job_with(|| parked_job(&release)).unwrap();
        let mut started = false;
        let e = state
            .start_preview_with(|| {
                started = true;
                Err(AppError::busy())
            })
            .unwrap_err();
        assert_eq!(e.kind, ErrorKind::Busy);
        assert!(!started, "the preview must not even try to start");
        release.store(true, Ordering::Relaxed);
        state.shutdown(Duration::from_secs(2));
    }
}
