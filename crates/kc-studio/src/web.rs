//! Websites and Chromium/Electron apps, driven through the DevTools protocol.
use crate::cdp::{Cdp, Pending};
use crate::driver::{shape_from_css, Driver, Hover};
use crate::keys::{for_char, Chord};
use crate::matcher::Candidate;
use crate::win;
use anyhow::{anyhow, bail, Context, Result};
use kc_core::{MouseButton, Rect};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::time::{Duration, Instant};

const PAGE: &str = include_str!("page.js");
const INJECT: &str = include_str!("inject.js");

/// Chrome, Edge or Brave: registry first, then the usual folders.
pub fn find_browser() -> Result<PathBuf> {
    use windows::core::HSTRING;
    use windows::Win32::System::Registry::*;
    for exe in ["chrome.exe", "msedge.exe", "brave.exe"] {
        for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
            let key = HSTRING::from(format!("Software\\Microsoft\\Windows\\CurrentVersion\\App Paths\\{exe}"));
            let mut buf = [0u16; 600];
            let mut n = (buf.len() * 2) as u32;
            let ok = unsafe { RegGetValueW(root, &key, None, RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut n)) };
            if ok.is_ok() {
                let p = PathBuf::from(String::from_utf16_lossy(&buf[..(n as usize / 2).saturating_sub(1)]).trim_matches('"'));
                if p.is_file() { return Ok(p); }
            }
        }
        let tail = match exe { "chrome.exe" => "Google\\Chrome", "msedge.exe" => "Microsoft\\Edge", _ => "BraveSoftware\\Brave-Browser" };
        for var in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
            let Some(base) = std::env::var_os(var) else { continue };
            let p = PathBuf::from(base).join(tail).join("Application").join(exe);
            if p.is_file() { return Ok(p); }
        }
    }
    bail!("Recording a website needs Chrome, Edge or Brave, and none was found")
}

/// Switches for our private browser. Nothing here touches the user's own profile.
pub fn browser_args(profile: &std::path::Path, port: u16, scale: f32) -> Vec<String> {
    let mut a: Vec<String> = ["--no-startup-window", "--no-first-run", "--no-default-browser-check", "--disable-sync", "--disable-background-networking",
        "--disable-component-update", "--disable-default-apps", "--disable-extensions", "--disable-search-engine-choice-screen", "--hide-crash-restore-bubble",
        "--disable-session-crashed-bubble", "--deny-permission-prompts", "--password-store=basic", "--metrics-recording-only", "--no-pings"].map(String::from).into();
    a.extend(chromium_args(port, scale));
    a.push(format!("--user-data-dir={}", profile.display()));
    a
}
/// Chromium stops drawing windows nobody can see unless told otherwise.
pub const KEEP_PAINTING: [&str; 4] = ["--disable-backgrounding-occluded-windows", "--disable-renderer-backgrounding", "--disable-background-timer-throttling",
    "--disable-features=CalculateNativeWinOcclusion,Translate,GlobalMediaControls"];
/// Shared with Electron apps: keep painting although nobody can see the window.
pub fn chromium_args(port: u16, scale: f32) -> Vec<String> {
    let mut a: Vec<String> = KEEP_PAINTING.map(String::from).into();
    a.push("--remote-debugging-address=127.0.0.1".into());
    a.push(format!("--remote-debugging-port={port}"));
    a.push(format!("--force-device-scale-factor={scale}"));
    a
}

pub struct Web {
    cdp: Cdp,
    hwnd: isize,
    /// CSS size of the page, and where it lies inside the recorded window (px).
    css: (f32, f32),
    offset: (f32, f32),
    window: (f32, f32),
    scale: f32,
    asked: Option<Pending>,
    seen: Option<Hover>,
    /// True when `goto` makes sense (a browser, not an app).
    browser: bool,
    last_css: Option<String>,
}

impl Web {
    /// Opens `url` in a new window of our browser: full page area, no toolbar, exactly `w`×`h` CSS px.
    pub fn open_browser(root: &Cdp, job: &crate::sandbox::Job, guard: &win::Guard, url: &str, w: u32, h: u32, scale: f32, headless: bool) -> Result<(Self, isize)> {
        let r = root.call("Target.createTarget", json!({"url": "about:blank", "newWindow": true, "background": true, "left": -20000, "top": -20000, "width": w, "height": h}))?;
        let cdp = root.attach(r["targetId"].as_str().context("no page")?)?;
        cdp.call("Page.enable", json!({}))?;
        cdp.call("Page.addScriptToEvaluateOnNewDocument", json!({"source": INJECT}))?;
        // Name the blank page so its window can be told apart.
        let mark = format!("kustcast-{}", cdp.target());
        cdp.eval(&format!("document.title='{mark}'"))?;
        let end = Instant::now() + Duration::from_secs(10);
        let hwnd = loop {
            let found = win::top_windows().into_iter().find(|h| win::title(*h).starts_with(&mark) && job.contains(win::pid_of(*h)));
            if let Some(h) = found { break h; }
            if Instant::now() > end { bail!("The browser did not open a window"); }
            std::thread::sleep(Duration::from_millis(10));
        };
        guard.main.store(hwnd, std::sync::atomic::Ordering::Relaxed);
        // Full screen removes tabs and toolbar. Hidden meanwhile, so nothing flashes on a monitor.
        win::hide(hwnd);
        win::make_tool_window(hwnd);
        let id = cdp.call("Browser.getWindowForTarget", json!({}))?["windowId"].clone();
        cdp.call("Browser.setWindowBounds", json!({"windowId": id, "bounds": {"windowState": "fullscreen"}}))?;
        let (pw, ph) = ((w as f32 * scale).round() as i32, (h as f32 * scale).round() as i32);
        let v = win::virtual_screen();
        let pos = if headless { (win::offscreen_x(), 0) } else { ((v.left.max(0) + 40).min(v.right - 200), 40) };
        let _ = cdp.call("Emulation.setFocusEmulationEnabled", json!({"enabled": true}));
        let _ = cdp.call("Page.setInterceptFileChooserDialog", json!({"enabled": true}));
        let mut me = Web { cdp, hwnd, css: (w as f32, h as f32), offset: (0.0, 0.0), window: (pw as f32, ph as f32), scale, asked: None, seen: None, browser: true, last_css: None };
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            win::place(hwnd, pos.0, pos.1, Some((pw, ph)));
            win::show_quietly(hwnd);
            std::thread::sleep(Duration::from_millis(60));
            let v = me.cdp.eval("[innerWidth,innerHeight]")?;
            if v[0].as_f64() == Some(w as f64) && v[1].as_f64() == Some(h as f64) { break; }
            if Instant::now() > end { bail!("The browser window could not be sized to {w}×{h} (got {v})"); }
        }
        if headless { *guard.pin.lock().unwrap() = Some((pos.0, pos.1, pw, ph)); }
        me.goto(url)?;
        Ok((me, hwnd))
    }

    /// Attaches to the page shown in an Electron/Chromium app's window.
    pub fn attach_app(root: &Cdp, hwnd: isize, wait: Duration) -> Result<Self> {
        let end = Instant::now() + wait;
        loop {
            let list = root.call("Target.getTargets", json!({}))?;
            for t in list["targetInfos"].as_array().into_iter().flatten().filter(|t| t["type"] == "page" && !t["url"].as_str().unwrap_or("").starts_with("devtools:")) {
                let Ok(cdp) = root.attach(t["targetId"].as_str().unwrap_or("")) else { continue };
                // Apps often keep hidden helper pages; take the one that is laid out in this window.
                let _ = cdp.call("Page.enable", json!({}));
                let _ = cdp.call("Emulation.setFocusEmulationEnabled", json!({"enabled": true}));
                let mut me = Web { cdp, hwnd, css: (1.0, 1.0), offset: (0.0, 0.0), window: (1.0, 1.0), scale: 1.0, asked: None, seen: None, browser: false, last_css: None };
                if me.measure().is_ok() {
                    let off = (me.css.0 * me.scale - me.window.0).abs();
                    if off < 40.0 { return Ok(me); }
                }
            }
            if Instant::now() > end { bail!("Could not find the app's page"); }
            std::thread::sleep(Duration::from_millis(150));
        }
    }
    /// Re-reads window and page geometry (the app may have been resized).
    fn measure(&mut self) -> Result<()> {
        use windows::Win32::UI::WindowsAndMessaging::*;
        let v = self.cdp.eval("[innerWidth,innerHeight,devicePixelRatio,document.visibilityState]")?;
        let f = |i: usize| v[i].as_f64().unwrap_or(0.0) as f32;
        if f(0) < 50.0 || f(1) < 50.0 || v[3] == "hidden" { bail!("page not shown"); }
        self.css = (f(0), f(1));
        self.scale = f(2).max(0.25);
        let frame = win::frame_rect(self.hwnd);
        self.window = ((frame.right - frame.left) as f32, (frame.bottom - frame.top) as f32);
        let (pw, ph) = (self.css.0 * self.scale, self.css.1 * self.scale);
        // The page's own child window tells exactly where it is; otherwise it fills the bottom of the client area.
        let mut best: Option<(f32, f32, f32)> = None;
        for h in child_windows(self.hwnd) {
            if !win::class(h).starts_with("Chrome_RenderWidgetHostHWND") { continue; }
            let r = win::window_rect(h);
            let err = ((r.right - r.left) as f32 - pw).abs() + ((r.bottom - r.top) as f32 - ph).abs();
            if best.is_none_or(|b| err < b.2) { best = Some(((r.left - frame.left) as f32, (r.top - frame.top) as f32, err)); }
        }
        self.offset = match best {
            Some((x, y, e)) if e < 8.0 => (x, y),
            _ => {
                let mut c = windows::Win32::Foundation::RECT::default();
                let mut p = windows::Win32::Foundation::POINT::default();
                unsafe { let _ = GetClientRect(win::hwnd(self.hwnd), &mut c); let _ = windows::Win32::Graphics::Gdi::ClientToScreen(win::hwnd(self.hwnd), &mut p); }
                ((p.x - frame.left) as f32, (p.y - frame.top) as f32 + (c.bottom as f32 - ph).max(0.0))
            }
        };
        Ok(())
    }
    fn to_css(&self, x: f32, y: f32) -> (f32, f32) { ((x * self.window.0 - self.offset.0) / self.scale, (y * self.window.1 - self.offset.1) / self.scale) }
    /// Page fractions to picture fractions.
    fn rect(&self, v: &Value) -> Option<Rect> {
        let n = |i: usize| v.get(i).and_then(|v| v.as_f64()).map(|v| v as f32);
        let (kx, ky) = (self.css.0 * self.scale / self.window.0, self.css.1 * self.scale / self.window.1);
        Some(Rect { x: n(0)? * kx + self.offset.0 / self.window.0, y: n(1)? * ky + self.offset.1 / self.window.1, w: n(2)? * kx, h: n(3)? * ky })
    }
    fn js(mode: &str, arg: Value, x: f32, y: f32) -> String { format!("({})({},{arg},{x},{y})", PAGE.trim(), json!(mode)) }
    fn page(&self, mode: &str, arg: Value, x: f32, y: f32) -> Result<Value> { self.cdp.eval(&Self::js(mode, arg, x, y)) }
    fn candidates(&self, v: Value) -> Vec<Candidate> {
        let s = |v: &Value| v.as_str().unwrap_or("").to_string();
        v.as_array().into_iter().flatten().filter_map(|d| Some(Candidate {
            role: s(&d["role"]), name: s(&d["name"]), alt: d["alt"].as_array().into_iter().flatten().map(s).collect(), selector: s(&d["sel"]),
            rect: self.rect(&d["rect"])?, interactive: d["act"] == true, editable: d["edit"] == true, in_view: d["seen"] == true,
            covered_by: d["covered"].as_str().map(String::from), index: d["i"].as_u64()? as usize,
        })).collect()
    }
    fn key(&self, kind: &str, k: &crate::keys::Key, mods: u32, text: Option<&str>) -> Result<()> {
        let mut p = json!({"type": kind, "modifiers": mods, "key": k.dom_key, "code": k.code, "windowsVirtualKeyCode": k.vk, "nativeVirtualKeyCode": k.vk});
        if let Some(t) = text { p["text"] = json!(t); p["unmodifiedText"] = json!(t); }
        self.cdp.call("Input.dispatchKeyEvent", p).map(|_| ())
    }
}

fn button_name(b: MouseButton) -> (&'static str, u32) { match b { MouseButton::Left => ("left", 1), MouseButton::Right => ("right", 2), MouseButton::Middle => ("middle", 4) } }

fn child_windows(h: isize) -> Vec<isize> {
    use windows::core::BOOL;
    use windows::Win32::Foundation::{HWND, LPARAM};
    extern "system" fn cb(h: HWND, l: LPARAM) -> BOOL { unsafe { (*(l.0 as *mut Vec<isize>)).push(h.0 as isize); } true.into() }
    let mut v: Vec<isize> = vec![];
    unsafe { let _ = windows::Win32::UI::WindowsAndMessaging::EnumChildWindows(Some(win::hwnd(h)), Some(cb), LPARAM(&mut v as *mut _ as isize)); }
    v
}

impl Driver for Web {
    fn size(&self) -> (f32, f32) { (self.window.0 / self.scale, self.window.1 / self.scale) }
    fn mouse_move(&mut self, x: f32, y: f32, held: Option<MouseButton>) -> Result<()> {
        let (x, y) = self.to_css(x, y);
        let (name, mask) = held.map_or(("none", 0), button_name);
        // Not awaited: a busy page must not make the cursor stutter.
        self.cdp.send("Input.dispatchMouseEvent", json!({"type": "mouseMoved", "x": x, "y": y, "button": name, "buttons": mask, "pointerType": "mouse"})).map(|_| ())
    }
    fn mouse_button(&mut self, x: f32, y: f32, button: MouseButton, down: bool, clicks: u32) -> Result<()> {
        let (x, y) = self.to_css(x, y);
        let (name, mask) = button_name(button);
        let p = json!({"type": if down { "mousePressed" } else { "mouseReleased" }, "x": x, "y": y, "button": name, "buttons": if down { mask } else { 0 }, "clickCount": clicks, "pointerType": "mouse"});
        // A click that navigates can leave the call unanswered for a while; the input itself has gone through.
        match self.cdp.call_within("Input.dispatchMouseEvent", p, Duration::from_secs(4)) { Err(e) if !format!("{e}").contains("stopped responding") => Err(e), _ => Ok(()) }
    }
    fn wheel(&mut self, x: f32, y: f32, dx: f32, dy: f32) -> Result<()> {
        let (x, y) = self.to_css(x, y);
        self.cdp.send("Input.dispatchMouseEvent", json!({"type": "mouseWheel", "x": x, "y": y, "deltaX": dx * 100.0, "deltaY": dy * 100.0, "pointerType": "mouse"})).map(|_| ())
    }
    fn type_char(&mut self, c: char) -> Result<()> {
        let Some((k, shift)) = for_char(c) else { return self.cdp.call("Input.insertText", json!({"text": c.to_string()})).map(|_| ()) };
        let text = if c == '\n' { "\r".to_string() } else { c.to_string() };
        let m = if shift { 8 } else { 0 };
        self.key("keyDown", &k, m, (c != '\t').then_some(text.as_str()))?;
        self.key("keyUp", &k, m, None)
    }
    fn chord(&mut self, c: &Chord) -> Result<()> {
        let m = c.mods.cdp();
        let mod_keys: Vec<crate::keys::Key> = [(c.mods.ctrl, "Control", 0x11), (c.mods.alt, "Alt", 0x12), (c.mods.shift, "Shift", 0x10), (c.mods.win, "Meta", 0x5B)].into_iter()
            .filter(|k| k.0).map(|k| crate::keys::Key { label: k.1.into(), dom_key: k.1.into(), code: format!("{}Left", k.1), vk: k.2 }).collect();
        for k in &mod_keys { self.key("rawKeyDown", k, m, None)?; }
        for k in &c.keys {
            let text = match k.dom_key.as_str() { _ if c.mods.command() => None, "Enter" => Some("\r".to_string()), t if t.chars().count() == 1 => Some(if c.mods.shift { t.to_uppercase() } else { t.into() }), _ => None };
            let mut k = k.clone();
            if c.mods.shift && k.dom_key.chars().count() == 1 { k.dom_key = k.dom_key.to_uppercase(); }
            self.key(if text.is_some() { "keyDown" } else { "rawKeyDown" }, &k, m, text.as_deref())?;
        }
        for k in c.keys.iter().rev() { self.key("keyUp", k, m, None)?; }
        for k in mod_keys.iter().rev() { self.key("keyUp", k, 0, None)?; }
        Ok(())
    }
    fn goto(&mut self, url: &str) -> Result<()> {
        if !self.browser { bail!("`goto` only works for websites"); }
        let url = crate::script::normalise_url(url)?;
        let r = self.cdp.call_within("Page.navigate", json!({"url": url}), Duration::from_secs(30))?;
        if let Some(e) = r["errorText"].as_str().filter(|e| !e.is_empty() && *e != "net::ERR_ABORTED") {
            let why = match e { "net::ERR_CONNECTION_REFUSED" => "nothing is listening there. Is the server running?", "net::ERR_NAME_NOT_RESOLVED" => "no site has that name", "net::ERR_INTERNET_DISCONNECTED" => "there is no internet connection", "net::ERR_FILE_NOT_FOUND" => "the file does not exist", _ => e };
            bail!("Could not open {url}: {why}");
        }
        let end = Instant::now() + Duration::from_secs(30);
        // Slow pages are still usable once the document is there, so a timeout is not an error.
        while Instant::now() < end {
            if self.cdp.eval("document.readyState=='complete' && (!document.fonts || document.fonts.status=='loaded')").is_ok_and(|v| v == true) { break; }
            std::thread::sleep(Duration::from_millis(50));
        }
        std::thread::sleep(Duration::from_millis(150));
        Ok(())
    }
    fn all(&mut self) -> Result<Vec<Candidate>> {
        self.last_css = None;
        if !self.browser { let _ = self.measure(); }
        Ok(self.candidates(self.page("list", json!(""), 0.0, 0.0)?))
    }
    fn by_selector(&mut self, s: &str) -> Result<Vec<Candidate>> {
        self.last_css = Some(s.into());
        if !self.browser { let _ = self.measure(); }
        let v = self.page("css", json!(s), 0.0, 0.0).map_err(|e| if format!("{e}").contains("valid selector") { anyhow!("`{s}` is not a valid CSS selector") } else { e })?;
        Ok(self.candidates(v))
    }
    fn reveal(&mut self, c: &Candidate) -> Result<()> {
        match self.last_css.clone() {
            Some(s) => self.page("reveal_css", json!(s), c.index as f32, 0.0),
            None => self.page("reveal", json!(c.index), 0.0, 0.0),
        }.map(|_| ())
    }
    fn hover(&mut self, x: f32, y: f32) -> Option<Hover> {
        if let Some(v) = self.asked.as_ref().and_then(|p| p.ready()) {
            self.asked = None;
            let v = &v["result"]["value"];
            if let Some(c) = v[0].as_str() { self.seen = Some(Hover { shape: shape_from_css(c), rect: self.rect(&v[1]) }); }
        }
        if self.asked.is_none() {
            let (x, y) = self.to_css(x, y);
            self.asked = self.cdp.send("Runtime.evaluate", json!({"expression": Self::js("shape", json!(""), x, y), "returnByValue": true})).ok();
        }
        self.seen
    }
    fn focused(&mut self) -> Option<Rect> { self.page("focus", json!(""), 0.0, 0.0).ok().and_then(|v| self.rect(&v)) }
    fn interactive(&mut self) -> Result<Vec<Candidate>> {
        self.last_css = None;
        if !self.browser { let _ = self.measure(); }
        Ok(self.candidates(self.page("list", json!("interactive"), 0.0, 0.0)?))
    }
}
