//! Finds the desktop window tree: Progman, the icon list view and Wallpaper Engine's windows.

use serde::Serialize;
use windows::core::{w, BOOL, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, EnumWindows, FindWindowW, GetAncestor, GetParent, GetWindowThreadProcessId, IsChild,
    IsWindowVisible, GA_PARENT,
};

use super::{class_name, hwnd_from, process_image_path, window_rect};
use crate::crop::Rect;
use crate::error::AppError;

const WPE_CLASSES: [&str; 2] = ["WPEDesktopDX11Window", "WPECloneView"];
const WPE_EXES: [&str; 2] = ["wallpaper64.exe", "wallpaper32.exe"];

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WpeWindow {
    pub hwnd: isize,
    pub class: String,
    pub rect: Rect,
    pub pid: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum TargetKind {
    Progman,
    WorkerW,
}

#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureTarget {
    pub hwnd: isize,
    pub rect: Rect,
    pub kind: TargetKind,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopWindows {
    pub progman: isize,
    pub progman_rect: Rect,
    pub listview: Option<isize>,
    pub icons_visible: bool,
    pub wpe: Vec<WpeWindow>,
    pub we_pid: Option<u32>,
    pub target: CaptureTarget,
}

unsafe extern "system" fn collect(hwnd: HWND, lparam: LPARAM) -> BOOL {
    (*(lparam.0 as *mut Vec<HWND>)).push(hwnd);
    BOOL(1)
}

/// Every descendant of `parent` (EnumChildWindows walks the whole subtree).
fn descendants(parent: HWND) -> Vec<HWND> {
    let mut v: Vec<HWND> = Vec::new();
    unsafe {
        let _ = EnumChildWindows(Some(parent), Some(collect), LPARAM(&mut v as *mut Vec<HWND> as isize));
    }
    v
}

fn top_level_windows() -> Vec<HWND> {
    let mut v: Vec<HWND> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(collect), LPARAM(&mut v as *mut Vec<HWND> as isize));
    }
    v
}

fn pid_of(hwnd: HWND) -> u32 {
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    pid
}

fn is_wpe_process(pid: u32) -> bool {
    process_image_path(pid)
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()))
        .is_some_and(|n| WPE_EXES.contains(&n.as_str()))
}

pub fn discover() -> Result<DesktopWindows, AppError> {
    let progman = unsafe { FindWindowW(w!("Progman"), PCWSTR::null()) }.map_err(|_| AppError::no_desktop_window())?;
    let progman_rect = window_rect(progman).ok_or_else(AppError::no_desktop_window)?;

    // 24H2+: everything sits under Progman. Pre-24H2 layouts (untested) put the WPE windows and the
    // icon view under top-level WorkerW windows, so walk those too.
    let mut all = descendants(progman);
    for top in top_level_windows() {
        if class_name(top) == "WorkerW" {
            all.extend(descendants(top));
        }
    }

    let mut listview = None;
    let mut wpe = Vec::new();
    for &h in &all {
        let class = class_name(h);
        if class == "SysListView32" && listview.is_none() {
            let parent_is_defview = unsafe { GetParent(h) }.is_ok_and(|p| class_name(p) == "SHELLDLL_DefView");
            if parent_is_defview {
                listview = Some(h);
            }
        } else if WPE_CLASSES.contains(&class.as_str()) && !wpe.iter().any(|w: &WpeWindow| w.hwnd == h.0 as isize) {
            let pid = pid_of(h);
            if !is_wpe_process(pid) {
                continue;
            }
            let Some(rect) = window_rect(h) else { continue };
            wpe.push(WpeWindow { hwnd: h.0 as isize, class, rect, pid });
        }
    }

    let icons_visible = listview.is_some_and(|l| unsafe { IsWindowVisible(l) }.as_bool());
    let we_pid = wpe.first().map(|w| w.pid);

    // Progman is the target when WE sits under it (this PC) or there is no WE. A top-level WorkerW host is
    // capturable by itself and excludes the icons.
    let mut target = CaptureTarget { hwnd: progman.0 as isize, rect: progman_rect, kind: TargetKind::Progman };
    if let Some(first) = wpe.first() {
        let host = unsafe { GetAncestor(hwnd_from(first.hwnd), GA_PARENT) };
        let under_progman = host.0.is_null() || host == progman || unsafe { IsChild(progman, host) }.as_bool();
        if !under_progman && class_name(host) == "WorkerW" {
            if let Some(rect) = window_rect(host) {
                target = CaptureTarget { hwnd: host.0 as isize, rect, kind: TargetKind::WorkerW };
            }
        }
    }

    Ok(DesktopWindows {
        progman: progman.0 as isize,
        progman_rect,
        listview: listview.map(|h| h.0 as isize),
        icons_visible,
        wpe,
        we_pid,
        target,
    })
}
