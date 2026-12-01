//! Monitors: geometry from EnumDisplayMonitors, names and device paths from QueryDisplayConfig.

use std::collections::HashMap;

use serde::Serialize;
use windows::Win32::Devices::Display::{
    DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QueryDisplayConfig, DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
    DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME, DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO,
    DISPLAYCONFIG_SOURCE_DEVICE_NAME, DISPLAYCONFIG_TARGET_DEVICE_NAME, QDC_ONLY_ACTIVE_PATHS,
};
use windows::core::BOOL;
use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};

use super::from_wide;
use crate::crop::Rect;

const MONITORINFOF_PRIMARY: u32 = 1;
/// Tries for the display-config buffers (see `display_names`).
const QUERY_ATTEMPTS: usize = 5;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Monitor {
    /// Device path (QueryDisplayConfig `monitorDevicePath`), or the GDI name as a fallback.
    pub id: String,
    /// `\\.\DISPLAY1`
    pub gdi_name: String,
    /// e.g. `Monitor-A`
    pub friendly: Option<String>,
    /// Physical px in virtual-desktop coordinates (may be negative).
    pub rect: Rect,
    pub primary: bool,
    /// `MDT_EFFECTIVE_DPI`
    pub dpi: u32,
    /// 1-based, sorted by (x, y): "M1", "M2".
    pub index: u32,
}

struct RawMonitor {
    hmon: HMONITOR,
    gdi_name: String,
    rect: Rect,
    primary: bool,
}

unsafe extern "system" fn collect(hmon: HMONITOR, _: HDC, _: *mut RECT, lparam: LPARAM) -> BOOL {
    let out = &mut *(lparam.0 as *mut Vec<RawMonitor>);
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    if GetMonitorInfoW(hmon, &mut info as *mut MONITORINFOEXW as *mut MONITORINFO).as_bool() {
        out.push(RawMonitor {
            hmon,
            gdi_name: from_wide(&info.szDevice),
            rect: info.monitorInfo.rcMonitor.into(),
            primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
        });
    }
    BOOL(1)
}

/// GDI device name (`\\.\DISPLAY1`) → (friendly name, device path), for every active display path.
fn display_names() -> HashMap<String, (Option<String>, String)> {
    let mut out = HashMap::new();
    unsafe {
        // The display topology can change between asking for the buffer sizes and filling the buffers (a monitor
        // plugged in right then): the query then says INSUFFICIENT_BUFFER and the sizes must be asked for again.
        let mut result = None;
        for _ in 0..QUERY_ATTEMPTS {
            let (mut np, mut nm) = (0u32, 0u32);
            if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut np, &mut nm).is_err() {
                return out;
            }
            let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); np as usize];
            let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); nm as usize];
            let status = QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut np, paths.as_mut_ptr(), &mut nm, modes.as_mut_ptr(), None);
            if status == ERROR_INSUFFICIENT_BUFFER {
                continue;
            }
            if status.is_err() {
                return out;
            }
            paths.truncate(np as usize);
            result = Some(paths);
            break;
        }
        let Some(paths) = result else { return out };
        for p in &paths {
            let mut src = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
            src.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
            src.header.size = std::mem::size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32;
            src.header.adapterId = p.sourceInfo.adapterId;
            src.header.id = p.sourceInfo.id;
            if DisplayConfigGetDeviceInfo(&mut src.header) != 0 {
                continue;
            }
            let mut tgt = DISPLAYCONFIG_TARGET_DEVICE_NAME::default();
            tgt.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME;
            tgt.header.size = std::mem::size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32;
            tgt.header.adapterId = p.targetInfo.adapterId;
            tgt.header.id = p.targetInfo.id;
            if DisplayConfigGetDeviceInfo(&mut tgt.header) != 0 {
                continue;
            }
            let friendly = from_wide(&tgt.monitorFriendlyDeviceName);
            let friendly = (!friendly.is_empty()).then_some(friendly);
            out.insert(from_wide(&src.viewGdiDeviceName), (friendly, from_wide(&tgt.monitorDevicePath)));
        }
    }
    out
}

/// All attached monitors, sorted left-to-right then top-to-bottom, with 1-based `index`.
pub fn enumerate() -> Vec<Monitor> {
    let mut raw: Vec<RawMonitor> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(collect), LPARAM(&mut raw as *mut Vec<RawMonitor> as isize));
    }
    let names = display_names();

    let mut mons: Vec<Monitor> = raw
        .into_iter()
        .map(|m| {
            let (friendly, path) = names.get(&m.gdi_name).cloned().unwrap_or((None, String::new()));
            let (mut dx, mut dy) = (96u32, 96u32);
            let dpi = unsafe { GetDpiForMonitor(m.hmon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) }.map_or(96, |_| dx);
            Monitor {
                id: if path.is_empty() { m.gdi_name.clone() } else { path },
                gdi_name: m.gdi_name,
                friendly,
                rect: m.rect,
                primary: m.primary,
                dpi,
                index: 0,
            }
        })
        .collect();
    mons.sort_by_key(|m| (m.rect.x, m.rect.y));
    for (i, m) in mons.iter_mut().enumerate() {
        m.index = i as u32 + 1;
    }
    mons
}
