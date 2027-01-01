//! Small Win32 helpers.
use crate::{geometry::Px, SourceId};
use std::ffi::c_void;
use std::path::PathBuf;
use std::time::Duration;
use windows::core::PWSTR;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub fn hwnd(h: isize) -> HWND { HWND(h as *mut c_void) }
pub fn hmon(h: isize) -> HMONITOR { HMONITOR(h as *mut c_void) }
pub fn px(r: RECT) -> Px { Px { x: r.left, y: r.top, w: r.right - r.left, h: r.bottom - r.top } }

/// Real (physical) pixels for this thread while alive, whatever the process is set to.
pub struct DpiScope(DPI_AWARENESS_CONTEXT);
impl DpiScope { pub fn new() -> Self { Self(unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) }) } }
impl Drop for DpiScope { fn drop(&mut self) { if !self.0 .0.is_null() { unsafe { SetThreadDpiAwarenessContext(self.0); } } } }

/// COM for this thread. Harmless if the thread already has it in another mode.
pub struct Com(bool);
impl Com { pub fn new() -> Self { Self(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok()) } }
impl Drop for Com { fn drop(&mut self) { if self.0 { unsafe { CoUninitialize() } } } }

/// Accurate short sleeps (the default timer tick is 15.6 ms, too coarse for 60 fps).
pub struct Timer(Option<HANDLE>);
impl Timer {
    pub fn new() -> Self { Self(unsafe { CreateWaitableTimerExW(None, None, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS.0) }.ok()) }
    pub fn sleep(&self, hns: i64) {
        if hns <= 0 { return; }
        if let Some(h) = self.0 {
            let due = -hns;
            unsafe { if SetWaitableTimer(h, &due, 0, None, None, false).is_ok() { WaitForSingleObject(h, 1000 + (hns / 10_000) as u32); return; } }
        }
        std::thread::sleep(Duration::from_nanos(hns as u64 * 100));
    }
}
impl Drop for Timer { fn drop(&mut self) { if let Some(h) = self.0 { unsafe { let _ = CloseHandle(h); } } } }

/// What WGC records of a window: the DWM frame bounds, not GetWindowRect (which adds invisible borders).
pub fn window_bounds(h: HWND) -> Option<Px> {
    let mut r = RECT::default();
    unsafe {
        if DwmGetWindowAttribute(h, DWMWA_EXTENDED_FRAME_BOUNDS, &mut r as *mut _ as *mut c_void, std::mem::size_of::<RECT>() as u32).is_err() { GetWindowRect(h, &mut r).ok()?; }
    }
    let p = px(r);
    (p.w > 0 && p.h > 0).then_some(p)
}
pub fn monitor_info(m: HMONITOR) -> Option<MONITORINFOEXW> {
    let mut i = MONITORINFOEXW::default();
    i.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    unsafe { GetMonitorInfoW(m, &mut i as *mut _ as *mut MONITORINFO) }.as_bool().then_some(i)
}
/// Screen rectangle of a source now; None while it has none (minimised or gone).
pub fn source_bounds(id: &SourceId) -> Option<Px> {
    match *id {
        SourceId::Monitor(m) => monitor_info(hmon(m)).map(|i| px(i.monitorInfo.rcMonitor)),
        SourceId::Window(w) => if unsafe { IsIconic(hwnd(w)) }.as_bool() { None } else { window_bounds(hwnd(w)) },
    }
}
pub fn dpi_scale(id: &SourceId) -> f32 {
    let dpi = unsafe {
        match *id {
            SourceId::Window(w) => GetDpiForWindow(hwnd(w)),
            SourceId::Monitor(m) => { let (mut x, mut y) = (96, 96); let _ = GetDpiForMonitor(hmon(m), MDT_EFFECTIVE_DPI, &mut x, &mut y); x }
        }
    };
    if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 }
}
pub fn window_pid(h: HWND) -> u32 { let mut p = 0; unsafe { GetWindowThreadProcessId(h, Some(&mut p)); } p }
pub fn window_title(h: HWND) -> String {
    let mut b = [0u16; 512];
    let n = unsafe { GetWindowTextW(h, &mut b) };
    String::from_utf16_lossy(&b[..n.max(0) as usize])
}
pub fn process_path(pid: u32) -> Option<PathBuf> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut b = vec![0u16; 2048];
        let mut n = b.len() as u32;
        let r = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(b.as_mut_ptr()), &mut n);
        let _ = CloseHandle(h);
        r.ok()?;
        Some(String::from_utf16_lossy(&b[..n as usize]).into())
    }
}
/// UTF-16, zero-terminated.
pub fn wide(s: &std::ffi::OsStr) -> Vec<u16> { use std::os::windows::ffi::OsStrExt; s.encode_wide().chain(Some(0)).collect() }
/// Take ownership of a CoTaskMem string.
pub fn take_pwstr(p: PWSTR) -> String { if p.is_null() { return String::new(); } unsafe { let s = p.to_string().unwrap_or_default(); CoTaskMemFree(Some(p.0 as *const c_void)); s } }
