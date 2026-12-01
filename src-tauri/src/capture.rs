//! Windows.Graphics.Capture on the desktop window: GPU crop into a cached staging texture, a frame pool and
//! a handler that never blocks the capture thread.
//!
//! Flow: `Session::start` â†’ `Shared::wait_first_frame` (frame size) â†’ the caller computes a crop and calls
//! `Shared::set_crop` â†’ frames now land in `Shared::latest` for the pacer.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crossbeam_channel::{unbounded, Receiver, Sender};
use windows::Win32::Graphics::Direct3D11::{
    ID3D11Texture2D, D3D11_BOX, D3D11_CPU_ACCESS_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows_capture::capture::{CaptureControl, Context, GraphicsCaptureApiError, GraphicsCaptureApiHandler};
use windows_capture::frame::Frame;
use windows_capture::graphics_capture_api::{self, GraphicsCaptureApi, InternalCaptureControl};
use windows_capture::settings::{
    ColorFormat, CursorCaptureSettings, DirtyRegionSettings, DrawBorderSettings, MinimumUpdateIntervalSettings,
    SecondaryWindowSettings, Settings,
};
use windows_capture::window::Window;

use crate::crop::Rect;
use crate::error::AppError;

pub type CapErr = Box<dyn std::error::Error + Send + Sync>;

/// Poison-tolerant lock: a panicking holder must not wedge the capture or the UI.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// `K = clamp(256 MB / frame_bytes, 4, 32)` buffers: at most about 250 MB in flight. Decimal MB, which
/// reproduces the plan's examples (2560Ã—1440 â†’ 17, 3840Ã—2160 â†’ 7).
pub fn pool_size_for(frame_bytes: usize) -> usize {
    (256_000_000 / frame_bytes.max(1)).clamp(4, 32)
}

/// A captured BGRA frame whose buffer returns to the pool when the last `Arc` drops.
pub struct PooledFrame {
    pub buf: Vec<u8>,
    pub seq: u64,
    pool: Sender<Vec<u8>>,
}

impl Drop for PooledFrame {
    fn drop(&mut self) {
        let _ = self.pool.send(std::mem::take(&mut self.buf));
    }
}

pub type FrameRef = Arc<PooledFrame>;

#[derive(Debug, Clone, Copy, Default)]
pub struct CaptureStats {
    /// Frames published to the pacer.
    pub frames: u64,
    /// Arrivals skipped because the pool was empty.
    pub dropped: u64,
    /// Published frames whose sampled pixels differed from the previous one.
    pub changes: u64,
}

/// State shared by the WGC thread, the pacer and the job. `Arc<Shared>` is the handler's `Flags`.
pub struct Shared {
    /// Capture-space crop. Set by the job once the frame size is known.
    pub crop: Mutex<Option<Rect>>,
    /// Frame size of the first frame. A later mismatch is `DisplayChanged`.
    pub expected: Mutex<Option<(u32, u32)>>,
    pub latest: Mutex<Option<FrameRef>>,
    pub first_frame: (Mutex<bool>, Condvar),
    pub pool_rx: Receiver<Vec<u8>>,
    pub pool_tx: Sender<Vec<u8>>,
    pub allocated: AtomicUsize,
    pub pool_cap: AtomicUsize,
    pub frame_bytes: AtomicUsize,
    pub seq: AtomicU64,
    pub dropped: AtomicU64,
    pub changes: AtomicU64,
    pub error: Mutex<Option<AppError>>,
    pub cancel: Arc<AtomicBool>,
}

impl Shared {
    pub fn new(cancel: Arc<AtomicBool>) -> Arc<Self> {
        let (pool_tx, pool_rx) = unbounded();
        Arc::new(Self {
            crop: Mutex::new(None),
            expected: Mutex::new(None),
            latest: Mutex::new(None),
            first_frame: (Mutex::new(false), Condvar::new()),
            pool_rx,
            pool_tx,
            allocated: AtomicUsize::new(0),
            pool_cap: AtomicUsize::new(4),
            frame_bytes: AtomicUsize::new(0),
            seq: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
            changes: AtomicU64::new(0),
            error: Mutex::new(None),
            cancel,
        })
    }

    /// Sets the crop (capture space) and sizes the buffer pool for it. Frames are published from now on.
    pub fn set_crop(&self, crop: Rect) {
        let bytes = crop.w.max(0) as usize * crop.h.max(0) as usize * 4;
        self.frame_bytes.store(bytes, Ordering::Release);
        self.pool_cap.store(pool_size_for(bytes), Ordering::Release);
        *lock(&self.crop) = Some(crop);
    }

    pub fn pool_cap(&self) -> usize {
        self.pool_cap.load(Ordering::Acquire)
    }

    /// Records the first error only; later ones are consequences.
    pub fn fail(&self, e: AppError) {
        lock(&self.error).get_or_insert(e);
    }

    pub fn error(&self) -> Option<AppError> {
        lock(&self.error).clone()
    }

    /// Cancelled by the user or failed.
    pub fn is_stopped(&self) -> bool {
        self.cancel.load(Ordering::Relaxed) || lock(&self.error).is_some()
    }

    pub fn latest(&self) -> Option<FrameRef> {
        lock(&self.latest).clone()
    }

    pub fn stats(&self) -> CaptureStats {
        CaptureStats {
            frames: self.seq.load(Ordering::Relaxed),
            dropped: self.dropped.load(Ordering::Relaxed),
            changes: self.changes.load(Ordering::Relaxed),
        }
    }

    /// Blocks until the first frame reports the frame size. `NoFrames` after `timeout`.
    pub fn wait_first_frame(&self, timeout: Duration) -> Result<(u32, u32), AppError> {
        let deadline = Instant::now() + timeout;
        let (flag, cv) = &self.first_frame;
        let mut seen = lock(flag);
        while !*seen {
            if let Some(e) = self.error() {
                return Err(e);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(AppError::no_frames());
            }
            seen = cv.wait_timeout(seen, left.min(Duration::from_millis(50))).unwrap_or_else(|e| e.into_inner()).0;
        }
        drop(seen);
        lock(&self.expected).ok_or_else(AppError::no_frames)
    }

    /// A buffer of the current frame size: a recycled one, a new one while under the cap, else `None` (drop the frame).
    pub(crate) fn take_buffer(&self) -> Option<Vec<u8>> {
        let need = self.frame_bytes.load(Ordering::Acquire);
        let mut buf = match self.pool_rx.try_recv() {
            Ok(b) => b,
            Err(_) if self.allocated.load(Ordering::Relaxed) < self.pool_cap() => {
                self.allocated.fetch_add(1, Ordering::Relaxed);
                Vec::new()
            }
            Err(_) => {
                self.dropped.fetch_add(1, Ordering::Relaxed);
                return None;
            }
        };
        buf.resize(need, 0);
        Some(buf)
    }

    /// Makes `buf` the newest frame. `changed` feeds the animation counter.
    pub fn publish(&self, buf: Vec<u8>, changed: bool) -> FrameRef {
        if changed {
            self.changes.fetch_add(1, Ordering::Relaxed);
        }
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        let frame = Arc::new(PooledFrame { buf, seq, pool: self.pool_tx.clone() });
        let old = lock(&self.latest).replace(frame.clone());
        drop(old); // returns its buffer to the pool, outside the lock
        frame
    }
}

/// FNV-1a over a 32Ã—32 grid of pixels: a cheap "did anything move" signal.
pub fn sample_hash(bgra: &[u8], w: usize, h: usize) -> u64 {
    const GRID: usize = 32;
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    if w == 0 || h == 0 || bgra.len() < w * h * 4 {
        return hash;
    }
    for gy in 0..GRID {
        let y = (gy * h + h / 2) / GRID;
        for gx in 0..GRID {
            let x = (gx * w + w / 2) / GRID;
            let i = (y * w + x) * 4;
            for &b in &bgra[i..i + 4] {
                hash = (hash ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3);
            }
        }
    }
    hash
}

/// Copies a crop box out of the frame texture through a cached staging texture.
#[derive(Default)]
pub(crate) struct Readback {
    staging: Option<ID3D11Texture2D>,
    w: u32,
    h: u32,
}

impl Readback {
    /// `CopySubresourceRegion(crop)` â†’ `Map(READ)` â†’ copy `w*4` bytes per row (RowPitch may be padded) â†’ `Unmap`.
    fn copy(&mut self, frame: &Frame, crop: Rect, dst: &mut [u8]) -> windows::core::Result<()> {
        let row = crop.w as usize * 4;
        let h = crop.h as usize;
        self.with_mapped(frame, crop, |src, pitch| {
            if pitch == row {
                dst[..row * h].copy_from_slice(&src[..row * h]);
            } else {
                for y in 0..h {
                    dst[y * row..(y + 1) * row].copy_from_slice(&src[y * pitch..y * pitch + row]);
                }
            }
        })
    }

    /// Copies `crop` into the staging texture, maps it and hands `f` the mapped bytes and the row pitch
    /// (`RowPitch` may exceed `w * 4`). The mapping ends when `f` returns. The preview downsamples from here
    /// without a full copy.
    pub(crate) fn with_mapped<R>(
        &mut self,
        frame: &Frame,
        crop: Rect,
        f: impl FnOnce(&[u8], usize) -> R,
    ) -> windows::core::Result<R> {
        let (w, h) = (crop.w as u32, crop.h as u32);
        if self.staging.is_none() || self.w != w || self.h != h {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: w,
                Height: h,
                MipLevels: 1,
                ArraySize: 1,
                Format: frame.desc().Format,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_STAGING,
                BindFlags: 0,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                MiscFlags: 0,
            };
            let mut tex = None;
            unsafe { frame.device().CreateTexture2D(&desc, None, Some(&mut tex))? };
            self.staging = tex;
            self.w = w;
            self.h = h;
        }
        let staging = self.staging.as_ref().expect("staging texture exists");
        let ctx = frame.device_context();
        let src_box = D3D11_BOX {
            left: crop.x as u32,
            top: crop.y as u32,
            front: 0,
            right: (crop.x + crop.w) as u32,
            bottom: (crop.y + crop.h) as u32,
            back: 1,
        };
        unsafe {
            ctx.CopySubresourceRegion(staging, 0, 0, 0, 0, frame.as_raw_texture(), 0, Some(&src_box));
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            ctx.Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            let row = w as usize * 4;
            let pitch = mapped.RowPitch as usize;
            let src = std::slice::from_raw_parts(mapped.pData as *const u8, pitch * (h as usize - 1) + row);
            let out = f(src, pitch);
            ctx.Unmap(staging, 0);
            Ok(out)
        }
    }
}

/// The WGC callback. It never blocks: no pool buffer means the arrival is dropped.
pub struct RecordHandler {
    shared: Arc<Shared>,
    rb: Readback,
    last_hash: Option<u64>,
}

impl GraphicsCaptureApiHandler for RecordHandler {
    type Flags = Arc<Shared>;
    type Error = CapErr;

    fn new(ctx: Context<Self::Flags>) -> Result<Self, Self::Error> {
        Ok(Self { shared: ctx.flags, rb: Readback::default(), last_hash: None })
    }

    fn on_frame_arrived(&mut self, frame: &mut Frame, ctl: InternalCaptureControl) -> Result<(), Self::Error> {
        let sh = &self.shared;
        if sh.is_stopped() {
            ctl.stop();
            return Ok(());
        }

        let size = (frame.width(), frame.height());
        {
            let mut expected = lock(&sh.expected);
            match *expected {
                None => {
                    *expected = Some(size);
                    drop(expected);
                    *lock(&sh.first_frame.0) = true;
                    sh.first_frame.1.notify_all();
                    return Ok(());
                }
                Some(e) if e != size => {
                    drop(expected);
                    sh.fail(AppError::display_changed());
                    ctl.stop();
                    return Ok(());
                }
                Some(_) => {}
            }
        }

        let Some(crop) = *lock(&sh.crop) else { return Ok(()) };
        if crop.x < 0 || crop.y < 0 || crop.right() as u32 > size.0 || crop.bottom() as u32 > size.1 {
            sh.fail(AppError::display_changed());
            ctl.stop();
            return Ok(());
        }
        let Some(mut buf) = sh.take_buffer() else { return Ok(()) };

        if let Err(e) = self.rb.copy(frame, crop, &mut buf) {
            let _ = sh.pool_tx.send(buf);
            sh.fail(AppError::capture_failed(e.to_string()));
            ctl.stop();
            return Ok(());
        }

        let hash = sample_hash(&buf, crop.w as usize, crop.h as usize);
        let changed = self.last_hash.is_some_and(|h| h != hash);
        self.last_hash = Some(hash);
        sh.publish(buf, changed);
        Ok(())
    }

    fn on_closed(&mut self) -> Result<(), Self::Error> {
        // The desktop window went away (explorer restarted).
        self.shared.fail(AppError::no_desktop_window());
        Ok(())
    }
}

pub struct SessionOpts {
    pub target_hwnd: isize,
    /// OS-side throttle for frame delivery (the preview uses ~250 ms). `None` = every frame.
    pub min_interval: Option<Duration>,
}

fn settings<F>(o: &SessionOpts, flags: F, border: DrawBorderSettings) -> Settings<F, Window> {
    let interval = match o.min_interval {
        Some(d) if GraphicsCaptureApi::is_minimum_update_interval_supported().unwrap_or(false) => {
            MinimumUpdateIntervalSettings::Custom(d)
        }
        _ => MinimumUpdateIntervalSettings::Default,
    };
    Settings::new(
        Window::from_raw_hwnd(o.target_hwnd as *mut std::ffi::c_void),
        CursorCaptureSettings::WithoutCursor,
        border,
        SecondaryWindowSettings::Default,
        interval,
        DirtyRegionSettings::Default,
        ColorFormat::Bgra8,
        flags,
    )
}

fn map_start_error(e: GraphicsCaptureApiError<CapErr>) -> AppError {
    match e {
        GraphicsCaptureApiError::ItemConvertFailed
        | GraphicsCaptureApiError::GraphicsCaptureApiError(graphics_capture_api::Error::Unsupported) => {
            AppError::capture_unsupported()
        }
        other => AppError::capture_failed(other.to_string()),
    }
}

/// A running WGC session. Dropping it stops the capture thread.
pub struct Session {
    control: Option<CaptureControl<RecordHandler, CapErr>>,
    pub shared: Arc<Shared>,
    pub warnings: Vec<String>,
}

/// Starts a free-threaded capture of the target without a border. Windows builds that can't turn the border
/// off get a second try with it on and a warning.
pub(crate) fn start_handler<H>(
    opts: &SessionOpts,
    flags: H::Flags,
    warnings: &mut Vec<String>,
) -> Result<CaptureControl<H, CapErr>, AppError>
where
    H: GraphicsCaptureApiHandler<Error = CapErr> + Send + 'static,
    H::Flags: Clone + Send,
{
    match H::start_free_threaded(settings(opts, flags.clone(), DrawBorderSettings::WithoutBorder)) {
        Ok(c) => Ok(c),
        Err(GraphicsCaptureApiError::GraphicsCaptureApiError(graphics_capture_api::Error::BorderConfigUnsupported)) => {
            warnings.push("Windows draws a yellow border around the desktop while capturing on this version".to_string());
            H::start_free_threaded(settings(opts, flags, DrawBorderSettings::Default)).map_err(map_start_error)
        }
        Err(e) => Err(map_start_error(e)),
    }
}

impl Session {
    pub fn start(opts: &SessionOpts, shared: Arc<Shared>) -> Result<Session, AppError> {
        let mut warnings = Vec::new();
        let control = start_handler::<RecordHandler>(opts, shared.clone(), &mut warnings)?;
        Ok(Session { control: Some(control), shared, warnings })
    }

    /// The capture thread ended by itself (error or closed item).
    pub fn is_finished(&self) -> bool {
        self.control.as_ref().is_none_or(|c| c.is_finished())
    }

    /// Stops and joins the capture thread. A recorded handler error wins over a join error.
    pub fn stop(mut self) -> Result<(), AppError> {
        self.stop_inner()
    }

    fn stop_inner(&mut self) -> Result<(), AppError> {
        let Some(control) = self.control.take() else { return Ok(()) };
        let res = control.stop();
        if let Some(e) = self.shared.error() {
            return Err(e);
        }
        res.map_err(|e| AppError::capture_failed(e.to_string()))
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.stop_inner();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pool_size_matches_the_plan_examples() {
        assert_eq!(pool_size_for(2560 * 1440 * 4), 17);
        assert_eq!(pool_size_for(3840 * 2160 * 4), 7);
        assert_eq!(pool_size_for(100), 32);
        assert_eq!(pool_size_for(usize::MAX / 8), 4);
        assert_eq!(pool_size_for(0), 32);
    }

    #[test]
    fn dropped_frames_return_their_buffer_to_the_pool() {
        let sh = Shared::new(Arc::new(AtomicBool::new(false)));
        sh.set_crop(Rect::new(0, 0, 8, 4));
        let buf = sh.take_buffer().unwrap();
        assert_eq!(buf.len(), 8 * 4 * 4);
        let f = sh.publish(buf, false);
        assert_eq!(f.seq, 0);
        assert!(sh.pool_rx.is_empty());
        let next = sh.publish(sh.take_buffer().unwrap(), true);
        assert_eq!(next.seq, 1);
        drop(f); // the old frame is no longer `latest`: dropping the last ref recycles it
        assert_eq!(sh.pool_rx.len(), 1);
        assert_eq!(sh.stats().changes, 1);
        assert_eq!(sh.stats().frames, 2);
    }

    #[test]
    fn an_empty_pool_drops_arrivals_instead_of_blocking() {
        let sh = Shared::new(Arc::new(AtomicBool::new(false)));
        sh.set_crop(Rect::new(0, 0, 8, 4));
        let cap = sh.pool_cap();
        let held: Vec<FrameRef> = (0..cap).map(|_| sh.publish(sh.take_buffer().unwrap(), false)).collect();
        // `latest` holds one; the rest are the `held` Arcs: all `cap` buffers are out.
        assert!(sh.take_buffer().is_none());
        assert_eq!(sh.stats().dropped, 1);
        drop(held);
        // `latest` still holds the newest, the others came back
        assert_eq!(sh.pool_rx.len(), cap - 1);
        assert!(sh.take_buffer().is_some());
    }

    #[test]
    fn buffers_resize_when_the_crop_changes() {
        let sh = Shared::new(Arc::new(AtomicBool::new(false)));
        sh.set_crop(Rect::new(0, 0, 8, 4));
        drop(sh.publish(sh.take_buffer().unwrap(), false));
        sh.set_crop(Rect::new(0, 0, 16, 8));
        assert_eq!(sh.take_buffer().unwrap().len(), 16 * 8 * 4);
    }

    #[test]
    fn sample_hash_sees_sampled_pixels_only() {
        let (w, h) = (64usize, 64usize);
        let a = vec![7u8; w * h * 4];
        let mut b = a.clone();
        assert_eq!(sample_hash(&a, w, h), sample_hash(&b, w, h));
        // pixel (1, 2) is not on the 32x32 grid of a 64x64 frame (grid x/y are 1, 3, 5, ...: even rows skipped)
        b[(2 * w + 1) * 4] = 99;
        assert_eq!(sample_hash(&a, w, h), sample_hash(&b, w, h));
        // pixel (1, 1) is
        b[(w + 1) * 4] = 99;
        assert_ne!(sample_hash(&a, w, h), sample_hash(&b, w, h));
        assert_eq!(sample_hash(&[], 0, 0), sample_hash(&[1, 2], 4, 4), "degenerate input hashes to the seed");
    }

    #[test]
    fn wait_first_frame_times_out_and_reports_errors() {
        let sh = Shared::new(Arc::new(AtomicBool::new(false)));
        let e = sh.wait_first_frame(Duration::from_millis(60)).unwrap_err();
        assert_eq!(e.kind, crate::error::ErrorKind::NoFrames);

        sh.fail(AppError::display_changed());
        let e = sh.wait_first_frame(Duration::from_secs(5)).unwrap_err();
        assert_eq!(e.kind, crate::error::ErrorKind::DisplayChanged);
    }

    #[test]
    fn wait_first_frame_wakes_when_a_frame_size_arrives() {
        let sh = Shared::new(Arc::new(AtomicBool::new(false)));
        let sh2 = sh.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(30));
            *lock(&sh2.expected) = Some((100, 50));
            *lock(&sh2.first_frame.0) = true;
            sh2.first_frame.1.notify_all();
        });
        assert_eq!(sh.wait_first_frame(Duration::from_secs(5)).unwrap(), (100, 50));
        t.join().unwrap();
    }

    #[test]
    fn only_the_first_error_is_kept() {
        let sh = Shared::new(Arc::new(AtomicBool::new(false)));
        assert!(!sh.is_stopped());
        sh.fail(AppError::display_changed());
        sh.fail(AppError::no_frames());
        assert_eq!(sh.error().unwrap().kind, crate::error::ErrorKind::DisplayChanged);
        assert!(sh.is_stopped());
        let c = Shared::new(Arc::new(AtomicBool::new(true)));
        assert!(c.is_stopped());
    }
}
