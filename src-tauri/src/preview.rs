//! The live monitor thumbnails: a slow WGC session on the desktop window whose frames are box-filtered down per
//! monitor, JPEG-encoded and sent to the UI as `preview-frame` events (about 4 per second).
//!
//! The session is throttled by Windows (`MinUpdateInterval`) and again by the handler, so an idle desktop costs
//! next to nothing. Frames are downscaled straight out of the mapped staging texture: there is no full-frame copy.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine;
use image::codecs::jpeg::JpegEncoder;
use image::ExtendedColorType;
use serde::Serialize;
use tauri::{AppHandle, Emitter};
use windows_capture::capture::{CaptureControl, Context, GraphicsCaptureApiHandler};
use windows_capture::frame::Frame;
use windows_capture::graphics_capture_api::InternalCaptureControl;

use crate::capture::{start_handler, CapErr, Readback, SessionOpts};
use crate::crop::{to_capture_space, Rect};
use crate::error::AppError;
use crate::win::desktop::CaptureTarget;

const JPEG_QUALITY: u8 = 75;
/// Frames arriving sooner than this after the last handled one are skipped (Windows builds without
/// `MinUpdateInterval` deliver every desktop change).
const MIN_GAP: Duration = Duration::from_millis(240);

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewFrame {
    pub monitor_id: String,
    pub data_url: String,
    pub width: u32,
    pub height: u32,
    /// The thumbnail differs from this monitor's previous one.
    pub changed: bool,
}

#[derive(Clone)]
pub struct PreviewFlags {
    pub app: AppHandle,
    /// Monitor id and rect in virtual-desktop px. Mapped into frame space when the first frame gives the size.
    pub monitors: Vec<(String, Rect)>,
    /// The capture target's rect in virtual-desktop px.
    pub target_rect: Rect,
    /// Thumbnail width cap.
    pub max_w: u32,
    pub interval: Duration,
    /// Set by `stop` so a deliberate stop isn't reported as a desktop change.
    pub stopping: Arc<AtomicBool>,
}

pub struct PreviewHandle {
    control: CaptureControl<PreviewHandler, CapErr>,
    stopping: Arc<AtomicBool>,
}

/// Box-filters `crop` of a BGRA image into RGB. The factor is `ceil(crop.w / max_w)`; large factors sample every
/// second pixel of each box, which is plenty for a thumbnail and four times cheaper. Returns `(rgb, w, h)`.
pub fn downscale_rgb(src: &[u8], pitch: usize, crop: Rect, max_w: u32) -> (Vec<u8>, u32, u32) {
    let f = (crop.w.max(1) as u32).div_ceil(max_w.max(1)).max(1) as usize;
    let (ow, oh) = (crop.w as usize / f, crop.h as usize / f);
    let step = if f >= 4 { 2 } else { 1 };
    let mut out = Vec::with_capacity(ow * oh * 3);
    for oy in 0..oh {
        for ox in 0..ow {
            let (mut b, mut g, mut r, mut n) = (0u32, 0u32, 0u32, 0u32);
            let mut y = 0;
            while y < f {
                let row = (crop.y as usize + oy * f + y) * pitch + (crop.x as usize + ox * f) * 4;
                let mut x = 0;
                while x < f {
                    let i = row + x * 4;
                    b += src[i] as u32;
                    g += src[i + 1] as u32;
                    r += src[i + 2] as u32;
                    n += 1;
                    x += step;
                }
                y += step;
            }
            out.extend_from_slice(&[(r / n) as u8, (g / n) as u8, (b / n) as u8]);
        }
    }
    (out, ow as u32, oh as u32)
}

/// FNV-1a over 8-byte words: a "did the picture change" signal for a small thumbnail.
fn thumb_hash(rgb: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    let (words, rest) = rgb.as_chunks::<8>();
    for w in words {
        hash = (hash ^ u64::from_le_bytes(*w)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    for &b in rest {
        hash = (hash ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn encode_jpeg(rgb: &[u8], w: u32, h: u32) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(32 * 1024);
    JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY).encode(rgb, w, h, ExtendedColorType::Rgb8).ok()?;
    Some(out)
}

struct PreviewHandler {
    flags: PreviewFlags,
    rb: Readback,
    size: Option<(u32, u32)>,
    /// Monitor id and its rect in frame space.
    crops: Vec<(String, Rect)>,
    last_run: Option<Instant>,
    hashes: HashMap<String, u64>,
}

impl PreviewHandler {
    fn desktop_changed(&self) {
        let _ = self.flags.app.emit("desktop-changed", ());
    }
}

impl GraphicsCaptureApiHandler for PreviewHandler {
    type Flags = PreviewFlags;
    type Error = CapErr;

    fn new(ctx: Context<Self::Flags>) -> Result<Self, Self::Error> {
        Ok(Self { flags: ctx.flags, rb: Readback::default(), size: None, crops: Vec::new(), last_run: None, hashes: HashMap::new() })
    }

    fn on_frame_arrived(&mut self, frame: &mut Frame, ctl: InternalCaptureControl) -> Result<(), Self::Error> {
        if self.flags.stopping.load(Ordering::Relaxed) {
            ctl.stop();
            return Ok(());
        }
        if self.last_run.is_some_and(|t| t.elapsed() < MIN_GAP) {
            return Ok(());
        }
        let size = (frame.width(), frame.height());
        match self.size {
            None => {
                self.size = Some(size);
                self.crops = self
                    .flags
                    .monitors
                    .iter()
                    .filter_map(|(id, rect)| {
                        to_capture_space(*rect, self.flags.target_rect, size.0, size.1).ok().map(|r| (id.clone(), r))
                    })
                    .collect();
            }
            Some(s) if s != size => {
                self.desktop_changed();
                ctl.stop();
                return Ok(());
            }
            Some(_) => {}
        }
        self.last_run = Some(Instant::now());

        let max_w = self.flags.max_w;
        let whole = Rect::new(0, 0, size.0 as i32, size.1 as i32);
        let crops = &self.crops;
        let thumbs = match self.rb.with_mapped(frame, whole, |src, pitch| {
            crops.iter().map(|(id, crop)| (id.clone(), downscale_rgb(src, pitch, *crop, max_w))).collect::<Vec<_>>()
        }) {
            Ok(t) => t,
            Err(_) => return Ok(()), // a failed readback skips this frame only
        };

        for (id, (rgb, w, h)) in thumbs {
            let hash = thumb_hash(&rgb);
            let changed = self.hashes.insert(id.clone(), hash).is_none_or(|prev| prev != hash);
            let Some(jpeg) = encode_jpeg(&rgb, w, h) else { continue };
            let data_url = format!("data:image/jpeg;base64,{}", base64::engine::general_purpose::STANDARD.encode(jpeg));
            let _ = self.flags.app.emit("preview-frame", PreviewFrame { monitor_id: id, data_url, width: w, height: h, changed });
        }
        Ok(())
    }

    fn on_closed(&mut self) -> Result<(), Self::Error> {
        if !self.flags.stopping.load(Ordering::Relaxed) {
            self.desktop_changed();
        }
        Ok(())
    }
}

pub fn start(target: &CaptureTarget, mut flags: PreviewFlags) -> Result<PreviewHandle, AppError> {
    flags.target_rect = target.rect;
    let stopping = flags.stopping.clone();
    let opts = SessionOpts { target_hwnd: target.hwnd, min_interval: Some(flags.interval) };
    let control = start_handler::<PreviewHandler>(&opts, flags, &mut Vec::new())?;
    Ok(PreviewHandle { control, stopping })
}

impl PreviewHandle {
    /// The capture thread ended by itself (the desktop window closed or changed size). The handle is dead weight
    /// then: `preview_start` replaces it instead of treating it as a running preview.
    pub fn is_finished(&self) -> bool {
        self.control.is_finished()
    }
}

/// Stops and joins the capture thread.
pub fn stop(h: PreviewHandle) {
    h.stopping.store(true, Ordering::Relaxed);
    let _ = h.control.stop();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `w`x`h` BGRA image with a row pitch of `pitch` bytes, every pixel `px`.
    fn solid(w: usize, h: usize, pitch: usize, px: [u8; 4]) -> Vec<u8> {
        let mut v = vec![0u8; pitch * h];
        for y in 0..h {
            for x in 0..w {
                v[y * pitch + x * 4..y * pitch + x * 4 + 4].copy_from_slice(&px);
            }
        }
        v
    }

    #[test]
    fn downscale_picks_the_factor_from_the_width_and_swaps_bgr_to_rgb() {
        let src = solid(2560, 8, 2560 * 4, [10, 20, 30, 255]); // B, G, R, A
        let (rgb, w, h) = downscale_rgb(&src, 2560 * 4, Rect::new(0, 0, 2560, 8), 384);
        assert_eq!((w, h), (365, 1), "ceil(2560/384) = 7");
        assert_eq!(rgb.len(), 365 * 3);
        assert_eq!(&rgb[..3], &[30, 20, 10]);
    }

    #[test]
    fn downscale_honours_pitch_and_crop_offset() {
        // 8x4 image, padded rows; the right half is red, the left half blue.
        let (w, h, pitch) = (8usize, 4usize, 8 * 4 + 16);
        let mut src = solid(w, h, pitch, [255, 0, 0, 255]);
        for y in 0..h {
            for x in 4..w {
                src[y * pitch + x * 4..y * pitch + x * 4 + 4].copy_from_slice(&[0, 0, 255, 255]);
            }
        }
        let (rgb, ow, oh) = downscale_rgb(&src, pitch, Rect::new(4, 0, 4, 4), 4);
        assert_eq!((ow, oh), (4, 4), "no scaling when the crop already fits");
        assert!(rgb.chunks(3).all(|p| p == [255, 0, 0]), "only the red half is read");
    }

    #[test]
    fn small_boxes_average_every_pixel() {
        // factor 2: a 2x2 box of black and white pixels averages to grey
        let mut src = solid(2, 2, 8, [0, 0, 0, 255]);
        src[0..4].copy_from_slice(&[200, 200, 200, 255]);
        let (rgb, w, h) = downscale_rgb(&src, 8, Rect::new(0, 0, 2, 2), 1);
        assert_eq!((w, h), (1, 1));
        assert_eq!(rgb, vec![50, 50, 50]);
    }

    #[test]
    fn thumb_hash_sees_any_byte() {
        let a = vec![7u8; 101];
        let mut b = a.clone();
        assert_eq!(thumb_hash(&a), thumb_hash(&b));
        b[100] = 8; // in the remainder
        assert_ne!(thumb_hash(&a), thumb_hash(&b));
        b[100] = 7;
        b[3] = 8;
        assert_ne!(thumb_hash(&a), thumb_hash(&b));
    }

    #[test]
    fn jpeg_encoding_gives_a_jpeg() {
        let rgb = vec![128u8; 16 * 16 * 3];
        let j = encode_jpeg(&rgb, 16, 16).expect("encoded");
        assert_eq!(&j[..2], &[0xff, 0xd8]);
    }

    #[test]
    fn frames_serialize_for_the_ui() {
        let f = PreviewFrame { monitor_id: "m".into(), data_url: "d".into(), width: 1, height: 2, changed: true };
        let v = serde_json::to_value(f).unwrap();
        assert_eq!(v["monitorId"], "m");
        assert_eq!(v["dataUrl"], "d");
        assert_eq!(v["changed"], true);
    }
}
