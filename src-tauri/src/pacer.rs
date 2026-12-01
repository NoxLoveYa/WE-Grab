//! Turns WGC's uneven frame arrivals into a steady stream: one frame per tick of a wall clock.
//!
//! The pacer sends an `Arc` to the newest frame on every tick. A tick with no new frame repeats the last one
//! (free), and surplus arrivals are simply never sent. So `duration Ã— fps` ticks give exactly that many frames.

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use crossbeam_channel::{SendTimeoutError, Sender};

use crate::capture::{FrameRef, Shared};
use crate::error::{AppError, ErrorKind};

const FIRST_FRAME_TIMEOUT: Duration = Duration::from_secs(3);
const SLEEP_SLICE: Duration = Duration::from_millis(20);
const SEND_SLICE: Duration = Duration::from_millis(50);
const TICK_EVERY: Duration = Duration::from_millis(100);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PaceStats {
    /// Frames sent to the writer.
    pub sent: u64,
    /// Sent frames that were the same capture as the previous one (WE had nothing new).
    pub repeated: u64,
    /// Ticks that began more than one period after they were due (the writer or the machine fell behind).
    pub late: u64,
}

/// Sends `total` frames at `fps` into `tx`, then returns (dropping `tx` closes the writer).
///
/// Cancellation returns `Ok` with fewer frames sent. A capture error returns that error.
pub fn run_pacer(
    shared: &Shared,
    fps: u32,
    total: u64,
    tx: Sender<FrameRef>,
    on_tick: impl FnMut(u64, &PaceStats),
) -> Result<PaceStats, AppError> {
    run_pacer_with(shared, fps, total, tx, on_tick, FIRST_FRAME_TIMEOUT)
}

fn run_pacer_with(
    shared: &Shared,
    fps: u32,
    total: u64,
    tx: Sender<FrameRef>,
    mut on_tick: impl FnMut(u64, &PaceStats),
    first_frame_timeout: Duration,
) -> Result<PaceStats, AppError> {
    let fps = fps.max(1) as u64;
    let mut stats = PaceStats::default();

    // Wait for the first published frame.
    let wait_start = Instant::now();
    while shared.latest().is_none() {
        if let Some(e) = shared.error() {
            return Err(e);
        }
        if shared.cancel.load(Ordering::Relaxed) {
            return Ok(stats);
        }
        if wait_start.elapsed() >= first_frame_timeout {
            return Err(AppError::no_frames());
        }
        std::thread::sleep(Duration::from_millis(2));
    }

    let t0 = Instant::now();
    let period = Duration::from_nanos(1_000_000_000 / fps);
    let mut last_seq: Option<u64> = None;
    let mut last_tick = t0;

    for n in 0..total {
        let due = t0 + Duration::from_nanos(n * 1_000_000_000 / fps);
        loop {
            if let Some(e) = shared.error() {
                return Err(e);
            }
            if shared.cancel.load(Ordering::Relaxed) {
                return Ok(stats);
            }
            let now = Instant::now();
            if now >= due {
                break;
            }
            std::thread::sleep((due - now).min(SLEEP_SLICE));
        }
        if Instant::now().saturating_duration_since(due) > period {
            stats.late += 1;
        }

        let Some(mut frame) = shared.latest() else { return Err(AppError::no_frames()) };
        if last_seq == Some(frame.seq) {
            stats.repeated += 1;
        }
        last_seq = Some(frame.seq);

        // Backpressure: block in slices so cancel and capture errors still get through.
        loop {
            match tx.send_timeout(frame, SEND_SLICE) {
                Ok(()) => break,
                Err(SendTimeoutError::Timeout(f)) => {
                    if let Some(e) = shared.error() {
                        return Err(e);
                    }
                    if shared.cancel.load(Ordering::Relaxed) {
                        return Ok(stats);
                    }
                    frame = f;
                }
                Err(SendTimeoutError::Disconnected(_)) => {
                    // The writer is gone; its own error carries the details.
                    return Err(AppError::new(ErrorKind::FfmpegFailed, "The frame writer stopped unexpectedly."));
                }
            }
        }
        stats.sent += 1;

        if last_tick.elapsed() >= TICK_EVERY {
            last_tick = Instant::now();
            on_tick(stats.sent, &stats);
        }
    }
    on_tick(stats.sent, &stats);
    Ok(stats)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    use crossbeam_channel::bounded;

    use super::*;
    use crate::crop::Rect;

    fn shared() -> Arc<Shared> {
        let sh = Shared::new(Arc::new(AtomicBool::new(false)));
        sh.set_crop(Rect::new(0, 0, 4, 4));
        sh
    }

    /// Publishes a new frame every `every` until `stop` is set; returns the number published.
    fn producer(sh: &Arc<Shared>, every: Duration, stop: Arc<AtomicBool>) -> std::thread::JoinHandle<u64> {
        let sh = sh.clone();
        std::thread::spawn(move || {
            let mut n = 0;
            while !stop.load(Ordering::Relaxed) {
                if let Some(buf) = sh.take_buffer() {
                    sh.publish(buf, true);
                    n += 1;
                }
                std::thread::sleep(every);
            }
            n
        })
    }

    #[test]
    fn sends_exactly_total_frames_on_the_clock() {
        let sh = shared();
        let stop = Arc::new(AtomicBool::new(false));
        let prod = producer(&sh, Duration::from_millis(7), stop.clone()); // uneven vs the 50 fps tick
        let (tx, rx) = bounded(8);
        let t = Instant::now();
        let drain = std::thread::spawn(move || rx.iter().count());
        let stats = run_pacer(&sh, 50, 25, tx, |_, _| {}).unwrap();
        let elapsed = t.elapsed();
        stop.store(true, Ordering::Relaxed);
        prod.join().unwrap();
        assert_eq!(drain.join().unwrap(), 25);
        assert_eq!(stats.sent, 25);
        assert!(elapsed >= Duration::from_millis(470) && elapsed < Duration::from_millis(900), "{elapsed:?}");
    }

    #[test]
    fn a_stalled_source_repeats_the_last_frame() {
        let sh = shared();
        sh.publish(sh.take_buffer().unwrap(), false);
        let (tx, rx) = bounded(32);
        let stats = run_pacer(&sh, 100, 20, tx, |_, _| {}).unwrap();
        assert_eq!(stats.sent, 20);
        assert_eq!(stats.repeated, 19, "every tick after the first repeats the only frame");
        assert_eq!(rx.iter().count(), 20);
    }

    #[test]
    fn a_slow_writer_makes_ticks_late_but_keeps_the_count() {
        let sh = shared();
        sh.publish(sh.take_buffer().unwrap(), false);
        let (tx, rx) = bounded(1);
        let drain = std::thread::spawn(move || {
            let mut n = 0;
            for _ in rx.iter() {
                n += 1;
                std::thread::sleep(Duration::from_millis(30));
            }
            n
        });
        let stats = run_pacer(&sh, 100, 12, tx, |_, _| {}).unwrap();
        assert_eq!(stats.sent, 12);
        assert!(stats.late > 0, "{stats:?}");
        assert_eq!(drain.join().unwrap(), 12);
    }

    #[test]
    fn no_frames_for_the_timeout_is_an_error() {
        let sh = shared();
        let (tx, _rx) = bounded(1);
        let e = run_pacer_with(&sh, 30, 5, tx, |_, _| {}, Duration::from_millis(80)).unwrap_err();
        assert_eq!(e.kind, ErrorKind::NoFrames);
    }

    #[test]
    fn cancel_ends_early_without_error() {
        let sh = shared();
        sh.publish(sh.take_buffer().unwrap(), false);
        let (tx, rx) = bounded(64);
        let cancel = sh.cancel.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            cancel.store(true, Ordering::Relaxed);
        });
        let stats = run_pacer(&sh, 20, 1000, tx, |_, _| {}).unwrap();
        t.join().unwrap();
        assert!(stats.sent > 0 && stats.sent < 20, "{stats:?}");
        assert_eq!(rx.iter().count() as u64, stats.sent);
    }

    #[test]
    fn a_capture_error_aborts_with_that_error() {
        let sh = shared();
        sh.publish(sh.take_buffer().unwrap(), false);
        let (tx, _rx) = bounded(64);
        let sh2 = sh.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(60));
            sh2.fail(AppError::display_changed());
        });
        let e = run_pacer(&sh, 20, 1000, tx, |_, _| {}).unwrap_err();
        t.join().unwrap();
        assert_eq!(e.kind, ErrorKind::DisplayChanged);
    }

    #[test]
    fn a_vanished_writer_is_ffmpeg_failed() {
        let sh = shared();
        sh.publish(sh.take_buffer().unwrap(), false);
        let (tx, rx) = bounded(2);
        drop(rx);
        let e = run_pacer(&sh, 30, 5, tx, |_, _| {}).unwrap_err();
        assert_eq!(e.kind, ErrorKind::FfmpegFailed);
    }

    #[test]
    fn progress_callback_fires_at_the_end() {
        let sh = shared();
        sh.publish(sh.take_buffer().unwrap(), false);
        let (tx, rx) = bounded(64);
        let mut last = 0;
        run_pacer(&sh, 100, 10, tx, |sent, _| last = sent).unwrap();
        assert_eq!(last, 10);
        drop(rx);
    }
}
