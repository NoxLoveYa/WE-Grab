//! One capture job: discover the desktop, record or grab, encode, name and clean up. No Tauri here, so tests
//! can drive it; the app wraps `spawn` and forwards the events.

use std::cell::Cell;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::capture::{CaptureStats, FrameRef, Session, SessionOpts, Shared};
use crate::crop::{icon_free_rect, icons_local, to_capture_space, IconCrop, Rect};
use crate::error::{AppError, ErrorKind};
use crate::ffmpeg::{self, ChildSlot, ClipSpec, Proc, StillSpec};
use crate::naming;
use crate::pacer;
use crate::we;
use crate::win::desktop::{self, CaptureTarget, TargetKind};
use crate::win::{self, icons, monitors};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// ---------------------------------------------------------------------------------------------------------------
// Request and events
// ---------------------------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Still,
    Clip,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Format {
    Png,
    Jpg,
    Webp,
    Webm,
    Mp4,
    Gif,
    Mkv,
}

impl Format {
    pub fn kind(self) -> Kind {
        match self {
            Format::Png | Format::Jpg | Format::Webp => Kind::Still,
            _ => Kind::Clip,
        }
    }

    pub fn ext(self) -> &'static str {
        match self {
            Format::Png => "png",
            Format::Jpg => "jpg",
            Format::Webp => "webp",
            Format::Webm => "webm",
            Format::Mp4 => "mp4",
            Format::Gif => "gif",
            Format::Mkv => "mkv",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Dither {
    Sierra,
    Bayer,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "camelCase")]
pub enum Scale {
    Native,
    Height { value: u32 },
    Width { value: u32 },
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobRequest {
    pub monitor_id: String,
    pub kind: Kind,
    pub format: Format,
    /// JPG/WebP quality, or the CRF of MP4/WebM.
    pub quality: u8,
    pub webp_lossless: bool,
    pub gif_colors: u16,
    pub gif_dither: Dither,
    /// Clips only, 1..=60.
    pub duration_s: f32,
    pub fps: u32,
    pub scale: Scale,
    pub loop_fade_s: Option<f32>,
    pub crop_icons: bool,
    pub out_dir: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Phase {
    Preparing,
    Capturing,
    Encoding,
    Finalizing,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum JobEvent {
    Progress {
        phase: Phase,
        elapsed_ms: u64,
        frames: u64,
        frames_total: u64,
        percent: f32,
        repeated: u64,
        late: u64,
        dropped: u64,
    },
    Done {
        path: String,
        bytes: u64,
        width: u32,
        height: u32,
        frames: u64,
        warnings: Vec<String>,
    },
    Failed {
        error: AppError,
    },
    Cancelled,
}

#[derive(Debug, Clone)]
pub struct JobDone {
    pub path: PathBuf,
    pub bytes: u64,
    pub width: u32,
    pub height: u32,
    pub frames: u64,
    pub warnings: Vec<String>,
}

impl From<JobDone> for JobEvent {
    fn from(d: JobDone) -> Self {
        JobEvent::Done {
            path: d.path.to_string_lossy().into_owned(),
            bytes: d.bytes,
            width: d.width,
            height: d.height,
            frames: d.frames,
            warnings: d.warnings,
        }
    }
}

/// Why a job did not finish.
#[derive(Debug, Clone)]
pub enum JobError {
    Cancelled,
    Failed(AppError),
}

impl From<AppError> for JobError {
    fn from(e: AppError) -> Self {
        JobError::Failed(e)
    }
}

impl From<std::io::Error> for JobError {
    fn from(e: std::io::Error) -> Self {
        JobError::Failed(e.into())
    }
}

pub struct JobEnv {
    pub ffmpeg: PathBuf,
    /// Scratch space for clips: `%TEMP%\we-grab`.
    pub temp_root: PathBuf,
}

// ---------------------------------------------------------------------------------------------------------------
// Pure helpers
// ---------------------------------------------------------------------------------------------------------------

const ALLOWED_FPS: [u32; 3] = [24, 30, 60];
const ALLOWED_GIF_FPS: [u32; 4] = [10, 20, 25, 50];
const DISK_MARGIN: u64 = 512_000_000;
/// While recording, the temp volume must keep at least this much free.
const DISK_FLOOR: u64 = 256_000_000;
/// Recording is 70 % of a clip's progress bar, encoding the rest.
const CAPTURE_SHARE: f32 = 70.0;
/// Of the encoding share, the GIF palette pass takes this part.
const GIF_PALETTE_SHARE: f32 = 0.4;

/// An output folder must be a local absolute path like `C:\Videos`. Relative paths would resolve against whatever the
/// working directory is, and UNC / device paths (`\\server\share`, `\\?\…`) reach places this app has no business in.
pub fn validate_out_dir(dir: &str) -> Result<PathBuf, AppError> {
    if dir.trim().is_empty() {
        return Err(AppError::invalid("Invalid request: no output folder."));
    }
    let path = PathBuf::from(dir);
    if dir.starts_with(r"\\") || dir.starts_with("//") || !path.is_absolute() {
        return Err(AppError::invalid(
            r"The output folder must be a local absolute path such as C:\Videos (network and relative paths aren't supported).",
        ));
    }
    Ok(path)
}

/// Rejects anything outside the ranges the UI offers.
pub fn validate(req: &JobRequest) -> Result<(), AppError> {
    let bad = |what: &str| Err(AppError::invalid(format!("Invalid request: {what}.")));
    if req.format.kind() != req.kind {
        return bad("the format doesn't match the kind");
    }
    validate_out_dir(&req.out_dir)?;
    let q = req.quality;
    match req.format {
        Format::Jpg | Format::Webp if !(50..=100).contains(&q) => return bad("quality must be 50-100"),
        Format::Mp4 if !(12..=30).contains(&q) => return bad("MP4 CRF must be 12-30"),
        Format::Webm if !(15..=50).contains(&q) => return bad("WebM CRF must be 15-50"),
        Format::Gif if !(32..=256).contains(&req.gif_colors) => return bad("GIF colours must be 32-256"),
        _ => {}
    }
    match req.scale {
        Scale::Height { value } if value != 720 && value != 1080 => return bad("height must be 720 or 1080"),
        Scale::Width { value } if !(320..=7680).contains(&value) => return bad("width must be 320-7680"),
        _ => {}
    }
    if req.kind == Kind::Clip {
        if !(1.0..=60.0).contains(&req.duration_s) {
            return bad("duration must be 1-60 s");
        }
        let fps_ok = if req.format == Format::Gif { ALLOWED_GIF_FPS.contains(&req.fps) } else { ALLOWED_FPS.contains(&req.fps) };
        if !fps_ok {
            return bad("fps isn't one of the offered values");
        }
        if let Some(f) = req.loop_fade_s {
            if !(0.2..=3.0f32.min(req.duration_s / 2.0)).contains(&f) {
                return bad("the crossfade must be 0.2 s up to 3 s and half the duration");
            }
        }
    }
    Ok(())
}

/// `(N, K)`: output frames, and extra recorded frames for the loop crossfade. A still is `(1, 0)`.
pub fn frame_counts(req: &JobRequest) -> (u64, u64) {
    if req.kind == Kind::Still {
        return (1, 0);
    }
    let n = ((req.duration_s as f64 * req.fps as f64).round() as u64).max(1);
    let k = req.loop_fade_s.map_or(0, |f| ((f as f64 * req.fps as f64).round() as u64).clamp(1, n.saturating_sub(1)));
    (n, k)
}

fn even(x: f64) -> u32 {
    let x = x.round() as i64;
    (x - x % 2).max(2) as u32
}

/// The scaled size, or `None` to keep the source size. Never upscales; always even.
pub fn output_size(w: u32, h: u32, scale: &Scale) -> Option<(u32, u32)> {
    match *scale {
        Scale::Native => None,
        Scale::Height { value: t } => (h > t).then(|| (even(w as f64 * t as f64 / h as f64), t - t % 2)),
        Scale::Width { value: t } => (w > t).then(|| (even(t as f64), even(h as f64 * t as f64 / w as f64))),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiskNeed {
    /// Stage-1 temp file.
    pub temp: u64,
    /// The final file.
    pub out: u64,
}

/// Expected disk use, from the plan's bytes-per-pixel estimates. `(w, h)` is the capture size, `(ow, oh)` the output.
pub fn disk_need(format: Format, (w, h): (u32, u32), (ow, oh): (u32, u32), n: u64, k: u64) -> DiskNeed {
    let px = |w: u32, h: u32| w as u64 * h as u64;
    match format {
        Format::Png | Format::Jpg | Format::Webp => DiskNeed { temp: 0, out: px(ow, oh) * 4 },
        Format::Mkv => DiskNeed { temp: px(w, h) * (n + k) / 2, out: px(ow, oh) * n * 3 / 2 },
        Format::Gif => DiskNeed { temp: px(w, h) * (n + k) / 2, out: px(ow, oh) * n * 3 / 10 },
        Format::Mp4 | Format::Webm => DiskNeed { temp: px(w, h) * (n + k) / 2, out: px(ow, oh) * n / 20 },
    }
}

/// `C:` for `C:\x\y`; empty when the path has no drive.
fn drive_of(p: &Path) -> String {
    match p.components().next() {
        Some(std::path::Component::Prefix(pre)) => pre.as_os_str().to_string_lossy().to_uppercase(),
        _ => String::new(),
    }
}

/// Checks both drives (one check when they are the same) against the need plus a margin.
pub fn preflight_disk(
    temp_dir: &Path,
    out_dir: &Path,
    need: DiskNeed,
    free: impl Fn(&Path) -> std::io::Result<u64>,
) -> Result<(), AppError> {
    let (td, od) = (drive_of(temp_dir), drive_of(out_dir));
    let checks: Vec<(&Path, String, u64)> = if need.temp == 0 {
        vec![(out_dir, od, need.out)]
    } else if td == od {
        vec![(out_dir, od, need.temp + need.out)]
    } else {
        vec![(temp_dir, td, need.temp), (out_dir, od, need.out)]
    };
    for (path, drive, bytes) in checks {
        let needed = bytes + DISK_MARGIN;
        // An unreadable free-space figure must not block the job; ffmpeg's own error still catches a full disk.
        if let Ok(have) = free(path) {
            if have < needed {
                return Err(AppError::disk_full(&drive, needed, have));
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------------------------
// Cleanup and progress reporting
// ---------------------------------------------------------------------------------------------------------------

/// Deletes the temp dir and the `.partial` file on every exit path. ffmpeg is gone by then (`Proc` kills on drop,
/// and locals declared later drop first), so nothing holds the files.
struct Cleanup {
    tmp: Option<PathBuf>,
    partial: Option<PathBuf>,
}

fn remove_with_retry(f: impl Fn() -> std::io::Result<()>) {
    for _ in 0..10 {
        match f() {
            Ok(()) => return,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

impl Cleanup {
    fn run(&mut self) {
        if let Some(p) = self.partial.take() {
            remove_with_retry(|| std::fs::remove_file(&p));
        }
        if let Some(t) = self.tmp.take() {
            remove_with_retry(|| std::fs::remove_dir_all(&t));
        }
    }
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        self.run();
    }
}

#[derive(Clone, Copy, Default)]
struct Counters {
    repeated: u64,
    late: u64,
    dropped: u64,
}

struct Reporter<'a> {
    sink: &'a dyn Fn(JobEvent),
    started: Instant,
    counters: Cell<Counters>,
}

impl Reporter<'_> {
    fn emit(&self, phase: Phase, frames: u64, frames_total: u64, percent: f32) {
        let c = self.counters.get();
        (self.sink)(JobEvent::Progress {
            phase,
            elapsed_ms: self.started.elapsed().as_millis() as u64,
            frames,
            frames_total,
            percent: percent.clamp(0.0, 100.0),
            repeated: c.repeated,
            late: c.late,
            dropped: c.dropped,
        });
    }
}

fn check_cancel(cancel: &AtomicBool) -> Result<(), JobError> {
    if cancel.load(Ordering::Relaxed) {
        Err(JobError::Cancelled)
    } else {
        Ok(())
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Capture start
// ---------------------------------------------------------------------------------------------------------------

pub struct Capture {
    pub session: Session,
    pub shared: Arc<Shared>,
    /// Crop in capture-frame space.
    pub crop: Rect,
    pub warnings: Vec<String>,
}

/// Polls until a frame is published. False on timeout, cancel or a capture error.
fn wait_latest(shared: &Shared, timeout: Duration) -> bool {
    let end = Instant::now() + timeout;
    while shared.latest().is_none() {
        if shared.is_stopped() || Instant::now() >= end {
            return false;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    true
}

/// Starts WGC on the target, reads the frame size, maps `screen_crop` (virtual-desktop px) into the frame and
/// begins publishing frames.
///
/// The first WGC frame only reports the size. A desktop that doesn't change (a paused wallpaper) sends nothing
/// after it, so when no frame follows quickly the session is restarted: its first frame is published right away
/// because the size and the crop are already known.
pub fn start_capture(
    target: &CaptureTarget,
    screen_crop: Rect,
    min_interval: Option<Duration>,
    cancel: &Arc<AtomicBool>,
) -> Result<Capture, AppError> {
    let opts = SessionOpts { target_hwnd: target.hwnd, min_interval };
    let shared = Shared::new(cancel.clone());
    let mut session = Session::start(&opts, shared.clone())?;
    let mut warnings = std::mem::take(&mut session.warnings);

    let (fw, fh) = shared.wait_first_frame(Duration::from_secs(3))?;
    let crop = to_capture_space(screen_crop, target.rect, fw, fh)?;
    shared.set_crop(crop);

    if !wait_latest(&shared, Duration::from_millis(600)) && !shared.is_stopped() {
        drop(session); // joins the capture thread
        session = Session::start(&opts, shared.clone())?;
        warnings.append(&mut session.warnings);
        wait_latest(&shared, Duration::from_secs(2));
    }
    Ok(Capture { session, shared, crop, warnings })
}

// ---------------------------------------------------------------------------------------------------------------
// Running a job
// ---------------------------------------------------------------------------------------------------------------

pub struct JobHandle {
    pub cancel: Arc<AtomicBool>,
    pub thread: JoinHandle<()>,
    child: ChildSlot,
}

impl JobHandle {
    /// A handle for a job thread that has no ffmpeg of its own to kill (the real jobs register theirs in `spawn`).
    pub fn from_thread(thread: JoinHandle<()>) -> Self {
        Self { cancel: Arc::new(AtomicBool::new(false)), thread, child: Arc::new(Mutex::new(None)) }
    }

    /// Sets the flag and kills the running ffmpeg, so the job thread unblocks at once.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
        if let Some(c) = lock(&self.child).as_mut() {
            let _ = c.kill();
        }
    }

    pub fn is_finished(&self) -> bool {
        self.thread.is_finished()
    }

    /// True while an ffmpeg process started by this job is registered (not yet reaped).
    pub fn child_running(&self) -> bool {
        lock(&self.child).is_some()
    }

    pub fn join(self) {
        let _ = self.thread.join();
    }
}

/// Runs the job on its own thread. Exactly one terminal event (`Done`, `Failed` or `Cancelled`) reaches `sink`.
pub fn spawn(req: JobRequest, env: JobEnv, sink: impl Fn(JobEvent) + Send + 'static) -> JobHandle {
    let cancel = Arc::new(AtomicBool::new(false));
    let child: ChildSlot = Arc::new(Mutex::new(None));
    let (c, ch) = (cancel.clone(), child.clone());
    let thread = std::thread::Builder::new()
        .name("job".into())
        .spawn(move || {
            let event = match run_blocking(&req, &env, &c, &ch, &sink) {
                Ok(done) => done.into(),
                Err(JobError::Cancelled) => JobEvent::Cancelled,
                Err(JobError::Failed(error)) => JobEvent::Failed { error },
            };
            sink(event);
        })
        .expect("spawn the job thread");
    JobHandle { cancel, thread, child }
}

struct Prepared {
    target: CaptureTarget,
    /// Crop rect in virtual-desktop px.
    screen_crop: Rect,
    stem: String,
    final_path: PathBuf,
    partial: PathBuf,
    /// Output frames and extra recorded frames for the loop.
    n: u64,
    k: u64,
    need: DiskNeed,
    warnings: Vec<String>,
}

fn prepare(req: &JobRequest, env: &JobEnv) -> Result<Prepared, AppError> {
    if !env.ffmpeg.is_file() {
        return Err(AppError::ffmpeg_missing().detail(format!("{} doesn't exist", env.ffmpeg.display())));
    }
    let mut warnings = Vec::new();

    let d = desktop::discover()?;
    if d.wpe.is_empty() {
        return Err(AppError::we_not_running());
    }
    if d.target.kind == TargetKind::WorkerW {
        warnings.push("Legacy desktop layout: capturing the wallpaper window directly (untested).".to_string());
    }

    let mons = monitors::enumerate();
    let mon = match mons.iter().find(|m| m.id == req.monitor_id) {
        Some(m) => m.clone(),
        None => {
            let fallback = mons.iter().find(|m| m.primary).or(mons.first()).ok_or_else(AppError::display_changed)?;
            warnings.push(format!("The selected monitor wasn't found; using M{}.", fallback.index));
            fallback.clone()
        }
    };

    // Title and playback settings. A config that can't be read only costs the title.
    let mut title = String::new();
    if let Some(cfg) = we::find_install(d.we_pid).and_then(|i| we::read_config(&i.config).ok()) {
        warnings.extend(we::playback_warnings(&cfg.playback));
        title = we::wallpaper_for(&cfg, &mon, &mons).map(|w| w.title).unwrap_or_default();
    }

    // Crop: the monitor, or its largest icon-free area.
    let mut crop_local = Rect::new(0, 0, mon.rect.w & !1, mon.rect.h & !1);
    if req.crop_icons && d.target.kind == TargetKind::Progman && d.icons_visible {
        if let Some(listview) = d.listview {
            let scan = icons::icon_rects(listview, 2000);
            warnings.extend(scan.warning);
            let pad = (6.0 * mon.dpi as f64 / 96.0).round() as i32;
            match icon_free_rect(mon.rect.w, mon.rect.h, &icons_local(mon.rect, &scan.rects), pad) {
                IconCrop::Crop { rect, .. } => crop_local = rect,
                IconCrop::Covered => warnings.push(
                    "Desktop icons cover the whole monitor, so there is no icon-free area: the full monitor was captured, icons included."
                        .to_string(),
                ),
                IconCrop::Clean => {}
            }
        }
    }
    let screen_crop = crop_local.offset(mon.rect.x, mon.rect.y);
    let size = (crop_local.w as u32, crop_local.h as u32);

    let (n, k) = frame_counts(req);
    let out_size = output_size(size.0, size.1, &req.scale).unwrap_or(size);

    let out_dir = validate_out_dir(&req.out_dir)?;
    std::fs::create_dir_all(&out_dir).map_err(|e| {
        let err = AppError::from(e);
        AppError::new(err.kind, format!("Couldn't create the output folder {}: {}", out_dir.display(), err.message))
    })?;
    let stem = naming::file_stem(&title, mon.index, &win::local_timestamp());
    // `unique` also skips names whose `.partial` twin exists, so cleanup never deletes someone else's file.
    let final_path = naming::unique(&out_dir, &stem, req.format.ext());
    let partial = naming::partial_of(&final_path);

    let need = disk_need(req.format, size, out_size, n, k);
    preflight_disk(&env.temp_root, &out_dir, need, win::free_bytes)?;

    Ok(Prepared { target: d.target, screen_crop, stem, final_path, partial, n, k, need, warnings })
}

/// Waits for a frame taken after the crop was set (`seq >= 1`) for up to a second, else uses the newest.
fn pick_still_frame(shared: &Shared, cancel: &AtomicBool) -> Result<FrameRef, JobError> {
    let end = Instant::now() + Duration::from_secs(1);
    loop {
        check_cancel(cancel)?;
        if let Some(e) = shared.error() {
            return Err(e.into());
        }
        let latest = shared.latest();
        if latest.as_ref().is_some_and(|f| f.seq >= 1) || (Instant::now() >= end && latest.is_some()) {
            return latest.ok_or_else(|| AppError::no_frames().into());
        }
        if Instant::now() >= end + Duration::from_secs(2) {
            return Err(AppError::no_frames().into());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Moves the finished file to its final name (a fresh unique one if the name got taken meanwhile).
fn finalize(partial: &Path, final_path: &Path, stem: &str, ext: &str) -> Result<PathBuf, AppError> {
    let dir = final_path.parent().unwrap_or(Path::new("."));
    let mut target = final_path.to_path_buf();
    if target.exists() {
        target = naming::unique(dir, stem, ext);
    }
    std::fs::rename(partial, &target)?;
    Ok(target)
}

pub fn run_blocking(
    req: &JobRequest,
    env: &JobEnv,
    cancel: &Arc<AtomicBool>,
    child: &ChildSlot,
    sink: &dyn Fn(JobEvent),
) -> Result<JobDone, JobError> {
    let mut rep = Reporter { sink, started: Instant::now(), counters: Cell::new(Counters::default()) };
    rep.emit(Phase::Preparing, 0, 0, 0.0);
    validate(req)?;
    check_cancel(cancel)?;
    let prep = prepare(req, env)?;
    check_cancel(cancel)?;

    // Declared first: dropped last, after every `Proc` has killed its ffmpeg.
    let mut cleanup = Cleanup { tmp: None, partial: Some(prep.partial.clone()) };
    let mut warnings = prep.warnings.clone();

    let result = match req.kind {
        Kind::Still => run_still(req, env, &prep, cancel, child, &mut rep, &mut warnings),
        Kind::Clip => run_clip(req, env, &prep, cancel, child, &mut rep, &mut warnings, &mut cleanup),
    };
    let (width, height, frames) = result?;

    rep.emit(Phase::Finalizing, frames, frames, 100.0);
    let path = finalize(&prep.partial, &prep.final_path, &prep.stem, req.format.ext())?;
    cleanup.run();
    let bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    Ok(JobDone { path, bytes, width, height, frames, warnings })
}

fn run_still(
    req: &JobRequest,
    env: &JobEnv,
    prep: &Prepared,
    cancel: &Arc<AtomicBool>,
    child: &ChildSlot,
    rep: &mut Reporter,
    warnings: &mut Vec<String>,
) -> Result<(u32, u32, u64), JobError> {
    let cap = start_capture(&prep.target, prep.screen_crop, None, cancel)?;
    warnings.extend(cap.warnings.iter().cloned());
    let frame = pick_still_frame(&cap.shared, cancel)?;
    cap.session.stop()?;
    check_cancel(cancel)?;

    let (w, h) = (cap.crop.w as u32, cap.crop.h as u32);
    let scale = output_size(w, h, &req.scale);
    let args = ffmpeg::still_args(&StillSpec {
        format: req.format,
        w,
        h,
        quality: req.quality,
        webp_lossless: req.webp_lossless,
        scale,
        out: &prep.partial,
    });
    rep.emit(Phase::Encoding, 0, 1, 50.0);
    let mut proc = Proc::spawn(&env.ffmpeg, &args, true, false, child)?;
    if let Some(mut stdin) = proc.stdin.take() {
        // A write error (ffmpeg died early) is explained by its stderr below.
        let _ = stdin.write_all(&frame.buf).and_then(|_| stdin.flush());
    }
    let exit = proc.wait(cancel, |_| {});
    check_cancel(cancel)?;
    if !exit.success {
        let drive = drive_of(Path::new(&req.out_dir));
        let free = win::free_bytes(Path::new(&req.out_dir)).unwrap_or(0);
        return Err(exit.error(|| AppError::disk_full(&drive, prep.need.out, free)).into());
    }
    let (ow, oh) = scale.unwrap_or((w, h));
    Ok((ow, oh, 1))
}

/// `%TEMP%\we-grab\job-<timestamp>-<pid>`, created fresh (a second job in the same second gets a suffix).
fn make_job_dir(root: &Path) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(root)?;
    let base = format!("job-{}-{}", win::local_timestamp(), std::process::id());
    for i in 1u32.. {
        let dir = root.join(if i == 1 { base.clone() } else { format!("{base}-{i}") });
        match std::fs::create_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    unreachable!("the counter is unbounded")
}

fn pct(part: u64, whole: u64) -> f64 {
    if whole == 0 {
        0.0
    } else {
        part as f64 * 100.0 / whole as f64
    }
}

/// Stage 1: records `total` paced frames into a lossless temp file. Returns the capture size and the stats.
#[allow(clippy::too_many_arguments)]
fn record(
    req: &JobRequest,
    env: &JobEnv,
    prep: &Prepared,
    tmp: &Path,
    cancel: &Arc<AtomicBool>,
    child: &ChildSlot,
    rep: &Reporter,
    warnings: &mut Vec<String>,
) -> Result<(u32, u32), JobError> {
    let total = prep.n + prep.k;
    let period = Duration::from_nanos(1_000_000_000 / req.fps as u64);
    let cap = start_capture(&prep.target, prep.screen_crop, Some(period / 2), cancel)?;
    let Capture { session, shared, crop, warnings: cap_warnings } = cap;
    warnings.extend(cap_warnings);
    let (w, h) = (crop.w as u32, crop.h as u32);
    check_cancel(cancel)?;

    let args = ffmpeg::capture_args(w, h, req.fps, &tmp.join("capture.mkv"));
    let mut proc = Proc::spawn(&env.ffmpeg, &args, true, false, child)?;
    let mut stdin = proc.stdin.take().expect("stdin was requested");
    let (tx, rx) = crossbeam_channel::bounded::<FrameRef>(shared.pool_cap());
    let writer = std::thread::Builder::new()
        .name("frame-writer".into())
        .spawn(move || -> std::io::Result<()> {
            for f in rx.iter() {
                stdin.write_all(&f.buf)?;
            }
            Ok(()) // dropping `stdin` ends ffmpeg's input
        })
        .map_err(|e| AppError::new(ErrorKind::Io, format!("Couldn't start the frame writer: {e}")))?;

    let tmp_drive = drive_of(tmp);
    let mut last_poll = Instant::now();
    let pace = pacer::run_pacer(&shared, req.fps, total, tx, |sent, stats| {
        let CaptureStats { dropped, .. } = shared.stats();
        rep.counters.set(Counters { repeated: stats.repeated, late: stats.late, dropped });
        rep.emit(Phase::Capturing, sent, total, CAPTURE_SHARE * (sent as f32 / total as f32));
        if last_poll.elapsed() >= Duration::from_secs(1) {
            last_poll = Instant::now();
            if let Ok(free) = win::free_bytes(tmp) {
                if free < DISK_FLOOR {
                    shared.fail(AppError::disk_full(&tmp_drive, prep.need.temp + DISK_FLOOR, free));
                }
            }
        }
    });

    // `pace` consumed the sender, so the writer is draining its last frames and then closes ffmpeg's stdin.
    let stopped = session.stop();
    let written = writer.join().unwrap_or_else(|_| Err(std::io::Error::other("the frame writer panicked")));
    let exit = proc.wait(cancel, |_| {});
    check_cancel(cancel)?;

    let free = win::free_bytes(tmp).unwrap_or(0);
    if !exit.success {
        return Err(exit.error(|| AppError::disk_full(&tmp_drive, prep.need.temp, free)).into());
    }
    written?;
    let stats = pace?;
    stopped?;

    let cs = shared.stats();
    rep.counters.set(Counters { repeated: stats.repeated, late: stats.late, dropped: cs.dropped });
    rep.emit(Phase::Capturing, stats.sent, total, CAPTURE_SHARE);
    if cs.changes == 0 {
        warnings.push("The wallpaper didn't change during the recording. Is it paused?".to_string());
    }
    let late = pct(stats.late, total);
    if late > 2.0 {
        warnings.push(format!(
            "{late:.0}% of frames were repeated because encoding couldn't keep up. Try 30 fps or a smaller monitor."
        ));
    }
    Ok((w, h))
}

/// One stage-2 ffmpeg run. Progress fills `span` percent of the bar starting at `base`; `palette` runs report
/// 0 until the single palette frame appears.
#[allow(clippy::too_many_arguments)]
fn encode_pass(
    req: &JobRequest,
    env: &JobEnv,
    prep: &Prepared,
    args: &[String],
    palette: bool,
    (base, span): (f32, f32),
    cancel: &Arc<AtomicBool>,
    child: &ChildSlot,
    rep: &Reporter,
) -> Result<(), JobError> {
    check_cancel(cancel)?;
    let total = prep.n;
    let mut proc = Proc::spawn(&env.ffmpeg, args, false, true, child)?;
    let exit = proc.wait(cancel, |p| {
        let frac = if palette { p.frame.min(1) as f32 } else { (p.frame as f32 / total as f32).min(1.0) };
        rep.emit(Phase::Encoding, if palette { 0 } else { p.frame.min(total) }, total, base + span * frac);
    });
    check_cancel(cancel)?;
    if !exit.success {
        let out_dir = Path::new(&req.out_dir);
        let free = win::free_bytes(out_dir).unwrap_or(0);
        return Err(exit.error(|| AppError::disk_full(&drive_of(out_dir), prep.need.out, free)).into());
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn run_clip(
    req: &JobRequest,
    env: &JobEnv,
    prep: &Prepared,
    cancel: &Arc<AtomicBool>,
    child: &ChildSlot,
    rep: &mut Reporter,
    warnings: &mut Vec<String>,
    cleanup: &mut Cleanup,
) -> Result<(u32, u32, u64), JobError> {
    let tmp = make_job_dir(&env.temp_root).map_err(|e| {
        let err = AppError::from(e);
        AppError::new(err.kind, format!("Couldn't create the temp folder {}: {}", env.temp_root.display(), err.message))
    })?;
    cleanup.tmp = Some(tmp.clone());

    let (w, h) = record(req, env, prep, &tmp, cancel, child, rep, warnings)?;

    let capture = tmp.join("capture.mkv");
    let palette = tmp.join("palette.png");
    let scale = output_size(w, h, &req.scale);
    let spec = ClipSpec {
        format: req.format,
        n: prep.n,
        k: prep.k,
        fps: req.fps,
        scale,
        crf: req.quality,
        gif_colors: req.gif_colors,
        gif_dither: req.gif_dither,
        capture: &capture,
        palette: &palette,
        out: &prep.partial,
    };
    let passes = ffmpeg::encode_passes(&spec);
    let encode_share = 100.0 - CAPTURE_SHARE;
    let shares: Vec<(f32, f32)> = if passes.len() == 2 {
        let a = encode_share * GIF_PALETTE_SHARE;
        vec![(CAPTURE_SHARE, a), (CAPTURE_SHARE + a, encode_share - a)]
    } else {
        vec![(CAPTURE_SHARE, encode_share)]
    };
    rep.emit(Phase::Encoding, 0, prep.n, CAPTURE_SHARE);
    for (i, (args, share)) in passes.iter().zip(shares).enumerate() {
        let palette_pass = passes.len() == 2 && i == 0;
        encode_pass(req, env, prep, args, palette_pass, share, cancel, child, rep)?;
    }

    let (ow, oh) = scale.unwrap_or((w, h));
    Ok((ow, oh, prep.n))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(kind: Kind, format: Format) -> JobRequest {
        JobRequest {
            monitor_id: String::new(),
            kind,
            format,
            quality: 90,
            webp_lossless: false,
            gif_colors: 256,
            gif_dither: Dither::Sierra,
            duration_s: 10.0,
            fps: 30,
            scale: Scale::Native,
            loop_fade_s: None,
            crop_icons: false,
            out_dir: r"C:\out".into(),
        }
    }

    fn clip(format: Format, q: u8) -> JobRequest {
        JobRequest { quality: q, ..req(Kind::Clip, format) }
    }

    #[test]
    fn output_size_never_upscales_and_stays_even() {
        assert_eq!(output_size(2560, 1440, &Scale::Native), None);
        assert_eq!(output_size(2560, 1440, &Scale::Height { value: 1080 }), Some((1920, 1080)));
        assert_eq!(output_size(2560, 1440, &Scale::Height { value: 720 }), Some((1280, 720)));
        assert_eq!(output_size(1920, 1080, &Scale::Height { value: 1080 }), None, "already 1080p");
        assert_eq!(output_size(1280, 720, &Scale::Height { value: 1080 }), None, "no upscaling");
        // odd-ratio crop: width rounds to even
        assert_eq!(output_size(2237, 1258, &Scale::Height { value: 720 }), Some((1280, 720)));
        assert_eq!(output_size(1001, 1001, &Scale::Height { value: 720 }), Some((720, 720)));
        assert_eq!(output_size(2560, 1440, &Scale::Width { value: 1280 }), Some((1280, 720)));
        assert_eq!(output_size(2560, 1440, &Scale::Width { value: 1001 }), Some((1000, 562)));
        assert_eq!(output_size(2560, 1440, &Scale::Width { value: 3000 }), None);
        assert_eq!(output_size(2560, 1440, &Scale::Width { value: 2560 }), None);
        let (w, h) = output_size(2238, 1258, &Scale::Width { value: 320 }).unwrap();
        assert!(w % 2 == 0 && h % 2 == 0 && w == 320 && h == 180);
    }

    #[test]
    fn job_dirs_are_unique_and_cleanup_removes_dir_and_partial() {
        let root = std::env::temp_dir().join(format!("wegrab-jobdir-{}", std::process::id()));
        let a = make_job_dir(&root).unwrap();
        let b = make_job_dir(&root).unwrap();
        assert_ne!(a, b);
        assert!(a.file_name().unwrap().to_string_lossy().starts_with("job-"));
        std::fs::write(a.join("capture.mkv"), b"x").unwrap();
        let partial = root.join("out.partial.mp4");
        std::fs::write(&partial, b"x").unwrap();
        {
            let _c = Cleanup { tmp: Some(a.clone()), partial: Some(partial.clone()) };
        }
        assert!(!a.exists() && !partial.exists(), "dropping the guard removes both");
        assert!(b.exists(), "other job dirs are untouched");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_missing_ffmpeg_fails_before_any_capture_work() {
        let env = JobEnv { ffmpeg: PathBuf::from(r"C:\nope\ffmpeg.exe"), temp_root: std::env::temp_dir() };
        let e = prepare(&req(Kind::Still, Format::Png), &env).err().unwrap();
        assert_eq!(e.kind, ErrorKind::FfmpegMissing);
    }

    #[test]
    fn frame_counts() {
        let mut r = clip(Format::Mp4, 18);
        assert_eq!(super::frame_counts(&r), (300, 0));
        r.loop_fade_s = Some(1.0);
        assert_eq!(super::frame_counts(&r), (300, 30));
        r.duration_s = 2.0;
        r.loop_fade_s = Some(0.5);
        assert_eq!(super::frame_counts(&r), (60, 15));
        r.fps = 24;
        r.duration_s = 1.5;
        assert_eq!(super::frame_counts(&r), (36, 12));
        assert_eq!(super::frame_counts(&req(Kind::Still, Format::Png)), (1, 0));
        let mut s = req(Kind::Still, Format::Png);
        s.loop_fade_s = Some(1.0);
        assert_eq!(super::frame_counts(&s), (1, 0), "a still never loops");
    }

    #[test]
    fn disk_need_follows_the_plan() {
        let n = disk_need(Format::Mp4, (2560, 1440), (2560, 1440), 300, 30);
        assert_eq!(n.temp, 2560 * 1440 * 330 / 2);
        assert_eq!(n.out, 2560 * 1440 * 300 / 20);
        assert_eq!(disk_need(Format::Mkv, (2560, 1440), (1280, 720), 60, 0).out, 1280 * 720 * 60 * 3 / 2);
        assert_eq!(disk_need(Format::Gif, (2560, 1440), (1280, 720), 40, 0).out, 1280 * 720 * 40 * 3 / 10);
        let s = disk_need(Format::Png, (2560, 1440), (2560, 1440), 1, 0);
        assert_eq!((s.temp, s.out), (0, 2560 * 1440 * 4));
    }

    #[test]
    fn preflight_checks_each_drive_or_their_sum() {
        let need = DiskNeed { temp: 1_000_000_000, out: 200_000_000 };
        let t = Path::new(r"C:\tmp");
        // same drive: needs temp + out + margin
        let tight = |_: &Path| Ok(1_600_000_000u64);
        let e = preflight_disk(t, Path::new(r"C:\out"), need, tight).unwrap_err();
        assert_eq!(e.kind, ErrorKind::DiskFull);
        assert_eq!(e.message, "Not enough disk space on drive C: (need about 1.7 GB, 1.6 GB free).");
        assert!(preflight_disk(t, Path::new(r"c:\out"), need, |_| Ok(1_800_000_000)).is_ok());
        // different drives: each against its own need
        let free = |p: &Path| Ok(if p.starts_with("D:") { 600_000_000u64 } else { 2_000_000_000 });
        let e = preflight_disk(t, Path::new(r"D:\out"), need, free).unwrap_err();
        assert!(e.message.contains("drive D:"), "{}", e.message);
        assert!(preflight_disk(t, Path::new(r"D:\out"), need, |p| Ok(if p.starts_with("D:") { 900_000_000 } else { 2_000_000_000 })).is_ok());
        // a still needs no temp
        let still = DiskNeed { temp: 0, out: 14_000_000 };
        assert!(preflight_disk(t, Path::new(r"D:\out"), still, |p| Ok(if p.starts_with("C:") { 0 } else { 600_000_000 })).is_ok());
        // an unreadable free-space figure doesn't block
        assert!(preflight_disk(t, Path::new(r"C:\out"), need, |_| Err(std::io::Error::other("x"))).is_ok());
    }

    #[test]
    fn validation_enforces_the_plan_ranges() {
        assert!(validate(&clip(Format::Mp4, 18)).is_ok());
        assert!(validate(&clip(Format::Mp4, 11)).is_err());
        assert!(validate(&clip(Format::Mp4, 31)).is_err());
        assert!(validate(&clip(Format::Webm, 14)).is_err());
        assert!(validate(&clip(Format::Webm, 50)).is_ok());
        assert!(validate(&req(Kind::Still, Format::Jpg)).is_ok());
        assert!(validate(&JobRequest { quality: 49, ..req(Kind::Still, Format::Webp) }).is_err());
        assert!(validate(&JobRequest { quality: 10, ..req(Kind::Still, Format::Png) }).is_ok(), "PNG has no quality");
        // kind/format mismatch
        assert!(validate(&req(Kind::Still, Format::Mp4)).is_err());
        assert!(validate(&req(Kind::Clip, Format::Png)).is_err());
        // fps
        assert!(validate(&JobRequest { fps: 25, ..clip(Format::Mp4, 18) }).is_err());
        assert!(validate(&JobRequest { fps: 25, ..clip(Format::Gif, 18) }).is_ok());
        assert!(validate(&JobRequest { fps: 30, ..clip(Format::Gif, 18) }).is_err());
        assert!(validate(&JobRequest { gif_colors: 16, ..clip(Format::Gif, 18) }).is_err());
        // duration, fade, scale, folder
        assert!(validate(&JobRequest { duration_s: 0.5, ..clip(Format::Mp4, 18) }).is_err());
        assert!(validate(&JobRequest { duration_s: 61.0, ..clip(Format::Mp4, 18) }).is_err());
        assert!(validate(&JobRequest { loop_fade_s: Some(0.1), ..clip(Format::Mp4, 18) }).is_err());
        assert!(validate(&JobRequest { loop_fade_s: Some(3.5), ..clip(Format::Mp4, 18) }).is_err());
        assert!(validate(&JobRequest { loop_fade_s: Some(1.0), duration_s: 1.0, ..clip(Format::Mp4, 18) }).is_err());
        assert!(validate(&JobRequest { loop_fade_s: Some(0.5), duration_s: 1.0, ..clip(Format::Mp4, 18) }).is_ok());
        assert!(validate(&JobRequest { scale: Scale::Height { value: 900 }, ..clip(Format::Mp4, 18) }).is_err());
        assert!(validate(&JobRequest { scale: Scale::Width { value: 300 }, ..clip(Format::Mp4, 18) }).is_err());
        assert!(validate(&JobRequest { out_dir: "  ".into(), ..clip(Format::Mp4, 18) }).is_err());
        for bad in [r"clips", r".\clips", r"\clips", r"C:clips", r"\\server\share\clips", "//server/share/clips", r"\\?\C:\clips"] {
            let e = validate(&JobRequest { out_dir: bad.into(), ..clip(Format::Mp4, 18) }).unwrap_err();
            assert_eq!(e.kind, ErrorKind::Invalid, "{bad} must be rejected");
        }
        for ok in [r"C:\clips", r"d:\a b\c", "C:/clips"] {
            assert!(validate(&JobRequest { out_dir: ok.into(), ..clip(Format::Mp4, 18) }).is_ok(), "{ok} must be accepted");
        }
        assert_eq!(validate(&clip(Format::Mp4, 99)).unwrap_err().kind, ErrorKind::Invalid);
    }

    #[test]
    fn request_and_events_use_the_ui_json_shape() {
        let json = r#"{"monitorId":"m","kind":"clip","format":"mp4","quality":18,"webpLossless":false,
            "gifColors":256,"gifDither":"sierra","durationS":10,"fps":30,"scale":{"mode":"height","value":1080},
            "loopFadeS":1.0,"cropIcons":true,"outDir":"C:\\o"}"#;
        let r: JobRequest = serde_json::from_str(json).unwrap();
        assert_eq!((r.kind, r.format, r.scale), (Kind::Clip, Format::Mp4, Scale::Height { value: 1080 }));
        assert_eq!(r.loop_fade_s, Some(1.0));
        let native: Scale = serde_json::from_str(r#"{"mode":"native"}"#).unwrap();
        assert_eq!(native, Scale::Native);

        let ev = JobEvent::Progress {
            phase: Phase::Capturing,
            elapsed_ms: 5,
            frames: 1,
            frames_total: 2,
            percent: 50.0,
            repeated: 3,
            late: 4,
            dropped: 5,
        };
        let v = serde_json::to_value(&ev).unwrap();
        assert_eq!(v["type"], "progress");
        assert_eq!(v["phase"], "capturing");
        assert_eq!((v["elapsedMs"].as_u64(), v["framesTotal"].as_u64()), (Some(5), Some(2)));
        assert_eq!(serde_json::to_value(JobEvent::Cancelled).unwrap()["type"], "cancelled");
        let done = serde_json::to_value(JobEvent::from(JobDone {
            path: r"C:\o\a.png".into(),
            bytes: 1,
            width: 2,
            height: 3,
            frames: 1,
            warnings: vec![],
        }))
        .unwrap();
        assert_eq!(done["type"], "done");
        assert_eq!(done["path"], r"C:\o\a.png");
        let failed = serde_json::to_value(JobEvent::Failed { error: AppError::busy() }).unwrap();
        assert_eq!(failed["error"]["kind"], "busy");
    }
}
