//! Ordinary Windows programs. Elements come from UI Automation; input is posted to the app's own windows
//! or done through automation patterns, never through the system-wide mouse and keyboard.
use crate::driver::{Driver, Hover};
use crate::keys::{for_char, Chord, Key, Mods};
use crate::matcher::Candidate;
use crate::win::{self, hwnd};
use anyhow::{bail, Context, Result};
use kc_core::{CursorShape, MouseButton, Rect};
use std::time::{Duration, Instant};
use windows::core::{Interface, BSTR};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{ClientToScreen, ScreenToClient};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::Controls::LVM_ENSUREVISIBLE;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub struct Native {
    main: isize,
    uia: IUIAutomation,
    cache: IUIAutomationCacheRequest,
    /// Elements of the last full look, in the order of `Candidate::index`.
    els: Vec<(IUIAutomationElement, Candidate, bool)>,
    looked: Instant,
    /// Where a press began: the window that gets the matching release.
    pressed: Option<isize>,
    /// For frameworks without per-control windows: the field being typed into and its text so far.
    field: Option<(IUIAutomationElement, String)>,
    typing: Option<isize>,
    /// Entries of an open menu, drop-down or dialog. Those are separate windows that the recording cannot show
    /// and that Windows would put on the user's screen, so menus and lists are not really opened: choosing an
    /// entry sends the command it stands for.
    extras: Vec<(Entry, Candidate)>,
    open: Option<Open>,
    aimed: Option<usize>,
    last: (f32, f32),
    opened: win::Popups,
    /// Window size the picture was set up for.
    base: (f32, f32),
    /// Its controls react to posted mouse messages. For WPF and the like such messages only confuse focus.
    classic: bool,
}
#[derive(Clone)]
enum Entry { Menu(u32), Combo(isize, usize), Element(IUIAutomationElement) }
#[derive(Clone, Copy)]
enum Open { Menu(HMENU, Rect), Combo(isize, Rect) }
/// Candidate indexes from here on are `extras`.
const EXTRA: usize = 1 << 20;
// Created and used on one MTA worker thread.
unsafe impl Send for Native {}

const ROLES: [(UIA_CONTROLTYPE_ID, &str, bool); 27] = [
    (UIA_ButtonControlTypeId, "button", true), (UIA_CheckBoxControlTypeId, "checkbox", true), (UIA_RadioButtonControlTypeId, "radio", true),
    (UIA_ComboBoxControlTypeId, "combobox", true), (UIA_EditControlTypeId, "textbox", true), (UIA_DocumentControlTypeId, "document", true),
    (UIA_HyperlinkControlTypeId, "link", true), (UIA_ListItemControlTypeId, "listitem", true), (UIA_MenuItemControlTypeId, "menuitem", true),
    (UIA_TabItemControlTypeId, "tab", true), (UIA_TreeItemControlTypeId, "treeitem", true), (UIA_SliderControlTypeId, "slider", true),
    (UIA_SpinnerControlTypeId, "spinner", true), (UIA_SplitButtonControlTypeId, "button", true), (UIA_DataItemControlTypeId, "row", true),
    (UIA_HeaderItemControlTypeId, "header", true), (UIA_TextControlTypeId, "text", false), (UIA_ImageControlTypeId, "image", false),
    (UIA_ListControlTypeId, "list", false), (UIA_TreeControlTypeId, "tree", false), (UIA_GroupControlTypeId, "group", false), (UIA_PaneControlTypeId, "pane", false),
    (UIA_TableControlTypeId, "table", false), (UIA_StatusBarControlTypeId, "status", false), (UIA_ToolBarControlTypeId, "toolbar", false),
    (UIA_CustomControlTypeId, "custom", false), (UIA_ProgressBarControlTypeId, "progress", false)];

impl Native {
    pub fn new(main: isize, opened: win::Popups) -> Result<Self> {
        let classic = posts("", &win::class(main));
        if classic { win::look_active(main); }
        unsafe {
            let uia: IUIAutomation = CoCreateInstance(&CUIAutomation8, None, CLSCTX_ALL).or_else(|_| CoCreateInstance(&CUIAutomation, None, CLSCTX_ALL)).context("UI Automation is not available")?;
            // A hung app must not hang us.
            if let Ok(u) = uia.cast::<IUIAutomation2>() { let _ = u.SetConnectionTimeout(3000); let _ = u.SetTransactionTimeout(5000); }
            let cache = uia.CreateCacheRequest()?;
            for p in [UIA_NamePropertyId, UIA_ControlTypePropertyId, UIA_AutomationIdPropertyId, UIA_BoundingRectanglePropertyId, UIA_IsEnabledPropertyId, UIA_FrameworkIdPropertyId,
                UIA_HelpTextPropertyId, UIA_NativeWindowHandlePropertyId, UIA_ClassNamePropertyId, UIA_IsInvokePatternAvailablePropertyId] { cache.AddProperty(p)?; }
            Ok(Self { main, uia, cache, els: vec![], looked: Instant::now() - Duration::from_secs(60), pressed: None, field: None, typing: None, extras: vec![], open: None, aimed: None, last: (0.5, 0.5), opened, base: size_of_frame(win::frame_rect(main)), classic })
        }
    }
    fn frame(&self) -> RECT { win::frame_rect(self.main) }
    fn screen(&self, x: f32, y: f32) -> POINT {
        let f = self.frame();
        let (s, l, t) = win::letterbox(self.base, size_of_frame(f));
        POINT { x: f.left + ((x * self.base.0 - l) / s).round() as i32, y: f.top + ((y * self.base.1 - t) / s).round() as i32 }
    }
    fn norm(&self, r: RECT) -> Rect {
        let f = self.frame();
        let (s, l, t) = win::letterbox(self.base, size_of_frame(f));
        Rect { x: ((r.left - f.left) as f32 * s + l) / self.base.0, y: ((r.top - f.top) as f32 * s + t) / self.base.1, w: (r.right - r.left) as f32 * s / self.base.0, h: (r.bottom - r.top) as f32 * s / self.base.1 }
    }
    fn look(&mut self) -> Result<()> {
        if !win::exists(self.main) { bail!("The app copy has closed its window"); }
        unsafe {
            let root = self.uia.ElementFromHandle(hwnd(self.main))?;
            let found = root.FindAllBuildCache(TreeScope_Descendants, &self.uia.ControlViewCondition()?, &self.cache).context("The app did not answer")?;
            let mut out: Vec<(IUIAutomationElement, Candidate, bool)> = vec![];
            for i in 0..found.Length()?.min(4000) {
                let Ok(e) = found.GetElement(i) else { continue };
                let r = e.CachedBoundingRectangle().unwrap_or_default();
                let kind = e.CachedControlType().unwrap_or_default();
                // Rows scrolled out of sight have no size in some lists, but can be scrolled to.
                let unseen = r.right - r.left < 2 || r.bottom - r.top < 2;
                if unseen && ![UIA_ListItemControlTypeId, UIA_TreeItemControlTypeId, UIA_DataItemControlTypeId].contains(&kind) { continue; }
                let invokable = e.GetCachedPropertyValue(UIA_IsInvokePatternAvailablePropertyId).is_ok_and(|v| v.Anonymous.Anonymous.Anonymous.boolVal.as_bool());
                let (role, act) = ROLES.iter().find(|r| r.0 == kind).map_or(("element", false), |r| (r.1, r.2));
                let rect = if unseen { Rect { x: 0.5, y: 0.5, w: 0.0, h: 0.0 } } else { self.norm(r) };
                let (cx, cy) = (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
                let framework = e.CachedFrameworkId().map(|s| s.to_string()).unwrap_or_default();
                let class = e.CachedClassName().map(|s| s.to_string()).unwrap_or_default();
                let (id, help) = (e.CachedAutomationId().unwrap_or_default().to_string(), e.CachedHelpText().unwrap_or_default().to_string());
                let enabled = e.CachedIsEnabled().is_ok_and(|b| b.as_bool());
                let c = Candidate {
                    role: role.into(), name: e.CachedName().unwrap_or_default().to_string(), alt: if help.is_empty() { vec![] } else { vec![help] },
                    // WinForms hands out window handles as ids; those change every run.
                    selector: if id.parse::<u64>().is_ok_and(|n| n > 0xFFFF) { String::new() } else { id },
                    rect, interactive: act || invokable, editable: matches!(role, "textbox" | "document") || role == "combobox" && class.contains("Edit"),
                    in_view: !unseen && (0.0..1.0).contains(&cx) && (0.0..1.0).contains(&cy), covered_by: (!enabled).then(|| "itself (it is disabled)".into()), index: out.len(),
                };
                out.push((e, c, posts(&framework, &class)));
            }
            // Rows scrolled out of a list still report where they would be.
            let lists: Vec<Rect> = out.iter().filter(|e| matches!(e.1.role.as_str(), "list" | "tree" | "table")).map(|e| e.1.rect).collect();
            for (_, c, _) in &mut out {
                if !matches!(c.role.as_str(), "listitem" | "treeitem" | "row") { continue; }
                let (cx, cy) = (c.rect.x + c.rect.w / 2.0, c.rect.y + c.rect.h / 2.0);
                if let Some(l) = lists.iter().find(|l| cx >= l.x && cx <= l.x + l.w && c.rect.w <= l.w + 0.02) { if cy < l.y || cy > l.y + l.h { c.in_view = false; } }
            }
            self.els = out;
            self.looked = Instant::now();
        }
        self.look_at_open();
        Ok(())
    }
    /// Lists what an opened menu, drop-down or dialog offers.
    fn look_at_open(&mut self) {
        let mut extras: Vec<(Entry, Candidate)> = vec![];
        let mut add = |entry: Entry, role: &str, name: String, near: Rect, i: usize| {
            // Where the entry would be: below its menu or box.
            let rect = Rect { x: near.x, y: (near.y + near.h * (i + 1) as f32).min(0.95), w: near.w.max(0.08), h: near.h };
            let index = EXTRA + extras.len();
            extras.push((entry, Candidate { role: role.into(), name, rect, interactive: true, in_view: true, index, ..Default::default() }));
        };
        unsafe {
            match self.open {
                Some(Open::Menu(m, near)) => for i in 0..GetMenuItemCount(Some(m)).max(0) {
                    let (name, id) = (menu_text(m, i as u32), GetMenuItemID(m, i));
                    if !name.is_empty() && id != u32::MAX && GetMenuState(m, i as u32, MF_BYPOSITION) & (MF_GRAYED.0 | MF_DISABLED.0) == 0 { add(Entry::Menu(id), "menuitem", name, near, i as usize); }
                    // One level of submenu, listed flat.
                    let sub = GetSubMenu(m, i);
                    for j in 0..GetMenuItemCount(Some(sub)).max(0) { let (n, id) = (menu_text(sub, j as u32), GetMenuItemID(sub, j)); if !n.is_empty() && id != u32::MAX { add(Entry::Menu(id), "menuitem", n, near, (i + j) as usize); } }
                },
                Some(Open::Combo(h, near)) => {
                    let ask = |msg: u32, w: usize, l: isize| { let mut r = 0usize; SendMessageTimeoutW(hwnd(h), msg, WPARAM(w), LPARAM(l), SMTO_ABORTIFHUNG, 1000, Some(&mut r)); r as i32 };
                    for i in 0..ask(CB_GETCOUNT, 0, 0).clamp(0, 500) as usize {
                        let n = ask(CB_GETLBTEXTLEN, i, 0);
                        if !(0..4000).contains(&n) { continue; }
                        let mut b = vec![0u16; n as usize + 2];
                        ask(CB_GETLBTEXT, i, b.as_mut_ptr() as isize);
                        add(Entry::Combo(h, i), "option", String::from_utf16_lossy(&b[..n as usize]), near, i);
                    }
                }
                None => {
                    let pid = win::pid_of(self.main);
                    let near = Rect { x: self.last.0, y: self.last.1, w: 0.1, h: 0.04 };
                    for h in win::top_windows() {
                        if h == self.main || win::pid_of(h) != pid || !win::visible(h) || matches!(win::class(h).as_str(), "SysShadow" | "tooltips_class32") { continue; }
                        let Ok(all) = self.uia.ElementFromHandle(hwnd(h)).and_then(|e| e.FindAllBuildCache(TreeScope_Descendants, &self.uia.ControlViewCondition()?, &self.cache)) else { continue };
                        for i in 0..all.Length().unwrap_or(0).min(300) {
                            let Ok(e) = all.GetElement(i) else { continue };
                            let kind = e.CachedControlType().unwrap_or_default();
                            let Some((_, role, true)) = ROLES.iter().find(|r| r.0 == kind) else { continue };
                            add(Entry::Element(e.clone()), role, e.CachedName().unwrap_or_default().to_string(), near, i as usize % 8);
                        }
                    }
                }
            }
        }
        self.extras = extras;
    }
    /// Carries out the entry the script aimed at.
    fn choose(&mut self, entry: Entry) -> Result<()> {
        self.open = None;
        match entry {
            Entry::Menu(id) => self.post(hwnd(self.main), WM_COMMAND, id as usize, 0),
            Entry::Combo(h, i) => unsafe {
                SendMessageTimeoutW(hwnd(h), CB_SETCURSEL, WPARAM(i), LPARAM(0), SMTO_ABORTIFHUNG, 1000, None);
                // The box only tells its parent about choices made by hand, so tell it ourselves.
                let (parent, id) = (GetParent(hwnd(h))?, GetDlgCtrlID(hwnd(h)) as u16 as usize);
                for code in [CBN_SELENDOK, CBN_SELCHANGE] { self.post(parent, WM_COMMAND, (code as usize) << 16 | id, h)?; }
                Ok(())
            },
            Entry::Element(e) => { self.use_element(&e, false, 1); Ok(()) }
        }
    }
    /// Smallest known element under a point.
    fn under(&self, x: f32, y: f32) -> Option<&(IUIAutomationElement, Candidate, bool)> {
        self.els.iter().filter(|(_, c, _)| { let r = c.rect; c.in_view && x >= r.x && y >= r.y && x <= r.x + r.w && y <= r.y + r.h })
            .min_by(|a, b| (a.1.rect.w * a.1.rect.h - if a.1.interactive { 0.0001 } else { 0.0 }).total_cmp(&(b.1.rect.w * b.1.rect.h - if b.1.interactive { 0.0001 } else { 0.0 })))
    }
    /// Deepest child window under a screen point.
    fn window_at(&self, p: POINT) -> HWND {
        unsafe {
            let mut h = hwnd(self.main);
            for _ in 0..32 {
                let mut q = p;
                let _ = ScreenToClient(h, &mut q);
                let c = RealChildWindowFromPoint(h, q);
                if c.is_invalid() || c == h || !IsWindowVisible(c).as_bool() { break; }
                h = c;
            }
            h
        }
    }
    fn post(&self, h: HWND, msg: u32, w: usize, l: isize) -> Result<()> { unsafe { PostMessageW(Some(h), msg, WPARAM(w), LPARAM(l)).context("The app copy has closed") } }
    /// Waits until the app has handled what was posted so far.
    fn settle(&self, h: HWND) { unsafe { SendMessageTimeoutW(h, WM_NULL, WPARAM(0), LPARAM(0), SMTO_ABORTIFHUNG, 1000, None); } }
    fn open_menu(&mut self, x: f32, y: f32) {
        let Some(c) = self.under(x, y).map(|e| e.1.clone()) else { return };
        unsafe {
            let bar = GetMenu(hwnd(self.main));
            for i in 0..GetMenuItemCount(Some(bar)).max(0) {
                if crate::matcher::normalise(&menu_text(bar, i as u32)) != crate::matcher::normalise(&c.name) { continue; }
                let sub = GetSubMenu(bar, i);
                if !sub.is_invalid() {
                    // Lets the app tick and grey its entries first.
                    SendMessageTimeoutW(hwnd(self.main), WM_INITMENUPOPUP, WPARAM(sub.0 as usize), LPARAM(i as isize), SMTO_ABORTIFHUNG, 1000, None);
                    self.open = Some(Open::Menu(sub, c.rect));
                    self.opened.lock().unwrap().push(format!("the {} menu", c.name));
                } else if GetMenuItemID(bar, i) != u32::MAX { let _ = self.post(hwnd(self.main), WM_COMMAND, GetMenuItemID(bar, i) as usize, 0); }
            }
        }
        self.looked -= Duration::from_secs(5);
    }
    fn focus_window(&self) -> HWND {
        unsafe {
            let mut g = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() };
            let t = GetWindowThreadProcessId(hwnd(self.main), None);
            if GetGUIThreadInfo(t, &mut g).is_ok() && !g.hwndFocus.is_invalid() { return g.hwndFocus; }
            self.typing.map_or(hwnd(self.main), hwnd)
        }
    }
    fn key_message(&self, h: HWND, k: &Key, down: bool, alt: bool) -> Result<()> {
        let scan = unsafe { MapVirtualKeyW(k.vk as u32, MAPVK_VK_TO_VSC) } as isize;
        let extended = matches!(k.vk, 0x21..=0x28 | 0x2D | 0x2E | 0x5B | 0x5D) as isize;
        let l = 1 | scan << 16 | extended << 24 | (alt as isize) << 29 | if down { 0 } else { 0b11 << 30 };
        self.post(h, match (down, alt) { (true, false) => WM_KEYDOWN, (false, false) => WM_KEYUP, (true, true) => WM_SYSKEYDOWN, (false, true) => WM_SYSKEYUP }, k.vk as usize, l)
    }
    /// Shortcuts read the key state of the app's own input queue, so the modifiers are set there. The user's
    /// keyboard is a different queue and is not touched.
    fn with_mods(&self, h: HWND, m: Mods, f: impl FnOnce() -> Result<()>) -> Result<()> {
        if m == Mods::default() { return f(); }
        unsafe {
            let (me, other) = (GetCurrentThreadId(), GetWindowThreadProcessId(h, None));
            // While the copy is in front its queue is the user's keyboard. The guard moves it back in a moment.
            let end = Instant::now() + Duration::from_secs(2);
            let in_front = || GetWindowThreadProcessId(GetForegroundWindow(), None) == other;
            while in_front() && Instant::now() < end { std::thread::sleep(Duration::from_millis(5)); }
            if in_front() || !AttachThreadInput(me, other, true).as_bool() { bail!("Could not press a shortcut in the app copy"); }
            let mut old = [0u8; 256];
            let _ = GetKeyboardState(&mut old);
            let mut st = old;
            for (on, vks) in [(m.ctrl, [0x11, 0xA2]), (m.alt, [0x12, 0xA4]), (m.shift, [0x10, 0xA0]), (m.win, [0x5B, 0x5B])] { for v in vks { st[v] = if on { 0x80 } else { 0 }; } }
            let _ = SetKeyboardState(&st);
            let r = f();
            // Sent messages overtake posted ones, so one round trip does not prove the keys were read. Hold the
            // modifiers as a person would, then wait for whatever the shortcut started.
            for _ in 0..2 { self.settle(h); std::thread::sleep(Duration::from_millis(45)); }
            self.settle(h);
            for v in [0x11, 0xA2, 0x12, 0xA4, 0x10, 0xA0, 0x5B] { old[v] = 0; }
            let _ = SetKeyboardState(&old);
            let _ = AttachThreadInput(me, other, false);
            r
        }
    }
    /// Uses the element's own action. False if it has none.
    fn act(&mut self, x: f32, y: f32, clicks: u32) -> bool {
        let Some((e, c, _)) = self.under(x, y).cloned() else { return false };
        self.use_element(&e, c.editable, clicks)
    }
    fn use_element(&mut self, e: &IUIAutomationElement, editable: bool, clicks: u32) -> bool {
        unsafe {
            // Never IUIAutomationElement::SetFocus: it brings the app to the front of the user's desktop.
            if editable {
                let text = e.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId).and_then(|v| v.CurrentValue()).map(|v| v.to_string());
                self.field = text.ok().map(|t| (e.clone(), t));
                return true;
            }
            self.field = None;
            if let Ok(p) = e.GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId) { return p.Toggle().is_ok(); }
            if let Ok(p) = e.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId) {
                let ok = p.Select().is_ok();
                if clicks < 2 { return ok; }
            }
            if let Ok(p) = e.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId) { return p.Invoke().is_ok(); }
            if let Ok(p) = e.GetCurrentPatternAs::<IUIAutomationExpandCollapsePattern>(UIA_ExpandCollapsePatternId) {
                let open = p.CurrentExpandCollapseState().is_ok_and(|s| s == ExpandCollapseState_Expanded);
                return if open { p.Collapse() } else { p.Expand() }.is_ok();
            }
        }
        false
    }
}

fn size_of_frame(f: RECT) -> (f32, f32) { ((f.right - f.left).max(1) as f32, (f.bottom - f.top).max(1) as f32) }

fn menu_text(m: HMENU, i: u32) -> String {
    let mut b = [0u16; 200];
    let n = unsafe { GetMenuStringW(m, i, Some(&mut b), MF_BYPOSITION) };
    // "Save\\tCtrl+S"
    String::from_utf16_lossy(&b[..n.max(0) as usize]).split('\t').next().unwrap_or("").replace('&', "")
}

/// Frameworks whose controls are real windows that react to posted mouse messages.
fn posts(framework: &str, class: &str) -> bool { matches!(framework, "Win32" | "WinForm" | "") && !class.starts_with("HwndWrapper") }

fn lparam(p: POINT) -> isize { ((p.y as u16 as u32) << 16 | p.x as u16 as u32) as i32 as isize }

impl Driver for Native {
    fn size(&self) -> (f32, f32) { self.base }
    fn begin(&mut self) { self.base = size_of_frame(self.frame()); }
    fn mouse_move(&mut self, x: f32, y: f32, held: Option<MouseButton>) -> Result<()> {
        if !self.classic { return Ok(()); }
        let p = self.screen(x, y);
        let h = self.pressed.filter(|_| held.is_some()).map_or_else(|| self.window_at(p), hwnd);
        let mut q = p;
        unsafe { let _ = ScreenToClient(h, &mut q); }
        self.post(h, WM_MOUSEMOVE, match held { Some(MouseButton::Left) => 1, Some(MouseButton::Right) => 2, Some(MouseButton::Middle) => 16, None => 0 }, lparam(q))
    }
    fn mouse_button(&mut self, x: f32, y: f32, button: MouseButton, down: bool, clicks: u32) -> Result<()> {
        if let Some(i) = self.aimed.filter(|i| *i >= EXTRA && button == MouseButton::Left) {
            if down { return Ok(()); }
            self.aimed = None;
            self.looked -= Duration::from_secs(5);
            let e = self.extras.get(i - EXTRA).map(|e| e.0.clone()).context("The menu has closed")?;
            return self.choose(e);
        }
        if !down { self.aimed = None; self.open = None; self.last = (x, y); if self.classic { win::look_active(self.main); } }
        if self.looked.elapsed() > Duration::from_secs(2) && down { let _ = self.look(); }
        let p = self.screen(x, y);
        let by_message = self.under(x, y).is_none_or(|e| e.2);
        if !by_message && button == MouseButton::Left {
            // Act on release, as a real button does.
            if !down { self.act(x, y, clicks); self.looked -= Duration::from_secs(5); }
            return Ok(());
        }
        self.field = None;
        // The drop-down of a combo box is a separate window the recording cannot show, so just focus the box.
        let combo = self.under(x, y).is_some_and(|e| e.1.role == "combobox" && !e.1.editable);
        let h = self.pressed.filter(|_| !down).map_or_else(|| self.window_at(p), hwnd);
        // Title bar: posted clicks there would start a move loop that follows the user's real mouse.
        let inside = unsafe {
            let (mut c, mut o) = (RECT::default(), POINT::default());
            let top = hwnd(self.main);
            let _ = GetClientRect(top, &mut c);
            let _ = ClientToScreen(top, &mut o);
            p.x >= o.x && p.y >= o.y && p.x < o.x + c.right && p.y < o.y + c.bottom
        };
        if !inside {
            // A classic menu bar belongs to the frame. The caption buttons are left alone: maximising would
            // bring the window onto the user's screen.
            if !down { self.open_menu(x, y); }
            return Ok(());
        }
        if combo && button == MouseButton::Left {
            if !down {
                if let Some((e, c, _)) = self.under(x, y).cloned() {
                    unsafe {
                        if let Ok(h) = e.CachedNativeWindowHandle() { if !h.is_invalid() { self.open = Some(Open::Combo(h.0 as isize, c.rect)); self.opened.lock().unwrap().push("a drop-down list".into()); } }
                    }
                }
                self.looked -= Duration::from_secs(5);
            }
            return Ok(());
        }
        let mut q = p;
        unsafe { let _ = ScreenToClient(h, &mut q); }
        let (msg, mask) = match (button, down, clicks) {
            (MouseButton::Left, true, 2) => (WM_LBUTTONDBLCLK, 1), (MouseButton::Left, true, _) => (WM_LBUTTONDOWN, 1), (MouseButton::Left, false, _) => (WM_LBUTTONUP, 0),
            (MouseButton::Right, true, _) => (WM_RBUTTONDOWN, 2), (MouseButton::Right, false, _) => (WM_RBUTTONUP, 0),
            (MouseButton::Middle, true, _) => (WM_MBUTTONDOWN, 16), (MouseButton::Middle, false, _) => (WM_MBUTTONUP, 0),
        };
        self.pressed = down.then_some(h.0 as isize);
        if down { self.typing = Some(h.0 as isize); }
        self.post(h, msg, mask, lparam(q))?;
        if !down { self.looked -= Duration::from_secs(5); }
        Ok(())
    }
    fn wheel(&mut self, x: f32, y: f32, dx: f32, dy: f32) -> Result<()> {
        let p = self.screen(x, y);
        let by_message = self.under(x, y).is_none_or(|e| e.2);
        if !by_message {
            unsafe {
                // Nearest scrollable ancestor.
                let walker = self.uia.ControlViewWalker()?;
                let mut e = self.under(x, y).map(|e| e.0.clone());
                for _ in 0..20 {
                    let Some(el) = e else { break };
                    if let Ok(s) = el.GetCurrentPatternAs::<IUIAutomationScrollPattern>(UIA_ScrollPatternId) {
                        if s.CurrentVerticallyScrollable().is_ok_and(|b| b.as_bool()) {
                            let n = (dy.abs() * 3.0).round().max(1.0) as i32;
                            for _ in 0..n { let _ = s.Scroll(ScrollAmount_NoAmount, if dy > 0.0 { ScrollAmount_SmallIncrement } else { ScrollAmount_SmallDecrement }); }
                            self.looked -= Duration::from_secs(5);
                            return Ok(());
                        }
                    }
                    e = walker.GetParentElement(&el).ok();
                }
            }
        }
        let h = self.window_at(p);
        for (msg, d) in [(WM_MOUSEWHEEL, -dy), (WM_MOUSEHWHEEL, dx)] {
            let d = (d * 120.0).round() as i16;
            if d != 0 { self.post(h, msg, (d as u16 as usize) << 16, lparam(p))?; }
        }
        self.looked -= Duration::from_secs(5);
        Ok(())
    }
    fn type_char(&mut self, c: char) -> Result<()> {
        if let Some((e, text)) = &mut self.field {
            if c != '\n' && c != '\t' {
                text.push(c);
                unsafe {
                    let v: IUIAutomationValuePattern = e.GetCurrentPatternAs(UIA_ValuePatternId)?;
                    return v.SetValue(&BSTR::from(text.as_str())).context("The field does not accept text");
                }
            }
        }
        let h = self.focus_window();
        if matches!(c, '\n' | '\t') { let (k, _) = for_char(c).unwrap(); self.key_message(h, &k, true, false)?; return self.key_message(h, &k, false, false); }
        let mut buf = [0u16; 2];
        for u in c.encode_utf16(&mut buf) { self.post(h, WM_CHAR, *u as usize, 1)?; }
        Ok(())
    }
    fn chord(&mut self, c: &Chord) -> Result<()> {
        let h = self.focus_window();
        self.with_mods(h, c.mods, || {
            let alt = c.mods.alt && !c.mods.ctrl;
            for k in &c.keys { self.key_message(h, k, true, alt)?; }
            for k in c.keys.iter().rev() { self.key_message(h, k, false, alt)?; }
            Ok(())
        })?;
        // Keep the running text right for fields that are set as a whole.
        if let Some((e, text)) = &mut self.field { if let Ok(v) = unsafe { e.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId).and_then(|v| v.CurrentValue()) } { *text = v.to_string(); } }
        self.looked -= Duration::from_secs(5);
        Ok(())
    }
    fn all(&mut self) -> Result<Vec<Candidate>> { self.look()?; Ok(self.extras.iter().map(|e| &e.1).chain(self.els.iter().map(|e| &e.1)).cloned().collect()) }
    fn aim(&mut self, c: &Candidate) { self.aimed = Some(c.index); }
    fn by_selector(&mut self, s: &str) -> Result<Vec<Candidate>> {
        let id = s.trim_start_matches('#');
        Ok(self.all()?.into_iter().filter(|c| c.selector == id).collect())
    }
    fn reveal(&mut self, c: &Candidate) -> Result<()> {
        let Some((e, ..)) = self.els.get(c.index) else { return Ok(()) };
        // Classic lists scroll by message. Automation would first bring the app to the front.
        let before = &self.els[..c.index];
        if let Some(l) = before.iter().rposition(|x| x.1.role == "list") {
            let row = before[l..].iter().filter(|x| x.1.role == c.role).count();
            let h = unsafe { before[l].0.CachedNativeWindowHandle() }.unwrap_or_default();
            let class = win::class(h.0 as isize).to_lowercase();
            let (msg, w) = if class.contains("syslistview32") { (LVM_ENSUREVISIBLE, row) } else if class.contains("listbox") { (LB_SETTOPINDEX, row.saturating_sub(3)) } else { (0, 0) };
            if msg != 0 { return self.post(h, msg, w, 0); }
        }
        unsafe { if let Ok(p) = e.GetCurrentPatternAs::<IUIAutomationScrollItemPattern>(UIA_ScrollItemPatternId) { let _ = p.ScrollIntoView(); } }
        Ok(())
    }
    fn hover(&mut self, x: f32, y: f32) -> Option<Hover> {
        let c = &self.under(x, y)?.1;
        let shape = match c.role.as_str() { "textbox" | "document" => CursorShape::IBeam, "link" => CursorShape::Hand, _ => CursorShape::Arrow };
        Some(Hover { shape, rect: c.interactive.then_some(c.rect) })
    }
    fn focused(&mut self) -> Option<Rect> {
        if let Some((e, _)) = &self.field { return unsafe { e.CurrentBoundingRectangle() }.ok().map(|r| self.norm(r)); }
        let h = self.focus_window();
        (h.0 as isize != self.main).then(|| self.norm(win::window_rect(h.0 as isize)))
    }
    fn interactive(&mut self) -> Result<Vec<Candidate>> { Ok(self.all()?.into_iter().filter(|c| c.interactive).collect()) }
}
