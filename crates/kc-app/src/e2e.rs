//! Real end-to-end checks: the app's own screens, driven by simulated input, against real capture.
//! Everything filmed is a small window made here. It is never activated, no device is opened, and all files are deleted.
//! Run with: cargo test -p kc-app e2e -- --ignored --test-threads 1
use crate::{app::{App, Gpu, Screen}, platform, recorder::{self, Mode, Phase}, settings::Settings, studio};
use eframe::egui::{self, accesskit, pos2, vec2, Event, Pos2, Rect};
use kc_capture::{Recorder, RecordOptions, Source, SourceId};
use std::{path::{Path, PathBuf}, process::{Child, Command}, sync::{atomic::Ordering, Arc}, time::{Duration, Instant}};
use windows::{core::w, Win32::{Foundation::*, Graphics::Gdi::*, System::LibraryLoader::GetModuleHandleW, UI::{HiDpi::*, WindowsAndMessaging::*}}};

const ORANGE: [u8; 3] = [230, 120, 30];
const BLUE: [u8; 3] = [30, 80, 220];

/// The picture to film, in its own process: an orange window with a blue pop-up of its own on top.
#[test]
#[ignore]
fn helper_window() {
    let Ok(v) = std::env::var("KC_E2E_WINDOW") else { return };
    let v: Vec<&str> = v.split(',').collect();
    let n = |i: usize| v[i].parse::<i32>().unwrap();
    let title = platform::wide(v[2]);
    unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT { unsafe {
        match m {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(h, &mut ps);
                let mut r = RECT::default();
                let _ = GetClientRect(h, &mut r);
                let c = if GetWindowLongPtrW(h, GWLP_USERDATA) == 1 { BLUE } else { ORANGE };
                let b = CreateSolidBrush(COLORREF(c[0] as u32 | (c[1] as u32) << 8 | (c[2] as u32) << 16));
                FillRect(dc, &r, b);
                let _ = DeleteObject(b.into());
                // Something that moves, so there are new pictures to record.
                let t = (windows::Win32::System::SystemInformation::GetTickCount64() / 16 % 300) as i32;
                let b = CreateSolidBrush(COLORREF(0xffffff));
                FillRect(dc, &RECT { left: t, top: 4, right: t + 20, bottom: 14 }, b);
                let _ = DeleteObject(b.into());
                let _ = EndPaint(h, &ps);
                LRESULT(0)
            }
            WM_TIMER => { let _ = InvalidateRect(Some(h), None, false); LRESULT(0) }
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            _ => DefWindowProcW(h, m, w, l),
        }
    } }
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let inst: HINSTANCE = GetModuleHandleW(None).unwrap().into();
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(proc), hInstance: inst, lpszClassName: w!("KcE2e"), ..Default::default() });
        let quiet = WS_EX_TOPMOST | WS_EX_NOACTIVATE;
        let h = CreateWindowExW(quiet | WS_EX_APPWINDOW, w!("KcE2e"), windows::core::PCWSTR(title.as_ptr()), WS_POPUP, n(0), n(1), 560, 400, None, None, Some(inst), None).unwrap();
        let p = CreateWindowExW(quiet | WS_EX_TOOLWINDOW, w!("KcE2e"), w!("menu"), WS_POPUP, n(0) + 330, n(1) + 180, 160, 140, Some(h), None, Some(inst), None).unwrap();
        SetWindowLongPtrW(p, GWLP_USERDATA, 1);
        for x in [h, p] { let _ = ShowWindow(x, SW_SHOWNOACTIVATE); SetTimer(Some(x), 1, 15, None); }
        let t0 = Instant::now();
        let mut m = MSG::default();
        // Never outlives a test that went wrong.
        while t0.elapsed().as_secs() < 60 && GetMessageW(&mut m, None, 0, 0).0 > 0 { DispatchMessageW(&m); }
    }
}

/// A recorder in its own process, to be killed half-way.
#[test]
#[ignore]
fn helper_recorder() {
    let (Ok(h), Ok(dir)) = (std::env::var("KC_E2E_HWND"), std::env::var("KC_E2E_DIR")) else { return };
    platform::keep_com_alive();
    std::fs::create_dir_all(&dir).unwrap();
    let _r = Recorder::start(RecordOptions { source: SourceId::Window(h.parse().unwrap()), area: None, fps: 30, mic: None, system_audio: true, webcam: None, out_dir: dir.into(), record_input: true }).unwrap();
    std::thread::sleep(Duration::from_secs(40));
}
fn child(test: &str, env: &[(&str, String)]) -> Kid {
    let mut c = Command::new(std::env::current_exe().unwrap());
    c.args(["--ignored", "--exact", test]).envs(env.iter().cloned()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    Kid(c.spawn().unwrap())
}
/// Killed however the test ends.
struct Kid(Child);
impl Drop for Kid { fn drop(&mut self) { let _ = self.0.kill(); let _ = self.0.wait(); } }

struct Target { kid: Kid, title: String, src: Source, mon: Source }
fn target(tag: &str) -> Target {
    platform::keep_com_alive();
    unsafe { let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2); }
    let (x, y) = platform::cursor_pos();
    let l = kc_capture::list_sources().unwrap();
    let on = |s: &&Source| matches!(s.id, SourceId::Monitor(_)) && x >= s.x && y >= s.y && x < s.x + s.width as i32 && y < s.y + s.height as i32;
    let mon = l.iter().find(on).or(l.iter().find(|s| matches!(s.id, SourceId::Monitor(_)))).expect("a display").clone();
    let title = format!("Kustcast test {tag} {}", std::process::id());
    let kid = child("e2e::helper_window", &[("KC_E2E_WINDOW", format!("{},{},{title}", mon.x + mon.width as i32 - 620, mon.y + mon.height as i32 - 520))]);
    let t0 = Instant::now();
    let src = loop {
        if let Some(s) = kc_capture::list_sources().unwrap().into_iter().find(|s| s.title == title) { break s; }
        assert!(t0.elapsed().as_secs() < 10, "the test window did not show");
        std::thread::sleep(Duration::from_millis(60));
    };
    std::thread::sleep(Duration::from_millis(300));
    Target { kid, title, src, mon }
}

/// The app without a window of its own: whichever screen would be in front gets the input.
struct Rig { ctx: egui::Context, a: App, t0: Instant, nodes: Vec<(String, Rect)>, root: PathBuf,
    /// Our processes, and how often one of them was in front. The person at the desk may switch windows; we may not.
    ours: Vec<u32>, fronts: usize }
impl Rig {
    fn new(tag: &str) -> Self { Self::at(std::env::temp_dir().join(format!("kc-e2e-{tag}-{}", std::process::id()))) }
    fn at(root: PathBuf) -> Self {
        platform::keep_com_alive();
        std::fs::create_dir_all(&root).unwrap();
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let (d, q) = kc_render::headless().unwrap();
        let r = Arc::new(egui::mutex::RwLock::new(eframe::egui_wgpu::Renderer::new(&d, eframe::wgpu::TextureFormat::Rgba8Unorm, Default::default())));
        let set = Settings { save_dir: root.clone(), export_dir: Some(root.clone()), mic: None, webcam: None, system_audio: false, countdown: 0, fps: 30, ..Default::default() };
        let a = App::new(ctx.clone(), Some(Gpu::new(d, q, r)), set, false);
        let mut s = Self { ctx, a, t0: Instant::now(), nodes: vec![], root, ours: vec![std::process::id()], fronts: 0 };
        s.step(vec![]); s.step(vec![]);
        s
    }
    fn size(&self) -> egui::Vec2 {
        if let Some(p) = &self.a.rec.pick { vec2(p.monitor.width as f32, p.monitor.height as f32) } else if self.a.rec.open || self.a.rec.busy() { self.a.rec.want_size() } else { vec2(1440.0, 1100.0) }
    }
    fn step(&mut self, events: Vec<Event>) {
        let i = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size())), max_texture_side: Some(16384), time: Some(1.0 + self.t0.elapsed().as_secs_f64()), focused: true, events, ..Default::default() };
        let a = &mut self.a;
        let mut o = self.ctx.run_ui(i, |ui| { a.pump(); if a.rec.pick.is_some() { recorder::area_ui(a, ui) } else if a.rec.open || a.rec.busy() { recorder::bar_ui(a, ui) } else { a.main_ui(ui) } });
        o.textures_delta.clear();
        if let Some(u) = o.platform_output.accesskit_update {
            self.nodes = u.nodes.iter().filter_map(|(_, n): &(accesskit::NodeId, accesskit::Node)| { let b = n.bounds()?; let l = n.label().or(n.value())?; Some((l.to_string(), Rect::from_min_max(pos2(b.x0 as f32, b.y0 as f32), pos2(b.x1 as f32, b.y1 as f32)))) }).collect();
        }
        if self.ours.contains(&front()) { self.fronts += 1; }
        std::thread::sleep(Duration::from_millis(12));
    }
    fn find(&self, name: &str) -> Option<Rect> { self.nodes.iter().rev().find(|n| n.0 == name).map(|n| n.1) }
    fn press(&mut self, p: Pos2, pressed: bool) { self.step(vec![Event::PointerMoved(p)]); self.step(vec![Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }]); }
    /// Click a control by the name a screen reader would say.
    fn click(&mut self, name: &str) {
        self.until(&format!("a control called {name}"), 15, |s| s.find(name).is_some());
        for _ in 0..3 { self.step(vec![]); }
        let p = self.find(name).unwrap().center();
        self.press(p, true); self.press(p, false); self.step(vec![]);
    }
    fn until(&mut self, what: &str, secs: u64, ok: impl Fn(&Self) -> bool) {
        let t0 = Instant::now();
        while !ok(self) {
            let names: Vec<&String> = self.nodes.iter().map(|n| &n.0).collect();
            assert!(t0.elapsed().as_secs() < secs, "timed out waiting for {what}; note {:?}; toasts {:?}; on screen {names:?}", self.a.rec.note, self.a.toasts.texts());
            self.step(vec![]);
        }
    }
    fn run(&mut self, secs: f64) { let t0 = Instant::now(); while t0.elapsed().as_secs_f64() < secs { self.step(vec![]); } }
    fn live(&self) -> bool { matches!(self.a.rec.phase, Phase::Live(_)) }
    /// Open the recorder from the library, seeing only the test window.
    fn open_bar(&mut self, t: &Target) {
        self.a.rec.only = Some(t.title.clone());
        self.ours.push(t.kid.0.id());
        self.a.screen = Screen::Library;
        self.click("New recording");
        self.until("the source list", 10, |s| s.a.rec.sources.iter().any(|x| x.title == t.title));
        assert!(self.a.rec.sources.iter().all(|s| matches!(s.id, SourceId::Monitor(_)) || s.title == t.title));
    }
    fn pick_window(&mut self, t: &Target) {
        self.click("Window");
        self.until("the picker", 5, |s| s.a.rec.panel.is_some());
        self.click(&t.title);
        assert_eq!(self.a.rec.window, Some(t.src.id.clone()));
    }
    fn opened(&mut self) { self.until("the editor", 30, |s| !s.a.rec.busy() && s.a.editor.as_ref().is_some_and(|e| e.media.last.is_some() && e.tex.is_some())); }
    fn colour(&self, x: f32, y: f32) -> [u8; 3] {
        let f = self.a.editor.as_ref().unwrap().media.last.as_ref().unwrap();
        let i = ((y * f.height as f32) as usize * f.width as usize + (x * f.width as f32) as usize) * 4;
        [f.data[i], f.data[i + 1], f.data[i + 2]]
    }
    fn duration(&self) -> f64 { self.a.editor.as_ref().unwrap().p.recording.duration }
    fn done(mut self) {
        assert_eq!(self.fronts, 0, "one of our windows came to the front");
        self.a.close_editor();
        self.a.studio.shutdown();
        let Self { a, root, ctx, .. } = self;
        drop(a); drop(ctx);
        for _ in 0..30 { if std::fs::remove_dir_all(&root).is_ok() || !root.exists() { break; } std::thread::sleep(Duration::from_millis(100)); }
        let _ = std::fs::remove_dir_all(crate::settings::dir());
        assert!(!root.exists(), "test files are left in {}", root.display());
    }
}
fn near(a: [u8; 3], b: [u8; 3]) -> bool { a.iter().zip(b).all(|(a, b)| a.abs_diff(b) < 40) }
/// The process whose window is in front.
fn front() -> u32 { let mut pid = 0; unsafe { GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid)); } pid }
/// Remove one of our own folders from the recycle bin again.
fn purge(marker: &str) -> usize {
    let needle: Vec<u8> = marker.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let drive = std::env::temp_dir().components().next().unwrap().as_os_str().to_string_lossy().into_owned();
    let mut n = 0;
    for sid in std::fs::read_dir(format!("{drive}\\$Recycle.Bin")).into_iter().flatten().flatten() { for f in std::fs::read_dir(sid.path()).into_iter().flatten().flatten() {
        let name = f.file_name().to_string_lossy().into_owned();
        if !name.starts_with("$I") || f.metadata().map_or(true, |m| m.len() > 4096) { continue; }
        if std::fs::read(f.path()).is_ok_and(|b| b.windows(needle.len()).any(|w| w == needle)) {
            let twin = f.path().with_file_name(name.replacen("$I", "$R", 1));
            if twin.is_dir() { let _ = std::fs::remove_dir_all(&twin); } else { let _ = std::fs::remove_file(&twin); }
            if std::fs::remove_file(f.path()).is_ok() { n += 1; }
        }
    } }
    n
}

#[test]
#[ignore]
fn window_recording_with_everything() {
    let t = target("window");
    let mut s = Rig::new("window");
    s.open_bar(&t);
    s.pick_window(&t);
    s.click("Computer sound is off");
    assert!(s.a.settings.system_audio && s.a.settings.mic.is_none() && s.a.settings.webcam.is_none());
    s.click("Frame rate and countdown");
    s.click("3 s");
    s.click("Frame rate and countdown");
    let c0 = Instant::now();
    s.click("Record");
    assert!(matches!(s.a.rec.phase, Phase::Countdown { .. }));
    s.until("the recording", 15, |s| s.live());
    assert!(c0.elapsed().as_secs_f32() > 2.7, "the countdown was cut short");
    assert!(s.find("Stop and edit").is_some() && s.find("Pause").is_some(), "no pill");
    s.run(1.6);
    s.click("Zoom here");
    s.click("Pause");
    assert!(matches!(&s.a.rec.phase, Phase::Live(l) if l.paused));
    let at = match &s.a.rec.phase { Phase::Live(l) => l.rec.as_ref().unwrap().time(), _ => 0.0 };
    s.run(1.5);
    let still = match &s.a.rec.phase { Phase::Live(l) => l.rec.as_ref().unwrap().time(), _ => 0.0 };
    assert!((still - at).abs() < 0.05, "time ran on while paused: {at} {still}");
    s.click("Resume");
    s.run(1.2);
    let want = match &s.a.rec.phase { Phase::Live(l) => l.rec.as_ref().unwrap().time(), _ => 0.0 };
    s.click("Stop and edit");
    s.opened();
    let (d, c) = (s.duration(), s.colour(0.3, 0.3));
    let e = s.a.editor.as_ref().unwrap();
    println!("window: {d:.2} s (pill said {want:.2}), colour {c:?}, pop-up spot {:?}, sound {:?}, markers {:?}, {} x {}", s.colour(0.73, 0.62), e.p.recording.system_audio, e.ev.markers, e.p.recording.width, e.p.recording.height);
    assert!((d - want).abs() < 0.35);
    assert!(near(c, ORANGE) && near(s.colour(0.73, 0.62), ORANGE), "only the window itself belongs here");
    assert_eq!(e.ev.markers.len(), 1);
    let wav = e.p.media(&e.dir, e.p.recording.system_audio.as_ref().expect("no sound track"));
    assert!(std::fs::metadata(&wav).unwrap().len() > 10_000);
    assert!(e.p.recording.mic.is_none() && e.p.recording.webcam.is_none());
    s.done();
    drop(t);
}

#[test]
#[ignore]
fn area_and_popups_over_a_window() {
    let t = target("area");
    let mut s = Rig::new("area");
    s.open_bar(&t);
    // Area: drag over the left part of the test window in the picker.
    s.click("Area");
    s.until("the area picker", 10, |s| s.a.rec.pick.is_some());
    let o = pos2((t.src.x - t.mon.x) as f32, (t.src.y - t.mon.y) as f32);
    let (a, b) = (o + vec2(20.0, 40.0), o + vec2(300.0, 360.0));
    s.press(a, true);
    for i in 1..=8 { s.step(vec![Event::PointerMoved(a + (b - a) * (i as f32 / 8.0))]); }
    s.press(b, false);
    s.step(vec![]);
    s.click("Use this area");
    let r = s.a.rec.area.clone().expect("no area").1;
    println!("area: {} x {}", (r.w * t.mon.width as f32).round(), (r.h * t.mon.height as f32).round());
    s.click("Record");
    s.until("the recording", 15, |s| s.live());
    s.run(1.5);
    s.click("Stop and edit");
    s.opened();
    let p = s.a.editor.as_ref().unwrap().p.recording.clone();
    println!("area: {:.2} s, {} x {}, colours {:?} {:?}", p.duration, p.width, p.height, s.colour(0.1, 0.1), s.colour(0.9, 0.9));
    assert!(near(s.colour(0.1, 0.1), ORANGE) && near(s.colour(0.9, 0.9), ORANGE));
    assert!(p.width.abs_diff(280) <= 2 && p.height.abs_diff(320) <= 2 && p.duration > 1.2);

    // A window with its pop-ups.
    s.open_bar(&t);
    s.click("Window");
    s.until("the picker", 5, |s| s.a.rec.panel.is_some());
    s.click("Include menus and pop-ups");
    assert!(s.a.settings.window_popups);
    s.click(&t.title);
    s.click("Record");
    s.until("the recording", 15, |s| s.live());
    s.run(1.5);
    s.a.close_editor();
    s.click("Stop and edit");
    s.opened();
    println!("pop-ups: {:.2} s, window {:?}, pop-up {:?}", s.duration(), s.colour(0.3, 0.3), s.colour(0.73, 0.62));
    assert!(near(s.colour(0.3, 0.3), ORANGE) && near(s.colour(0.73, 0.62), BLUE), "the pop-up is missing");
    s.done();
    drop(t);
}

#[test]
#[ignore]
fn discard_and_a_window_that_closes() {
    let mut t = target("gone");
    let mut s = Rig::new("gone");
    s.open_bar(&t);
    s.pick_window(&t);
    s.click("Record");
    s.until("the recording", 15, |s| s.live());
    let dir = match &s.a.rec.phase { Phase::Live(l) => l.dir.clone(), _ => unreachable!() };
    s.run(0.8);
    s.click("Discard");
    s.click("Keep");
    assert!(s.live() && dir.exists());
    s.click("Discard");
    s.step(vec![]);
    s.click("Discard");
    s.until("the discard", 20, |s| !s.a.rec.busy());
    s.run(0.2);
    assert!(!dir.exists() && s.a.editor.is_none(), "still there");
    assert!(s.a.toasts.texts().iter().any(|t| t.contains("recycle bin")));
    let n = purge(&dir.file_name().unwrap().to_string_lossy());
    println!("discard: gone from the library, {n} entry removed from the recycle bin");
    assert_eq!(n, 1);

    s.open_bar(&t);
    s.click("Record");
    s.until("the recording", 15, |s| s.live());
    s.run(1.5);
    t.kid.0.kill().unwrap();
    s.opened();
    println!("closed window: {:.2} s kept, {:?}", s.duration(), s.a.toasts.texts());
    assert!(s.duration() > 1.0 && near(s.colour(0.3, 0.3), ORANGE));
    assert!(s.a.toasts.texts().iter().any(|t| t.contains("ended early")));
    s.done();
}

#[test]
#[ignore]
fn recover_after_a_crash() {
    let t = target("crash");
    let root = std::env::temp_dir().join(format!("kc-e2e-crash-{}", std::process::id()));
    let dir = root.join("Cut off.kustcast");
    let mut rec = child("e2e::helper_recorder", &[("KC_E2E_HWND", recorder::key(&t.src.id).to_string()), ("KC_E2E_DIR", dir.display().to_string())]);
    std::thread::sleep(Duration::from_secs(7));
    assert!(rec.0.try_wait().unwrap().is_none(), "the recorder stopped by itself");
    rec.0.kill().unwrap();
    rec.0.wait().unwrap();
    assert!(!dir.join("project.json").exists());
    let mut s = Rig::at(root);
    s.until("the recovery offer", 20, |s| s.a.library.broken.len() == 1);
    s.click("Recover");
    s.opened();
    let e = s.a.editor.as_ref().unwrap();
    println!("recovered {:.2} s of about 6, sound {:?}, colour {:?}", s.duration(), e.p.recording.system_audio, s.colour(0.3, 0.3));
    assert!(s.duration() > 3.0 && near(s.colour(0.3, 0.3), ORANGE) && dir.join("project.json").exists());
    assert!(s.a.library.broken.is_empty());
    s.done();
    drop(t);
}

#[test]
#[ignore]
fn hotkeys_and_tray() {
    use windows::Win32::UI::Input::KeyboardAndMouse::*;
    let t = target("keys");
    let mut s = Rig::new("keys");
    s.a.rec.only = Some(t.title.clone());
    // Keys no keyboard has, so nothing of yours is taken. The first already belongs to someone else: this thread.
    s.a.settings.hotkeys = ["Ctrl+Alt+Shift+F22".into(), "Ctrl+Alt+Shift+F23".into(), "Ctrl+Alt+Shift+F24".into()];
    let all = MOD_CONTROL | MOD_ALT | MOD_SHIFT;
    unsafe { RegisterHotKey(None, 77, all, 0x85).unwrap(); }
    let jobs = s.a.jobs.clone();
    platform::start_shell(s.a.settings.parsed_hotkeys(), move |e| jobs.post(move |a| a.handle(e)));
    s.until("the taken shortcut", 5, |s| s.a.taken == [true, false, false]);
    assert!(s.a.toasts.texts().iter().any(|t| t.contains("Ctrl+Alt+Shift+F22 is used by another program")) || { s.step(vec![]); s.a.toasts.texts().iter().any(|t| t.contains("F22")) });
    s.a.sheet = Some(crate::app::Sheet::Settings);
    s.run(0.2);
    assert!(s.find("Used by another program").is_some(), "settings do not say so");
    unsafe { UnregisterHotKey(None, 77).unwrap(); }
    platform::set_hotkeys(s.a.settings.parsed_hotkeys());
    s.until("the shortcut to be free", 5, |s| s.a.taken == [false; 3]);
    s.run(0.2);
    assert!(s.find("Used by another program").is_none());
    // Registered for real: nobody else can have them now.
    for vk in [0x85, 0x86, 0x87] { assert!(unsafe { RegisterHotKey(None, 78, all, vk) }.is_err(), "{vk:#x} is free"); }
    s.a.sheet = None;
    println!("hotkeys: three registered; tray icon {}", platform::TRAY.load(Ordering::Acquire));
    assert!(platform::TRAY.load(Ordering::Acquire));

    platform::fake_hotkey(0);
    s.until("the bar", 5, |s| s.a.rec.open && s.a.rec.sources.iter().any(|x| x.title == t.title));
    s.a.rec.mode = Mode::Window;
    s.a.rec.window = Some(t.src.id.clone());
    platform::fake_hotkey(0);
    s.until("the recording", 15, |s| s.live());
    s.run(0.8);
    platform::fake_hotkey(1);
    s.until("the pause", 3, |s| matches!(&s.a.rec.phase, Phase::Live(l) if l.paused));
    platform::fake_hotkey(1);
    s.until("the resume", 3, |s| matches!(&s.a.rec.phase, Phase::Live(l) if !l.paused));
    platform::fake_hotkey(2);
    s.run(0.6);
    platform::fake_hotkey(0);
    s.opened();
    assert_eq!(s.a.editor.as_ref().unwrap().ev.markers.len(), 1);
    println!("hotkeys: start, pause, resume, marker, stop: {:.2} s", s.duration());
    // A click on the tray icon puts the bar away.
    platform::fake_hotkey(0);
    s.until("the bar again", 5, |s| s.a.rec.open);
    platform::fake_tray_click();
    s.until("the tray click", 5, |s| !s.a.rec.open);
    platform::stop_shell();
    s.done();
    drop(t);
}

fn diff(a: &kc_render::VideoFrame, b: &kc_render::VideoFrame) -> usize { a.data.chunks_exact(4).zip(b.data.chunks_exact(4)).filter(|(a, b)| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > 30)).count() }

#[test]
#[ignore]
fn native_program_in_the_studio() {
    let mut s = Rig::new("native");
    s.a.screen = Screen::Studio;
    s.a.studio.what = studio::What::App;
    s.a.studio.exe = "charmap".into();
    s.click("Start the copy");
    s.until("the copy", 40, |s| s.a.studio.tex.is_some() || s.a.studio.failed.is_some());
    assert!(s.a.studio.failed.is_none(), "{:?}", s.a.studio.failed);
    s.run(0.5);
    s.click("Record");
    s.until("the recording", 15, |s| s.a.studio.recording.is_some());
    s.run(0.8);
    let m = s.ctx.read_response(egui::Id::unique("mirror")).unwrap().rect;
    for k in [(0.3, 0.3), (0.6, 0.45)] { let p = m.min + m.size() * vec2(k.0, k.1); s.press(p, true); s.press(p, false); s.run(0.7); }
    let (p, q) = (s.a.studio.tex.clone().unwrap().resolution(), s.a.studio.session.as_ref().unwrap().focus_steals());
    s.click("Stop and edit");
    s.opened();
    let (dir, rec, clicks) = { let e = s.a.editor.as_ref().unwrap(); (e.dir.clone(), e.p.recording.clone(), e.ev.clicks.clone()) };
    let mut v = kc_render::VideoReader::open(&dir.join(&rec.video), 30.0, rec.height).unwrap();
    let a = v.wait(0.2).unwrap();
    let b = v.wait(rec.duration - 0.2).unwrap();
    println!("charmap: mirror {p:?}, {:.2} s, clicks {:?}, {} pixels changed, {q} focus steals", rec.duration, clicks.iter().map(|c| (c.x, c.y)).collect::<Vec<_>>(), diff(&a, &b));
    assert_eq!(clicks.len(), 2);
    assert!((clicks[0].x - 0.3).abs() < 0.02 && (clicks[1].y - 0.45).abs() < 0.02);
    assert!(diff(&a, &b) > 40, "the clicks did nothing");
    drop(v);
    s.done();
}

#[test]
#[ignore]
fn gif_and_webm_from_the_sheet() {
    let mut s = Rig::new("formats");
    let dir = s.root.join("Clip.kustcast");
    std::fs::create_dir_all(&dir).unwrap();
    let ff = kc_render::ffmpeg_path().unwrap();
    assert!(Command::new(&ff).args(["-v", "error", "-f", "lavfi", "-i", "testsrc2=s=640x360:r=30:d=2", "-pix_fmt", "yuv420p"]).arg(dir.join("screen.mp4")).status().unwrap().success());
    let rec = kc_core::Recording { video: "screen.mp4".into(), width: 640, height: 360, fps: 30.0, duration: 2.0, ..Default::default() };
    recorder::save_project(&dir, "Clip", rec, &Default::default(), None, &Default::default()).unwrap();
    s.a.open_project(dir);
    s.opened();
    s.click("Export");
    s.click("720p");
    let probe = |f: &Path| { let o = Command::new(ff.with_file_name("ffprobe.exe")).args(["-v", "error", "-show_entries", "stream=codec_name,width,height,r_frame_rate:stream_tags=alpha_mode:format=duration", "-of", "csv=p=0"]).arg(f).output().unwrap(); String::from_utf8_lossy(&o.stdout).replace(['\r', '\n'], " ") };
    for (name, ext, codec) in [("GIF", "gif", "gif"), ("WebM", "webm", "vp9")] {
        s.click(name);
        s.click("Export video");
        s.until("the export", 60, |s| s.a.export.done.is_some() || s.a.export.failed.is_some());
        assert_eq!(s.a.export.failed, None);
        let f = s.root.join(format!("Clip.{ext}"));
        let p = probe(&f);
        println!("{name}: {p}, {} KB", std::fs::metadata(&f).unwrap().len() / 1000);
        assert!(p.contains(codec) && p.contains("1280,720"), "{p}");
        s.click("Again");
    }
    s.done();
}
