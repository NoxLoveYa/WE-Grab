//! Live tests: they need a real desktop session and Wallpaper Engine running.
//! Run: `cargo test --test live -- --ignored --test-threads=1 --nocapture`
//!
//! They only READ: window enumeration, config reads. They never move windows, send input or write WE's config.

use we_grab_lib::crop::{icon_free_rect, icons_local, IconCrop, Rect};
use we_grab_lib::we;
use we_grab_lib::win::{self, desktop, icons, monitors};

#[test]
#[ignore = "needs a desktop session"]
fn layout() {
    win::ensure_dpi_aware();

    let mons = monitors::enumerate();
    println!("monitors:");
    for m in &mons {
        println!(
            "  M{} {} {:?} rect=({},{},{},{}) dpi={} primary={}\n     id={}",
            m.index, m.gdi_name, m.friendly, m.rect.x, m.rect.y, m.rect.w, m.rect.h, m.dpi, m.primary, m.id
        );
    }

    let d = desktop::discover().expect("discover desktop");
    let r = d.progman_rect;
    println!("progman  hwnd={:#x} rect=({},{},{},{})", d.progman, r.x, r.y, r.w, r.h);
    println!("listview {:?} icons_visible={}", d.listview.map(|h| format!("{h:#x}")), d.icons_visible);
    for w in &d.wpe {
        println!(
            "wpe      hwnd={:#x} class={} pid={} rect=({},{},{},{})",
            w.hwnd, w.class, w.pid, w.rect.x, w.rect.y, w.rect.w, w.rect.h
        );
    }
    println!(
        "target   hwnd={:#x} kind={:?} rect=({},{},{},{}) we_pid={:?}",
        d.target.hwnd, d.target.kind, d.target.rect.x, d.target.rect.y, d.target.rect.w, d.target.rect.h, d.we_pid
    );

    // Wallpaper Engine: install, config, titles, playback.
    let install = we::find_install(d.we_pid).expect("Wallpaper Engine install not found");
    println!("we       dir={} config={}", install.dir.display(), install.config.display());
    let cfg = we::read_config(&install.config).expect("read WE config");
    println!("config   user={} fps={:?} selected={:?}", cfg.user, cfg.fps, cfg.selected);
    println!("         locations={:?}", cfg.locations);
    println!("playback maximized={} fullscreen={} focus={}", cfg.playback.maximized, cfg.playback.fullscreen, cfg.playback.focus);
    for w in we::playback_warnings(&cfg.playback) {
        println!("  warning: {w}");
    }
    for m in &mons {
        let info = we::wallpaper_for(&cfg, m, &mons).unwrap_or_else(|| panic!("no wallpaper for M{}", m.index));
        println!("title    M{} = {:?} (type {:?})\n         file={}", m.index, info.title, info.kind, info.file);
        assert!(!info.title.trim().is_empty(), "wallpaper title must not be empty");
    }

    // Always: the invariants that hold on any layout.
    assert!(!mons.is_empty(), "no monitors");
    assert!(mons.iter().any(|m| m.primary && m.rect.x == 0 && m.rect.y == 0), "primary must sit at the origin");
    let union = mons.iter().skip(1).fold(mons[0].rect, |u, m| {
        let (x, y) = (u.x.min(m.rect.x), u.y.min(m.rect.y));
        Rect::new(x, y, u.right().max(m.rect.right()) - x, u.bottom().max(m.rect.bottom()) - y)
    });
    assert_eq!(d.progman_rect, union, "Progman must cover the virtual desktop");
    assert!(!d.wpe.is_empty(), "no Wallpaper Engine window found");
    assert_eq!(d.target.kind, desktop::TargetKind::Progman);

    // The dev PC with both monitors attached: WEGRAB_EXPECT_MONITORS=2
    if std::env::var("WEGRAB_EXPECT_MONITORS").as_deref() == Ok("2") {
        assert_eq!(mons.len(), 2, "expected two monitors");
        assert_eq!(mons[0].rect, Rect::new(-2560, 0, 2560, 1440));
        assert_eq!(mons[1].rect, Rect::new(0, 0, 2560, 1440));
        assert_eq!((d.progman_rect.w, d.progman_rect.h), (5120, 1440));
    } else if mons.len() != 2 {
        println!("NOTE: {} monitor(s) attached; set WEGRAB_EXPECT_MONITORS=2 to assert the two-monitor dev layout", mons.len());
    }
}

#[test]
#[ignore = "needs a desktop session"]
fn icons() {
    win::ensure_dpi_aware();
    let mons = monitors::enumerate();
    let d = desktop::discover().expect("discover desktop");
    let Some(listview) = d.listview else { panic!("no desktop icon list view found") };
    println!("listview {listview:#x} visible={}", d.icons_visible);

    let t = std::time::Instant::now();
    let scan = icons::icon_rects(listview, 2000);
    println!("uia read took {:?}, warning={:?}", t.elapsed(), scan.warning);
    assert!(scan.warning.is_none(), "UIA failed: {:?}", scan.warning);
    println!("{} icon rect(s) in total", scan.rects.len());

    let union = d.progman_rect;
    for r in &scan.rects {
        assert!(
            mons.iter().any(|m| m.rect.intersects(r)),
            "icon rect {r:?} lies on no monitor"
        );
        assert!(
            union.intersect(r) == Some(*r),
            "icon rect {r:?} sticks out of the desktop {union:?}"
        );
    }

    for m in &mons {
        let local = icons_local(m.rect, &scan.rects);
        println!("M{} {} icons on this monitor (visible={})", m.index, local.len(), d.icons_visible);
        for r in &local {
            println!("    icon ({},{},{},{})", r.x, r.y, r.w, r.h);
        }
        let pad = (6.0 * m.dpi as f64 / 96.0).round() as i32;
        let t = std::time::Instant::now();
        let crop = icon_free_rect(m.rect.w, m.rect.h, &local, pad);
        println!("M{} icon_free_rect(pad={pad}) = {crop:?} in {:?}", m.index, t.elapsed());
        match crop {
            IconCrop::Clean => assert!(local.is_empty() || !d.icons_visible, "Clean but icons exist"),
            IconCrop::Crop { rect, fraction } => {
                let ideal_h = rect.w as f64 * m.rect.h as f64 / m.rect.w as f64;
                assert!((rect.h as f64 - ideal_h).abs() <= 1.0, "aspect off: {rect:?}");
                assert!(rect.w % 2 == 0 && rect.h % 2 == 0, "odd size {rect:?}");
                assert!(rect.x >= 0 && rect.y >= 0 && rect.right() <= m.rect.w && rect.bottom() <= m.rect.h);
                for r in &local {
                    let padded = Rect::new(r.x - pad, r.y - pad, r.w + 2 * pad, r.h + 2 * pad);
                    assert!(!padded.intersects(&rect), "crop {rect:?} hits icon {r:?}");
                }
                println!("M{} crop keeps {:.1}% of the width", m.index, fraction * 100.0);
            }
        }
        if !m.primary {
            assert_eq!(crop, IconCrop::Clean, "secondary monitors carry no icons here");
        }
    }
}

mod capture_helpers {
    use super::Rect;

    /// Mean luma (BT.709) over a 64x36 grid of a BGRA frame.
    pub fn mean_luma(bgra: &[u8], w: usize, h: usize) -> f64 {
        let (gx, gy) = (64usize, 36usize);
        let mut sum = 0.0;
        for j in 0..gy {
            for i in 0..gx {
                let (x, y) = ((i * w + w / 2) / gx, (j * h + h / 2) / gy);
                let p = &bgra[(y * w + x) * 4..];
                sum += 0.2126 * p[2] as f64 + 0.7152 * p[1] as f64 + 0.0722 * p[0] as f64;
            }
        }
        sum / (gx * gy) as f64
    }

    /// Hash of every byte, 8 at a time: tells two frames apart even when a few pixels moved.
    pub fn full_hash(buf: &[u8]) -> u64 {
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        let (chunks, rest) = buf.as_chunks::<8>();
        for c in chunks {
            h = (h ^ u64::from_le_bytes(*c)).wrapping_mul(0x0000_0100_0000_01b3);
            h ^= h >> 29;
        }
        for &b in rest {
            h = (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3);
        }
        h
    }

    /// Downscales a BGRA frame to `out_w` wide, draws outlines (monitor-local rects) and writes a PNG.
    pub fn save_png(bgra: &[u8], w: usize, h: usize, out_w: u32, overlays: &[(Rect, [u8; 3])], path: &std::path::Path) {
        let mut rgb = Vec::with_capacity(w * h * 3);
        for p in bgra.as_chunks::<4>().0 {
            rgb.extend_from_slice(&[p[2], p[1], p[0]]);
        }
        let img = image::RgbImage::from_raw(w as u32, h as u32, rgb).expect("rgb buffer size");
        let out_h = (out_w as u64 * h as u64 / w as u64) as u32;
        let mut small = image::imageops::resize(&img, out_w, out_h, image::imageops::FilterType::Triangle);
        let s = out_w as f64 / w as f64;
        for (r, color) in overlays {
            let (x0, y0) = ((r.x as f64 * s) as i64, (r.y as f64 * s) as i64);
            let (x1, y1) = (((r.x + r.w) as f64 * s) as i64 - 1, ((r.y + r.h) as f64 * s) as i64 - 1);
            let mut put = |x: i64, y: i64| {
                if x >= 0 && y >= 0 && (x as u32) < out_w && (y as u32) < out_h {
                    small.put_pixel(x as u32, y as u32, image::Rgb(*color));
                }
            };
            for t in 0..2 {
                for x in x0..=x1 {
                    put(x, y0 + t);
                    put(x, y1 - t);
                }
                for y in y0..=y1 {
                    put(x0 + t, y);
                    put(x1 - t, y);
                }
            }
        }
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        small.save(path).expect("save png");
    }
}

#[test]
#[ignore = "needs a desktop session"]
fn capture_1s_each_monitor() {
    use std::collections::HashSet;
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;
    use std::time::Duration;

    use capture_helpers::{full_hash, mean_luma, save_png};
    use we_grab_lib::capture::{FrameRef, Session, SessionOpts, Shared};
    use we_grab_lib::crop::to_capture_space;
    use we_grab_lib::pacer::run_pacer;
    use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

    win::ensure_dpi_aware();
    let expect_anim = std::env::var("WEGRAB_EXPECT_ANIMATION").as_deref() == Ok("1");
    let mons = monitors::enumerate();
    let d = desktop::discover().expect("discover desktop");
    let install = we::find_install(d.we_pid).expect("WE install");
    let cfg_meta = || {
        let m = std::fs::metadata(&install.config).expect("config.json metadata");
        (m.len(), m.modified().expect("mtime"))
    };
    let cfg_before = cfg_meta();
    let fg_before = unsafe { GetForegroundWindow() };
    let out_dir = std::env::temp_dir().join("wegrab-check");

    // Icon overlay for the check image (primary monitor only carries icons).
    let scan = d.listview.map(|l| icons::icon_rects(l, 2000));

    for m in &mons {
        let shared = Shared::new(Arc::new(AtomicBool::new(false)));
        let session = Session::start(&SessionOpts { target_hwnd: d.target.hwnd, min_interval: None }, shared.clone())
            .expect("start session");
        let (fw, fh) = shared.wait_first_frame(Duration::from_secs(3)).expect("first frame");
        let crop = to_capture_space(m.rect, d.target.rect, fw, fh).expect("crop");
        assert_eq!((crop.w, crop.h), (m.rect.w, m.rect.h), "crop must be the whole monitor");
        shared.set_crop(crop);

        let (tx, rx) = crossbeam_channel::bounded::<FrameRef>(shared.pool_cap());
        let sh: &Shared = &shared;
        let (mut received, mut min_luma, mut luma_sum) = (0u64, f64::MAX, 0.0);
        let mut distinct = HashSet::new();
        let mut last: Option<FrameRef> = None;
        let started = std::time::Instant::now();
        let stats = std::thread::scope(|s| {
            let pacer = s.spawn(move || run_pacer(sh, 30, 30, tx, |_, _| {}));
            for f in rx.iter() {
                assert_eq!(f.buf.len(), (m.rect.w * m.rect.h * 4) as usize, "buffer length");
                let l = mean_luma(&f.buf, m.rect.w as usize, m.rect.h as usize);
                min_luma = min_luma.min(l);
                luma_sum += l;
                distinct.insert(full_hash(&f.buf));
                received += 1;
                last = Some(f);
            }
            pacer.join().expect("pacer thread")
        })
        .expect("pacer");
        let elapsed = started.elapsed();
        let cap = shared.stats();
        session.stop().expect("stop session");

        println!(
            "M{}: received={received} sent={} repeated={} late={} in {elapsed:?}\n    wgc: published={} dropped={} sampled-changes={}  distinct(full)={}  luma min={min_luma:.1} mean={:.1}",
            m.index, stats.sent, stats.repeated, stats.late, cap.frames, cap.dropped, cap.changes, distinct.len(),
            luma_sum / received.max(1) as f64
        );

        assert_eq!(received, 30, "exactly 30 frames");
        assert_eq!(stats.sent, 30);
        assert!(min_luma > 4.0, "frames look black (min mean luma {min_luma:.2})");
        if expect_anim {
            assert!(distinct.len() >= 2, "WEGRAB_EXPECT_ANIMATION=1 but all 30 frames were identical");
        } else {
            println!("    (animation not required: {} distinct frame hash(es))", distinct.len());
        }

        // Check image: monitor frame, plus the icon crop (red) and the padded icons (green) on icon monitors.
        let frame = last.expect("a frame");
        let mut overlays = Vec::new();
        if let Some(scan) = scan.as_ref().filter(|_| d.icons_visible) {
            let local = icons_local(m.rect, &scan.rects);
            let pad = (6.0 * m.dpi as f64 / 96.0).round() as i32;
            for r in &local {
                overlays.push((Rect::new(r.x - pad, r.y - pad, r.w + 2 * pad, r.h + 2 * pad), [0, 255, 0]));
            }
            if let IconCrop::Crop { rect, .. } = icon_free_rect(m.rect.w, m.rect.h, &local, pad) {
                overlays.push((rect, [255, 0, 0]));
            }
        }
        let path = out_dir.join(format!("M{}.png", m.index));
        save_png(&frame.buf, m.rect.w as usize, m.rect.h as usize, 800, &overlays, &path);
        println!("    saved {}", path.display());
    }

    assert_eq!(unsafe { GetForegroundWindow() }, fg_before, "the foreground window changed during capture");
    assert_eq!(cfg_meta(), cfg_before, "WE config.json changed during capture");
}

/// Helpers for the job tests: scratch dirs, running a job, ffprobe.
mod jobs {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::AtomicBool;
    use std::sync::{Arc, Mutex};

    use we_grab_lib::ffmpeg;
    use we_grab_lib::job::{self, Dither, Format, JobDone, JobEnv, JobError, JobEvent, JobRequest, Kind, Scale};
    use we_grab_lib::win::monitors;

    /// A scratch dir per test; removed on drop so a failing test doesn't litter %TEMP%.
    pub struct Scratch {
        pub root: PathBuf,
    }

    impl Scratch {
        pub fn new(name: &str) -> Scratch {
            let root = std::env::temp_dir().join(format!("wegrab-test-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).unwrap();
            Scratch { root }
        }

        pub fn out(&self) -> PathBuf {
            self.root.join("out")
        }

        /// Where jobs put their `job-*` temp dirs.
        pub fn temp_root(&self) -> PathBuf {
            self.root.join("tmp")
        }

        pub fn env(&self) -> JobEnv {
            JobEnv { ffmpeg: ffmpeg::locate().expect("locate ffmpeg (run npm run fetch-ffmpeg)"), temp_root: self.temp_root() }
        }

        /// Files under `out` (any depth) and `job-*` dirs left under `tmp`.
        pub fn leftovers(&self) -> Vec<PathBuf> {
            fn walk(dir: &Path, into: &mut Vec<PathBuf>) {
                if let Ok(rd) = std::fs::read_dir(dir) {
                    for e in rd.flatten() {
                        into.push(e.path());
                        if e.path().is_dir() {
                            walk(&e.path(), into);
                        }
                    }
                }
            }
            let mut v = Vec::new();
            walk(&self.temp_root(), &mut v);
            v
        }

        pub fn out_files(&self) -> Vec<PathBuf> {
            std::fs::read_dir(self.out()).map(|rd| rd.flatten().map(|e| e.path()).collect()).unwrap_or_default()
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    pub fn primary_id() -> String {
        let mons = monitors::enumerate();
        mons.iter().find(|m| m.primary).or(mons.first()).expect("a monitor").id.clone()
    }

    pub fn request(kind: Kind, format: Format, out_dir: &Path) -> JobRequest {
        JobRequest {
            monitor_id: primary_id(),
            kind,
            format,
            quality: match format {
                Format::Jpg => 92,
                Format::Webp => 90,
                Format::Mp4 => 18,
                Format::Webm => 28,
                _ => 0,
            },
            webp_lossless: false,
            gif_colors: 256,
            gif_dither: Dither::Sierra,
            duration_s: 2.0,
            fps: 30,
            scale: Scale::Native,
            loop_fade_s: None,
            crop_icons: false,
            out_dir: out_dir.to_string_lossy().into_owned(),
        }
    }

    pub type Events = Arc<Mutex<Vec<JobEvent>>>;

    /// Runs a job to the end on this thread and returns its result and every event.
    pub fn run(req: &JobRequest, env: &JobEnv) -> (Result<JobDone, JobError>, Vec<JobEvent>) {
        let events: Events = Arc::default();
        let sink = events.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let child = Arc::default();
        let res = job::run_blocking(req, env, &cancel, &child, &move |e| sink.lock().unwrap().push(e));
        let ev = events.lock().unwrap().clone();
        (res, ev)
    }

    pub fn ok(req: &JobRequest, env: &JobEnv) -> (JobDone, Vec<JobEvent>) {
        let (r, ev) = run(req, env);
        match r {
            Ok(d) => (d, ev),
            Err(JobError::Cancelled) => panic!("job was cancelled"),
            Err(JobError::Failed(e)) => panic!("job failed: {} / {:?}", e.message, e.detail),
        }
    }

    pub fn ffprobe() -> PathBuf {
        let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("tools").join("ffprobe.exe");
        assert!(p.is_file(), "tools\\ffprobe.exe missing (run npm run fetch-ffmpeg)");
        p
    }

    #[derive(Debug, Clone)]
    pub struct Probe {
        pub codec: String,
        pub w: u32,
        pub h: u32,
        pub pix_fmt: String,
        pub frames: u64,
        pub fps: String,
        pub duration: f64,
        pub bytes: u64,
    }

    pub fn probe(path: &Path) -> Probe {
        let out = std::process::Command::new(ffprobe())
            .args(["-v", "error", "-count_frames", "-select_streams", "v:0", "-show_entries"])
            .arg("stream=codec_name,width,height,pix_fmt,nb_read_frames,avg_frame_rate:format=duration,size")
            .args(["-of", "json"])
            .arg(path)
            .output()
            .expect("run ffprobe");
        assert!(out.status.success(), "ffprobe failed on {}: {}", path.display(), String::from_utf8_lossy(&out.stderr));
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).expect("ffprobe json");
        let s = &v["streams"][0];
        let num = |x: &serde_json::Value| x.as_str().and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.0);
        Probe {
            codec: s["codec_name"].as_str().unwrap_or("").to_string(),
            w: s["width"].as_u64().unwrap_or(0) as u32,
            h: s["height"].as_u64().unwrap_or(0) as u32,
            pix_fmt: s["pix_fmt"].as_str().unwrap_or("-").to_string(),
            frames: s["nb_read_frames"].as_str().and_then(|s| s.parse().ok()).unwrap_or(0),
            fps: s["avg_frame_rate"].as_str().unwrap_or("").to_string(),
            duration: num(&v["format"]["duration"]),
            bytes: v["format"]["size"].as_str().and_then(|s| s.parse().ok()).unwrap_or(0),
        }
    }

    pub fn fps_text(avg_frame_rate: &str) -> String {
        match avg_frame_rate.split_once('/') {
            Some((a, b)) => match (a.parse::<f64>(), b.parse::<f64>()) {
                (Ok(a), Ok(b)) if b > 0.0 => format!("{:.2}", a / b),
                _ => avg_frame_rate.to_string(),
            },
            None => avg_frame_rate.to_string(),
        }
    }

    pub fn print_header() {
        println!(
            "{:<14} {:<7} {:>9} {:>7} {:>8} {:<9} {:>7} {:>11}",
            "output", "codec", "size", "fps", "dur(s)", "pix_fmt", "frames", "bytes"
        );
    }

    pub fn print_row(label: &str, p: &Probe) {
        println!(
            "{:<14} {:<7} {:>9} {:>7} {:>8.3} {:<9} {:>7} {:>11}",
            label,
            p.codec,
            format!("{}x{}", p.w, p.h),
            fps_text(&p.fps),
            p.duration,
            p.pix_fmt,
            p.frames,
            p.bytes
        );
    }
}

/// The size a job on the primary monitor should produce: the monitor, the icon crop, then the scale rule.
fn expected_size(crop_icons: bool, scale: &we_grab_lib::job::Scale) -> (u32, u32) {
    let mons = monitors::enumerate();
    let m = mons.iter().find(|m| m.primary).unwrap_or(&mons[0]);
    let d = desktop::discover().expect("discover");
    let (mut w, mut h) = ((m.rect.w & !1) as u32, (m.rect.h & !1) as u32);
    if crop_icons && d.icons_visible {
        if let Some(lv) = d.listview {
            let scan = icons::icon_rects(lv, 2000);
            let pad = (6.0 * m.dpi as f64 / 96.0).round() as i32;
            if let IconCrop::Crop { rect, .. } = icon_free_rect(m.rect.w, m.rect.h, &icons_local(m.rect, &scan.rects), pad) {
                (w, h) = (rect.w as u32, rect.h as u32);
            }
        }
    }
    we_grab_lib::job::output_size(w, h, scale).unwrap_or((w, h))
}

#[test]
#[ignore = "needs a desktop session"]
fn formats() {
    use jobs::*;
    use we_grab_lib::job::{Format, JobEvent, Kind, Scale};

    win::ensure_dpi_aware();
    let sc = Scratch::new("formats");
    let env = sc.env();
    println!("ffmpeg: {}", env.ffmpeg.display());
    print_header();

    struct Case {
        label: &'static str,
        req: we_grab_lib::job::JobRequest,
        codec: &'static str,
        pix_fmts: &'static [&'static str],
        frames: u64,
    }
    let out = sc.out();
    let still = |format: Format| request(Kind::Still, format, &out);
    let mut cases = vec![
        Case { label: "png", req: still(Format::Png), codec: "png", pix_fmts: &["rgb24"], frames: 1 },
        Case { label: "jpg", req: still(Format::Jpg), codec: "mjpeg", pix_fmts: &["yuvj444p", "yuv444p"], frames: 1 },
        Case { label: "webp lossy", req: still(Format::Webp), codec: "webp", pix_fmts: &[], frames: 1 },
    ];
    let mut lossless = still(Format::Webp);
    lossless.webp_lossless = true;
    cases.push(Case { label: "webp lossless", req: lossless, codec: "webp", pix_fmts: &[], frames: 1 });
    let mut crop = still(Format::Png);
    crop.crop_icons = true;
    cases.push(Case { label: "png icon-crop", req: crop, codec: "png", pix_fmts: &["rgb24"], frames: 1 });

    for c in cases {
        let (done, events) = ok(&c.req, &env);
        let p = probe(&done.path);
        print_row(c.label, &p);
        assert_eq!(p.codec, c.codec, "{}: codec", c.label);
        assert!(c.pix_fmts.is_empty() || c.pix_fmts.contains(&p.pix_fmt.as_str()), "{}: pix_fmt {} not in {:?}", c.label, p.pix_fmt, c.pix_fmts);
        assert_eq!(p.frames, c.frames, "{}: frames", c.label);
        let want = expected_size(c.req.crop_icons, &Scale::Native);
        assert_eq!((p.w, p.h), want, "{}: size", c.label);
        assert_eq!((done.width, done.height), want, "{}: reported size", c.label);
        assert!(done.path.extension().is_some_and(|e| e == c.req.format.ext()));
        let name = done.path.file_name().unwrap().to_string_lossy().into_owned();
        assert!(!name.contains(".partial"), "{name}");
        assert!(matches!(events.first(), Some(JobEvent::Progress { .. })), "starts with a progress event");
        println!("      {} ({} warnings: {:?})", done.path.display(), done.warnings.len(), done.warnings);
    }

    // exactly the 5 outputs, no partials, no temp dirs
    let files = sc.out_files();
    assert_eq!(files.len(), 5, "{files:?}");
    assert!(files.iter().all(|f| !f.to_string_lossy().contains(".partial")), "{files:?}");
    assert!(sc.leftovers().is_empty(), "temp leftovers: {:?}", sc.leftovers());
}
