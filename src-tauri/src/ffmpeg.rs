//! The bundled ffmpeg: locating it, building every command line, running it and reading its progress.
//!
//! Every invocation starts with the same prefix and writes progress to stdout and errors to stderr, so the two
//! never need demuxing. Both pipes are always drained on their own threads: a full pipe would stall ffmpeg.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::io::{self, BufRead, BufReader, Read};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::error::{AppError, ErrorKind};
use crate::job::{Dither, Format};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
/// What Tauri names the sidecar next to the app.
const INSTALLED_NAME: &str = "ffmpeg.exe";
/// What `scripts/fetch-ffmpeg.ps1` names it in `src-tauri/binaries`.
const DEV_NAME: &str = "ffmpeg-x86_64-pc-windows-msvc.exe";
/// How many stderr lines are kept.
const STDERR_LINES: usize = 64;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// ---------------------------------------------------------------------------------------------------------------
// Locate and probe
// ---------------------------------------------------------------------------------------------------------------

fn locate_from(env: Option<OsString>, exe_dir: Option<PathBuf>, dev_dir: Option<PathBuf>) -> Result<PathBuf, AppError> {
    // An override is exclusive: pointing it at a missing file must fail, that is how "ffmpeg missing" is simulated.
    if let Some(p) = env.filter(|p| !p.is_empty()) {
        let p = PathBuf::from(p);
        return if p.is_file() {
            Ok(p)
        } else {
            Err(AppError::ffmpeg_missing().detail(format!("WEGRAB_FFMPEG points to {}", p.display())))
        };
    }
    exe_dir
        .map(|d| d.join(INSTALLED_NAME))
        .into_iter()
        .chain(dev_dir.map(|d| d.join(DEV_NAME)))
        .find(|p| p.is_file())
        .ok_or_else(AppError::ffmpeg_missing)
}

/// `ffmpeg.exe` next to the app, else (debug builds) `WEGRAB_FFMPEG` or the dev sidecar in `src-tauri/binaries`.
///
/// The override exists for tests and for simulating a missing ffmpeg, so release builds ignore it: an environment
/// variable must not be able to swap the program a shipped app runs.
pub fn locate() -> Result<PathBuf, AppError> {
    let exe_dir = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf));
    let dev_dir = cfg!(debug_assertions).then(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("binaries"));
    let env_override = if cfg!(debug_assertions) { std::env::var_os("WEGRAB_FFMPEG") } else { None };
    locate_from(env_override, exe_dir, dev_dir)
}

fn spawn_error(e: io::Error) -> AppError {
    if e.kind() == io::ErrorKind::NotFound {
        AppError::ffmpeg_missing().detail(e.to_string())
    } else {
        e.into()
    }
}

/// The first line of `ffmpeg -version`, e.g. `ffmpeg version 9.1 Copyright (c) 2000-2026 the FFmpeg developers`.
pub fn version(path: &Path) -> Result<String, AppError> {
    let out = Command::new(path)
        .args(["-hide_banner", "-version"])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(spawn_error)?;
    let text = String::from_utf8_lossy(&out.stdout);
    match text.lines().next().map(str::trim).filter(|l| !l.is_empty()) {
        Some(line) if out.status.success() => Ok(line.to_string()),
        _ => Err(AppError::new(ErrorKind::FfmpegFailed, "ffmpeg failed: it didn't report a version.")),
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Argument builders
// ---------------------------------------------------------------------------------------------------------------

fn strs<const N: usize>(a: [&str; N]) -> Vec<String> {
    a.into_iter().map(str::to_string).collect()
}

fn path_arg(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// `-hide_banner -loglevel error -nostats -progress pipe:1 -y`
pub fn prefix() -> Vec<String> {
    strs(["-hide_banner", "-loglevel", "error", "-nostats", "-progress", "pipe:1", "-y"])
}

/// The JPEG pixel format. ffmpeg 9.1's mjpeg encoder still accepts the (deprecated) full-range `yuvj444p`, so no
/// `yuv444p -color_range pc` fallback is needed (settled by the live `formats` test).
const JPG_PIX_FMT: &str = "yuvj444p";

/// BT.709 limited-range YUV, which ffmpeg would otherwise guess as BT.601.
const POST_YUV: &str = "scale=out_color_matrix=bt709:out_range=tv,format=yuv420p";
const TAGS: [&str; 8] = ["-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709", "-color_range", "tv"];

/// `qv = clamp(round(2 + (100 - q) * 29 / 99), 2, 31)`: JPEG quality 100..=1 as mjpeg's qscale.
pub fn jpg_qscale(quality: u8) -> u32 {
    let q = quality.clamp(1, 100) as f64;
    (2.0 + (100.0 - q) * 29.0 / 99.0).round().clamp(2.0, 31.0) as u32
}

fn scale_filter(w: u32, h: u32) -> String {
    format!("scale={w}:{h}:flags=lanczos")
}

pub struct StillSpec<'a> {
    pub format: Format,
    /// Size of the raw frame on stdin.
    pub w: u32,
    pub h: u32,
    /// JPG or WebP quality.
    pub quality: u8,
    pub webp_lossless: bool,
    pub scale: Option<(u32, u32)>,
    pub out: &'a Path,
}

/// One raw `bgr0` frame on stdin → a still.
pub fn still_args(s: &StillSpec) -> Vec<String> {
    let mut a = prefix();
    a.extend(strs(["-f", "rawvideo", "-pix_fmt", "bgr0", "-video_size"]));
    a.push(format!("{}x{}", s.w, s.h));
    a.extend(strs(["-i", "pipe:0", "-frames:v", "1"]));
    if let Some((w, h)) = s.scale {
        a.push("-vf".into());
        a.push(scale_filter(w, h));
    }
    match s.format {
        Format::Png => a.extend(strs(["-c:v", "png", "-pred", "mixed", "-pix_fmt", "rgb24", "-update", "1", "-f", "image2"])),
        Format::Jpg => {
            a.extend(strs(["-c:v", "mjpeg", "-q:v"]));
            a.push(jpg_qscale(s.quality).to_string());
            a.extend(strs(["-pix_fmt", JPG_PIX_FMT, "-update", "1", "-f", "image2"]));
        }
        Format::Webp if s.webp_lossless => {
            a.extend(strs(["-c:v", "libwebp", "-lossless", "1", "-quality", "100", "-compression_level", "6"]));
            a.extend(strs(["-pix_fmt", "bgra", "-f", "webp"]));
        }
        _ => {
            a.extend(strs(["-c:v", "libwebp", "-lossless", "0", "-quality"]));
            a.push(s.quality.to_string());
            a.extend(strs(["-compression_level", "6", "-preset", "picture", "-pix_fmt", "yuv420p", "-f", "webp"]));
        }
    }
    a.push(path_arg(s.out));
    a
}

/// Clip stage 1: raw frames on stdin → lossless temp MKV.
pub fn capture_args(w: u32, h: u32, fps: u32, out: &Path) -> Vec<String> {
    let mut a = prefix();
    a.extend(strs(["-f", "rawvideo", "-pix_fmt", "bgr0", "-video_size"]));
    a.push(format!("{w}x{h}"));
    a.push("-framerate".into());
    a.push(fps.to_string());
    a.extend(strs(["-i", "pipe:0", "-c:v", "libx264rgb", "-preset", "ultrafast", "-qp", "0", "-g"]));
    a.push(fps.to_string());
    a.extend(strs(["-pix_fmt", "bgr0", "-f", "matroska"]));
    a.push(path_arg(out));
    a
}

fn join_filters(parts: &[&str]) -> String {
    parts.iter().copied().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(",")
}

/// The stage-2 video graph; its output label is `[v]`. `n` output frames come from `n + k` recorded ones.
///
/// Without a loop (`k = 0`) it is `[0:v]{scale,}{post}[v]`. With one, input 0 (`trim=start_frame=k`) crossfades its
/// last `k` frames into input 1 (`trim=end_frame=k`, the first recorded frames). The output is exactly `n` frames
/// and ends on recorded frame `k-1`, right before it restarts on frame `k`.
pub fn video_graph(n: u64, k: u64, fps: u32, scale: Option<(u32, u32)>, post: &str) -> String {
    let sc = scale.map(|(w, h)| scale_filter(w, h)).unwrap_or_default();
    if k == 0 {
        let chain = join_filters(&[&sc, post]);
        return format!("[0:v]{}[v]", if chain.is_empty() { "null" } else { &chain });
    }
    let fade = k as f64 / fps as f64;
    let offset = n.saturating_sub(k) as f64 / fps as f64;
    let a = join_filters(&[&format!("trim=start_frame={k}"), "setpts=PTS-STARTPTS", &sc]);
    let b = join_filters(&[&format!("trim=end_frame={k}"), "setpts=PTS-STARTPTS", &sc]);
    let x = join_filters(&[&format!("xfade=transition=fade:duration={fade:.6}:offset={offset:.6}"), post]);
    format!("[0:v]{a}[a];[1:v]{b}[b];[a][b]{x}[v]")
}

pub struct ClipSpec<'a> {
    pub format: Format,
    pub n: u64,
    pub k: u64,
    pub fps: u32,
    pub scale: Option<(u32, u32)>,
    /// MP4 or WebM CRF.
    pub crf: u8,
    pub gif_colors: u16,
    pub gif_dither: Dither,
    /// The stage-1 temp file.
    pub capture: &'a Path,
    pub palette: &'a Path,
    pub out: &'a Path,
}

fn dither_arg(d: Dither) -> &'static str {
    match d {
        Dither::Sierra => "sierra2_4a",
        Dither::Bayer => "bayer:bayer_scale=3",
        Dither::None => "none",
    }
}

/// Stage 2: one ffmpeg run per entry (GIF has two: the palette, then the encode).
pub fn encode_passes(s: &ClipSpec) -> Vec<Vec<String>> {
    // `P IN`
    let mut head = prefix();
    head.extend(strs(["-nostdin", "-i"]));
    head.push(path_arg(s.capture));
    let inputs = if s.k > 0 {
        head.extend(strs(["-i"]));
        head.push(path_arg(s.capture));
        2
    } else {
        1
    };
    let graph = |post: &str| video_graph(s.n, s.k, s.fps, s.scale, post);
    let mut a = head.clone();

    match s.format {
        Format::Mp4 => {
            a.extend(strs(["-filter_complex"]));
            a.push(graph(POST_YUV));
            a.extend(strs(["-map", "[v]", "-an", "-c:v", "libx264", "-preset", "slow", "-crf"]));
            a.push(s.crf.to_string());
            a.extend(strs(["-profile:v", "high", "-pix_fmt", "yuv420p"]));
            a.extend(TAGS.map(str::to_string));
            a.extend(strs(["-movflags", "+faststart", "-f", "mp4"]));
            a.push(path_arg(s.out));
            vec![a]
        }
        Format::Webm => {
            a.extend(strs(["-filter_complex"]));
            a.push(graph(POST_YUV));
            a.extend(strs(["-map", "[v]", "-an", "-c:v", "libvpx-vp9", "-crf"]));
            a.push(s.crf.to_string());
            a.extend(strs(["-b:v", "0", "-deadline", "good", "-cpu-used", "4", "-row-mt", "1", "-tile-columns", "2"]));
            a.extend(strs(["-auto-alt-ref", "1", "-lag-in-frames", "25", "-pix_fmt", "yuv420p"]));
            a.extend(TAGS.map(str::to_string));
            a.extend(strs(["-f", "webm"]));
            a.push(path_arg(s.out));
            vec![a]
        }
        Format::Gif => {
            a.extend(strs(["-filter_complex"]));
            a.push(format!("{};[v]palettegen=max_colors={}:stats_mode=diff[p]", graph(""), s.gif_colors));
            a.extend(strs(["-map", "[p]", "-frames:v", "1", "-update", "1", "-f", "image2"]));
            a.push(path_arg(s.palette));

            let mut b = head;
            b.push("-i".into());
            b.push(path_arg(s.palette));
            b.push("-filter_complex".into());
            b.push(format!(
                "{};[v][{inputs}:v]paletteuse=dither={}:diff_mode=rectangle[o]",
                graph(""),
                dither_arg(s.gif_dither)
            ));
            b.extend(strs(["-map", "[o]", "-loop", "0", "-f", "gif"]));
            b.push(path_arg(s.out));
            vec![a, b]
        }
        _ => {
            // Format::Mkv, the lossless archive. (Stills never reach stage 2.)
            a.extend(strs(["-filter_complex"]));
            a.push(graph("format=bgr0"));
            a.extend(strs(["-map", "[v]", "-an", "-c:v", "ffv1", "-level", "3", "-coder", "1", "-context", "1"]));
            a.extend(strs(["-g", "1", "-slices", "16", "-slicecrc", "1", "-pix_fmt", "bgr0", "-f", "matroska"]));
            a.push(path_arg(s.out));
            vec![a]
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Progress and stderr
// ---------------------------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct FfProgress {
    pub frame: u64,
    pub out_time_us: i64,
    pub speed: Option<f32>,
    pub end: bool,
}

/// Feeds one `key=value` line of `-progress` output into `acc`. Returns true when a `progress=continue|end` line
/// closes a block.
pub fn parse_progress_line(line: &str, acc: &mut FfProgress) -> bool {
    let Some((key, value)) = line.trim().split_once('=') else { return false };
    let value = value.trim();
    match key.trim() {
        "frame" => {
            if let Ok(v) = value.parse() {
                acc.frame = v;
            }
        }
        // `N/A` before the first output timestamp.
        "out_time_us" => acc.out_time_us = value.parse().unwrap_or(0),
        "speed" => acc.speed = value.trim_end_matches('x').trim().parse().ok(),
        "progress" => {
            acc.end = value == "end";
            return true;
        }
        _ => {}
    }
    false
}

pub fn classify_stderr(tail: &[String]) -> ErrorKind {
    let full = tail.iter().any(|l| {
        let l = l.to_lowercase();
        l.contains("no space left on device") || l.contains("there is not enough space")
    });
    if full {
        ErrorKind::DiskFull
    } else {
        ErrorKind::FfmpegFailed
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Running
// ---------------------------------------------------------------------------------------------------------------

/// The child currently running, shared with whoever may cancel the job from another thread.
pub type ChildSlot = Arc<Mutex<Option<Child>>>;

#[derive(Debug, Clone)]
pub struct Exit {
    pub success: bool,
    pub code: Option<i32>,
    /// The last lines ffmpeg wrote to stderr.
    pub stderr: Vec<String>,
}

impl Exit {
    /// The error for a failed run. `disk_full` builds the message when stderr says the disk filled up.
    pub fn error(&self, disk_full: impl FnOnce() -> AppError) -> AppError {
        match classify_stderr(&self.stderr) {
            ErrorKind::DiskFull => {
                let e = disk_full();
                let tail = &self.stderr[self.stderr.len().saturating_sub(20)..];
                e.detail(tail.join("\n"))
            }
            _ => AppError::ffmpeg_failed(&self.stderr, self.code),
        }
    }
}

pub struct Proc {
    slot: ChildSlot,
    /// Present for runs that read frames from stdin. Drop it to signal the end of the input.
    pub stdin: Option<ChildStdin>,
    progress: Arc<Mutex<FfProgress>>,
    tail: Arc<Mutex<VecDeque<String>>>,
    threads: Vec<JoinHandle<()>>,
    finished: bool,
}

/// Reads lines until EOF, tolerating invalid UTF-8 so the pipe is always drained.
fn for_each_line(r: impl Read, mut f: impl FnMut(&str)) {
    let mut r = BufReader::new(r);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match r.read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => break,
            Ok(_) => f(String::from_utf8_lossy(&buf).trim_end()),
        }
    }
}

impl Proc {
    /// Starts ffmpeg, puts it in the kill-on-close job and registers it in `slot`.
    ///
    /// `stdin` pipes frames in; otherwise stdin is null (and the args carry `-nostdin`). `low_priority` is for the
    /// offline stages, which must not starve the desktop.
    pub fn spawn(ffmpeg: &Path, args: &[String], stdin: bool, low_priority: bool, slot: &ChildSlot) -> Result<Proc, AppError> {
        let mut cmd = Command::new(ffmpeg);
        cmd.args(args)
            .creation_flags(CREATE_NO_WINDOW | if low_priority { BELOW_NORMAL_PRIORITY_CLASS } else { 0 })
            .stdin(if stdin { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd.spawn().map_err(spawn_error)?;
        if let Err(e) = crate::win::assign_to_job(&child) {
            // Not fatal: the job only matters if WE-Grab dies mid-run.
            eprintln!("[ffmpeg] couldn't add the process to the kill-on-close job: {e}");
        }

        let stdin = child.stdin.take();
        let stdout = child.stdout.take().expect("stdout piped");
        let stderr = child.stderr.take().expect("stderr piped");
        let progress = Arc::new(Mutex::new(FfProgress::default()));
        let tail = Arc::new(Mutex::new(VecDeque::with_capacity(STDERR_LINES)));

        let p = progress.clone();
        let out_thread = std::thread::Builder::new().name("ffmpeg-progress".into()).spawn(move || {
            let mut acc = FfProgress::default();
            for_each_line(stdout, |line| {
                if parse_progress_line(line, &mut acc) {
                    *lock(&p) = acc;
                }
            });
        });
        let t = tail.clone();
        let err_thread = std::thread::Builder::new().name("ffmpeg-stderr".into()).spawn(move || {
            for_each_line(stderr, |line| {
                if line.is_empty() {
                    return;
                }
                let mut t = lock(&t);
                if t.len() == STDERR_LINES {
                    t.pop_front();
                }
                t.push_back(line.to_string());
            });
        });
        let threads = match (out_thread, err_thread) {
            (Ok(a), Ok(b)) => vec![a, b],
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(AppError::new(ErrorKind::Io, "Couldn't start the ffmpeg reader threads."));
            }
        };

        *lock(slot) = Some(child);
        Ok(Proc { slot: slot.clone(), stdin, progress, tail, threads, finished: false })
    }

    /// The last completed `-progress` block.
    pub fn progress(&self) -> FfProgress {
        *lock(&self.progress)
    }

    /// Waits for ffmpeg to exit, calling `tick` about every 100 ms with the latest progress. `cancel` kills it.
    pub fn wait(&mut self, cancel: &AtomicBool, mut tick: impl FnMut(&FfProgress)) -> Exit {
        // The input must be closed or a stdin-fed ffmpeg never ends.
        self.stdin.take();
        let mut last_tick = Instant::now() - Duration::from_secs(1);
        let status = loop {
            {
                let mut g = lock(&self.slot);
                match g.as_mut() {
                    None => break None,
                    Some(child) => {
                        if cancel.load(Ordering::Relaxed) {
                            let _ = child.kill();
                        }
                        match child.try_wait() {
                            Ok(Some(st)) => break Some(st),
                            Ok(None) => {}
                            Err(_) => break None,
                        }
                    }
                }
            }
            if last_tick.elapsed() >= Duration::from_millis(100) {
                last_tick = Instant::now();
                tick(&self.progress());
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        lock(&self.slot).take();
        self.finish();
        tick(&self.progress());
        Exit {
            success: status.is_some_and(|s| s.success()),
            code: status.and_then(|s| s.code()),
            stderr: lock(&self.tail).iter().cloned().collect(),
        }
    }

    fn finish(&mut self) {
        self.finished = true;
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

impl Drop for Proc {
    /// A run that was abandoned (an error elsewhere) must not leave ffmpeg behind or its files locked.
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        self.stdin.take();
        if let Some(mut child) = lock(&self.slot).take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        self.finish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> PathBuf {
        PathBuf::from(s)
    }

    fn j(a: &[String]) -> String {
        a.join(" ")
    }

    const P: &str = "-hide_banner -loglevel error -nostats -progress pipe:1 -y";

    fn still(format: Format, quality: u8, lossless: bool, scale: Option<(u32, u32)>) -> String {
        let out = p(r"C:\o\a.png");
        j(&still_args(&StillSpec { format, w: 2560, h: 1440, quality, webp_lossless: lossless, scale, out: &out }))
    }

    #[test]
    fn golden_stills() {
        let head = format!("{P} -f rawvideo -pix_fmt bgr0 -video_size 2560x1440 -i pipe:0 -frames:v 1");
        assert_eq!(
            still(Format::Png, 0, false, None),
            format!(r"{head} -c:v png -pred mixed -pix_fmt rgb24 -update 1 -f image2 C:\o\a.png")
        );
        assert_eq!(
            still(Format::Jpg, 92, false, None),
            format!(r"{head} -c:v mjpeg -q:v 4 -pix_fmt yuvj444p -update 1 -f image2 C:\o\a.png")
        );
        assert_eq!(
            still(Format::Webp, 90, false, None),
            format!(
                r"{head} -c:v libwebp -lossless 0 -quality 90 -compression_level 6 -preset picture -pix_fmt yuv420p -f webp C:\o\a.png"
            )
        );
        assert_eq!(
            still(Format::Webp, 90, true, None),
            format!(
                r"{head} -c:v libwebp -lossless 1 -quality 100 -compression_level 6 -pix_fmt bgra -f webp C:\o\a.png"
            )
        );
        assert_eq!(
            still(Format::Png, 0, false, Some((1280, 720))),
            format!(
                r"{head} -vf scale=1280:720:flags=lanczos -c:v png -pred mixed -pix_fmt rgb24 -update 1 -f image2 C:\o\a.png"
            )
        );
    }

    #[test]
    fn jpg_quality_maps_to_qscale() {
        assert_eq!(jpg_qscale(100), 2);
        assert_eq!(jpg_qscale(92), 4);
        assert_eq!(jpg_qscale(50), 17);
        assert_eq!(jpg_qscale(1), 31);
        assert_eq!(jpg_qscale(0), 31);
    }

    #[test]
    fn golden_stage_one() {
        assert_eq!(
            j(&capture_args(2560, 1440, 30, &p(r"C:\t\capture.mkv"))),
            format!(
                r"{P} -f rawvideo -pix_fmt bgr0 -video_size 2560x1440 -framerate 30 -i pipe:0 -c:v libx264rgb -preset ultrafast -qp 0 -g 30 -pix_fmt bgr0 -f matroska C:\t\capture.mkv"
            )
        );
    }

    #[test]
    fn graph_without_loop() {
        assert_eq!(video_graph(300, 0, 30, None, ""), "[0:v]null[v]");
        assert_eq!(video_graph(300, 0, 30, Some((1280, 720)), ""), "[0:v]scale=1280:720:flags=lanczos[v]");
        assert_eq!(video_graph(300, 0, 30, None, "format=bgr0"), "[0:v]format=bgr0[v]");
        assert_eq!(
            video_graph(300, 0, 30, Some((1280, 720)), "format=bgr0"),
            "[0:v]scale=1280:720:flags=lanczos,format=bgr0[v]"
        );
    }

    #[test]
    fn graph_with_loop_matches_the_plan() {
        assert_eq!(
            video_graph(300, 30, 30, None, ""),
            "[0:v]trim=start_frame=30,setpts=PTS-STARTPTS[a];[1:v]trim=end_frame=30,setpts=PTS-STARTPTS[b];\
             [a][b]xfade=transition=fade:duration=1.000000:offset=9.000000[v]"
        );
        assert_eq!(
            video_graph(300, 30, 30, Some((1280, 720)), "format=bgr0"),
            "[0:v]trim=start_frame=30,setpts=PTS-STARTPTS,scale=1280:720:flags=lanczos[a];\
             [1:v]trim=end_frame=30,setpts=PTS-STARTPTS,scale=1280:720:flags=lanczos[b];\
             [a][b]xfade=transition=fade:duration=1.000000:offset=9.000000,format=bgr0[v]"
        );
        // 20 fps, 0.5 s fade over 2 s
        assert!(video_graph(40, 10, 20, None, "").ends_with("duration=0.500000:offset=1.500000[v]"));
    }

    fn spec<'a>(
        format: Format,
        k: u64,
        scale: Option<(u32, u32)>,
        cap: &'a Path,
        pal: &'a Path,
        out: &'a Path,
    ) -> ClipSpec<'a> {
        ClipSpec {
            format,
            n: 300,
            k,
            fps: 30,
            scale,
            crf: 18,
            gif_colors: 256,
            gif_dither: Dither::Sierra,
            capture: cap,
            palette: pal,
            out,
        }
    }

    const CAP: &str = r"C:\t\capture.mkv";
    const PAL: &str = r"C:\t\palette.png";
    const OUT: &str = r"C:\o\a.partial.mp4";

    #[test]
    fn golden_mp4() {
        let (cap, pal, out) = (p(CAP), p(PAL), p(OUT));
        let passes = encode_passes(&spec(Format::Mp4, 0, None, &cap, &pal, &out));
        assert_eq!(passes.len(), 1);
        assert_eq!(
            j(&passes[0]),
            format!(
                r#"{P} -nostdin -i {CAP} -filter_complex [0:v]scale=out_color_matrix=bt709:out_range=tv,format=yuv420p[v] -map [v] -an -c:v libx264 -preset slow -crf 18 -profile:v high -pix_fmt yuv420p -colorspace bt709 -color_primaries bt709 -color_trc bt709 -color_range tv -movflags +faststart -f mp4 {OUT}"#
            )
        );
    }

    #[test]
    fn golden_mp4_loop_scaled_has_two_inputs() {
        let (cap, pal, out) = (p(CAP), p(PAL), p(OUT));
        let passes = encode_passes(&spec(Format::Mp4, 30, Some((1280, 720)), &cap, &pal, &out));
        assert_eq!(
            j(&passes[0]),
            format!(
                r"{P} -nostdin -i {CAP} -i {CAP} -filter_complex [0:v]trim=start_frame=30,setpts=PTS-STARTPTS,scale=1280:720:flags=lanczos[a];[1:v]trim=end_frame=30,setpts=PTS-STARTPTS,scale=1280:720:flags=lanczos[b];[a][b]xfade=transition=fade:duration=1.000000:offset=9.000000,scale=out_color_matrix=bt709:out_range=tv,format=yuv420p[v] -map [v] -an -c:v libx264 -preset slow -crf 18 -profile:v high -pix_fmt yuv420p -colorspace bt709 -color_primaries bt709 -color_trc bt709 -color_range tv -movflags +faststart -f mp4 {OUT}"
            )
        );
    }

    #[test]
    fn golden_webm() {
        let (cap, pal, out) = (p(CAP), p(PAL), p(r"C:\o\a.partial.webm"));
        let mut s = spec(Format::Webm, 0, None, &cap, &pal, &out);
        s.crf = 28;
        assert_eq!(
            j(&encode_passes(&s)[0]),
            format!(
                r"{P} -nostdin -i {CAP} -filter_complex [0:v]scale=out_color_matrix=bt709:out_range=tv,format=yuv420p[v] -map [v] -an -c:v libvpx-vp9 -crf 28 -b:v 0 -deadline good -cpu-used 4 -row-mt 1 -tile-columns 2 -auto-alt-ref 1 -lag-in-frames 25 -pix_fmt yuv420p -colorspace bt709 -color_primaries bt709 -color_trc bt709 -color_range tv -f webm C:\o\a.partial.webm"
            )
        );
    }

    #[test]
    fn golden_mkv_ffv1() {
        let (cap, pal, out) = (p(CAP), p(PAL), p(r"C:\o\a.partial.mkv"));
        assert_eq!(
            j(&encode_passes(&spec(Format::Mkv, 0, None, &cap, &pal, &out))[0]),
            format!(
                r"{P} -nostdin -i {CAP} -filter_complex [0:v]format=bgr0[v] -map [v] -an -c:v ffv1 -level 3 -coder 1 -context 1 -g 1 -slices 16 -slicecrc 1 -pix_fmt bgr0 -f matroska C:\o\a.partial.mkv"
            )
        );
    }

    #[test]
    fn golden_gif_passes_and_palette_input_index() {
        let (cap, pal, out) = (p(CAP), p(PAL), p(r"C:\o\a.partial.gif"));
        // no loop: one capture input, the palette is input 1
        let mut s = spec(Format::Gif, 0, Some((1280, 720)), &cap, &pal, &out);
        s.gif_colors = 128;
        s.gif_dither = Dither::Bayer;
        let passes = encode_passes(&s);
        assert_eq!(passes.len(), 2);
        assert_eq!(
            j(&passes[0]),
            format!(
                r"{P} -nostdin -i {CAP} -filter_complex [0:v]scale=1280:720:flags=lanczos[v];[v]palettegen=max_colors=128:stats_mode=diff[p] -map [p] -frames:v 1 -update 1 -f image2 {PAL}"
            )
        );
        assert_eq!(
            j(&passes[1]),
            format!(
                r"{P} -nostdin -i {CAP} -i {PAL} -filter_complex [0:v]scale=1280:720:flags=lanczos[v];[v][1:v]paletteuse=dither=bayer:bayer_scale=3:diff_mode=rectangle[o] -map [o] -loop 0 -f gif C:\o\a.partial.gif"
            )
        );

        // loop: two capture inputs, the palette is input 2
        let looped = encode_passes(&spec(Format::Gif, 30, None, &cap, &pal, &out));
        assert!(j(&looped[0]).contains(&format!("-i {CAP} -i {CAP} -filter_complex")));
        assert!(j(&looped[0]).contains("xfade=transition=fade:duration=1.000000:offset=9.000000[v];[v]palettegen"));
        assert!(j(&looped[1]).contains(&format!("-i {CAP} -i {CAP} -i {PAL} -filter_complex")));
        assert!(j(&looped[1]).contains("[v][2:v]paletteuse=dither=sierra2_4a:diff_mode=rectangle[o]"));

        let mut none = spec(Format::Gif, 0, None, &cap, &pal, &out);
        none.gif_dither = Dither::None;
        assert!(j(&encode_passes(&none)[1]).contains("[v][1:v]paletteuse=dither=none:"));
    }

    #[test]
    fn progress_parser_reads_blocks() {
        let sample = "frame=12\nfps=29.97\nstream_0_0_q=-1.0\nbitrate=N/A\ntotal_size=1234\nout_time_us=400000\nout_time_ms=400000\n\
                      out_time=00:00:00.400000\ndup_frames=0\ndrop_frames=0\nspeed=1.23x\nprogress=continue\n\
                      frame=24\nout_time_us=N/A\nspeed=N/A\nprogress=end\n";
        let mut acc = FfProgress::default();
        let mut closed = Vec::new();
        for line in sample.lines() {
            if parse_progress_line(line, &mut acc) {
                closed.push(acc);
            }
        }
        assert_eq!(closed.len(), 2);
        assert_eq!(closed[0], FfProgress { frame: 12, out_time_us: 400_000, speed: Some(1.23), end: false });
        assert_eq!(closed[1], FfProgress { frame: 24, out_time_us: 0, speed: None, end: true });
        assert!(!parse_progress_line("garbage line", &mut acc));
    }

    #[test]
    fn stderr_classification() {
        let l = |s: &str| vec![s.to_string()];
        assert_eq!(classify_stderr(&l("av_interleaved_write_frame(): No space left on device")), ErrorKind::DiskFull);
        assert_eq!(classify_stderr(&l("There is not enough space on the disk.")), ErrorKind::DiskFull);
        assert_eq!(classify_stderr(&l("Conversion failed!")), ErrorKind::FfmpegFailed);
        assert_eq!(classify_stderr(&[]), ErrorKind::FfmpegFailed);

        let exit = Exit { success: false, code: Some(1), stderr: l("No space left on device") };
        assert_eq!(exit.error(|| AppError::disk_full("C:", 1, 0)).kind, ErrorKind::DiskFull);
        let exit = Exit { success: false, code: Some(1), stderr: l("Conversion failed!") };
        assert_eq!(exit.error(|| AppError::disk_full("C:", 1, 0)).message, "ffmpeg failed: Conversion failed!");
    }

    #[test]
    fn locate_prefers_the_override_and_never_falls_through_from_it() {
        let dir = std::env::temp_dir().join(format!("wegrab-locate-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let installed = dir.join(INSTALLED_NAME);
        let dev = dir.join(DEV_NAME);
        std::fs::write(&installed, b"").unwrap();
        std::fs::write(&dev, b"").unwrap();
        let custom = dir.join("custom.exe");
        std::fs::write(&custom, b"").unwrap();

        let got = |env: Option<&str>, exe: Option<&Path>, dv: Option<&Path>| {
            locate_from(env.map(OsString::from), exe.map(Path::to_path_buf), dv.map(Path::to_path_buf))
        };
        assert_eq!(got(Some(custom.to_str().unwrap()), Some(&dir), Some(&dir)).unwrap(), custom);
        // a bad override fails even though the app dir has ffmpeg
        let e = got(Some(r"C:\nope.exe"), Some(&dir), Some(&dir)).unwrap_err();
        assert_eq!(e.kind, ErrorKind::FfmpegMissing);
        // empty override is ignored
        assert_eq!(got(Some(""), Some(&dir), None).unwrap(), installed);
        // the installed name wins over the dev sidecar
        assert_eq!(got(None, Some(&dir), Some(&dir)).unwrap(), installed);
        std::fs::remove_file(&installed).unwrap();
        assert_eq!(got(None, Some(&dir), Some(&dir)).unwrap(), dev);
        assert_eq!(got(None, Some(&dir), None).unwrap_err().kind, ErrorKind::FfmpegMissing);
        assert_eq!(got(None, None, None).unwrap_err().kind, ErrorKind::FfmpegMissing);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn spawn_of_a_missing_binary_is_ffmpeg_missing() {
        let slot: ChildSlot = Arc::new(Mutex::new(None));
        let e = Proc::spawn(Path::new(r"C:\definitely\not\here\ffmpeg.exe"), &[], false, false, &slot).err().unwrap();
        assert_eq!(e.kind, ErrorKind::FfmpegMissing);
        assert!(lock(&slot).is_none());
        assert_eq!(version(Path::new(r"C:\definitely\not\here\ffmpeg.exe")).unwrap_err().kind, ErrorKind::FfmpegMissing);
    }
}
