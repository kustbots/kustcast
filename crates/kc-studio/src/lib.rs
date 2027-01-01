//! Studio mode: run a private copy of an app off-screen, drive it, and record it without
//! touching the user's own mouse, keyboard or open windows.
mod cdp;
mod driver;
mod engine;
pub mod human;
pub mod keys;
pub mod matcher;
mod native;
mod sandbox;
pub mod script;
mod web;
mod win;
use anyhow::{anyhow, bail, Context, Result};
use engine::{Engine, Log};
use kc_capture::{RecordOptions, Recorder, SourceId};
use kc_core::{Caption, InputEvents, MouseButton, Project, Recording, Zoom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::mpsc::{channel, sync_channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
pub use script::*;
pub use web::find_browser;

#[derive(Clone, Debug)]
pub enum Target {
    /// A website, in a private Chrome/Edge profile driven over the DevTools protocol.
    Web { url: String },
    /// A second instance of a desktop program. `isolated` gives it throwaway APPDATA/LOCALAPPDATA/TEMP
    /// (and --user-data-dir for Chromium/Electron apps) so it starts as a clean copy.
    App { exe: PathBuf, args: Vec<String>, isolated: bool },
}
#[derive(Clone, Debug)]
pub struct StudioOptions { pub target: Target, pub width: u32, pub height: u32, /// false = visible window
    pub headless: bool }
impl StudioOptions {
    /// What a script asks for, 1280×720 unless it says otherwise. Apps start as clean copies.
    pub fn from_script(s: &Script) -> Result<Self> {
        let target = match (&s.url, &s.app) {
            (Some(u), None) => Target::Web { url: u.clone() },
            (None, Some(a)) => Target::App { exe: resolve_exe(a)?, args: s.args.clone(), isolated: true },
            _ => bail!("The script needs `url` (a website or local page) or `app` (a program)"),
        };
        Ok(Self { target, width: s.width.unwrap_or(1280), height: s.height.unwrap_or(720), headless: true })
    }
}
/// A program path, or a bare name looked up on PATH ("charmap").
pub fn resolve_exe(name: &str) -> Result<PathBuf> {
    let p = PathBuf::from(name.trim().trim_matches('"'));
    let with_ext = |p: &Path| if p.extension().is_some() { p.to_path_buf() } else { p.with_extension("exe") };
    if p.components().count() > 1 {
        let p = std::path::absolute(with_ext(&p))?;
        if p.is_file() { return Ok(p); }
        bail!("There is no program at {}", p.display());
    }
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).map(|d| d.join(with_ext(&p))).find(|f| f.is_file())
        .ok_or_else(|| anyhow!("No program called {name} was found. Give its full path"))
}

#[derive(Clone, Debug)]
pub enum InputAction {
    Move { x: f32, y: f32 }, // normalised
    Down { button: MouseButton }, Up { button: MouseButton },
    Scroll { dx: f32, dy: f32 }, // wheel notches, +dy = down
    Text(String),
    /// Physical names, e.g. ["Ctrl","S"].
    Keys(Vec<String>),
}

/// Captions and zooms made by `say` and `zoom` steps, in source time.
#[derive(Clone, Debug, Default)]
pub struct Overlays { pub captions: Vec<Caption>, pub zooms: Vec<Zoom> }
impl Overlays {
    /// Adds them to a project and re-plans the automatic zooms around them.
    pub fn apply(&self, p: &mut Project, events: &InputEvents) {
        let end = p.recording.duration;
        for c in self.captions.iter().filter(|c| c.start < end) {
            let id = p.new_id();
            p.captions.push(Caption { id, end: c.end.min(end), ..c.clone() });
        }
        for z in self.zooms.iter().filter(|z| z.start < end) {
            let id = p.new_id();
            p.zooms.push(Zoom { id, end: z.end.min(end), ..z.clone() });
        }
        if p.zoom.auto { p.regenerate_auto_zooms(events); }
        p.zooms.sort_by(|a, b| a.start.total_cmp(&b.start));
    }
}

enum Msg { Input(InputAction, Instant), Run(Box<dyn FnOnce(&mut Engine) + Send>) }
struct Ready { hwnd: isize, scale: f32, chromium: bool, steals: Arc<AtomicU32>, popups: win::Popups }

/// One running app copy. Send inputs by hand (mirror view) or with `run_script`. Dropping it closes the copy
/// and deletes its throwaway profile.
pub struct Session {
    tx: Option<Sender<Msg>>,
    thread: Option<std::thread::JoinHandle<()>>,
    ready: Ready,
    log: Arc<Mutex<Log>>,
    cancel: Arc<AtomicBool>,
    recorder: Option<(Recorder, PathBuf)>,
    saver: Option<Saver>,
    warnings: Vec<String>,
}
impl Session {
    /// Starts the copy and returns once its window is ready. Blocking (about 1-5 s).
    pub fn launch(o: StudioOptions) -> Result<Self> {
        win::keep_com_alive();
        let (tx, rx) = channel();
        let (up, started) = sync_channel(1);
        let (log, cancel) = (Arc::new(Mutex::new(Log::default())), Arc::new(AtomicBool::new(false)));
        let (l, c) = (log.clone(), cancel.clone());
        let thread = std::thread::Builder::new().name("studio".into()).spawn(move || worker(o, rx, up, l, c))?;
        let ready = match started.recv() {
            Ok(Ok(r)) => r,
            Ok(Err(e)) => { let _ = thread.join(); return Err(e); }
            Err(_) => { let _ = thread.join(); bail!("Studio mode failed to start"); }
        };
        Ok(Self { tx: Some(tx), thread: Some(thread), ready, log, cancel, recorder: None, saver: None, warnings: vec![] })
    }
    pub fn source(&self) -> SourceId { SourceId::Window(self.ready.hwnd) }
    /// Queue an input; returns at once. Logged as telemetry while recording.
    pub fn input(&self, a: InputAction) { if let Some(tx) = &self.tx { let _ = tx.send(Msg::Input(a, Instant::now())); } }
    pub fn start_recording(&mut self, out_dir: &Path, fps: u32) -> Result<()> {
        if self.recorder.is_some() { bail!("Already recording"); }
        if !self.is_alive() { bail!("The app copy has closed"); }
        let r = Recorder::start(RecordOptions { source: self.source(), area: None, fps, mic: None, system_audio: false, webcam: None, out_dir: out_dir.into(), record_input: false })?;
        *self.log.lock().unwrap() = Log { start: Some(r.clock().start), ..Default::default() };
        self.recorder = Some((r, out_dir.into()));
        self.saver = Some(Saver::start(self.log.clone(), out_dir.into())?);
        self.on_engine(|e| e.begin())?
    }
    pub fn is_recording(&self) -> bool { self.recorder.is_some() }
    /// Finishes the video and writes events.json beside it.
    pub fn stop_recording(&mut self) -> Result<(Recording, InputEvents)> {
        let (r, dir) = self.recorder.take().ok_or_else(|| anyhow!("Not recording"))?;
        drop(self.saver.take());
        if let Some(f) = r.failure() { log::warn!("{f}"); }
        let (mut rec, extra) = r.stop()?;
        let mut ev: InputEvents = { let mut l = self.log.lock().unwrap(); l.start = None; std::mem::take(&mut l.events) };
        let end = rec.duration;
        ev.moves.retain(|m| m.t <= end);
        ev.clicks.retain(|c| c.t <= end);
        ev.scrolls.retain(|s| s.t <= end);
        ev.keys.retain(|k| k.t <= end);
        ev.focus.retain(|f| f.t <= end);
        ev.markers = extra.markers;
        rec.dpi_scale = self.ready.scale;
        for tail in [" - Google Chrome", " - Brave", " - Microsoft\u{200b} Edge", " - Microsoft Edge"] { if let Some(s) = rec.source_name.strip_suffix(tail) { rec.source_name = s.into(); } }
        save_events(&dir, &ev)?;
        Ok((rec, ev))
    }
    /// Blocking; run it on a worker thread. `progress(step index, description)`; return false to cancel.
    pub fn run_script(&mut self, s: &Script, progress: &mut dyn FnMut(usize, &str) -> bool) -> Result<()> {
        self.cancel.store(false, Relaxed);
        self.warnings.clear();
        self.ready.popups.lock().unwrap().clear();
        for (i, step) in s.steps.iter().enumerate() {
            let what = step.describe();
            if !progress(i, &what) { bail!("Cancelled"); }
            if let Some(f) = self.recorder.as_ref().and_then(|r| r.0.failure()) { bail!("Recording stopped before step {} ({what}): {f}", i + 1); }
            let st = step.clone();
            self.on_engine(move |e| e.step(&st))?.with_context(|| format!("Step {} ({what})", i + 1))?;
            for p in self.ready.popups.lock().unwrap().drain(..) { self.warnings.push(format!("Step {} ({what}) opened {p}. It is not in the recording, because Windows gives it a window of its own", i + 1)); }
        }
        self.on_engine(|e| e.finish())?
    }
    /// Names/roles of things that can be clicked, for writing scripts.
    pub fn elements(&self) -> Result<Vec<Element>> {
        let list = self.on_engine(|e| e.driver.interactive())??;
        Ok(list.into_iter().map(|c| Element { role: c.role, name: if c.name.is_empty() { c.alt.into_iter().next().unwrap_or_default() } else { c.name }, selector: c.selector, rect: c.rect }).collect())
    }
    /// Captions and zooms from the script run during the current or last recording.
    pub fn overlays(&self) -> Overlays { self.log.lock().unwrap().overlays.clone() }
    /// Things the last script did that the video does not show, such as opening a menu or dialog.
    pub fn warnings(&self) -> Vec<String> { self.warnings.clone() }
    /// Set to true from another thread to stop a running script quickly.
    pub fn cancel_handle(&self) -> Arc<AtomicBool> { self.cancel.clone() }
    /// False once the copy's window is gone.
    pub fn is_alive(&self) -> bool { win::exists(self.ready.hwnd) }
    /// Recorded pixels per page/window unit (2 = crisp).
    pub fn scale(&self) -> f32 { self.ready.scale }
    /// True when driven through the DevTools protocol (websites, Electron), false for ordinary programs.
    pub fn is_chromium(&self) -> bool { self.ready.chromium }
    /// How often the copy took the keyboard focus and had it taken back. Normally 0.
    pub fn focus_steals(&self) -> u32 { self.ready.steals.load(Relaxed) }

    fn on_engine<R: Send + 'static>(&self, f: impl FnOnce(&mut Engine) -> R + Send + 'static) -> Result<R> {
        let (tx, rx) = sync_channel(1);
        let job = Msg::Run(Box::new(move |e| { let _ = tx.send(f(e)); }));
        self.tx.as_ref().and_then(|t| t.send(job).ok()).ok_or_else(|| anyhow!("The app copy has closed"))?;
        rx.recv().map_err(|_| anyhow!("The app copy has closed"))
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        self.cancel.store(true, Relaxed);
        drop(self.saver.take());
        drop(self.recorder.take());
        drop(self.tx.take());
        if let Some(t) = self.thread.take() { let _ = t.join(); }
    }
}
#[derive(Clone, Debug, serde::Serialize)]
pub struct Element { pub role: String, pub name: String, pub selector: String, pub rect: kc_core::Rect }

/// Writes events.json about once a second while recording, so a recording that is cut short by a crash still has
/// its cursor and zooms.
struct Saver { stop: Arc<AtomicBool>, thread: Option<std::thread::JoinHandle<()>> }
impl Saver {
    fn start(log: Arc<Mutex<Log>>, dir: PathBuf) -> Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let s = stop.clone();
        let thread = std::thread::Builder::new().name("studio-save".into()).spawn(move || {
            let mut next = Instant::now();
            while !s.load(Relaxed) {
                if Instant::now() < next { std::thread::sleep(Duration::from_millis(25)); continue; }
                next = Instant::now() + Duration::from_secs(1);
                let ev = log.lock().unwrap().events.clone();
                if let Err(e) = save_events(&dir, &ev) { log::warn!("events.json: {e:#}"); }
            }
        })?;
        Ok(Self { stop, thread: Some(thread) })
    }
}
impl Drop for Saver { fn drop(&mut self) { self.stop.store(true, Relaxed); if let Some(t) = self.thread.take() { let _ = t.join(); } } }
/// Readers see the old file or the new one, never half of one.
fn save_events(dir: &Path, ev: &InputEvents) -> Result<()> {
    let tmp = dir.join("events.json.tmp");
    std::fs::write(&tmp, serde_json::to_vec(ev)?)?;
    std::fs::rename(&tmp, dir.join("events.json"))?;
    Ok(())
}

/// Dropping it ends the processes, stops watching, then deletes their folder.
struct AppCopy { _guard: win::Guard, _job: Arc<sandbox::Job>, _profile: sandbox::TempProfile }
// Said outright, because others may still hold the job when a launch fails, and its files stay locked until it ends.
impl Drop for AppCopy { fn drop(&mut self) { self._job.end(); } }

fn worker(o: StudioOptions, rx: Receiver<Msg>, up: std::sync::mpsc::SyncSender<Result<Ready>>, log: Arc<Mutex<Log>>, cancel: Arc<AtomicBool>) {
    win::prepare_thread();
    let (driver, _copy, ready) = match start(&o, &cancel, false) { Ok(v) => v, Err(e) => { let _ = up.send(Err(e)); return; } };
    let mut engine = Engine::new(driver, log, cancel);
    let _ = up.send(Ok(ready));
    let mut next = None;
    loop {
        let Some(m) = next.take().or_else(|| rx.recv().ok()) else { break };
        match m {
            Msg::Run(f) => f(&mut engine),
            Msg::Input(a, at) => {
                // When moves arrive faster than the app handles them, keep only the newest.
                if matches!(a, InputAction::Move { .. }) && at.elapsed() > Duration::from_millis(30) {
                    if let Ok(n) = rx.try_recv() {
                        let newer = matches!(n, Msg::Input(InputAction::Move { .. }, _));
                        next = Some(n);
                        if newer { continue; }
                    }
                }
                if let Err(e) = engine.input(a, at) { log::warn!("input: {e:#}"); }
            }
        }
    }
}

/// Sharp enough to zoom into, small enough for a hardware encoder.
fn pick_scale(w: u32, h: u32) -> f32 {
    for s in [2.0f32, 1.5] { if w as f32 * s <= 4096.0 && (w as f32 * s) * (h as f32 * s) <= 2560.0 * 1600.0 { return s; } }
    1.0
}

/// `known_chromium`: an earlier try showed that the program is a Chromium shell.
fn start(o: &StudioOptions, cancel: &AtomicBool, known_chromium: bool) -> Result<(Box<dyn driver::Driver>, AppCopy, Ready)> {
    let (w, h) = (o.width.clamp(200, 4096) & !1, o.height.clamp(150, 4096) & !1);
    let v = win::virtual_screen();
    let mut scale = pick_scale(w, h);
    // A visible window has to fit on the screen.
    if !o.headless && (w as f32 * scale) as i32 + 40 > v.right { scale = 1.0; }
    let profile = sandbox::TempProfile::new()?;
    match &o.target {
        Target::Web { url } => {
            let url = script::normalise_url(url)?;
            let exe = web::find_browser()?;
            let port = cdp::free_port()?;
            let args = web::browser_args(&profile.sub("browser")?, port, scale);
            let job = Arc::new(sandbox::Job::launch(sandbox::Launch { exe: &exe, args: &args, env: &[], cwd: None, hidden: true })?);
            let guard = win::Guard::start(job.clone(), o.headless);
            let (steals, popups) = (guard.steals.clone(), guard.popups.clone());
            let copy = AppCopy { _guard: guard, _job: job.clone(), _profile: profile };
            let root = cdp::Cdp::connect(port, &job, Duration::from_secs(20)).context("The private browser did not start")?;
            let _ = root.call("Browser.setDownloadBehavior", serde_json::json!({"behavior": "allow", "downloadPath": copy._profile.sub("downloads")?}));
            let (d, hwnd) = web::Web::open_browser(&root, &job, &copy._guard, &url, w, h, scale, o.headless)?;
            Ok((Box::new(d), copy, Ready { hwnd, scale, chromium: true, steals, popups }))
        }
        Target::App { exe, args, isolated } => {
            let exe = real_exe(&resolve_exe(&exe.to_string_lossy())?);
            let chromium = is_chromium(&exe) || known_chromium;
            let port = if chromium { Some(cdp::free_port()?) } else { None };
            let mut all = args.clone();
            if let Some(p) = port {
                all.extend(web::chromium_args(p, scale));
                if *isolated { all.push(format!("--user-data-dir={}", profile.sub("app-data")?.display())); }
            } else { scale = 1.0; }
            let mut env = if *isolated { clean_home(&profile)? } else { vec![] };
            // Apps built on WebView2 (Tauri and others) stop painting off-screen without these.
            env.push(("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS".into(), web::KEEP_PAINTING.join(" ").into()));
            let running = sandbox::already_running(&exe);
            let _lock = o.headless.then(win::ForegroundLock::new);
            let job = Arc::new(sandbox::Job::launch(sandbox::Launch { exe: &exe, args: &all, env: &env, cwd: exe.parent(), hidden: o.headless })?);
            let guard = win::Guard::start(job.clone(), o.headless);
            let (steals, popups) = (guard.steals.clone(), guard.popups.clone());
            let copy = AppCopy { _guard: guard, _job: job.clone(), _profile: profile };
            let hwnd = win::wait_for_window(&job, &exe, running, cancel)?;
            copy._guard.main.store(hwnd, Relaxed);
            if !chromium && win::class(hwnd).starts_with("Chrome_WidgetWin") {
                // It needs switches to paint off-screen and to be driven, so start over with them.
                drop(copy);
                return start(o, cancel, true);
            }
            if o.headless && win::class(hwnd).starts_with("HwndWrapper[") {
                bail!("{} is built with WPF, which stops drawing when its window is off-screen, so it cannot be recorded this way. Open it normally and record its window instead", exe.file_name().unwrap_or_default().to_string_lossy());
            }
            let (x, y) = if o.headless { (win::offscreen_x(), 0) } else { (v.left.max(0) + 40, 40) };
            let size = win::resizable(hwnd).then_some(((w as f32 * scale) as i32, (h as f32 * scale) as i32));
            // Twice: the frame's invisible borders are only known once it is shown.
            win::place(hwnd, x, y, size);
            if o.headless { win::never_next(hwnd); win::remove_taskbar_button(hwnd); }
            win::square_corners(hwnd);
            win::show_quietly(hwnd);
            std::thread::sleep(Duration::from_millis(150));
            win::place(hwnd, x, y, size);
            if o.headless { win::never_next(hwnd); win::remove_taskbar_button(hwnd); }
            std::thread::sleep(Duration::from_millis(250));
            let page = port.map(|p| cdp::Cdp::connect(p, &job, Duration::from_secs(10)).and_then(|root| web::Web::attach_app(&root, hwnd, Duration::from_secs(10))));
            match page {
                Some(Ok(d)) => Ok((Box::new(d), copy, Ready { hwnd, scale, chromium: true, steals, popups })),
                other => {
                    if let Some(Err(e)) = other { log::warn!("Controlling the app as an ordinary window: {e:#}"); }
                    Ok((Box::new(native::Native::new(hwnd, popups.clone())?), copy, Ready { hwnd, scale: 1.0, chromium: false, steals, popups }))
                }
            }
        }
    }
}

/// Electron and other Chromium shells carry their resource packs beside the program.
fn is_chromium(exe: &Path) -> bool {
    let Some(dir) = exe.parent() else { return false };
    let here = |d: &Path| ["resources\\app.asar", "resources\\default_app.asar", "resources\\app\\package.json", "chrome_100_percent.pak", "resources.pak"].iter().any(|f| d.join(f).is_file());
    // Chrome and newer VS Code keep them one level down, in a folder named after the version.
    here(dir) || std::fs::read_dir(dir).into_iter().flatten().flatten().any(|e| versioned(&e.file_name().to_string_lossy()) && here(&e.path()))
}
/// "141.0.7390.55" or a commit such as "5333c1dd67". Any other subfolder may belong to a different program.
fn versioned(name: &str) -> bool { name.len() >= 6 && name.bytes().any(|b| b.is_ascii_digit()) && name.bytes().all(|b| b.is_ascii_hexdigit() || b == b'.') }
/// Installers such as Squirrel put a small starter beside `app-1.2.3\name.exe`, which would leave our process group.
fn real_exe(exe: &Path) -> PathBuf {
    let (Some(dir), Some(name)) = (exe.parent(), exe.file_name()) else { return exe.into() };
    if is_chromium(exe) { return exe.into(); }
    let version = |p: &Path| -> Vec<u32> { p.file_name().and_then(|n| n.to_str()).unwrap_or("").trim_start_matches("app-").split('.').map(|n| n.parse().unwrap_or(0)).collect() };
    std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path())
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("app-")) && p.join(name).is_file())
        .max_by_key(|p| version(p)).map_or_else(|| exe.into(), |p| p.join(name))
}
/// Empty user folders, so the copy neither sees nor changes the user's own settings.
fn clean_home(p: &sandbox::TempProfile) -> Result<Vec<(String, std::ffi::OsString)>> {
    let home = p.sub("home")?;
    for d in ["Desktop", "Documents", "Downloads", "Pictures"] { p.sub(&format!("home\\{d}"))?; }
    let (roaming, local, temp) = (p.sub("home\\AppData\\Roaming")?, p.sub("home\\AppData\\Local")?, p.sub("home\\AppData\\Local\\Temp")?);
    Ok([("USERPROFILE", home.clone()), ("HOME", home), ("APPDATA", roaming), ("LOCALAPPDATA", local), ("TEMP", temp.clone()), ("TMP", temp)].into_iter().map(|(k, v)| (k.to_string(), v.into_os_string())).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn version_folders() {
        for n in ["141.0.7390.55", "5333c1dd67"] { assert!(versioned(n)); }
        for n in ["resources", "app-1.0.9", "en-US", "0409", "Microsoft-Edge-WebView"] { assert!(!versioned(n)); }
    }
    #[test]
    fn scales_stay_encodable() {
        assert_eq!(pick_scale(1280, 720), 2.0);
        assert_eq!(pick_scale(1600, 900), 1.5);
        assert_eq!(pick_scale(1920, 1080), 1.0);
    }
    #[test]
    fn overlays_survive_auto_zoom() {
        let rec = Recording { duration: 10.0, width: 100, height: 100, ..Default::default() };
        let ev = InputEvents::default();
        let mut p = Project::from_recording("t", rec, &ev);
        let o = Overlays {
            captions: vec![Caption { id: 0, start: 9.0, end: 12.0, text: "x".into(), words: vec![] }],
            zooms: vec![Zoom { id: 0, start: 1.0, end: 3.0, scale: 2.0, focus: kc_core::ZoomFocus::FollowCursor, auto: false, enabled: true, instant: false }],
        };
        o.apply(&mut p, &ev);
        assert_eq!(p.captions[0].end, 10.0);
        assert!(p.zooms.iter().any(|z| !z.auto && z.start == 1.0) && p.captions[0].id != p.zooms[0].id);
    }
    #[test]
    fn events_are_saved_while_recording() {
        let dir = std::env::temp_dir().join(format!("kustcast-saver-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let log = Arc::new(Mutex::new(Log::default()));
        let saver = Saver::start(log.clone(), dir.clone()).unwrap();
        log.lock().unwrap().events.markers.push(1.5);
        std::thread::sleep(Duration::from_millis(1300));
        let ev: InputEvents = serde_json::from_slice(&std::fs::read(dir.join("events.json")).unwrap()).unwrap();
        assert_eq!(ev.markers, [1.5]);
        drop(saver);
        assert!(!dir.join("events.json.tmp").exists());
        std::fs::remove_file(dir.join("events.json")).unwrap();
        std::fs::remove_dir(&dir).unwrap();
    }
    #[test]
    fn script_options() {
        let s = Script::parse(r#"{"url":"example.com","steps":[]}"#).unwrap();
        let o = StudioOptions::from_script(&s).unwrap();
        assert!(o.headless && (o.width, o.height) == (1280, 720));
        assert!(StudioOptions::from_script(&Script::default()).is_err());
        assert!(resolve_exe("no-such-program-here").is_err());
        assert!(resolve_exe("charmap").unwrap().is_file());
    }
}
