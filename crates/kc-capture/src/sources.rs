//! What can be recorded: displays and real application windows.
use crate::gfx::{Capture, Gpu, Readback};
use crate::{win, Image, Source, SourceId};
use anyhow::{Context, Result};
use std::collections::HashMap;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use windows::core::{BOOL, PCWSTR};
use windows::Win32::Devices::Display::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub fn list() -> Result<Vec<Source>> {
    let _dpi = win::DpiScope::new();
    let mut out = monitors();
    out.extend(windows());
    Ok(out)
}

fn monitors() -> Vec<Source> {
    unsafe extern "system" fn cb(m: HMONITOR, _: HDC, _: *mut RECT, l: LPARAM) -> BOOL { (*(l.0 as *mut Vec<HMONITOR>)).push(m); true.into() }
    let mut v: Vec<HMONITOR> = vec![];
    unsafe { let _ = EnumDisplayMonitors(None, None, Some(cb), LPARAM(&mut v as *mut _ as isize)); }
    let names = monitor_names();
    let mut out: Vec<Source> = v.into_iter().filter_map(|m| {
        let i = win::monitor_info(m)?;
        let r = win::px(i.monitorInfo.rcMonitor);
        let dev = from_wide(&i.szDevice);
        Some(Source { id: SourceId::Monitor(m.0 as isize), title: names.get(&dev).cloned().unwrap_or_default(), app: "Display".into(), exe: None, width: r.w as u32, height: r.h as u32, x: r.x, y: r.y, primary: i.monitorInfo.dwFlags & 1 != 0 })
    }).collect();
    out.sort_by_key(|s| (!s.primary, s.x, s.y));
    for (i, s) in out.iter_mut().enumerate() { s.title = if s.title.is_empty() { format!("Display {}", i + 1) } else { format!("Display {} ({})", i + 1, s.title) }; }
    out
}

/// GDI device name to the name printed on the monitor.
fn monitor_names() -> HashMap<String, String> {
    let mut out = HashMap::new();
    unsafe {
        let (mut np, mut nm) = (0, 0);
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut np, &mut nm).is_err() { return out; }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); np as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); nm as usize];
        if QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut np, paths.as_mut_ptr(), &mut nm, modes.as_mut_ptr(), None).is_err() { return out; }
        for p in paths.iter().take(np as usize) {
            let mut s = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
            s.header = DISPLAYCONFIG_DEVICE_INFO_HEADER { r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, size: std::mem::size_of_val(&s) as u32, adapterId: p.sourceInfo.adapterId, id: p.sourceInfo.id };
            let mut t = DISPLAYCONFIG_TARGET_DEVICE_NAME::default();
            t.header = DISPLAYCONFIG_DEVICE_INFO_HEADER { r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME, size: std::mem::size_of_val(&t) as u32, adapterId: p.targetInfo.adapterId, id: p.targetInfo.id };
            if DisplayConfigGetDeviceInfo(&mut s.header) == 0 && DisplayConfigGetDeviceInfo(&mut t.header) == 0 {
                let n = from_wide(&t.monitorFriendlyDeviceName);
                out.insert(from_wide(&s.viewGdiDeviceName), if n.is_empty() { "Built-in".into() } else { n });
            }
        }
    }
    out
}
fn from_wide(b: &[u16]) -> String { String::from_utf16_lossy(&b[..b.iter().position(|c| *c == 0).unwrap_or(b.len())]) }

fn windows() -> Vec<Source> {
    unsafe extern "system" fn cb(h: HWND, l: LPARAM) -> BOOL { (*(l.0 as *mut Vec<HWND>)).push(h); true.into() }
    let mut v: Vec<HWND> = vec![];
    unsafe { let _ = EnumWindows(Some(cb), LPARAM(&mut v as *mut _ as isize)); }
    let mut names = HashMap::new();
    v.into_iter().filter_map(|h| window(h, &mut names)).collect()
}

fn window(h: HWND, names: &mut HashMap<PathBuf, String>) -> Option<Source> {
    unsafe {
        if !IsWindowVisible(h).as_bool() { return None; }
        let ex = GetWindowLongPtrW(h, GWL_EXSTYLE) as u32;
        let app_window = ex & WS_EX_APPWINDOW.0 != 0;
        if ex & WS_EX_TOOLWINDOW.0 != 0 { return None; }
        if !app_window && (ex & WS_EX_NOACTIVATE.0 != 0 || GetWindow(h, GW_OWNER).is_ok_and(|o| !o.is_invalid())) { return None; }
        let mut cloaked = 0u32;
        let _ = DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut cloaked as *mut _ as *mut c_void, 4);
        if cloaked != 0 { return None; }
        let mut aff = 0;
        if GetWindowDisplayAffinity(h, &mut aff).is_ok() && aff != 0 { return None; }
        let title = win::window_title(h);
        if title.trim().is_empty() { return None; }
        let mut cls = [0u16; 128];
        let n = GetClassNameW(h, &mut cls).max(0) as usize;
        if ["Progman", "WorkerW", "Shell_TrayWnd", "Shell_SecondaryTrayWnd"].contains(&String::from_utf16_lossy(&cls[..n]).as_str()) { return None; }
        let mut pid = win::window_pid(h);
        if pid == std::process::id() { return None; }
        let r = if IsIconic(h).as_bool() {
            let mut p = WINDOWPLACEMENT { length: std::mem::size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
            GetWindowPlacement(h, &mut p).ok()?;
            win::px(p.rcNormalPosition)
        } else { win::window_bounds(h)? };
        if r.w < 80 || r.h < 60 { return None; }
        let mut exe = win::process_path(pid);
        // Store apps sit inside a shared host process; the real app owns a child window.
        if exe.as_deref().and_then(Path::file_name).is_some_and(|f| f.eq_ignore_ascii_case("ApplicationFrameHost.exe")) {
            if let Some(p) = hosted_pid(h, pid) { pid = p; exe = win::process_path(pid); }
        }
        let app = match &exe { Some(p) => names.entry(p.clone()).or_insert_with(|| app_name(p)).clone(), None => title.clone() };
        Some(Source { id: SourceId::Window(h.0 as isize), title, app, exe, width: r.w as u32, height: r.h as u32, x: r.x, y: r.y, primary: false })
    }
}
fn hosted_pid(h: HWND, host: u32) -> Option<u32> {
    unsafe extern "system" fn cb(h: HWND, l: LPARAM) -> BOOL {
        let s = &mut *(l.0 as *mut (u32, u32));
        let p = win::window_pid(h);
        if p != 0 && p != s.0 { s.1 = p; return false.into(); }
        true.into()
    }
    let mut s = (host, 0u32);
    unsafe { let _ = EnumChildWindows(Some(h), Some(cb), LPARAM(&mut s as *mut _ as isize)); }
    (s.1 != 0).then_some(s.1)
}

/// "Google Chrome" rather than "chrome.exe".
fn app_name(p: &Path) -> String { description(p).unwrap_or_else(|| p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()) }
fn description(p: &Path) -> Option<String> {
    unsafe {
        let w = win::wide(p.as_os_str());
        let n = GetFileVersionInfoSizeW(PCWSTR(w.as_ptr()), None);
        if n == 0 { return None; }
        let mut b = vec![0u8; n as usize];
        GetFileVersionInfoW(PCWSTR(w.as_ptr()), None, n, b.as_mut_ptr() as *mut c_void).ok()?;
        let query = |q: &str| -> Option<(*const u8, usize)> {
            let q: Vec<u16> = q.encode_utf16().chain(Some(0)).collect();
            let (mut v, mut l) = (std::ptr::null_mut(), 0);
            (VerQueryValueW(b.as_ptr() as *const c_void, PCWSTR(q.as_ptr()), &mut v, &mut l).as_bool() && !v.is_null() && l > 0).then_some((v as *const u8, l as usize))
        };
        let (t, l) = query("\\VarFileInfo\\Translation")?;
        if l < 4 { return None; }
        let (lang, cp) = ((t as *const u16).read_unaligned(), (t as *const u16).add(1).read_unaligned());
        let (s, l) = query(&format!("\\StringFileInfo\\{lang:04x}{cp:04x}\\FileDescription"))?;
        let s = from_wide(std::slice::from_raw_parts(s as *const u16, l));
        let s = s.trim();
        (!s.is_empty()).then(|| s.to_string())
    }
}

pub fn thumbnail(id: &SourceId, max_width: u32) -> Result<Image> {
    let _dpi = win::DpiScope::new();
    let _com = win::Com::new();
    let gpu = Gpu::new()?;
    let mut cap = Capture::open(&gpu, id, 0)?;
    let f = cap.first(id, 800)?;
    let img = Readback::default().read(&gpu, &f).context("Could not read the picture")?;
    Ok(shrink(img, max_width.max(1)))
}

/// Area-average downscale.
pub fn shrink(img: Image, max_w: u32) -> Image {
    if img.width <= max_w { return img; }
    let (w, h) = (max_w, ((img.height as u64 * max_w as u64 / img.width as u64) as u32).max(1));
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        let (y0, y1) = ((y as u64 * img.height as u64 / h as u64) as usize, (((y + 1) as u64 * img.height as u64).div_ceil(h as u64) as usize).min(img.height as usize));
        for x in 0..w {
            let (x0, x1) = ((x as u64 * img.width as u64 / w as u64) as usize, (((x + 1) as u64 * img.width as u64).div_ceil(w as u64) as usize).min(img.width as usize));
            let mut s = [0u32; 3];
            for yy in y0..y1 { for px in img.rgba[(yy * img.width as usize + x0) * 4..(yy * img.width as usize + x1) * 4].chunks_exact(4) { for c in 0..3 { s[c] += px[c] as u32; } } }
            let n = ((y1 - y0) * (x1 - x0)).max(1) as u32;
            rgba.extend([(s[0] / n) as u8, (s[1] / n) as u8, (s[2] / n) as u8, 255]);
        }
    }
    Image { width: w, height: h, rgba }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shrinks() {
        let mut rgba = vec![];
        for _ in 0..4 { for x in 0..8 { let v = if x < 4 { 200 } else { 100 }; rgba.extend([v, v, v, 255]); } }
        let o = shrink(Image { width: 8, height: 4, rgba }, 2);
        assert_eq!((o.width, o.height, o.rgba), (2, 1, vec![200, 200, 200, 255, 100, 100, 100, 255]));
    }
}
