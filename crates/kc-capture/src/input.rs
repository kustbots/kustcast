//! Mouse, keyboard and cursor telemetry. The hook callbacks only timestamp and queue; a second thread
//! samples the cursor at ~120 Hz and turns the queue into events; a third asks UI Automation what was
//! clicked, because that can take a while.
use crate::clock::{qpc, SEC};
use crate::geometry::{self, Fit, Px};
use crate::keys::{self, Key, Mods};
use crate::{win, Shared, SourceId};
use anyhow::{anyhow, Result};
use kc_core::*;
use std::cell::RefCell;
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, sync_channel, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;
use windows::core::Interface;
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Ole::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Copy, Debug)]
enum Raw {
    Button { q: i64, x: i32, y: i32, button: MouseButton, down: bool },
    Wheel { q: i64, x: i32, y: i32, dx: f32, dy: f32 },
    Key { q: i64, vk: u32, down: bool, mods: Mods },
}

thread_local! { static QUEUE: RefCell<Option<Sender<Raw>>> = const { RefCell::new(None) }; }
fn queue(r: Raw) { QUEUE.with(|t| if let Ok(t) = t.try_borrow() { if let Some(t) = &*t { let _ = t.send(r); } }); }

unsafe extern "system" fn mouse_hook(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && w.0 as u32 != WM_MOUSEMOVE {
        let m = &*(l.0 as *const MSLLHOOKSTRUCT);
        let (q, x, y) = (qpc(), m.pt.x, m.pt.y);
        let b = |button, down| queue(Raw::Button { q, x, y, button, down });
        let notches = (m.mouseData >> 16) as i16 as f32 / 120.0;
        match w.0 as u32 {
            WM_LBUTTONDOWN => b(MouseButton::Left, true), WM_LBUTTONUP => b(MouseButton::Left, false),
            WM_RBUTTONDOWN => b(MouseButton::Right, true), WM_RBUTTONUP => b(MouseButton::Right, false),
            WM_MBUTTONDOWN => b(MouseButton::Middle, true), WM_MBUTTONUP => b(MouseButton::Middle, false),
            WM_MOUSEWHEEL => queue(Raw::Wheel { q, x, y, dx: 0.0, dy: notches }),
            WM_MOUSEHWHEEL => queue(Raw::Wheel { q, x, y, dx: notches, dy: 0.0 }),
            _ => {}
        }
    }
    CallNextHookEx(None, code, w, l)
}
unsafe extern "system" fn key_hook(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let k = &*(l.0 as *const KBDLLHOOKSTRUCT);
        let held = |v: VIRTUAL_KEY| (GetAsyncKeyState(v.0 as i32) as u16) & 0x8000 != 0;
        let mods = Mods { ctrl: held(VK_CONTROL), alt: held(VK_MENU), shift: held(VK_SHIFT), win: held(VK_LWIN) || held(VK_RWIN), ralt: held(VK_RMENU) };
        queue(Raw::Key { q: qpc(), vk: k.vkCode, down: matches!(w.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN), mods });
    }
    CallNextHookEx(None, code, w, l)
}

/// Removes its hook however the thread ends.
struct Hook(HHOOK);
impl Drop for Hook { fn drop(&mut self) { unsafe { let _ = UnhookWindowsHookEx(self.0); } } }

/// Where the recorded content is on screen and in the video right now.
struct Mapper { id: SourceId, area: Option<Rect>, out: (u32, u32), last: Option<(Px, Fit)> }
impl Mapper {
    fn refresh(&mut self) {
        // While minimised the last known place stands.
        if let Some(b) = win::source_bounds(&self.id) {
            if self.last.as_ref().is_none_or(|l| l.0 != b) { self.last = Some((b, geometry::fit((b.w as u32, b.h as u32), self.area, self.out))); }
        }
    }
    fn point(&self, x: i32, y: i32) -> (f32, f32) { self.last.as_ref().map_or((0.0, 0.0), |(b, f)| geometry::to_video(f, (b.x, b.y), x as f64, y as f64)) }
    /// Clicks count if they reach the recorded thing, and not our own hidden control bar.
    fn wants_point(&self, x: i32, y: i32) -> bool {
        let h = unsafe { GetAncestor(WindowFromPoint(POINT { x, y }), GA_ROOT) };
        !own_hidden(h) && self.same_app(h)
    }
    fn wants_keys(&self) -> bool { let h = unsafe { GetForegroundWindow() }; !own_hidden(h) && self.same_app(h) }
    fn same_app(&self, h: HWND) -> bool {
        match self.id { SourceId::Monitor(_) => true, SourceId::Window(w) => h.0 as isize == w || (!h.is_invalid() && win::window_pid(h) == win::window_pid(win::hwnd(w))) }
    }
}
fn own_hidden(h: HWND) -> bool {
    let mut a = 0;
    !h.is_invalid() && win::window_pid(h) == std::process::id() && unsafe { GetWindowDisplayAffinity(h, &mut a) }.is_ok() && a != 0
}

/// System cursor handles are shared, so comparing them identifies the shape in any app.
struct Shapes(Vec<(isize, CursorShape)>);
impl Shapes {
    fn load() -> Self {
        use CursorShape::*;
        Self([(IDC_ARROW, Arrow), (IDC_HAND, Hand), (IDC_IBEAM, IBeam), (IDC_CROSS, Cross), (IDC_SIZEWE, ResizeH), (IDC_SIZENS, ResizeV), (IDC_SIZENWSE, ResizeNwse), (IDC_SIZENESW, ResizeNesw), (IDC_SIZEALL, Move), (IDC_WAIT, Wait), (IDC_APPSTARTING, Arrow), (IDC_NO, NotAllowed)]
            .into_iter().filter_map(|(n, s)| unsafe { LoadCursorW(None, n) }.ok().map(|h| (h.0 as isize, s))).collect())
    }
    fn of(&self, c: &CURSORINFO) -> CursorShape {
        if c.flags.0 & CURSOR_SHOWING.0 == 0 { return CursorShape::Hidden; }
        self.0.iter().find(|x| x.0 == c.hCursor.0 as isize).map_or(CursorShape::Arrow, |x| x.1)
    }
}

/// Keeps cursor samples compact: nothing while still, but a hold sample just before movement restarts so
/// the cursor does not appear to glide through the time it was resting.
#[derive(Default)]
pub struct Moves { out: Vec<CursorSample>, held: Option<CursorSample> }
impl Moves {
    pub fn push(&mut self, s: CursorSample) {
        if let Some(l) = self.out.last() {
            if (l.x - s.x).abs() < 1e-6 && (l.y - s.y).abs() < 1e-6 && l.shape == s.shape { self.held = Some(s); return; }
        }
        if let Some(h) = self.held.take() { self.out.push(h); }
        self.out.push(s);
    }
    fn so_far(&self) -> Vec<CursorSample> { self.out.iter().copied().chain(self.held).collect() }
    pub fn finish(mut self) -> Vec<CursorSample> { if let Some(h) = self.held.take() { self.out.push(h); } self.out }
}

/// Lets the journal ask the input thread for a copy of everything so far.
#[derive(Default)]
pub struct Tap { want: AtomicBool, slot: Mutex<Option<InputEvents>>, rects: Arc<Mutex<Vec<FocusRect>>> }
impl Tap {
    pub fn ask(&self) -> Option<InputEvents> {
        self.want.store(true, Ordering::SeqCst);
        for _ in 0..20 {
            std::thread::sleep(Duration::from_millis(5));
            if let Some(mut e) = self.slot.lock().unwrap_or_else(|e| e.into_inner()).take() { e.focus = self.rects.lock().unwrap_or_else(|e| e.into_inner()).clone(); return Some(e); }
        }
        None
    }
}

/// Pairs presses with releases.
#[derive(Clone, Default)]
struct Clicks { out: Vec<Click>, open: Vec<(MouseButton, usize)>, last: Option<(MouseButton, f64, i32, i32)> }
impl Clicks {
    #[allow(clippy::too_many_arguments)]
    fn down(&mut self, t: f64, button: MouseButton, sx: i32, sy: i32, (x, y): (f32, f32), dbl_time: f64, dbl_dist: (i32, i32)) {
        let double = self.last.is_some_and(|(b, lt, lx, ly)| b == button && t - lt <= dbl_time && (sx - lx).abs() <= dbl_dist.0 && (sy - ly).abs() <= dbl_dist.1);
        self.last = if double { None } else { Some((button, t, sx, sy)) };
        self.open.retain(|o| o.0 != button);
        self.open.push((button, self.out.len()));
        self.out.push(Click { t, up_t: t + 0.08, x, y, button, double });
    }
    fn up(&mut self, t: f64, button: MouseButton) {
        if let Some(i) = self.open.iter().position(|o| o.0 == button) { let c = &mut self.out[self.open.swap_remove(i).1]; c.up_t = t.max(c.t); }
    }
    /// A button still held at the end counts as held until then.
    fn finish(mut self, end: f64) -> Vec<Click> { for (_, i) in &self.open { let c = &mut self.out[*i]; c.up_t = end.max(c.t); } self.out }
}

enum Ask { Click { t: f64, x: i32, y: i32, map: (Px, Fit) }, Caret { t: f64, map: (Px, Fit) } }

pub struct InputRecorder { hook_thread: u32, hook: Option<JoinHandle<()>>, worker: Option<JoinHandle<InputEvents>>, focus: Option<JoinHandle<()>>, rects: Arc<Mutex<Vec<FocusRect>>>, pub tap: Arc<Tap> }
impl InputRecorder {
    pub fn start(id: SourceId, area: Option<Rect>, out: (u32, u32), shared: Arc<Shared>) -> Result<Self> {
        let (raw_tx, raw_rx) = channel();
        let (ready_tx, ready_rx) = sync_channel::<Result<u32>>(1);
        let hook = std::thread::Builder::new().name("kc-hooks".into()).spawn(move || unsafe {
            let _dpi = win::DpiScope::new();
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
            QUEUE.with(|t| *t.borrow_mut() = Some(raw_tx));
            let mut m = MSG::default();
            // Forces the message queue to exist before anyone posts WM_QUIT to it.
            let _ = PeekMessageW(&mut m, None, 0, 0, PM_NOREMOVE);
            let module: Option<HINSTANCE> = GetModuleHandleW(None).ok().map(|h| h.into());
            let hooks = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook), module, 0).map(Hook).and_then(|a| Ok((a, SetWindowsHookExW(WH_KEYBOARD_LL, Some(key_hook), module, 0).map(Hook)?)));
            match hooks {
                Ok(_hooks) => {
                    let _ = ready_tx.send(Ok(GetCurrentThreadId()));
                    while GetMessageW(&mut m, None, 0, 0).0 > 0 { DispatchMessageW(&m); }
                }
                Err(e) => { let _ = ready_tx.send(Err(anyhow!("Windows refused the mouse and keyboard hooks: {e}"))); }
            }
            QUEUE.with(|t| t.borrow_mut().take());
        })?;
        let hook_thread = ready_rx.recv_timeout(Duration::from_secs(3)).map_err(|_| anyhow!("Input recording did not start"))??;
        let rects = Arc::new(Mutex::new(vec![]));
        let (ask_tx, ask_rx) = channel();
        let r = rects.clone();
        let focus = std::thread::Builder::new().name("kc-focus".into()).spawn(move || focus_worker(ask_rx, r)).ok();
        let tap = Arc::new(Tap { rects: rects.clone(), ..Default::default() });
        let t = tap.clone();
        let worker = std::thread::Builder::new().name("kc-input".into()).spawn(move || {
            let _dpi = win::DpiScope::new();
            let mut map = Mapper { id, area, out, last: None };
            map.refresh();
            process(raw_rx, ask_tx, map, &shared, &t)
        })?;
        Ok(Self { hook_thread, hook: Some(hook), worker: Some(worker), focus, rects, tap })
    }
    /// The clock must be finished or `shared.stop` set first.
    pub fn stop(mut self) -> InputEvents {
        self.unhook();
        let mut ev = self.worker.take().and_then(|w| crate::join_within(w, Duration::from_secs(3))).unwrap_or_default();
        // An unresponsive app can hold UI Automation up; its answers are optional.
        if let Some(f) = self.focus.take() { crate::join_within(f, Duration::from_millis(1500)); }
        ev.focus = std::mem::take(&mut *self.rects.lock().unwrap_or_else(|e| e.into_inner()));
        ev.focus.sort_by(|a, b| a.t.total_cmp(&b.t));
        ev
    }
    fn unhook(&mut self) {
        if let Some(h) = self.hook.take() {
            unsafe { let _ = PostThreadMessageW(self.hook_thread, WM_QUIT, WPARAM(0), LPARAM(0)); }
            crate::join_within(h, Duration::from_secs(2));
        }
    }
}
impl Drop for InputRecorder { fn drop(&mut self) { self.unhook(); } }

fn process(rx: Receiver<Raw>, ask: Sender<Ask>, mut map: Mapper, s: &Shared, tap: &Tap) -> InputEvents {
    let (timer, shapes) = (win::Timer::new(), Shapes::load());
    let (mut moves, mut clicks, mut ev) = (Moves::default(), Clicks::default(), InputEvents::default());
    let mut down: HashSet<u32> = HashSet::new();
    let mut last_caret = -10.0;
    let (dbl_time, dbl_dist) = unsafe { (GetDoubleClickTime() as f64 / 1000.0, (GetSystemMetrics(SM_CXDOUBLECLK) / 2, GetSystemMetrics(SM_CYDOUBLECLK) / 2)) };
    let mut next = qpc();
    loop {
        let stopping = s.stop.load(Ordering::SeqCst);
        map.refresh();
        let q = qpc();
        if let Some(t) = s.clock.at(q) {
            let mut c = CURSORINFO { cbSize: std::mem::size_of::<CURSORINFO>() as u32, ..Default::default() };
            if unsafe { GetCursorInfo(&mut c) }.is_ok() { let (x, y) = map.point(c.ptScreenPos.x, c.ptScreenPos.y); moves.push(CursorSample { t, x, y, shape: shapes.of(&c) }); }
        }
        let ended = loop {
            let raw = match rx.try_recv() { Ok(r) => r, Err(TryRecvError::Empty) => break false, Err(TryRecvError::Disconnected) => break true };
            match raw {
                Raw::Button { q, x, y, button, down: true } => if let Some(t) = s.clock.at(q) {
                    if map.wants_point(x, y) {
                        clicks.down(t, button, x, y, map.point(x, y), dbl_time, dbl_dist);
                        if let Some(m) = map.last { let _ = ask.send(Ask::Click { t, x, y, map: m }); }
                    }
                },
                Raw::Button { q, button, .. } => clicks.up(s.clock.clamped(q), button),
                Raw::Wheel { q, x, y, dx, dy } => if let Some(t) = s.clock.at(q) {
                    if map.wants_point(x, y) { let (x, y) = map.point(x, y); ev.scrolls.push(Scroll { t, x, y, dx, dy }); }
                },
                Raw::Key { vk, down: false, .. } => { down.remove(&vk); }
                Raw::Key { q, vk, mods, .. } => {
                    // Holding a key down repeats it; only the press counts.
                    if !down.insert(vk) { continue; }
                    let Some(t) = s.clock.at(q) else { continue };
                    if keys::is_modifier(vk) || !map.wants_keys() { continue; }
                    let oem = if keys::is_oem(vk) { char::from_u32(unsafe { MapVirtualKeyW(vk, MAPVK_VK_TO_CHAR) } & 0xFFFF) } else { None };
                    match keys::classify(vk, mods, oem) {
                        Key::Ignore => {}
                        Key::Named(keys) => ev.keys.push(KeyPress { t, keys, text_entry: false }),
                        Key::Text => {
                            ev.keys.push(KeyPress { t, keys: vec![], text_entry: true });
                            if t - last_caret > 1.0 { last_caret = t; if let Some(m) = map.last { let _ = ask.send(Ask::Caret { t, map: m }); } }
                        }
                    }
                }
            }
        };
        if ended || stopping { break; }
        if tap.want.swap(false, Ordering::SeqCst) {
            let e = InputEvents { moves: moves.so_far(), clicks: clicks.clone().finish(s.clock.clamped(qpc())), ..ev.clone() };
            *tap.slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(e);
        }
        next = (next + SEC / 120).max(qpc() - SEC / 120);
        timer.sleep(next - qpc());
    }
    let end = s.clock.clamped(i64::MAX / 4);
    ev.moves = moves.finish();
    ev.clicks = clicks.finish(end);
    ev
}

/// Keep a rectangle only if it says something about where to look.
fn useful(r: &Rect) -> bool { r.w > 0.004 && r.h > 0.004 && r.w * r.h < 0.45 && r.x < 1.0 && r.y < 1.0 && r.x + r.w > 0.0 && r.y + r.h > 0.0 }

fn focus_worker(rx: Receiver<Ask>, out: Arc<Mutex<Vec<FocusRect>>>) {
    let (_dpi, _com) = (win::DpiScope::new(), win::Com::new());
    let uia: IUIAutomation = match unsafe { CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER) } { Ok(u) => u, Err(e) => { log::info!("no UI Automation: {e}"); return; } };
    if let Ok(u) = uia.cast::<IUIAutomation2>() { unsafe { let _ = u.SetConnectionTimeout(400); let _ = u.SetTransactionTimeout(400); } }
    while let Ok(mut a) = rx.recv() {
        // If answers are slow, only the newest question matters.
        while let Ok(n) = rx.try_recv() { a = n; }
        let (t, (b, f), r) = match a {
            Ask::Click { t, x, y, map } => {
                // Asking about our own windows could wait on a UI thread that is waiting for us.
                if win::window_pid(unsafe { WindowFromPoint(POINT { x, y }) }) == std::process::id() { continue; }
                (t, map, unsafe { uia.ElementFromPoint(POINT { x, y }).and_then(|e| e.CurrentBoundingRectangle()) }.ok().map(win::px))
            }
            Ask::Caret { t, map } => {
                if win::window_pid(unsafe { GetForegroundWindow() }) == std::process::id() { continue; }
                (t, map, caret(&uia, &map))
            }
        };
        if let Some(r) = r.map(|r| geometry::rect_to_video(&f, (b.x, b.y), r)).filter(useful) { out.lock().unwrap_or_else(|e| e.into_inner()).push(FocusRect { t, rect: r }); }
    }
}
/// The focused field, or the line being typed on when the field is most of the picture (an editor).
fn caret(uia: &IUIAutomation, (b, f): &(Px, Fit)) -> Option<Px> {
    unsafe {
        let e = uia.GetFocusedElement().ok()?;
        let whole = win::px(e.CurrentBoundingRectangle().ok()?);
        if useful(&geometry::rect_to_video(f, (b.x, b.y), whole)) { return Some(whole); }
        let mut active = windows::core::BOOL::default();
        let range = e.GetCurrentPatternAs::<IUIAutomationTextPattern2>(UIA_TextPattern2Id).ok()?.GetCaretRange(&mut active).ok()?;
        let mut v = rects(&range);
        if v.is_empty() { range.ExpandToEnclosingUnit(TextUnit_Line).ok()?; v = rects(&range); }
        v.first().map(|r| Px { h: r.h.max(20), ..*r })
    }
}
unsafe fn rects(r: &IUIAutomationTextRange) -> Vec<Px> {
    let Ok(a) = r.GetBoundingRectangles() else { return vec![] };
    if a.is_null() { return vec![]; }
    let n = SafeArrayGetUBound(a, 1).map_or(0, |u| u + 1);
    let v: Vec<f64> = (0..n).map(|i| { let mut d = 0f64; let _ = SafeArrayGetElement(a, &i, &mut d as *mut _ as *mut _); d }).collect();
    let _ = SafeArrayDestroy(a);
    v.chunks_exact(4).map(|c| Px { x: c[0] as i32, y: c[1] as i32, w: c[2] as i32, h: c[3] as i32 }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn m(t: f64, x: f32) -> CursorSample { CursorSample { t, x, y: 0.0, shape: CursorShape::Arrow } }
    #[test]
    fn rest_is_held_then_released() {
        let mut v = Moves::default();
        for s in [m(0.0, 0.1), m(0.1, 0.1), m(0.2, 0.1), m(0.3, 0.5), m(0.4, 0.5)] { v.push(s); }
        assert_eq!(v.finish().iter().map(|s| s.t).collect::<Vec<_>>(), vec![0.0, 0.2, 0.3, 0.4]);
    }
    #[test]
    fn clicks_pair_and_double() {
        let mut c = Clicks::default();
        let l = MouseButton::Left;
        c.down(1.0, l, 5, 5, (0.1, 0.1), 0.5, (4, 4)); c.up(1.1, l);
        c.down(1.3, l, 6, 5, (0.1, 0.1), 0.5, (4, 4)); c.up(1.4, l);
        c.down(1.5, l, 6, 5, (0.1, 0.1), 0.5, (4, 4));
        let v = c.finish(3.0);
        assert_eq!(v.iter().map(|c| (c.double, c.up_t)).collect::<Vec<_>>(), vec![(false, 1.1), (true, 1.4), (false, 3.0)]);
    }
}
