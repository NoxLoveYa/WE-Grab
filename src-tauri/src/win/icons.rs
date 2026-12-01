//! Desktop icon rectangles through UI Automation.
//!
//! UIA is the documented cross-process route to another app's controls. Nothing is allocated in or written
//! to explorer's memory, so security software has nothing to flag.

use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
use windows::Win32::UI::Accessibility::{CUIAutomation8, IUIAutomation2, TreeScope_Children};

use super::hwnd_from;
use crate::crop::Rect;

pub const ICON_SCAN_WARNING: &str = "Couldn't read desktop icon positions";

#[derive(Debug, Clone)]
pub struct IconScan {
    /// Screen-space physical px; each rect includes the icon's label.
    pub rects: Vec<Rect>,
    /// Set when UIA failed or timed out (`rects` is then empty). The job continues with it as a warning.
    pub warning: Option<String>,
}

/// Uninitializes COM on drop, but only if this call initialized it.
struct ComGuard(bool);

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

fn read_rects(listview: isize, timeout_ms: u32) -> windows::core::Result<Vec<Rect>> {
    // S_OK / S_FALSE mean we must balance with CoUninitialize; RPC_E_CHANGED_MODE means the thread is already an STA.
    let _com = ComGuard(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok());
    unsafe {
        let uia: IUIAutomation2 = CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
        uia.SetConnectionTimeout(timeout_ms)?;
        uia.SetTransactionTimeout(timeout_ms)?;
        let list = uia.ElementFromHandle(hwnd_from(listview))?;
        let items = list.FindAll(TreeScope_Children, &uia.CreateTrueCondition()?)?;
        let mut rects = Vec::new();
        for i in 0..items.Length()? {
            let Ok(r) = items.GetElement(i).and_then(|e| e.CurrentBoundingRectangle()) else { continue };
            let r = Rect::from(r);
            if !r.is_empty() {
                rects.push(r);
            }
        }
        Ok(rects)
    }
}

/// Icon rects of the desktop `SysListView32`. A UIA failure or timeout gives no rects and a warning.
pub fn icon_rects(listview: isize, timeout_ms: u32) -> IconScan {
    match read_rects(listview, timeout_ms) {
        Ok(rects) => IconScan { rects, warning: None },
        Err(_) => IconScan { rects: Vec::new(), warning: Some(ICON_SCAN_WARNING.to_string()) },
    }
}
