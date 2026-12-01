//! Small Win32 helpers: strings, DPI, time, disk, the kill-on-close job object, explorer and the registry.

pub mod desktop;
pub mod icons;
pub mod monitors;

use std::ffi::{c_void, OsString};
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, RECT};
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, CoUninitialize, IBindCtx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows::Win32::System::Registry::{RegGetValueW, HKEY, RRF_RT_REG_SZ};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{SHOpenFolderAndSelectItems, SHParseDisplayName};
use windows::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetWindowRect};

use crate::crop::Rect;

/// NUL-terminated UTF-16.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// UTF-16 up to the first NUL.
pub fn from_wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

impl From<RECT> for Rect {
    fn from(r: RECT) -> Self {
        Rect::new(r.left, r.top, r.right - r.left, r.bottom - r.top)
    }
}

pub fn hwnd_from(h: isize) -> HWND {
    HWND(h as *mut c_void)
}

pub fn window_rect(hwnd: HWND) -> Option<Rect> {
    let mut r = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut r) }.ok()?;
    Some(r.into())
}

pub fn class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    let n = unsafe { GetClassNameW(hwnd, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

/// Makes the process per-monitor DPI aware, so window and monitor rects are physical pixels.
/// An error (already set by the manifest) is fine.
pub fn ensure_dpi_aware() {
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

/// Local time as `YYYYMMDD-HHMMSS`.
pub fn local_timestamp() -> String {
    let t = unsafe { GetLocalTime() };
    format!("{:04}{:02}{:02}-{:02}{:02}{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
}

/// Free bytes for the caller on the volume holding `path` (or its nearest existing ancestor).
pub fn free_bytes(path: &Path) -> io::Result<u64> {
    let mut p = path;
    while !p.exists() {
        p = p.parent().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no existing ancestor"))?;
    }
    let w = wide(&p.to_string_lossy());
    let mut avail = 0u64;
    unsafe { GetDiskFreeSpaceExW(PCWSTR(w.as_ptr()), Some(&mut avail), None, None) }
        .map_err(|_| io::Error::last_os_error())?;
    Ok(avail)
}

struct JobHandle(HANDLE);
// The handle is only ever passed to Win32 calls that are thread-safe.
unsafe impl Send for JobHandle {}
unsafe impl Sync for JobHandle {}

static JOB: OnceLock<JobHandle> = OnceLock::new();

/// A process-wide job object that kills its members when WE-Grab exits for any reason.
pub fn kill_on_close_job() -> &'static HANDLE {
    &JOB.get_or_init(|| unsafe {
        let Ok(job) = CreateJobObjectW(None, PCWSTR::null()) else {
            return JobHandle(HANDLE::default());
        };
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let _ = SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const c_void,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );
        JobHandle(job)
    })
    .0
}

/// Puts a spawned child into the kill-on-close job.
pub fn assign_to_job(child: &std::process::Child) -> io::Result<()> {
    let job = *kill_on_close_job();
    if job.is_invalid() {
        return Err(io::Error::other("job object unavailable"));
    }
    unsafe { AssignProcessToJobObject(job, HANDLE(child.as_raw_handle())) }.map_err(|_| io::Error::last_os_error())
}

/// Opens an Explorer window with `path` selected, through the shell API: the path is handed over as a parsed
/// item, never as a command line, so no character in it can be taken for an option.
pub fn reveal_in_explorer(path: &Path) -> io::Result<()> {
    // COM must be up on this thread. S_FALSE / RPC_E_CHANGED_MODE just mean it already is; only a real
    // success is paired with an uninitialize.
    let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let result = (|| {
        let wide = wide(&path.to_string_lossy());
        let mut item: *mut ITEMIDLIST = std::ptr::null_mut();
        unsafe { SHParseDisplayName(PCWSTR(wide.as_ptr()), None::<&IBindCtx>, &mut item, 0, None) }
            .map_err(io::Error::other)?;
        let shown = unsafe { SHOpenFolderAndSelectItems(item, None, 0) }.map_err(io::Error::other);
        unsafe { CoTaskMemFree(Some(item as *const c_void)) };
        shown
    })();
    if com.is_ok() {
        unsafe { CoUninitialize() };
    }
    result
}

/// Opens `path` (a folder) in Explorer. The caller has checked the path (absolute, local).
pub fn open_dir(path: &Path) -> io::Result<()> {
    if !path.is_dir() {
        return Err(io::Error::new(io::ErrorKind::NotFound, format!("{} is not a folder", path.display())));
    }
    Command::new("explorer").arg(path).spawn().map(|_| ())
}

/// Full image path of a process, or `None` when it cannot be opened.
pub fn process_image_path(pid: u32) -> Option<PathBuf> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let r = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len);
        let _ = CloseHandle(h);
        r.ok()?;
        Some(PathBuf::from(OsString::from_wide(&buf[..len as usize])))
    }
}

/// A `REG_SZ` value, or `None` when missing or of another type.
pub fn reg_string(root: HKEY, sub: &str, value: &str) -> Option<String> {
    let sub = wide(sub);
    let val = wide(value);
    unsafe {
        let mut size = 0u32;
        let r = RegGetValueW(root, PCWSTR(sub.as_ptr()), PCWSTR(val.as_ptr()), RRF_RT_REG_SZ, None, None, Some(&mut size));
        if r.is_err() || size == 0 {
            return None;
        }
        let mut buf = vec![0u16; size as usize / 2 + 1];
        let mut size = (buf.len() * 2) as u32;
        let r = RegGetValueW(
            root,
            PCWSTR(sub.as_ptr()),
            PCWSTR(val.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut c_void),
            Some(&mut size),
        );
        if r.is_err() {
            return None;
        }
        Some(from_wide(&buf))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_round_trip() {
        let w = wide("Prog man ü");
        assert_eq!(*w.last().unwrap(), 0);
        assert_eq!(from_wide(&w), "Prog man ü");
        assert_eq!(from_wide(&[104, 105, 0, 120]), "hi");
    }

    #[test]
    fn timestamp_shape() {
        let t = local_timestamp();
        assert_eq!(t.len(), 15);
        assert_eq!(t.as_bytes()[8], b'-');
        assert!(t.chars().enumerate().all(|(i, c)| i == 8 || c.is_ascii_digit()));
    }

    #[test]
    fn free_bytes_walks_up_to_an_existing_ancestor() {
        let p = std::env::temp_dir().join("wegrab-no-such-dir").join("deeper");
        assert!(free_bytes(&p).unwrap() > 0);
    }

    #[test]
    fn own_process_has_an_image_path() {
        let p = process_image_path(std::process::id()).expect("own image path");
        assert!(p.is_file());
    }

    #[test]
    fn job_object_exists() {
        assert!(!kill_on_close_job().is_invalid());
    }
}
