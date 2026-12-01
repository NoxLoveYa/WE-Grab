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
