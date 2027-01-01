//! The few Win32 pieces egui does not cover: hotkeys, tray icon, recycle bin, clipboard files, window tweaks.
use anyhow::{anyhow, bail, Context as _, Result};
use std::{os::windows::ffi::OsStrExt, path::Path, sync::{atomic::{AtomicU32, Ordering}, OnceLock}};
use windows::{core::{w, BOOL, PCWSTR}, Win32::{
    Foundation::{GlobalFree, HANDLE, HWND, LPARAM, LRESULT, POINT, WPARAM},
    Graphics::{Dwm::*, Gdi::{CreateBitmap, DeleteObject}},
    System::{DataExchange::*, LibraryLoader::GetModuleHandleW, Memory::*, Threading::GetCurrentProcessId},
    UI::{Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*},
}};

pub fn wide(s: impl AsRef<std::ffi::OsStr>) -> Vec<u16> { s.as_ref().encode_wide().chain([0]).collect() }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event { ToggleRecord, Pause, Marker, TrayOpen, TrayRecord, TrayQuit, /// After registering: which of the three another program already owns.
    Hotkeys([bool; 3]) }

/// A hotkey like "Ctrl+Alt+R".
pub fn parse_hotkey(s: &str) -> Option<(u32, u32)> {
    let mut m = 0u32;
    let mut vk = None;
    for p in s.split('+').map(str::trim) {
        match p.to_ascii_lowercase().as_str() {
            "ctrl" => m |= MOD_CONTROL.0, "alt" => m |= MOD_ALT.0, "shift" => m |= MOD_SHIFT.0, "win" => m |= MOD_WIN.0,
            k if k.len() == 1 && k.as_bytes()[0].is_ascii_alphanumeric() => vk = Some(k.as_bytes()[0].to_ascii_uppercase() as u32),
            k if k.starts_with('f') => { let n: u32 = k[1..].parse().ok()?; if !(1..=24).contains(&n) { return None; } vk = Some(0x6F + n) }
            _ => return None,
        }
    }
    let vk = vk?;
    // A bare letter would swallow normal typing everywhere.
    if m == 0 && vk < 0x70 { return None; }
    Some((m, vk))
}

static THREAD: AtomicU32 = AtomicU32::new(0);
type Sink = Box<dyn Fn(Event) + Send + Sync>;
static SINK: OnceLock<Sink> = OnceLock::new();
static KEYS: std::sync::Mutex<[Option<(u32, u32)>; 3]> = std::sync::Mutex::new([None; 3]);
const WM_TRAY: u32 = WM_APP + 1;
const WM_REKEY: u32 = WM_APP + 2;
const WM_TIPTEXT: u32 = WM_APP + 3;
const WM_RETRAY: u32 = WM_APP + 4;
static TASKBAR: AtomicU32 = AtomicU32::new(0);
/// The tray icon is showing.
pub static TRAY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Runs a hidden window on its own thread for global hotkeys and the tray icon.
pub fn start_shell(keys: [Option<(u32, u32)>; 3], sink: impl Fn(Event) + Send + Sync + 'static) {
    if SINK.set(Box::new(sink)).is_err() { return; }
    *KEYS.lock().unwrap() = keys;
    std::thread::Builder::new().name("shell".into()).spawn(|| if let Err(e) = unsafe { shell_loop() } { log::error!("tray/hotkeys unavailable: {e:#}"); }).ok();
}
pub fn set_hotkeys(keys: [Option<(u32, u32)>; 3]) { *KEYS.lock().unwrap() = keys; post(WM_REKEY, 0); }
pub fn set_tray_recording(on: bool) { post(WM_TIPTEXT, on as usize); }
fn post(msg: u32, w: usize) { let t = THREAD.load(Ordering::Acquire); if t != 0 { unsafe { let _ = PostThreadMessageW(t, msg, WPARAM(w), LPARAM(0)); } } }
fn emit(e: Event) { if let Some(s) = SINK.get() { s(e) } }

unsafe fn register() {
    let k = *KEYS.lock().unwrap();
    let mut taken = [false; 3];
    for (i, k) in k.iter().enumerate() {
        let _ = UnregisterHotKey(None, i as i32 + 1);
        if let Some((m, vk)) = k { if RegisterHotKey(None, i as i32 + 1, HOT_KEY_MODIFIERS(*m) | MOD_NOREPEAT, *vk).is_err() { taken[i] = true; } }
    }
    emit(Event::Hotkeys(taken));
}
unsafe extern "system" fn tray_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // Explorer restarted and forgot every tray icon.
    if msg != 0 && msg == TASKBAR.load(Ordering::Relaxed) { post(WM_RETRAY, 0); return LRESULT(0); }
    if msg == WM_TRAY {
        match lp.0 as u32 & 0xffff {
            WM_LBUTTONUP => emit(Event::TrayOpen),
            WM_RBUTTONUP => {
                if let Ok(m) = CreatePopupMenu() {
                    let _ = AppendMenuW(m, MF_STRING, 1, w!("Open Kustcast"));
                    let _ = AppendMenuW(m, MF_STRING, 2, w!("Start or stop recording"));
                    let _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
                    let _ = AppendMenuW(m, MF_STRING, 3, w!("Quit"));
                    let mut p = POINT::default();
                    let _ = GetCursorPos(&mut p);
                    let _ = SetForegroundWindow(h);
                    match TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON, p.x, p.y, None, h, None).0 { 1 => emit(Event::TrayOpen), 2 => emit(Event::TrayRecord), 3 => emit(Event::TrayQuit), _ => {} }
                    let _ = DestroyMenu(m);
                }
            }
            _ => {}
        }
        return LRESULT(0);
    }
    DefWindowProcW(h, msg, wp, lp)
}
unsafe fn shell_loop() -> Result<()> {
    THREAD.store(windows::Win32::System::Threading::GetCurrentThreadId(), Ordering::Release);
    let inst = GetModuleHandleW(None)?;
    let cls = WNDCLASSW { lpfnWndProc: Some(tray_proc), hInstance: inst.into(), lpszClassName: w!("KustcastShell"), ..Default::default() };
    RegisterClassW(&cls);
    let h = CreateWindowExW(WINDOW_EX_STYLE(0), w!("KustcastShell"), w!("KustcastShell"), WINDOW_STYLE(0), 0, 0, 0, 0, None, None, Some(inst.into()), None)?;
    let (px, n) = icon_rgba(32);
    let icon = make_icon(&px, n as i32)?;
    let mut nid = NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: h, uID: 1, uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP, uCallbackMessage: WM_TRAY, hIcon: icon, ..Default::default() };
    let tip = |n: &mut NOTIFYICONDATAW, s: &str| { n.szTip = [0; 128]; for (d, c) in n.szTip.iter_mut().take(127).zip(s.encode_utf16()) { *d = c; } };
    tip(&mut nid, "Kustcast");
    TASKBAR.store(RegisterWindowMessageW(w!("TaskbarCreated")), Ordering::Relaxed);
    let add = |n: &NOTIFYICONDATAW| { let ok = Shell_NotifyIconW(NIM_ADD, n).as_bool(); TRAY.store(ok, Ordering::Release); if !ok { log::warn!("the tray icon could not be added"); } };
    add(&nid);
    register();
    let mut m = MSG::default();
    while GetMessageW(&mut m, None, 0, 0).0 > 0 {
        if m.hwnd.is_invalid() { match m.message {
            WM_HOTKEY => emit([Event::ToggleRecord, Event::Pause, Event::Marker][(m.wParam.0.clamp(1, 3)) - 1]),
            WM_REKEY => register(),
            WM_RETRAY => add(&nid),
            WM_TIPTEXT => { tip(&mut nid, if m.wParam.0 == 1 { "Kustcast is recording" } else { "Kustcast" }); let _ = Shell_NotifyIconW(NIM_MODIFY, &nid); }
            _ => {}
        } }
        let _ = TranslateMessage(&m);
        DispatchMessageW(&m);
    }
    let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
    Ok(())
}
/// Remove the tray icon and end the shell thread; called on exit.
pub fn stop_shell() { post(WM_QUIT, 0); std::thread::sleep(std::time::Duration::from_millis(40)); }

unsafe fn make_icon(rgba: &[u8], n: i32) -> Result<HICON> {
    let bgra: Vec<u8> = rgba.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0], p[3]]).collect();
    let color = CreateBitmap(n, n, 1, 32, Some(bgra.as_ptr() as _));
    let mask = CreateBitmap(n, n, 1, 1, None);
    let ic = CreateIconIndirect(&ICONINFO { fIcon: BOOL(1), xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color });
    let _ = DeleteObject(color.into());
    let _ = DeleteObject(mask.into());
    Ok(ic?)
}

/// The app icon, drawn in code: a dark tile, the lamp, two arcs of light and the shore line.
pub fn icon_rgba(n: usize) -> (Vec<u8>, usize) {
    const S: usize = 4;
    let mut out = vec![0u8; n * n * 4];
    let u = 24.0 / n as f32;
    for y in 0..n { for x in 0..n {
        let mut acc = [0f32; 4];
        for sy in 0..S { for sx in 0..S {
            let px = (x as f32 + (sx as f32 + 0.5) / S as f32) * u;
            let py = (y as f32 + (sy as f32 + 0.5) / S as f32) * u;
            // rounded tile
            let q = ((px - 12.0).abs() - 6.5).max(0.0).hypot(((py - 12.0).abs() - 6.5).max(0.0));
            if q > 5.3 { continue; }
            let mut c = [23.0, 24.0, 27.0];
            let (dx, dy) = (px - 8.2, py - 11.0);
            let (r, a) = (dx.hypot(dy), dy.atan2(dx).abs());
            if r < 2.9 { c = [244.0, 179.0, 44.0]; }
            if ((r - 5.9).abs() < 0.95 && a < 0.95) || ((r - 9.3).abs() < 0.95 && a < 0.72) { c = [236.0, 237.0, 239.0]; }
            if (py - 18.6).abs() < 0.95 && px > 5.2 && px < 18.8 { c = [236.0, 237.0, 239.0]; }
            for i in 0..3 { acc[i] += c[i]; }
            acc[3] += 1.0;
        } }
        let o = (y * n + x) * 4;
        if acc[3] > 0.0 { for i in 0..3 { out[o + i] = (acc[i] / acc[3]) as u8; } out[o + 3] = (acc[3] / (S * S) as f32 * 255.0) as u8; }
    } }
    (out, n)
}

/// Find one of our own top-level windows by title.
pub fn own_window(title: &str) -> Option<isize> {
    struct Q { title: Vec<u16>, pid: u32, out: isize }
    unsafe extern "system" fn cb(h: HWND, l: LPARAM) -> BOOL {
        let q = &mut *(l.0 as *mut Q);
        let mut pid = 0;
        GetWindowThreadProcessId(h, Some(&mut pid));
        if pid == q.pid { let mut b = [0u16; 128]; let n = GetWindowTextW(h, &mut b) as usize; if b[..n] == q.title[..q.title.len() - 1] { q.out = h.0 as isize; return BOOL(0); } }
        BOOL(1)
    }
    let mut q = Q { title: wide(title), pid: unsafe { GetCurrentProcessId() }, out: 0 };
    unsafe { let _ = EnumWindows(Some(cb), LPARAM(&mut q as *mut _ as isize)); }
    (q.out != 0).then_some(q.out)
}
/// Rounded corners and a border colour for our borderless windows (Windows 11; ignored on 10).
pub fn dress_window(hwnd: isize, light: bool) {
    unsafe {
        let h = HWND(hwnd as _);
        let pref = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(h, DWMWA_WINDOW_CORNER_PREFERENCE, &pref as *const _ as _, 4);
        let border: u32 = if light { 0x00CDC6C2 } else { 0x00403A36 };
        let _ = DwmSetWindowAttribute(h, DWMWA_BORDER_COLOR, &border as *const _ as _, 4);
        let dark = BOOL(!light as i32);
        let _ = DwmSetWindowAttribute(h, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const _ as _, 4);
    }
}

/// Send a file or folder to the recycle bin.
pub fn recycle(path: &Path) -> Result<()> {
    let mut from = wide(path);
    from.push(0);
    let mut op = SHFILEOPSTRUCTW { wFunc: FO_DELETE, pFrom: PCWSTR(from.as_ptr()), fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI).0 as u16, ..Default::default() };
    let r = unsafe { SHFileOperationW(&mut op) };
    if r != 0 || op.fAnyOperationsAborted.as_bool() { bail!("Windows could not move it to the recycle bin (code {r})"); }
    Ok(())
}
pub fn reveal(path: &Path) { let _ = std::process::Command::new("explorer").arg(format!("/select,{}", path.display())).spawn(); }
pub fn open(path: &str) { unsafe { ShellExecuteW(None, w!("open"), PCWSTR(wide(path).as_ptr()), None, None, SW_SHOWNORMAL); } }

/// Put a file on the clipboard, so it can be pasted in a chat or folder.
pub fn copy_file(path: &Path) -> Result<()> {
    let name = wide(path);
    let head = size_of::<DROPFILES>();
    unsafe {
        let g = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, head + name.len() * 2 + 2)?;
        let p = GlobalLock(g) as *mut u8;
        if p.is_null() { let _ = GlobalFree(Some(g)); bail!("out of memory"); }
        (p as *mut DROPFILES).write_unaligned(DROPFILES { pFiles: head as u32, fWide: BOOL(1), ..Default::default() });
        std::ptr::copy_nonoverlapping(name.as_ptr() as *const u8, p.add(head), name.len() * 2);
        let _ = GlobalUnlock(g);
        // Another program may hold the clipboard for a moment.
        let mut ok = false;
        for _ in 0..10 { if OpenClipboard(None).is_ok() { ok = true; break; } std::thread::sleep(std::time::Duration::from_millis(20)); }
        if !ok { let _ = GlobalFree(Some(g)); bail!("the clipboard is busy"); }
        let _ = EmptyClipboard();
        let r = SetClipboardData(15, Some(HANDLE(g.0))); // CF_HDROP
        let _ = CloseClipboard();
        if r.is_err() { let _ = GlobalFree(Some(g)); }
        r.context("clipboard refused the file")?;
    }
    Ok(())
}

pub fn videos_dir() -> std::path::PathBuf {
    unsafe { SHGetKnownFolderPath(&FOLDERID_Videos, KF_FLAG_DEFAULT, None).ok().and_then(|p| { let s = p.to_string().ok(); windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as _)); s }) }
        .map(Into::into).unwrap_or_else(|| std::env::temp_dir())
}
/// Only one Kustcast at a time; a second launch shows the first one's window.
pub fn single_instance() -> Result<HANDLE> {
    unsafe {
        let h = windows::Win32::System::Threading::CreateMutexW(None, true, w!("Local\\KustcastApp"))?;
        if windows::Win32::Foundation::GetLastError() == windows::Win32::Foundation::ERROR_ALREADY_EXISTS {
            if let Ok(w) = FindWindowW(w!("KustcastShell"), None) { let _ = PostMessageW(Some(w), WM_TRAY, WPARAM(0), LPARAM(WM_LBUTTONUP as isize)); }
            return Err(anyhow!("already running"));
        }
        Ok(h)
    }
}
/// Put a window exactly over a screen rectangle, in physical pixels.
pub fn place_window(hwnd: isize, x: i32, y: i32, w: i32, h: i32) { unsafe { let _ = SetWindowPos(HWND(hwnd as _), Some(HWND_TOPMOST), x, y, w, h, SWP_SHOWWINDOW | SWP_FRAMECHANGED); } }
/// Local date and time for file names, e.g. "2027-01-01 14.30.05".
pub fn stamp() -> String { let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() }; format!("{:04}-{:02}-{:02} {:02}.{:02}.{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond) }
/// True if the window belongs to a program running as administrator while we are not: Windows hides its input from us.
pub fn elevated_above_us(hwnd: isize) -> bool {
    use windows::Win32::{Foundation::CloseHandle, Security::*, System::Threading::*, UI::WindowsAndMessaging::GetWindowThreadProcessId};
    unsafe fn check(pid: u32) -> Option<bool> { unsafe {
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut tok = HANDLE::default();
        let r = if OpenProcessToken(p, TOKEN_QUERY, &mut tok).is_ok() {
            let mut e = TOKEN_ELEVATION::default();
            let mut n = 0;
            let ok = GetTokenInformation(tok, TokenElevation, Some(&mut e as *mut _ as _), size_of::<TOKEN_ELEVATION>() as u32, &mut n).is_ok();
            let _ = CloseHandle(tok);
            ok && e.TokenIsElevated != 0
        } else { true }; // we may not even look: it runs above us
        let _ = CloseHandle(p);
        Some(r)
    } }
    unsafe { let mut pid = 0; GetWindowThreadProcessId(HWND(hwnd as _), Some(&mut pid)); !check(std::process::id()).unwrap_or(false) && check(pid).unwrap_or(false) }
}
/// For failures before any window exists.
/// Keeps COM's shared apartment for the whole run. Without it, Windows tears capture down between two
/// recordings and the second one can crash.
pub fn keep_com_alive() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| unsafe { let _ = windows::Win32::System::Com::CoIncrementMTAUsage(); });
}
pub fn message(s: &str) { unsafe { MessageBoxW(None, PCWSTR(wide(s).as_ptr()), w!("Kustcast"), MB_OK | MB_ICONERROR); } }
/// Bring a window someone chose to the front (restoring it), before filming its place on screen.
pub fn raise(hwnd: isize) { if cfg!(test) { return; } unsafe { let h = HWND(hwnd as _); if IsIconic(h).as_bool() { let _ = ShowWindowAsync(h, SW_RESTORE); } let _ = SetForegroundWindow(h); } }
/// 0 = visible to capture, 1 = black box, 0x11 = left out.
pub fn affinity(hwnd: isize) -> Option<u32> { let mut a = 0; unsafe { GetWindowDisplayAffinity(HWND(hwnd as _), &mut a).ok()?; } Some(a) }
pub fn cursor_pos() -> (i32, i32) { let mut p = POINT::default(); unsafe { let _ = GetCursorPos(&mut p); } (p.x, p.y) }

/// What Windows would send the shell thread, for tests.
#[cfg(test)]
pub fn fake_hotkey(i: usize) { post(WM_HOTKEY, i + 1); }
#[cfg(test)]
pub fn fake_tray_click() { unsafe { if let Ok(h) = FindWindowExW(None, None, w!("KustcastShell"), None) { let mut pid = 0; GetWindowThreadProcessId(h, Some(&mut pid)); if pid == GetCurrentProcessId() { let _ = PostMessageW(Some(h), WM_TRAY, WPARAM(1), LPARAM(WM_LBUTTONUP as isize)); } } } }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hotkeys() {
        assert_eq!(parse_hotkey("Ctrl+Alt+R"), Some((3, 'R' as u32)));
        assert_eq!(parse_hotkey("F9"), Some((0, 0x78)));
        assert_eq!(parse_hotkey("Shift + F12"), Some((4, 0x7B)));
        assert_eq!(parse_hotkey("R"), None);
        assert_eq!(parse_hotkey("Ctrl+"), None);
    }
    #[test]
    fn icon_has_shape() { let (p, n) = icon_rgba(32); assert_eq!(p.len(), n * n * 4); assert_eq!(p[3], 0); assert!(p[(16 * 32 + 11) * 4] > 200); }
}
