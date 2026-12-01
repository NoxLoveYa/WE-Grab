//! Pure geometry: mapping monitors into capture-frame space and finding the biggest icon-free crop.

use serde::Serialize;

use crate::error::AppError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    pub const fn right(&self) -> i32 {
        self.x + self.w
    }

    pub const fn bottom(&self) -> i32 {
        self.y + self.h
    }

    pub const fn is_empty(&self) -> bool {
        self.w <= 0 || self.h <= 0
    }

    pub fn intersects(&self, o: &Rect) -> bool {
        self.x < o.right() && o.x < self.right() && self.y < o.bottom() && o.y < self.bottom()
    }

    /// The overlap of the two rects, or `None` when they only touch or do not meet.
    pub fn intersect(&self, o: &Rect) -> Option<Rect> {
        let x = self.x.max(o.x);
        let y = self.y.max(o.y);
        let r = self.right().min(o.right());
        let b = self.bottom().min(o.bottom());
        (r > x && b > y).then(|| Rect::new(x, y, r - x, b - y))
    }

    pub const fn offset(&self, dx: i32, dy: i32) -> Rect {
        Rect::new(self.x + dx, self.y + dy, self.w, self.h)
    }
}

fn floor_even(v: i32) -> i32 {
    v - v.rem_euclid(2)
}

/// Maps a monitor rect (virtual-desktop px) into the target's frame coordinates.
///
/// The scale is 1.0 when the process is DPI-aware. Other values are tolerated.
pub fn to_capture_space(mon: Rect, target: Rect, frame_w: u32, frame_h: u32) -> Result<Rect, AppError> {
    if target.is_empty() || frame_w == 0 || frame_h == 0 {
        return Err(AppError::display_changed());
    }
    let sx = frame_w as f64 / target.w as f64;
    let sy = frame_h as f64 / target.h as f64;
    if (sx - 1.0).abs() > 1e-6 || (sy - 1.0).abs() > 1e-6 {
        eprintln!("[crop] frame {frame_w}x{frame_h} differs from target {}x{} (scale {sx:.3}/{sy:.3})", target.w, target.h);
    }
    let x = (((mon.x - target.x) as f64) * sx).round() as i32;
    let y = (((mon.y - target.y) as f64) * sy).round() as i32;
    let w = ((mon.w as f64) * sx).round() as i32;
    let h = ((mon.h as f64) * sy).round() as i32;

    let x = x.clamp(0, frame_w as i32);
    let y = y.clamp(0, frame_h as i32);
    let w = floor_even(w.min(frame_w as i32 - x));
    let h = floor_even(h.min(frame_h as i32 - y));
    if w <= 0 || h <= 0 {
        return Err(AppError::display_changed());
    }
    Ok(Rect::new(x, y, w, h))
}

/// Icon rects (screen coords) → monitor-local rects, clipped to the monitor. Rects off the monitor vanish.
pub fn icons_local(mon: Rect, icons: &[Rect]) -> Vec<Rect> {
    icons.iter().filter_map(|i| i.intersect(&mon)).map(|r| r.offset(-mon.x, -mon.y)).collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum IconCrop {
    Clean,
    /// `rect` is monitor-local; `fraction` = `rect.w / mon.w`.
    Crop { rect: Rect, fraction: f32 },
}

/// The closest even height for a width, keeping the monitor's aspect (error ≤ 1 px) and never above `mon_h`.
fn height_for(w: i32, mon_w: i32, mon_h: i32) -> i32 {
    let exact = w as f64 * mon_h as f64 / mon_w as f64;
    let h = 2 * (exact / 2.0).round() as i32;
    h.clamp(2, floor_even(mon_h).max(2))
}

/// Obstacles inside a monitor plus the only x/y values worth testing for a placement.
///
/// Any free placement can slide left until it hits 0 or an obstacle's right edge, then up until it hits 0 or an
/// obstacle's bottom edge, staying free. So only those candidate x/y values need testing.
struct Grid {
    obstacles: Vec<Rect>,
    xs: Vec<i32>,
    ys: Vec<i32>,
    mon_w: i32,
    mon_h: i32,
}

impl Grid {
    fn new(obstacles: Vec<Rect>, mon_w: i32, mon_h: i32) -> Self {
        let mut xs: Vec<i32> = std::iter::once(0).chain(obstacles.iter().map(Rect::right)).collect();
        let mut ys: Vec<i32> = std::iter::once(0).chain(obstacles.iter().map(Rect::bottom)).collect();
        xs.sort_unstable();
        xs.dedup();
        ys.sort_unstable();
        ys.dedup();
        Self { obstacles, xs, ys, mon_w, mon_h }
    }

    /// Free placements of a `w`×`h` rect. With `first_only` it stops at the first.
    fn placements(&self, w: i32, h: i32, first_only: bool) -> Vec<(i32, i32)> {
        let mut found = Vec::new();
        for &x in self.xs.iter().take_while(|&&x| x + w <= self.mon_w) {
            for &y in self.ys.iter().take_while(|&&y| y + h <= self.mon_h) {
                let cand = Rect::new(x, y, w, h);
                if !self.obstacles.iter().any(|o| o.intersects(&cand)) {
                    found.push((x, y));
                    if first_only {
                        return found;
                    }
                }
            }
        }
        found
    }

    fn feasible(&self, w: i32, first_only: bool) -> Vec<(i32, i32)> {
        self.placements(w, height_for(w, self.mon_w, self.mon_h), first_only)
    }
}

/// The largest rect with the monitor's aspect ratio that avoids every icon.
///
/// `pad` grows each icon rect first. If nothing at all is free, a 2 px sliver at the origin comes back, so
/// `fraction` is tiny and the UI warns.
pub fn icon_free_rect(mon_w: i32, mon_h: i32, icons_local: &[Rect], pad: i32) -> IconCrop {
    let mon = Rect::new(0, 0, mon_w, mon_h);
    let obstacles: Vec<Rect> = icons_local
        .iter()
        .filter_map(|r| Rect::new(r.x - pad, r.y - pad, r.w + 2 * pad, r.h + 2 * pad).intersect(&mon))
        .collect();
    if obstacles.is_empty() {
        return IconCrop::Clean;
    }

    let grid = Grid::new(obstacles, mon_w, mon_h);

    // Feasibility is monotonic in w: search the largest even w = 2k.
    let (mut lo, mut hi) = (1, floor_even(mon_w) / 2);
    if hi < 1 || grid.feasible(2, true).is_empty() {
        let w = 2.min(mon_w.max(2));
        return IconCrop::Crop {
            rect: Rect::new(0, 0, w, height_for(w, mon_w, mon_h)),
            fraction: w as f32 / mon_w.max(1) as f32,
        };
    }
    while lo < hi {
        let mid = (lo + hi + 1) / 2;
        if grid.feasible(2 * mid, true).is_empty() {
            hi = mid - 1;
        } else {
            lo = mid;
        }
    }
    let w = 2 * lo;
    let h = height_for(w, mon_w, mon_h);
    let (cx, cy) = (mon_w as i64, mon_h as i64);
    let dist = |&(x, y): &(i32, i32)| {
        let dx = 2 * x as i64 + w as i64 - cx;
        let dy = 2 * y as i64 + h as i64 - cy;
        dx * dx + dy * dy
    };
    let (x, y) = grid.feasible(w, false).into_iter().min_by_key(dist).expect("w was feasible");
    IconCrop::Crop { rect: Rect::new(x, y, w, h), fraction: w as f32 / mon_w as f32 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ErrorKind;

    #[test]
    fn maps_negative_x_monitor() {
        let target = Rect::new(-2560, 0, 5120, 1440);
        let left = to_capture_space(Rect::new(-2560, 0, 2560, 1440), target, 5120, 1440).unwrap();
        assert_eq!(left, Rect::new(0, 0, 2560, 1440));
        let right = to_capture_space(Rect::new(0, 0, 2560, 1440), target, 5120, 1440).unwrap();
        assert_eq!(right, Rect::new(2560, 0, 2560, 1440));
    }

    #[test]
    fn maps_mixed_sizes_with_y_offset() {
        // 2560x1440 at (0,0) and 1920x1080 at (2560,360)
        let target = Rect::new(0, 0, 4480, 1440);
        let small = to_capture_space(Rect::new(2560, 360, 1920, 1080), target, 4480, 1440).unwrap();
        assert_eq!(small, Rect::new(2560, 360, 1920, 1080));
        let big = to_capture_space(Rect::new(0, 0, 2560, 1440), target, 4480, 1440).unwrap();
        assert_eq!(big, Rect::new(0, 0, 2560, 1440));
    }

    #[test]
    fn scale_mismatch_scales_the_box() {
        // frame is 1.5x the window rect
        let target = Rect::new(0, 0, 2000, 1000);
        let r = to_capture_space(Rect::new(1000, 0, 1000, 1000), target, 3000, 1500).unwrap();
        assert_eq!(r, Rect::new(1500, 0, 1500, 1500));
    }

    #[test]
    fn mapping_clamps_and_rejects_empty() {
        let target = Rect::new(0, 0, 100, 100);
        // runs off the right edge: clamped, even
        let r = to_capture_space(Rect::new(51, 0, 100, 100), target, 100, 100).unwrap();
        assert_eq!(r, Rect::new(51, 0, 48, 100));
        // fully outside
        let e = to_capture_space(Rect::new(500, 0, 100, 100), target, 100, 100).unwrap_err();
        assert_eq!(e.kind, ErrorKind::DisplayChanged);
    }

    #[test]
    fn rect_basics() {
        let a = Rect::new(0, 0, 10, 10);
        assert!(a.intersects(&Rect::new(9, 9, 5, 5)));
        assert!(!a.intersects(&Rect::new(10, 0, 5, 5)), "touching edges do not intersect");
        assert_eq!(a.intersect(&Rect::new(5, 5, 10, 10)), Some(Rect::new(5, 5, 5, 5)));
        assert_eq!(a.intersect(&Rect::new(10, 0, 5, 5)), None);
        assert_eq!(a.offset(3, -2), Rect::new(3, -2, 10, 10));
    }

    #[test]
    fn icons_local_clips_and_offsets() {
        let mon = Rect::new(0, 0, 2560, 1440);
        let icons = [Rect::new(-100, 10, 160, 50), Rect::new(-2000, 0, 50, 50), Rect::new(2500, 1400, 200, 200)];
        let l = icons_local(mon, &icons);
        assert_eq!(l, vec![Rect::new(0, 10, 60, 50), Rect::new(2500, 1400, 60, 40)]);
        let left = icons_local(Rect::new(-2560, 0, 2560, 1440), &icons);
        assert_eq!(left, vec![Rect::new(2460, 10, 100, 50), Rect::new(560, 0, 50, 50)]);
    }

    #[test]
    fn no_icons_is_clean() {
        assert_eq!(icon_free_rect(2560, 1440, &[], 6), IconCrop::Clean);
        // icons entirely off the monitor count as none
        assert_eq!(icon_free_rect(2560, 1440, &[Rect::new(3000, 0, 50, 50)], 6), IconCrop::Clean);
    }

    fn assert_aspect(rect: Rect, mon_w: i32, mon_h: i32) {
        let ideal_h = rect.w as f64 * mon_h as f64 / mon_w as f64;
        assert!((rect.h as f64 - ideal_h).abs() <= 1.0, "aspect off: {rect:?} vs ideal h {ideal_h}");
    }

    #[test]
    fn left_icon_column_pushes_the_crop_right() {
        let icons = [Rect::new(0, 0, 120, 1440)];
        let IconCrop::Crop { rect, fraction } = icon_free_rect(2560, 1440, &icons, 0) else { panic!("expected crop") };
        assert!(rect.x >= 120, "{rect:?}");
        assert_eq!(rect.w, 2440);
        assert_aspect(rect, 2560, 1440);
        assert!((fraction - 2440.0 / 2560.0).abs() < 1e-4);
    }

    #[test]
    fn pad_grows_obstacles() {
        let icons = [Rect::new(0, 0, 100, 1440)];
        let IconCrop::Crop { rect, .. } = icon_free_rect(2560, 1440, &icons, 10) else { panic!("expected crop") };
        assert!(rect.x >= 110, "{rect:?}");
    }

    #[test]
    fn corner_icons_leave_a_big_crop() {
        // Recycle-bin-like icon bottom right: the crop slides up/left and stays large
        let icons = [Rect::new(2440, 1300, 120, 140)];
        let IconCrop::Crop { rect, fraction } = icon_free_rect(2560, 1440, &icons, 6) else { panic!("expected crop") };
        assert!(fraction > 0.9, "{rect:?} {fraction}");
        assert!(!Rect::new(2434, 1294, 132, 152).intersects(&rect));
        assert_aspect(rect, 2560, 1440);
    }

    #[test]
    fn fully_covered_monitor_gives_a_sliver() {
        let icons = [Rect::new(0, 0, 2560, 1440)];
        let IconCrop::Crop { rect, fraction } = icon_free_rect(2560, 1440, &icons, 0) else { panic!("expected crop") };
        assert!(fraction < 0.1, "{fraction}");
        assert!(rect.w > 0 && rect.h > 0);
    }

    #[test]
    fn nearly_covered_monitor_gives_a_tiny_rect() {
        // a grid of big tiles leaving 4 px gaps: only slivers fit
        let mut icons = Vec::new();
        for gx in 0..16 {
            for gy in 0..9 {
                icons.push(Rect::new(gx * 160, gy * 160, 156, 156));
            }
        }
        let IconCrop::Crop { rect, fraction } = icon_free_rect(2560, 1440, &icons, 0) else { panic!("expected crop") };
        assert!(fraction < 0.1, "{rect:?} {fraction}");
        assert!(icons.iter().all(|i| !i.intersects(&rect)));
    }

    #[test]
    fn sizes_are_always_even_and_inside() {
        let monitors = [(2560, 1440), (1920, 1080), (3440, 1440), (1366, 768), (1080, 1920)];
        for (w, h) in monitors {
            for (i, icons) in [
                vec![Rect::new(13, 7, 77, 91)],
                vec![Rect::new(w / 2 - 40, h / 2 - 40, 81, 83), Rect::new(0, 0, 61, 57)],
                (0..40).map(|k| Rect::new(11 + (k % 5) * 97, 9 + (k / 5) * 101, 83, 89)).collect(),
            ]
            .into_iter()
            .enumerate()
            {
                let IconCrop::Crop { rect, .. } = icon_free_rect(w, h, &icons, 7) else { panic!("expected crop") };
                assert_eq!(rect.w % 2, 0, "{w}x{h} case {i}: {rect:?}");
                assert_eq!(rect.h % 2, 0, "{w}x{h} case {i}: {rect:?}");
                assert!(rect.x >= 0 && rect.y >= 0 && rect.right() <= w && rect.bottom() <= h, "{rect:?}");
                assert_aspect(rect, w, h);
                for ic in &icons {
                    let padded = Rect::new(ic.x - 7, ic.y - 7, ic.w + 14, ic.h + 14);
                    assert!(!padded.intersects(&rect), "{w}x{h} case {i}: {rect:?} hits {ic:?}");
                }
            }
        }
    }
}
