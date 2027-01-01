//! App state shared by every window, the job queue, and the main window's shell.
use crate::{editor::Editor, export::ExportUi, icons::{self, Icon}, library::Library, platform, recorder::RecorderUi, settings::{Settings, ThemePref}, studio::StudioUi, theme::{self, bold, font, t}, widgets::*};
use anyhow::Result;
use eframe::egui::{self, pos2, vec2, Align2, Color32, Id, Rect, Sense, Stroke, Ui, ViewportCommand, ViewportId};
use kc_core::{FrameState, Project};
use kc_render::{Compositor, VideoFrame};
use std::{path::{Path, PathBuf}, sync::{atomic::{AtomicBool, Ordering}, mpsc}, time::Duration};

pub type Msg = Box<dyn FnOnce(&mut App) + Send>;
/// Runs work off the UI thread; results come back as closures run on it.
#[derive(Clone)]
pub struct Jobs { tx: mpsc::Sender<Msg>, pub ctx: egui::Context }
pub fn bar_id() -> ViewportId { ViewportId::from_hash_of("kc-bar") }
pub fn area_id() -> ViewportId { ViewportId::from_hash_of("kc-area") }
/// Whether the recorder bar and the area picker exist right now.
static OPEN: [AtomicBool; 2] = [AtomicBool::new(false), AtomicBool::new(false)];
/// Repaint one of our windows, if it exists. Asking egui to repaint a window that does not exist makes it
/// open a blank one in front of everything for a moment.
pub fn wake(ctx: &egui::Context, id: ViewportId) {
    let there = if id == bar_id() { OPEN[0].load(Ordering::Acquire) } else if id == area_id() { OPEN[1].load(Ordering::Acquire) } else { true };
    if there { ctx.request_repaint_of(id); }
}
impl Jobs {
    pub fn post(&self, f: impl FnOnce(&mut App) + Send + 'static) {
        let _ = self.tx.send(Box::new(f));
        for v in [ViewportId::ROOT, bar_id(), area_id()] { wake(&self.ctx, v); }
    }
    pub fn run<R: Send + 'static>(&self, name: &str, work: impl FnOnce(&Jobs) -> R + Send + 'static, done: impl FnOnce(&mut App, R) + Send + 'static) {
        let j = self.clone();
        let n = name.to_owned();
        let r = std::thread::Builder::new().name(n.clone()).spawn(move || {
            match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&j))) {
                Ok(r) => j.post(move |a| done(a, r)),
                Err(_) => j.post(move |a| a.toasts.add(Tone::Bad, format!("Something went wrong in “{n}”. Your project is safe."))),
            }
        });
        if let Err(e) = r { self.post(move |a| a.toasts.add(Tone::Bad, format!("Could not start a worker: {e}"))); }
    }
    /// Like `run`, for fallible work: errors become a toast prefixed with `what`.
    pub fn try_run<R: Send + 'static>(&self, what: &str, work: impl FnOnce(&Jobs) -> Result<R> + Send + 'static, done: impl FnOnce(&mut App, R) + Send + 'static) {
        let w = what.to_owned();
        self.run(what, work, move |a, r| match r { Ok(v) => done(a, v), Err(e) => a.toasts.add(Tone::Bad, format!("{w}: {e:#}")) });
    }
}

/// The compositor on egui's own device; its texture is shown directly.
pub struct Gpu { pub device: eframe::wgpu::Device, pub queue: eframe::wgpu::Queue, pub renderer: std::sync::Arc<egui::mutex::RwLock<eframe::egui_wgpu::Renderer>>, comp: Option<Result<Compositor, String>>, tex: Option<(egui::TextureId, (u32, u32))> }
impl Gpu {
    pub fn new(device: eframe::wgpu::Device, queue: eframe::wgpu::Queue, renderer: std::sync::Arc<egui::mutex::RwLock<eframe::egui_wgpu::Renderer>>) -> Self { Self { device, queue, renderer, comp: None, tex: None } }
    pub fn compose(&mut self, p: &Project, dir: &Path, f: &FrameState, screen: Option<&VideoFrame>, webcam: Option<&VideoFrame>, size: (u32, u32)) -> Result<egui::TextureId, String> {
        let c = self.comp.get_or_insert_with(|| Compositor::new(&self.device, &self.queue).map_err(|e| format!("{e:#}"))).as_mut().map_err(|e| e.clone())?;
        let view = c.render(&self.device, &self.queue, p, dir, f, screen, webcam, size).map_err(|e| format!("{e:#}"))?;
        let filter = eframe::wgpu::FilterMode::Linear;
        let mut r = self.renderer.write();
        match self.tex {
            Some((id, s)) if s == size => Ok(id),
            Some((id, _)) => { r.update_egui_texture_from_wgpu_texture(&self.device, view, filter, id); self.tex = Some((id, size)); Ok(id) }
            None => { let id = r.register_native_texture(&self.device, view, filter); self.tex = Some((id, size)); Ok(id) }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Screen { Library, Studio, Editor }
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Sheet { Settings, Shortcuts, Ffmpeg }

pub struct App {
    pub ctx: egui::Context,
    pub jobs: Jobs,
    rx: mpsc::Receiver<Msg>,
    pub gpu: Option<Gpu>,
    pub screen: Screen,
    pub sheet: Option<Sheet>,
    pub settings: Settings,
    pub toasts: Toasts,
    pub library: Library,
    pub rec: RecorderUi,
    pub studio: StudioUi,
    pub editor: Option<Editor>,
    pub export: ExportUi,
    pub style_clip: Option<crate::looks::Look>,
    pub has_ffmpeg: bool,
    /// Offscreen demo rendering: no workers, no OS calls.
    pub offline: bool,
    pub quitting: bool,
    rebind: Option<usize>,
    /// Global shortcuts another program already owns.
    pub taken: [bool; 3],
    dressed: bool,
}

impl App {
    pub fn new(ctx: egui::Context, gpu: Option<Gpu>, settings: Settings, offline: bool) -> Self {
        let (tx, rx) = mpsc::channel();
        let jobs = Jobs { tx, ctx: ctx.clone() };
        theme::install_fonts(&ctx);
        theme::apply(&ctx, settings.light());
        let mut a = Self {
            ctx, jobs, rx, gpu, screen: Screen::Library, sheet: None, toasts: Default::default(), library: Default::default(), rec: RecorderUi::new(&settings), studio: Default::default(), editor: None, export: ExportUi::new(&settings),
            style_clip: None, has_ffmpeg: true, settings, offline, quitting: false, rebind: None, taken: [false; 3], dressed: offline,
        };
        if !offline {
            a.library.refresh(&a.jobs, &a.settings.save_dir);
            crate::library::find_interrupted(&a.jobs, &a.settings.save_dir);
            a.check_ffmpeg(false);
        }
        a
    }
    pub fn check_ffmpeg(&mut self, tell: bool) {
        self.jobs.run("ffmpeg check", |_| kc_render::ffmpeg_path().is_some(), move |a, ok| {
            a.has_ffmpeg = ok;
            if ok && tell { a.toasts.add(Tone::Good, "ffmpeg found"); if a.sheet == Some(Sheet::Ffmpeg) { a.sheet = None; } }
            if !ok && tell { a.toasts.add(Tone::Bad, "ffmpeg is still not found"); }
        });
    }
    /// Run finished jobs.
    pub fn pump(&mut self) { while let Ok(m) = self.rx.try_recv() { m(self); } }
    pub fn save_settings(&self) { if !self.offline { let s = self.settings.clone(); std::thread::spawn(move || s.save()); } }

    pub fn show_main(&mut self, visible: bool) {
        self.ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Visible(visible));
        if visible {
            self.ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Minimized(false));
            self.ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Focus);
        }
        self.ctx.request_repaint_of(ViewportId::ROOT);
    }
    pub fn open_project(&mut self, dir: PathBuf) {
        self.close_editor();
        self.library.opening = Some(dir.clone());
        let d = dir.clone();
        self.jobs.run("open project", move |_| Project::load(&d), move |a, r| {
            a.library.opening = None;
            match r {
                Ok((p, ev)) => { a.editor = Some(Editor::new(dir, p, ev, &a.jobs)); a.export.reset_for(a.editor.as_ref().unwrap(), &a.settings); a.screen = Screen::Editor; }
                Err(e) => a.toasts.add(Tone::Bad, format!("Could not open the project: {e:#}")),
            }
        });
    }
    pub fn close_editor(&mut self) { if let Some(mut e) = self.editor.take() { e.save_now(); if let Err(m) = e.save_result() { self.toasts.add(Tone::Bad, m); } } }
    pub fn handle(&mut self, e: platform::Event) {
        use platform::Event::*;
        match e {
            ToggleRecord | TrayRecord => crate::recorder::toggle(self),
            Pause => crate::recorder::toggle_pause(self),
            Marker => crate::recorder::mark(self),
            TrayOpen => if !self.rec.busy() { self.rec.open = false; self.show_main(true); },
            TrayQuit => { self.quitting = true; self.ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Close); self.ctx.request_repaint_of(ViewportId::ROOT); }
            Hotkeys(taken) => {
                self.taken = taken;
                let v: Vec<&str> = (0..3).filter(|i| taken[*i]).map(|i| self.settings.hotkeys[i].as_str()).collect();
                if !v.is_empty() { let s = format!("{} {} used by another program. Pick a different shortcut in Settings.", v.join(" and "), if v.len() == 1 { "is" } else { "are" }); self.toasts.add(Tone::Bad, s); }
            }
        }
    }

    /// The main window.
    pub fn main_ui(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        if !self.dressed { if let Some(h) = platform::own_window("Kustcast") { platform::dress_window(h, !t().dark); self.dressed = true; } }
        let full = ui.max_rect();
        ui.painter().rect_filled(full, 0, t().panel);
        let bar = full.with_max_y(full.min.y + 40.0);
        let body = full.with_min_y(bar.max.y);
        let mut bui = ui.new_child(egui::UiBuilder::new().id_salt("body").max_rect(body));
        bui.set_clip_rect(body);
        if self.sheet.is_some() { /* sheets are modal; the page still draws under them */ }
        match self.screen {
            Screen::Editor if self.editor.is_some() => crate::editor::ui(self, &mut bui),
            Screen::Studio => crate::studio::ui(self, &mut bui),
            _ => { self.screen = Screen::Library; crate::library::ui(self, &mut bui) }
        }
        self.title_bar(ui, bar);
        self.sheets(&ctx);
        self.shortcuts(&ctx);
        self.toasts.show(&ctx);
        resize_edges(ui, full);
    }

    fn title_bar(&mut self, ui: &mut Ui, bar: Rect) {
        let t = t();
        let ctx = ui.ctx().clone();
        ui.painter().rect_filled(bar, 0, t.panel);
        ui.painter().hline(bar.x_range(), bar.max.y - 0.5, Stroke::new(1.0, t.line));
        let drag = ui.interact(bar, Id::unique("titlebar"), Sense::click_and_drag());
        let maxed = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        if drag.double_clicked() { ctx.send_viewport_cmd(ViewportCommand::Maximized(!maxed)); }
        else if drag.drag_started_by(egui::PointerButton::Primary) { ctx.send_viewport_cmd(ViewportCommand::StartDrag); }
        // Window buttons
        for (i, (ic, name)) in [(Icon::Close, "Close"), (if maxed { Icon::Restore } else { Icon::Maximize }, if maxed { "Restore" } else { "Maximise" }), (Icon::Minimize, "Minimise")].into_iter().enumerate() {
            let r = Rect::from_min_size(pos2(bar.max.x - 46.0 * (i + 1) as f32, bar.min.y), vec2(46.0, bar.height() - 1.0));
            let b = ui.interact(r, Id::unique(("wb", i)), Sense::click());
            let a = anim(ui, &b, false);
            ui.painter().rect_filled(r, 0, theme::alpha(if i == 0 { t.rec } else { t.control_hover }, a.hover));
            icons::at(ui.painter(), r.center(), 15.0, ic, if i == 0 { theme::mix(t.text2, Color32::WHITE, a.hover) } else { theme::mix(t.text2, t.text, a.hover) });
            b.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
            if b.clicked() { ctx.send_viewport_cmd(match i { 0 => ViewportCommand::Close, 1 => ViewportCommand::Maximized(!maxed), _ => ViewportCommand::Minimized(true) }); }
        }
        let inner = Rect::from_min_max(bar.min + vec2(12.0, 0.0), bar.max - vec2(46.0 * 3.0 + 8.0, 1.0));
        let mut l = ui.new_child(egui::UiBuilder::new().id_salt("tb-l").max_rect(inner).layout(egui::Layout::left_to_right(egui::Align::Center)));
        l.spacing_mut().item_spacing.x = 2.0;
        let (lr, _) = l.allocate_exact_size(vec2(24.0, 24.0), Sense::hover());
        icons::logo(l.painter(), lr.shrink(2.0), t.accent, t.text);
        l.add_space(8.0);
        for (s, name) in [(Screen::Library, "Library"), (Screen::Studio, "App studio")] {
            if nav(&mut l, name, self.screen == s).clicked() { self.screen = s; }
        }
        if let Some(e) = &self.editor {
            let (name, dir) = (e.p.name.clone(), e.dir.clone());
            let r = nav(&mut l, &name, self.screen == Screen::Editor);
            if r.clicked() { self.screen = Screen::Editor; }
            let _ = dir;
            if self.screen == Screen::Editor {
                let s = self.editor.as_ref().unwrap().save_state();
                l.add_space(6.0);
                l.label(egui::RichText::new(s).font(font(11.5)).color(t.text3));
            }
        }
        let mut r = ui.new_child(egui::UiBuilder::new().id_salt("tb-r").max_rect(inner).layout(egui::Layout::right_to_left(egui::Align::Center)));
        r.spacing_mut().item_spacing.x = 4.0;
        if icon_btn(&mut r, Icon::Settings, "Settings", "").clicked() { self.sheet = Some(Sheet::Settings); }
        if icon_btn(&mut r, Icon::Keys, "Keyboard shortcuts", "?").clicked() { self.sheet = Some(Sheet::Shortcuts); }
        r.add_space(4.0);
        if self.screen == Screen::Editor {
            let open = self.export.open;
            if btn("Export").icon(Icon::Export).kind(if open { Kind::Secondary } else { Kind::Primary }).tip("Export video", "Ctrl+E").show(&mut r).clicked() { self.export.open = !open; }
        }
        self.export.chip(&mut r);
        if self.screen != Screen::Library { if btn("Record").icon(Icon::Record).tip("New recording", &self.settings.hotkeys[0]).show(&mut r).clicked() { crate::recorder::open_bar(self); } }
        if !self.has_ffmpeg { if btn("ffmpeg needed").icon(Icon::Warn).kind(Kind::Danger).show(&mut r).clicked() { self.sheet = Some(Sheet::Ffmpeg); } }
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        if ctx.text_edit_focused() { return; }
        if ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Text(s) if s == "?"))) { self.sheet = if self.sheet == Some(Sheet::Shortcuts) { None } else { Some(Sheet::Shortcuts) }; }
    }

    fn sheets(&mut self, ctx: &egui::Context) {
        let Some(s) = self.sheet else { return };
        let mut open = true;
        let m = egui::Modal::new(Id::unique("sheet")).backdrop_color(Color32::from_black_alpha(130)).frame(sheet_frame()).show(ctx, |ui| {
            let (title, w) = match s { Sheet::Settings => ("Settings", 460.0), Sheet::Shortcuts => ("Keyboard shortcuts", 620.0), Sheet::Ffmpeg => ("Kustcast needs ffmpeg", 480.0) };
            ui.set_width(w);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(title).font(bold(16.0)));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| if icon_btn(ui, Icon::Close, "Close", "Esc").clicked() { open = false; });
            });
            ui.add_space(8.0);
            match s { Sheet::Settings => self.settings_ui(ui), Sheet::Shortcuts => shortcuts_ui(ui, &self.settings.hotkeys), Sheet::Ffmpeg => self.ffmpeg_ui(ui) }
        });
        if (m.should_close() && self.rebind.is_none()) || !open { self.sheet = None; self.rebind = None; }
    }

    fn settings_ui(&mut self, ui: &mut Ui) {
        let mut ch = false;
        field(ui, "Theme", |ui| if segmented(ui, "theme", &mut self.settings.theme, &[(ThemePref::System, "Match Windows"), (ThemePref::Dark, "Dark"), (ThemePref::Light, "Light")]) { ch = true; });
        if ch { theme::apply(ui.ctx(), self.settings.light()); self.dressed = self.offline; }
        field(ui, "Save projects in", |ui| {
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width() - 84.0, theme::ROW), Sense::hover());
            ui.painter().rect_filled(r, theme::R, t().control);
            text_in(ui.painter(), r.shrink2(vec2(10.0, 0.0)), &self.settings.save_dir.display().to_string(), font(12.5), t().text);
            if btn("Change…").w(76.0).show(ui).clicked() {
                let cur = self.settings.save_dir.clone();
                self.jobs.run("choose folder", move |_| rfd::FileDialog::new().set_directory(cur).pick_folder(), |a, d| if let Some(d) = d { a.settings.save_dir = d; a.save_settings(); a.library.refresh(&a.jobs, &a.settings.save_dir); });
            }
        });
        field(ui, "New recordings", |ui| {
            let mut o = vec![(None, "Default (Shallows)".to_owned())];
            o.extend(crate::looks::built_in().into_iter().map(|l| l.name).chain(crate::looks::user().into_iter().map(|l| l.1.name)).map(|n| (Some(n.clone()), n)));
            ch |= dropdown(ui, "deflook", &mut self.settings.default_look, &o, ui.available_width());
        });
        section(ui, "Shortcuts that work everywhere", false);
        for (i, n) in ["Start or stop", "Pause", "Mark a zoom"].into_iter().enumerate() {
            field(ui, n, |ui| {
                let on = self.rebind == Some(i);
                if self.taken[i] && !on { ui.spacing_mut().item_spacing.x = 8.0; }
                if btn(if on { "Press keys…" } else { &self.settings.hotkeys[i] }).w(160.0).on(on).show(ui).clicked() { self.rebind = if on { None } else { Some(i) }; }
                if self.taken[i] && !on { let (r, _) = ui.allocate_exact_size(vec2(14.0, theme::ROW), Sense::hover()); crate::icons::at(ui.painter(), r.center(), 14.0, Icon::Warn, t().rec); ui.label(egui::RichText::new("Used by another program").font(font(12.0)).color(t().text2)); }
            });
        }
        if let Some(i) = self.rebind {
            let got = ui.input(|inp| inp.events.iter().find_map(|e| match e { egui::Event::Key { key, pressed: true, modifiers: m, .. } => Some((*key, *m)), _ => None }));
            if let Some((k, m)) = got {
                if k == egui::Key::Escape { self.rebind = None; } else {
                    let s = format!("{}{}{}{}", if m.ctrl { "Ctrl+" } else { "" }, if m.alt { "Alt+" } else { "" }, if m.shift { "Shift+" } else { "" }, k.name());
                    if platform::parse_hotkey(&s).is_some() {
                        self.settings.hotkeys[i] = s; self.rebind = None; ch = true;
                        platform::set_hotkeys(self.settings.parsed_hotkeys());
                    } else { self.toasts.add(Tone::Info, "Use Ctrl, Alt or Shift with a letter or digit, or a function key"); }
                }
            }
        }
        rule(ui);
        ui.horizontal(|ui| {
            hint(ui, &format!("Kustcast {} · free and open source · nothing is uploaded", env!("CARGO_PKG_VERSION")));
        });
        if ch { self.save_settings(); }
    }

    fn ffmpeg_ui(&mut self, ui: &mut Ui) {
        ui.add(egui::Label::new(egui::RichText::new("Kustcast uses ffmpeg, a free video tool, to read and write video. It was not found on this PC. Install it once in either of these ways, then check again.").color(t().text2)).wrap());
        ui.add_space(8.0);
        heading(ui, "With winget, in a terminal");
        const CMD: &str = "winget install Gyan.FFmpeg";
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width() - 90.0, 32.0), Sense::hover());
            ui.painter().rect_filled(r, theme::R, t().control);
            ui.painter().text(r.left_center() + vec2(12.0, 0.0), Align2::LEFT_CENTER, CMD, theme::mono(12.5), t().text);
            if btn("Copy").icon(Icon::Copy).h(32.0).w(82.0).show(ui).clicked() { ui.ctx().copy_text(CMD.into()); self.toasts.add(Tone::Good, "Command copied"); }
        });
        ui.add_space(6.0);
        heading(ui, "Or by hand");
        hint(ui, "Download a build, then put ffmpeg.exe and ffprobe.exe next to kustcast.exe or in %LOCALAPPDATA%\\Kustcast\\bin.");
        if btn("Open the download page").icon(Icon::Globe).show(ui).clicked() { platform::open("https://ffmpeg.org/download.html#build-windows"); }
        ui.add_space(10.0);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| if btn("Check again").primary().h(32.0).show(ui).clicked() { self.check_ffmpeg(true); });
    }
}

fn nav(ui: &mut Ui, name: &str, on: bool) -> egui::Response {
    let g = elide(ui.painter(), name, if on { bold(12.5) } else { font(12.5) }, t().text, 260.0);
    let (r, resp) = ui.allocate_exact_size(vec2(g.size().x + 20.0, 28.0), Sense::click());
    let a = anim(ui, &resp, on);
    ui.painter().rect_filled(r, theme::R, theme::alpha(t().control_hover, (a.hover * 0.7).max(a.on * 0.9)));
    ui.painter().galley_with_override_text_color(r.center() - g.size() / 2.0, g, theme::mix(t().text2, t().text, a.on.max(a.hover)));
    focus_ring(ui, &resp, r, theme::R);
    let n = name.to_owned();
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, &n));
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn shortcuts_ui(ui: &mut Ui, hot: &[String; 3]) {
    let cols: [(&str, Vec<(&str, &str)>); 2] = [
        ("Playback and timeline", vec![("Play or pause", "Space"), ("Back, stop, forward", "J K L"), ("One frame", "Left Right"), ("One second", "Shift+Left"), ("Start, end", "Home End"), ("Zoom the timeline", "Ctrl+Wheel"), ("Fit the timeline", "Shift+F"), ("Select more", "Ctrl+Click")]),
        ("Editing", vec![("Split at the playhead", "S"), ("Add a zoom", "Z"), ("Delete selection", "Del"), ("Undo", "Ctrl+Z"), ("Redo", "Ctrl+Y"), ("Select all in a track", "Ctrl+A"), ("Export", "Ctrl+E"), ("This sheet", "?")]),
    ];
    ui.columns(2, |c| for (ui, (h, rows)) in c.iter_mut().zip(cols) {
        ui.spacing_mut().item_spacing.y = 2.0;
        heading(ui, h);
        ui.add_space(4.0);
        for (n, k) in rows { key_row(ui, n, k); }
    });
    ui.add_space(12.0);
    heading(ui, "Anywhere in Windows");
    ui.add_space(4.0);
    ui.columns(3, |c| for (ui, (n, k)) in c.iter_mut().zip([("Start or stop", &hot[0]), ("Pause", &hot[1]), ("Mark a zoom", &hot[2])]) { label(ui, n); ui.horizontal(|ui| keycaps(ui, k)); });
}
fn key_row(ui: &mut Ui, name: &str, keys: &str) {
    ui.horizontal(|ui| {
        ui.set_height(27.0);
        let (r, _) = ui.allocate_exact_size(vec2(158.0, 27.0), Sense::hover());
        text_in(ui.painter(), r, name, font(12.5), t().text2);
        for (i, g) in keys.split(' ').enumerate() { if i > 0 { ui.add_space(6.0); } keycaps(ui, g); }
    });
}

/// Invisible resize handles round a borderless window.
pub fn resize_edges(ui: &mut Ui, full: Rect) {
    use egui::{viewport::ResizeDirection as D, CursorIcon as C};
    if ui.input(|i| i.viewport().maximized.unwrap_or(false)) { return; }
    let Some(p) = ui.input(|i| i.pointer.latest_pos()) else { return };
    if ui.ctx().dragged_id().is_some() { return; }
    let m = 5.0;
    let (l, r, t, b) = (p.x < full.min.x + m, p.x > full.max.x - m, p.y < full.min.y + m, p.y > full.max.y - m);
    let (d, c) = match (l, r, t, b) {
        (true, _, true, _) => (D::NorthWest, C::ResizeNwSe), (_, true, true, _) => (D::NorthEast, C::ResizeNeSw), (true, _, _, true) => (D::SouthWest, C::ResizeNeSw), (_, true, _, true) => (D::SouthEast, C::ResizeNwSe),
        (true, ..) => (D::West, C::ResizeHorizontal), (_, true, ..) => (D::East, C::ResizeHorizontal), (_, _, true, _) => (D::North, C::ResizeVertical), (_, _, _, true) => (D::South, C::ResizeVertical), _ => return,
    };
    ui.ctx().set_cursor_icon(c);
    if ui.input(|i| i.pointer.primary_pressed()) { ui.ctx().send_viewport_cmd(ViewportCommand::BeginResize(d)); }
}

/// Everything here runs on the UI thread; deferred windows only need the type to say so.
struct UiThread<T>(T);
unsafe impl<T> Send for UiThread<T> {}
unsafe impl<T> Sync for UiThread<T> {}
impl<T> UiThread<T> { fn get(&self) -> &T { &self.0 } }

/// Opens and closes the bar and the area picker. They are created hidden and shown once, at their final size.
/// Also runs while the main window is hidden, when egui would otherwise not draw anything.
fn windows(a: &mut App, ctx: &egui::Context) {
    let want = [a.rec.open || a.rec.busy(), a.rec.pick.is_some()];
    for (i, id, title) in [(0, bar_id(), crate::recorder::BAR_TITLE), (1, area_id(), crate::recorder::AREA_TITLE)] {
        if !want[i] { a.rec.shown[i] = false; }
        if want[i] != OPEN[i].load(Ordering::Acquire) {
            ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::RequestPaintWhileHidden);
            ctx.request_repaint_of(ViewportId::ROOT);
        } else if want[i] && !a.rec.shown[i] {
            if let Some(h) = platform::own_window(title) {
                if i == 1 { crate::recorder::place_area(a, h); }
                a.rec.shown[i] = true;
                ctx.send_viewport_cmd_to(id, ViewportCommand::Visible(true));
                ctx.send_viewport_cmd_to(id, ViewportCommand::Focus);
                ctx.request_repaint_of(id);
            }
            ctx.request_repaint_of(ViewportId::ROOT);
        }
    }
}

pub struct Shell { pub app: std::rc::Rc<std::cell::RefCell<App>> }
impl eframe::App for Shell {
    fn logic(&mut self, ctx: &egui::Context, _f: &mut eframe::Frame) { let mut a = self.app.borrow_mut(); a.pump(); windows(&mut a, ctx); }
    fn ui(&mut self, ui: &mut Ui, _f: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        {
            let mut a = self.app.borrow_mut();
            a.pump();
            if ctx.input(|i| i.viewport().close_requested()) && !a.quitting {
                if a.rec.busy() { ctx.send_viewport_cmd(ViewportCommand::CancelClose); a.toasts.add(Tone::Info, "Stop the recording first"); }
                else if a.export.running() { ctx.send_viewport_cmd(ViewportCommand::CancelClose); a.toasts.add(Tone::Info, "An export is still running. Cancel it first, or wait for it to finish."); }
            }
            a.main_ui(ui);
        }
        let (bar, area) = { let a = self.app.borrow(); (a.rec.bar_builder(), a.rec.area_builder()) };
        let there = [bar.is_some(), area.is_some()];
        if let Some(b) = bar { let app = UiThread(self.app.clone()); ctx.show_viewport_deferred(bar_id(), b, move |ui, _| { let mut a = app.get().borrow_mut(); a.pump(); crate::recorder::bar_ui(&mut a, ui); }); }
        if let Some(b) = area { let app = UiThread(self.app.clone()); ctx.show_viewport_deferred(area_id(), b, move |ui, _| { let mut a = app.get().borrow_mut(); a.pump(); crate::recorder::area_ui(&mut a, ui); }); }
        for (o, t) in OPEN.iter().zip(there) { o.store(t, Ordering::Release); }
    }
    fn clear_color(&self, _v: &egui::Visuals) -> [f32; 4] { t().panel.to_normalized_gamma_f32() }
    fn on_exit(&mut self) {
        let mut a = self.app.borrow_mut();
        a.close_editor();
        a.studio.shutdown();
        a.settings.save();
        platform::stop_shell();
    }
}
pub fn soon(ctx: &egui::Context, ms: u64) { ctx.request_repaint_after(Duration::from_millis(ms)); }

#[cfg(test)]
mod tests {
    use super::*;
    /// A finished job must not make egui open a blank window for a bar or picker that is closed.
    #[test]
    fn jobs_do_not_open_windows() {
        let ctx = egui::Context::default();
        ctx.run_ui(Default::default(), |_| {}).textures_delta.clear();
        let (tx, _rx) = mpsc::channel();
        Jobs { tx, ctx: ctx.clone() }.post(|_| {});
        wake(&ctx, bar_id());
        // The pass of another window: egui only drops unknown windows in the main window's own pass.
        let child = ViewportId::from_hash_of("other");
        let mut o = ctx.run_ui(egui::RawInput { viewport_id: child, viewports: std::iter::once((child, Default::default())).collect(), ..Default::default() }, |_| {});
        o.textures_delta.clear();
        assert!(!o.viewport_output.contains_key(&bar_id()) && !o.viewport_output.contains_key(&area_id()), "a closed window was opened");
    }
}
