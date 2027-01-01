//! Window handling for the private copy: off-screen placement, and a guard that gives focus back
//! if the copy takes it.
use crate::sandbox::Job;
use anyhow::{anyhow, bail, Result};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering::*};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::core::BOOL;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::System::Com::{CoCreateInstance, CoIncrementMTAUsage, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED};
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::HiDpi::{SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::Shell::{ITaskbarList, TaskbarList};
use windows::Win32::UI::WindowsAndMessaging::*;

pub fn hwnd(h: isize) -> HWND { HWND(h as *mut _) }

/// Keeps COM loaded for the life of the program. Without this it is torn down whenever the last thread using it
/// ends, while capture objects cached by the Windows bindings live on, and the next recording crashes.
pub fn keep_com_alive() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| unsafe { let _ = CoIncrementMTAUsage(); });
}
/// Physical pixels everywhere on this thread, and COM ready for use.
pub fn prepare_thread() {
    unsafe {
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
}
pub fn virtual_screen() -> RECT {
    unsafe {
        let (x, y) = (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN));
        RECT { left: x, top: y, right: x + GetSystemMetrics(SM_CXVIRTUALSCREEN), bottom: y + GetSystemMetrics(SM_CYVIRTUALSCREEN) }
    }
}
/// Left edge used for hidden windows: clear of every monitor.
pub fn offscreen_x() -> i32 { virtual_screen().right + 256 }
fn on_screen(r: &RECT) -> bool {
    let v = virtual_screen();
    r.right > v.left && r.left < v.right && r.bottom > v.top && r.top < v.bottom && r.right > r.left && r.bottom > r.top
}

pub fn processes() -> Vec<u32> {
    let mut v = vec![0u32; 8192];
    let mut n = 0;
    unsafe { let _ = windows::Win32::System::ProcessStatus::K32EnumProcesses(v.as_mut_ptr(), (v.len() * 4) as u32, &mut n); }
    v.truncate(n as usize / 4);
    v
}

pub fn top_windows() -> Vec<isize> {
    extern "system" fn cb(h: HWND, l: LPARAM) -> BOOL { unsafe { (*(l.0 as *mut Vec<isize>)).push(h.0 as isize); } true.into() }
    let mut v: Vec<isize> = vec![];
    unsafe { let _ = EnumWindows(Some(cb), LPARAM(&mut v as *mut _ as isize)); }
    v
}
pub fn pid_of(h: isize) -> u32 { let mut p = 0; unsafe { GetWindowThreadProcessId(hwnd(h), Some(&mut p)); } p }
pub fn title(h: isize) -> String { let mut b = [0u16; 512]; let n = unsafe { GetWindowTextW(hwnd(h), &mut b) }; String::from_utf16_lossy(&b[..n.max(0) as usize]) }
pub fn class(h: isize) -> String { let mut b = [0u16; 256]; let n = unsafe { GetClassNameW(hwnd(h), &mut b) }; String::from_utf16_lossy(&b[..n.max(0) as usize]) }
pub fn visible(h: isize) -> bool { unsafe { IsWindowVisible(hwnd(h)).as_bool() } }
pub fn exists(h: isize) -> bool { unsafe { IsWindow(Some(hwnd(h))).as_bool() } }
pub fn window_rect(h: isize) -> RECT { let mut r = RECT::default(); unsafe { let _ = GetWindowRect(hwnd(h), &mut r); } r }
/// What a screen capture of the window shows: its frame without the invisible resize borders.
pub fn frame_rect(h: isize) -> RECT {
    let mut r = RECT::default();
    let ok = unsafe { DwmGetWindowAttribute(hwnd(h), DWMWA_EXTENDED_FRAME_BOUNDS, &mut r as *mut _ as *mut _, size_of::<RECT>() as u32) };
    if ok.is_ok() && r.right > r.left { r } else { window_rect(h) }
}

/// The app's main window: titled, unowned, large enough. `settled` also accepts a window that exists but was
/// never shown, because we start programs hidden.
pub fn main_window(job: &Job, settled: bool) -> Option<isize> {
    let pids = job.pids();
    let mut best: Option<(bool, i64, isize)> = None;
    for h in top_windows() {
        if !pids.contains(&pid_of(h)) { continue; }
        let owned = unsafe { GetWindow(hwnd(h), GW_OWNER).is_ok_and(|o| !o.is_invalid()) };
        let style = unsafe { GetWindowLongW(hwnd(h), GWL_STYLE) } as u32;
        let ex = unsafe { GetWindowLongW(hwnd(h), GWL_EXSTYLE) } as u32;
        let (r, vis, c) = (window_rect(h), visible(h), class(h));
        let (w, hh) = ((r.right - r.left) as i64, (r.bottom - r.top) as i64);
        // WinForms apps own their form through a hidden parking window, so ownership alone does not rule one out.
        let framed = style & (WS_CAPTION.0 | WS_THICKFRAME.0) != 0;
        if w < 120 || hh < 80 || ex & WS_EX_TOOLWINDOW.0 != 0 || c == "ConsoleWindowClass" || c.contains("IME") || c == "#32768" { continue; }
        if title(h).is_empty() && !(vis && framed) { continue; }
        if owned && !(vis && framed) { continue; }
        if !vis && !(settled && framed) { continue; }
        let key = (vis, w * hh, h);
        if best.is_none_or(|b| (key.0, key.1) > (b.0, b.1)) { best = Some(key); }
    }
    best.map(|b| b.2)
}

/// Puts the window where it belongs, without activating it. Coordinates are for the visible frame.
pub fn place(h: isize, x: i32, y: i32, size: Option<(i32, i32)>) {
    unsafe {
        let (w, f) = (window_rect(h), frame_rect(h));
        let (l, t, r, b) = (f.left - w.left, f.top - w.top, w.right - f.right, w.bottom - f.bottom);
        // NOSENDCHANGING skips the size limit Windows sets from the monitor.
        let mut flags = SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOSENDCHANGING | SWP_NOOWNERZORDER;
        if size.is_none() { flags |= SWP_NOSIZE; }
        let (cx, cy) = size.unwrap_or_default();
        let _ = SetWindowPos(hwnd(h), None, x - l, y - t, cx + l + r, cy + t + b, flags);
    }
}
pub fn show_quietly(h: isize) {
    unsafe {
        if IsZoomed(hwnd(h)).as_bool() || IsIconic(hwnd(h)).as_bool() { let _ = ShowWindow(hwnd(h), SW_SHOWNOACTIVATE); }
        let _ = ShowWindow(hwnd(h), SW_SHOWNA);
    }
}
pub fn hide(h: isize) { unsafe { let _ = ShowWindow(hwnd(h), SW_HIDE); } }
pub fn resizable(h: isize) -> bool { unsafe { GetWindowLongW(hwnd(h), GWL_STYLE) as u32 & WS_THICKFRAME.0 != 0 } }
pub fn remove_taskbar_button(h: isize) {
    unsafe {
        let list: windows::core::Result<ITaskbarList> = CoCreateInstance(&TaskbarList, None, CLSCTX_ALL);
        if let Ok(l) = list { if l.HrInit().is_ok() { let _ = l.DeleteTab(hwnd(h)); } }
    }
}
/// When the user minimises or closes the window in front, Windows brings up the next one. This keeps it from
/// choosing the copy. The title bar looks the same.
pub fn never_next(h: isize) {
    unsafe {
        let ex = GetWindowLongW(hwnd(h), GWL_EXSTYLE);
        if ex & WS_EX_NOACTIVATE.0 as i32 == 0 { SetWindowLongW(hwnd(h), GWL_EXSTYLE, ex | WS_EX_NOACTIVATE.0 as i32); }
        let _ = SetWindowPos(hwnd(h), Some(HWND_BOTTOM), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    }
}
/// Can the user be working in this window? Not if it was just minimised, hidden or closed.
fn usable(h: isize) -> bool { exists(h) && visible(h) && unsafe { !IsIconic(hwnd(h)).as_bool() } }
/// The frontmost window of the user's own that can take focus, or else the desktop.
fn next_user_window(job: &Job) -> isize {
    top_windows().into_iter().find(|h| {
        let ex = unsafe { GetWindowLongW(hwnd(*h), GWL_EXSTYLE) } as u32;
        let mut cloaked = 0u32;
        let _ = unsafe { DwmGetWindowAttribute(hwnd(*h), DWMWA_CLOAKED, &mut cloaked as *mut _ as *mut _, 4) };
        usable(*h) && cloaked == 0 && ex & (WS_EX_NOACTIVATE.0 | WS_EX_TOOLWINDOW.0) == 0 && !title(*h).is_empty() && !job.contains(pid_of(*h))
    }).unwrap_or_else(|| unsafe { GetShellWindow().0 as isize })
}
/// No taskbar button, no Alt+Tab entry, no activation by clicks. Changes how a native title bar looks.
pub fn make_tool_window(h: isize) {
    unsafe { let ex = GetWindowLongW(hwnd(h), GWL_EXSTYLE); SetWindowLongW(hwnd(h), GWL_EXSTYLE, ex | (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0) as i32); }
}
pub fn square_corners(h: isize) {
    let v = DWMWCP_DONOTROUND;
    unsafe { let _ = DwmSetWindowAttribute(hwnd(h), DWMWA_WINDOW_CORNER_PREFERENCE, &v as *const _ as *const _, 4); }
}

/// Gives the foreground back to `to`. Only used when the private copy has just taken it.
fn restore_foreground(to: isize) -> bool {
    unsafe {
        if SetForegroundWindow(hwnd(to)).as_bool() && GetForegroundWindow().0 as isize == to { return true; }
        let now = GetForegroundWindow();
        let (me, other) = (GetCurrentThreadId(), GetWindowThreadProcessId(now, None));
        if other == 0 || !AttachThreadInput(me, other, true).as_bool() { return false; }
        let _ = SetForegroundWindow(hwnd(to));
        let _ = AttachThreadInput(me, other, false);
        if GetForegroundWindow().0 as isize == to { return true; }
        // Windows refused. Hiding the thief makes Windows itself go back to the window that was in front before.
        let _ = ShowWindow(now, SW_HIDE);
        let back = GetForegroundWindow() != now;
        let _ = ShowWindow(now, SW_SHOWNA);
        if !back { return false; }
        if GetForegroundWindow().0 as isize != to { let _ = SetForegroundWindow(hwnd(to)); }
        true
    }
}

/// While this lives, no program can bring itself to the front; the user's own clicks still can. Windows only
/// grants it to the program in front (our app when its button was just clicked), so the guard is still needed.
pub struct ForegroundLock(bool);
impl ForegroundLock { pub fn new() -> Self { Self(unsafe { LockSetForegroundWindow(LSFW_LOCK).is_ok() }) } }
impl Drop for ForegroundLock { fn drop(&mut self) { if self.0 { unsafe { let _ = LockSetForegroundWindow(LSFW_UNLOCK); } } } }

/// Watches the copy for as long as it lives: returns focus to the user's window if the copy takes it, and
/// moves any window the copy opens off the user's screens.
/// Separate windows the copy has opened (menus, dialogs, drop-downs). They are not part of a window recording.
pub type Popups = Arc<Mutex<Vec<String>>>;
pub struct Guard { stop: Arc<AtomicBool>, pub main: Arc<AtomicIsize>, pub steals: Arc<AtomicU32>, pub popups: Popups, /// Visible frame (x, y, w, h) the main window must keep. Chrome resets it after dialogs and display changes.
    pub pin: Arc<Mutex<Option<(i32, i32, i32, i32)>>>, thread: Option<std::thread::JoinHandle<()>> }
impl Guard {
    pub fn start(job: Arc<Job>, headless: bool) -> Self {
        let (stop, main, steals) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicIsize::new(0)), Arc::new(AtomicU32::new(0)));
        let popups: Popups = Default::default();
        let pin: Arc<Mutex<Option<(i32, i32, i32, i32)>>> = Default::default();
        let want = pin.clone();
        let (s, m, n, pop) = (stop.clone(), main.clone(), steals.clone(), popups.clone());
        // Read before the copy runs its first instruction that matters.
        let first = unsafe { GetForegroundWindow().0 as isize };
        let thread = std::thread::Builder::new().name("studio-guard".into()).spawn(move || {
            prepare_thread();
            let begun = Instant::now();
            let mut known: Vec<isize> = vec![];
            let (mut users, mut swept, mut pinned) = (first, Instant::now() - Duration::from_secs(1), Instant::now());
            while !s.load(Relaxed) {
                let early = begun.elapsed() < Duration::from_secs(15);
                let now = unsafe { GetForegroundWindow().0 as isize };
                if now != 0 && now != users {
                    if job.contains(pid_of(now)) {
                        n.fetch_add(1, Relaxed);
                        if !usable(users) { users = next_user_window(&job); }
                        if restore_foreground(users) { log::debug!("returned focus to the user's window"); }
                        // Refused. Trying again at once would only make things flicker.
                        else { std::thread::sleep(Duration::from_millis(60)); }
                    } else { users = now; }
                }
                if let Some((x, y, w, hh)) = *want.lock().unwrap() {
                    let (h, r) = (m.load(Relaxed), frame_rect(m.load(Relaxed)));
                    if exists(h) && (r.left, r.top, r.right - r.left, r.bottom - r.top) != (x, y, w, hh) { place(h, x, y, Some((w, hh))); }
                }
                if swept.elapsed() > Duration::from_millis(if early { 8 } else { 40 }) {
                    swept = Instant::now();
                    let (pids, main) = (job.pids(), m.load(Relaxed));
                    for h in top_windows() {
                        if h == main || !pids.contains(&pid_of(h)) || !visible(h) { continue; }
                        let r = window_rect(h);
                        if main != 0 && !known.contains(&h) {
                            known.push(h);
                            if let Some(d) = describe_popup(h, &r) { pop.lock().unwrap().push(d); }
                        }
                        if !headless || !on_screen(&r) || class(h) == "tooltips_class32" && r.right - r.left < 4 { continue; }
                        let x = offscreen_x() + if main != 0 { (r.left - virtual_screen().left).clamp(0, 400) } else { 0 };
                        place(h, x, r.top.max(0), None);
                    }
                    known.retain(|h| visible(*h)); // a menu opened twice counts twice
                    // Display changes make Windows pull stray windows back onto a monitor.
                    if headless && main != 0 && pinned.elapsed() > Duration::from_millis(250) {
                        pinned = Instant::now();
                        if on_screen(&window_rect(main)) { place(main, offscreen_x(), 0, None); }
                    }
                }
                std::thread::sleep(Duration::from_millis(if early { 2 } else { 6 }));
            }
        }).ok();
        Self { stop, main, steals, popups, pin, thread }
    }
}
impl Drop for Guard { fn drop(&mut self) { self.stop.store(true, Relaxed); if let Some(t) = self.thread.take() { let _ = t.join(); } } }

/// None for windows nobody would notice, such as shadows and tooltips.
fn describe_popup(h: isize, r: &RECT) -> Option<String> {
    let (w, hh, c, t) = (r.right - r.left, r.bottom - r.top, class(h), title(h));
    if w < 24 || hh < 12 || matches!(c.as_str(), "SysShadow" | "tooltips_class32") || c.contains("IME") || c.contains("tooltip") { return None; }
    let cloaked = { let mut v = 0u32; unsafe { DwmGetWindowAttribute(hwnd(h), DWMWA_CLOAKED, &mut v as *mut _ as *mut _, 4).is_ok() && v != 0 } };
    if cloaked { return None; }
    let kind = match c.as_str() { "#32768" => "a menu", "ComboLBox" => "a drop-down list", "#32770" => "a dialog", _ => "a separate window" };
    Some(if t.is_empty() { kind.into() } else { format!("{kind} (\"{t}\")") })
}

/// Waits for the copy's window, and explains it when none comes.
pub fn wait_for_window(job: &Job, exe: &std::path::Path, was_running: bool, cancel: &AtomicBool) -> Result<isize> {
    let name = exe.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let start = Instant::now();
    let mut seen: Option<(isize, Instant)> = None;
    loop {
        if cancel.load(Relaxed) { bail!("Cancelled"); }
        let t = start.elapsed().as_secs_f32();
        if let Some(h) = main_window(job, t > 0.8) {
            match seen { Some((s, at)) if s == h => if at.elapsed() > Duration::from_millis(350) { return Ok(h); }, _ => seen = Some((h, Instant::now())) }
        } else { seen = None; }
        if job.pids().is_empty() {
            let code = job.exit_code().unwrap_or(0);
            if was_running {
                bail!("{name} only allows one copy: it handed over to the one you already have open and closed. Your open window is not used. Close it first, or record it as a normal window");
            }
            bail!("{name} closed without opening a window (exit code {code}). Store apps and launchers that start another program cannot be run as a private copy");
        }
        if t > 30.0 { return Err(anyhow!("{name} is running but did not open a window within 30 seconds")); }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Draws the title bar as if the window were in front. Only a picture; focus does not change.
pub fn look_active(h: isize) { unsafe { let _ = PostMessageW(Some(hwnd(h)), WM_NCACTIVATE, WPARAM(1), LPARAM(-1)); } }

/// How a window of size `now` appears in a picture that was set up for size `base`: (scale, left, top) in
/// picture pixels. The recorder letterboxes a window that changes size, and positions must follow.
pub fn letterbox(base: (f32, f32), now: (f32, f32)) -> (f32, f32, f32) {
    if (base.0 - now.0).abs() <= 1.0 && (base.1 - now.1).abs() <= 1.0 { return (1.0, 0.0, 0.0); }
    let s = (base.0 / now.0).min(base.1 / now.1);
    (s, (base.0 - now.0 * s) / 2.0, (base.1 - now.1 * s) / 2.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn letterbox_centres() {
        assert_eq!(letterbox((800.0, 600.0), (800.0, 600.0)), (1.0, 0.0, 0.0));
        assert_eq!(letterbox((800.0, 800.0), (400.0, 800.0)), (1.0, 200.0, 0.0));
        assert_eq!(letterbox((400.0, 400.0), (400.0, 800.0)), (0.5, 100.0, 0.0));
    }
}
