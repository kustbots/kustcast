//! Keeps windows placed off-screen alive. Windows clips classic (GDI) painting to the visible desktop, so
//! an app parked at x = -10000 shows a blank client area to every capture API. Asking it to print itself
//! makes it paint in full, and Windows Graphics Capture then sees that as a normal new frame.
use crate::{geometry::Px, win};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::core::BOOL;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::Xps::*;
use windows::Win32::UI::WindowsAndMessaging::{IsHungAppWindow, IsIconic, IsWindow, PW_RENDERFULLCONTENT};

pub struct Nudger(Arc<AtomicBool>);
impl Nudger {
    pub fn start(hwnd: isize) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let s = stop.clone();
        // Never joined: the app being asked may be hung, and the thread owns nothing that matters.
        let _ = std::thread::Builder::new().name("kc-nudge".into()).spawn(move || {
            let _dpi = win::DpiScope::new();
            let dc = unsafe { CreateCompatibleDC(None) };
            while !s.load(Ordering::SeqCst) {
                let h = win::hwnd(hwnd);
                if !unsafe { IsWindow(Some(h)) }.as_bool() { break; }
                let pause = match interval(h) {
                    Some(every) if !unsafe { IsHungAppWindow(h) }.as_bool() => {
                        let t = Instant::now();
                        unsafe { let _ = PrintWindow(h, dc, PRINT_WINDOW_FLAGS(PW_RENDERFULLCONTENT)); }
                        // Leave the app at least as much time as the painting took.
                        every.saturating_sub(t.elapsed()).max(t.elapsed())
                    }
                    _ => Duration::from_millis(200),
                };
                std::thread::sleep(pause);
            }
            unsafe { let _ = DeleteDC(dc); }
        });
        Self(stop)
    }
}
impl Drop for Nudger { fn drop(&mut self) { self.0.store(true, Ordering::SeqCst); } }

/// How often the window needs help: 30 a second when off-screen, 10 when it hangs over an edge, else never.
fn interval(h: HWND) -> Option<Duration> {
    if unsafe { IsIconic(h) }.as_bool() { return None; }
    match shown(h)? { v if v < 0.05 => Some(Duration::from_millis(33)), v if v < 0.999 => Some(Duration::from_millis(100)), _ => None }
}
fn shown(h: HWND) -> Option<f64> {
    unsafe extern "system" fn cb(_: HMONITOR, _: HDC, r: *mut RECT, l: LPARAM) -> BOOL { (*(l.0 as *mut Vec<Px>)).push(win::px(*r)); true.into() }
    let mut mons: Vec<Px> = vec![];
    unsafe { let _ = EnumDisplayMonitors(None, None, Some(cb), LPARAM(&mut mons as *mut _ as isize)); }
    Some(visible(win::window_bounds(h)?, &mons))
}
/// Fraction of a window lying on some display.
fn visible(w: Px, mons: &[Px]) -> f64 {
    let on = |a: i32, al: i32, b: i32, bl: i32| ((a + al).min(b + bl) - a.max(b)).max(0) as i64;
    let sum: i64 = mons.iter().map(|m| on(w.x, w.w, m.x, m.w) * on(w.y, w.h, m.y, m.h)).sum();
    sum as f64 / (w.w as i64 * w.h as i64).max(1) as f64
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn visibility() {
        let mons = [Px { x: 0, y: 0, w: 1920, h: 1080 }, Px { x: -1920, y: 48, w: 1920, h: 1080 }];
        let v = |x, y| visible(Px { x, y, w: 800, h: 600 }, &mons);
        assert_eq!(v(-10000, 100), 0.0);
        assert_eq!(v(100, 100), 1.0);
        assert_eq!(v(-400, 100), 1.0); // across both displays
        assert_eq!(v(1520, 100), 0.5);
    }
}
