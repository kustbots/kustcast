//! The floating recorder bar, the area picker and the recording pill. One always-on-top window changes shape between them.
use crate::{app::App, icons::{self, Icon}, looks::{self, Look}, platform, settings::Settings, theme::{self, alpha, bold, font, mix, t}, widgets::*};
use anyhow::Result;
use eframe::egui::{self, pos2, vec2, Align2, Color32, Id, Key, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2, ViewportBuilder, ViewportCommand};
use kc_capture::{Device, RecordOptions, Recorder, Source, SourceId, Stats};
use kc_core::Project;
use std::{collections::HashMap, path::PathBuf, time::Duration};

pub const BAR_TITLE: &str = "Kustcast Recorder";
pub const AREA_TITLE: &str = "Kustcast Area";
pub const BAR: Vec2 = vec2(916.0, 68.0);
pub const PILL: Vec2 = vec2(372.0, 48.0);

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode { Screen, Window, Area }
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Panel { Source, Mic, Webcam, Options }
pub enum Phase { Idle, Countdown { ends: f64 }, Starting, Live(Live), Stopping }
pub struct Live { pub rec: Option<Recorder>, pub dir: PathBuf, pub name: String, pub stats: Stats, pub paused: bool, pub ask_discard: bool, pub marked: f64, pub mic_heard: bool, pub warned: usize, pub warn: Option<String>, pub mic: bool, pub system: bool }
/// What to leave out after a device failed to open.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Skip { pub mic: bool, pub webcam: bool, pub system: bool }
/// Seconds of silence before the pill says the microphone is not heard.
const MIC_GRACE: f64 = 4.0;
pub struct AreaPick { pub monitor: Source, pub tex: egui::TextureHandle, pub rect: Option<Rect>, drag: Option<(Handle, Pos2, Rect)> }
#[derive(Clone, Copy, PartialEq)]
enum Handle { New, Move, Edge(i8, i8) }

pub struct RecorderUi {
    pub open: bool, pub mode: Mode, pub panel: Option<Panel>, pub phase: Phase,
    pub sources: Vec<Source>, pub thumbs: HashMap<isize, egui::TextureHandle>, thumbs_at: f64, pub thumbs_busy: bool, pub shown: [bool; 2],
    pub mics: Vec<Device>, pub cams: Vec<Device>,
    pub screen: Option<SourceId>, pub window: Option<SourceId>, pub area: Option<(SourceId, kc_core::Rect)>,
    pub pick: Option<AreaPick>, pub note: Option<String>, pub retry: Option<Skip>, pub monitor: Option<crate::mic::Monitor>, pub elevated: bool, pub demo_level: f32, skip: Skip,
    size: Vec2, dressed: bool, pos: Option<Pos2>,
    /// Tests: list only windows with this title, take no pictures of anything else, and log no input on displays.
    #[cfg(test)]
    pub only: Option<String>,
}
pub fn key(s: &SourceId) -> isize { match s { SourceId::Monitor(h) | SourceId::Window(h) => *h } }

impl RecorderUi {
    pub fn new(_s: &Settings) -> Self { Self { open: false, mode: Mode::Screen, panel: None, phase: Phase::Idle, sources: vec![], thumbs: Default::default(), thumbs_at: -9.0, thumbs_busy: false, shown: [false; 2], mics: vec![], cams: vec![], screen: None, window: None, area: None, pick: None, note: None, retry: None, monitor: None, elevated: false, demo_level: 0.0, skip: Skip::default(), size: Vec2::ZERO, dressed: false, pos: None, #[cfg(test)] only: None } }
    pub fn busy(&self) -> bool { !matches!(self.phase, Phase::Idle) }
    pub fn bar_builder(&self) -> Option<ViewportBuilder> {
        if !self.open && !self.busy() { return None; }
        let mut b = ViewportBuilder::default().with_title(BAR_TITLE).with_decorations(false).with_always_on_top().with_resizable(false).with_taskbar(false).with_visible(false).with_inner_size(BAR).with_drag_and_drop(false);
        if let Some(p) = self.pos { b = b.with_position(p); }
        Some(b)
    }
    pub fn area_builder(&self) -> Option<ViewportBuilder> {
        self.pick.as_ref().map(|_| ViewportBuilder::default().with_title(AREA_TITLE).with_decorations(false).with_always_on_top().with_resizable(false).with_taskbar(false).with_visible(false).with_inner_size([400.0, 300.0]).with_drag_and_drop(false))
    }
    pub fn want_size(&self) -> Vec2 {
        if self.busy() { return PILL + vec2(0.0, if self.pill_warning().is_some() { 34.0 } else { 0.0 }); }
        let rows = |n: usize| 26.0 + 32.0 * (n.max(1) + 1) as f32;
        let extra = match self.panel { Some(Panel::Source) => if self.mode == Mode::Window { 420.0 } else { let n = self.sources.iter().filter(|s| matches!(s.id, SourceId::Monitor(_))).count(); 26.0 + 178.0 * n.div_ceil(4).max(1) as f32 }, Some(Panel::Mic) => rows(self.mics.len()), Some(Panel::Webcam) => rows(self.cams.len()), Some(Panel::Options) => 152.0, None => 0.0 };
        BAR + vec2(0.0, extra.min(420.0) + if self.note.is_some() { 44.0 } else { 0.0 })
    }
    /// A line under the pill: a silent mic first, then anything the recorder reports.
    pub fn pill_warning(&self) -> Option<String> {
        let Phase::Live(l) = &self.phase else { return None };
        if l.ask_discard { return None; }
        if l.mic && !l.mic_heard && !l.paused && l.stats.elapsed > MIC_GRACE { return Some("No sound from your microphone. Is it muted?".into()); }
        l.warn.clone()
    }
    pub fn chosen(&self) -> Option<&Source> {
        let id = match self.mode { Mode::Screen => self.screen.as_ref(), Mode::Window => self.window.as_ref(), Mode::Area => self.area.as_ref().map(|a| &a.0) }?;
        self.sources.iter().find(|s| s.id == *id)
    }
}
pub fn default_look(s: &Settings) -> Option<Look> {
    // A look that was deleted falls back to the first built-in one.
    let named = s.default_look.as_ref().and_then(|n| looks::user().into_iter().map(|l| l.1).chain(looks::built_in()).find(|l| l.name == *n));
    named.or_else(|| looks::built_in().into_iter().next())
}

pub fn open_bar(a: &mut App) {
    if a.rec.busy() { return; }
    if let Some(m) = a.ctx.input_for(egui::ViewportId::ROOT, |i| i.viewport().monitor_size) { a.rec.pos = Some(pos2((m.x - BAR.x) / 2.0, 28.0)); }
    a.rec.open = true;
    a.rec.skip = Skip::default();
    a.rec.retry = None;
    a.rec.dressed = false;
    a.rec.size = BAR;
    a.rec.panel = None;
    a.show_main(false);
    refresh_sources(a);
    a.jobs.run("devices", |_| (kc_capture::list_mics().unwrap_or_default(), kc_capture::list_webcams().unwrap_or_default()), |a, (m, c)| {
        // Forget devices that are unplugged.
        if a.settings.mic.as_ref().is_some_and(|id| !m.iter().any(|d| d.id == *id)) { a.settings.mic = None; }
        if a.settings.webcam.as_ref().is_some_and(|id| !c.iter().any(|d| d.id == *id)) { a.settings.webcam = None; }
        a.rec.mics = m; a.rec.cams = c;
    });
}
pub fn close_bar(a: &mut App) { a.rec.open = false; a.rec.panel = None; a.rec.pick = None; a.rec.monitor = None; a.show_main(true); }

fn refresh_sources(a: &mut App) {
    if a.offline || a.rec.thumbs_busy { return; }
    a.rec.thumbs_busy = true;
    a.rec.thumbs_at = a.ctx.time();
    #[cfg(test)]
    let only = a.rec.only.clone();
    a.jobs.run("sources", move |j| {
        let s = match kc_capture::list_sources() { Ok(s) => s, Err(e) => { let m = format!("Could not list screens: {e:#}"); j.post(move |a| a.rec.note = Some(m)); vec![] } };
        #[cfg(test)]
        let s: Vec<Source> = s.into_iter().filter(|s| only.as_ref().is_none_or(|o| matches!(s.id, SourceId::Monitor(_)) || s.title == *o)).collect();
        let list = s.clone();
        #[cfg(test)]
        let s: Vec<Source> = s.into_iter().filter(|s| only.is_none() || matches!(s.id, SourceId::Window(_))).collect();
        j.post(move |a| {
            let r = &mut a.rec;
            r.sources = list;
            let src = &r.sources;
            let has = |v: &Option<SourceId>| v.as_ref().is_some_and(|i| src.iter().any(|s| s.id == *i));
            if !has(&r.screen) { r.screen = src.iter().filter(|s| matches!(s.id, SourceId::Monitor(_))).max_by_key(|s| s.primary).map(|s| s.id.clone()); }
            if !has(&r.window) { r.window = None; }
            if r.area.as_ref().is_some_and(|x| !src.iter().any(|s| s.id == x.0)) { r.area = None; }
        });
        for s in s {
            if let Ok(i) = kc_capture::thumbnail(&s.id, 320) {
                let img = egui::ColorImage::from_rgba_unmultiplied([i.width as _, i.height as _], &i.rgba);
                let k = key(&s.id);
                j.post(move |a| match a.rec.thumbs.get_mut(&k) { Some(t) => t.set(img, egui::TextureOptions::LINEAR), None => { let t = a.ctx.load_texture("src", img, egui::TextureOptions::LINEAR); a.rec.thumbs.insert(k, t); } });
            }
        }
    }, |a, _| a.rec.thumbs_busy = false);
}

/// Hotkey: start, or stop and save.
pub fn toggle(a: &mut App) {
    match &a.rec.phase {
        Phase::Idle => if a.rec.open { begin(a) } else { open_bar(a) },
        Phase::Countdown { .. } => a.rec.phase = Phase::Idle,
        Phase::Live(_) => finish(a, false, None),
        _ => {}
    }
}
pub fn toggle_pause(a: &mut App) { if let Phase::Live(l) = &mut a.rec.phase { if let Some(r) = &l.rec { if r.is_paused() { r.resume() } else { r.pause() } l.paused = r.is_paused(); } } }
pub fn mark(a: &mut App) { let now = a.ctx.time(); if let Phase::Live(l) = &mut a.rec.phase { if let Some(r) = &l.rec { r.mark(); l.marked = now; } } }

pub fn begin(a: &mut App) {
    if a.rec.chosen().is_none() {
        match a.rec.mode { Mode::Area => pick_area(a), _ => a.rec.panel = Some(Panel::Source) }
        return;
    }
    a.rec.panel = None;
    a.rec.note = None;
    a.rec.retry = None;
    if a.settings.countdown == 0 { start(a) } else { a.rec.phase = Phase::Countdown { ends: a.ctx.time() + a.settings.countdown as f64 }; }
}
fn start(a: &mut App) {
    let Some(src) = a.rec.chosen().cloned() else { a.rec.phase = Phase::Idle; a.rec.note = Some("The window you picked is gone. Choose another source.".into()); refresh_sources(a); return };
    let base = if src.title.trim().is_empty() { src.app.clone() } else { src.title.clone() };
    let short: String = base.chars().take(40).collect();
    let name = format!("{} {}", short.trim(), platform::stamp());
    let dir = crate::library::fresh_dir(&a.settings.save_dir, &name);
    let sk = std::mem::take(&mut a.rec.skip);
    let o = RecordOptions { source: src.id, area: if a.rec.mode == Mode::Area { a.rec.area.as_ref().map(|x| x.1) } else { None }, fps: a.settings.fps, mic: a.settings.mic.clone().filter(|_| !sk.mic), system_audio: a.settings.system_audio && !sk.system, webcam: a.settings.webcam.clone().filter(|_| !sk.webcam), out_dir: dir.clone(), record_input: true };
    let popups = a.rec.mode == Mode::Window && a.settings.window_popups;
    #[cfg(test)]
    let o = RecordOptions { record_input: !(a.rec.only.is_some() && (popups || a.rec.mode != Mode::Window)), ..o };
    // Free the microphone for the recorder.
    a.rec.monitor = None;
    a.rec.phase = Phase::Starting;
    let asked = Skip { mic: o.mic.is_some(), webcam: o.webcam.is_some(), system: o.system_audio };
    a.jobs.run("start recording", move |_| -> Result<Recorder> {
        let mut o = o;
        if popups { (o.source, o.area) = window_place(&o.source)?; }
        std::fs::create_dir_all(&o.out_dir)?;
        let d = o.out_dir.clone();
        Recorder::start(o).inspect_err(|_| { let _ = std::fs::remove_dir_all(d); })
    }, move |a, r| match r {
        Ok(rec) => { platform::set_tray_recording(true); a.rec.phase = Phase::Live(Live { rec: Some(rec), dir, name, stats: Default::default(), paused: false, ask_discard: false, marked: -9.0, mic_heard: false, warned: 0, warn: None, mic: asked.mic, system: asked.system }); }
        Err(e) => { let m = format!("{e:#}"); a.rec.phase = Phase::Idle; a.rec.retry = blame(&m, asked).map(|b| Skip { mic: b.mic || sk.mic, webcam: b.webcam || sk.webcam, system: b.system || sk.system }); a.rec.note = Some(format!("Recording did not start: {m}")); }
    });
}
/// Which optional device an error is about, if it was one we asked for.
fn blame(msg: &str, asked: Skip) -> Option<Skip> {
    let m = msg.to_lowercase();
    let has = |w: &[&str]| w.iter().any(|w| m.contains(w));
    let b = Skip { mic: asked.mic && has(&["microphone"]), webcam: asked.webcam && has(&["webcam", "camera"]), system: asked.system && has(&["system sound", "computer sound", "loopback"]) };
    (b != Skip::default()).then_some(b)
}
/// The display a window is on and its place there, so its menus and pop-ups are filmed too.
fn window_place(id: &SourceId) -> Result<(SourceId, Option<kc_core::Rect>)> {
    let SourceId::Window(h) = id else { return Ok((id.clone(), None)) };
    platform::raise(*h);
    std::thread::sleep(Duration::from_millis(350));
    let l = kc_capture::list_sources()?;
    let w = l.iter().find(|s| s.id == *id).ok_or_else(|| anyhow::anyhow!("The window was closed"))?;
    let (m, r) = place_on(w, l.iter().filter(|s| matches!(s.id, SourceId::Monitor(_)))).ok_or_else(|| anyhow::anyhow!("The window is not on any display"))?;
    Ok((m.id.clone(), Some(r)))
}
fn place_on<'a>(w: &Source, mons: impl Iterator<Item = &'a Source>) -> Option<(&'a Source, kc_core::Rect)> {
    let cut = |m: &Source| { let (x0, y0) = (w.x.max(m.x), w.y.max(m.y)); let (x1, y1) = ((w.x + w.width as i32).min(m.x + m.width as i32), (w.y + w.height as i32).min(m.y + m.height as i32)); (x0 - m.x, y0 - m.y, x1 - x0, y1 - y0) };
    mons.map(|m| (m, cut(m))).filter(|(_, c)| c.2 > 1 && c.3 > 1).max_by_key(|(_, c)| c.2 as i64 * c.3 as i64).map(|(m, c)| { let (mw, mh) = (m.width as f32, m.height as f32); (m, kc_core::Rect { x: c.0 as f32 / mw, y: c.1 as f32 / mh, w: c.2 as f32 / mw, h: c.3 as f32 / mh }) })
}
pub fn finish(a: &mut App, discard: bool, why: Option<String>) {
    let Phase::Live(l) = &mut a.rec.phase else { return };
    let (Some(rec), dir, name) = (l.rec.take(), l.dir.clone(), l.name.clone()) else { return };
    a.rec.phase = Phase::Stopping;
    platform::set_tray_recording(false);
    let look = default_look(&a.settings);
    a.rec.monitor = None;
    a.jobs.run("finish recording", move |_| -> Result<Option<PathBuf>> {
        let r = rec.stop();
        if discard { platform::recycle(&dir)?; return Ok(None); }
        let (r, ev) = r?;
        save_project(&dir, &name, r, &ev, look, &Default::default())?;
        Ok(Some(dir))
    }, move |a, r| {
        a.rec.phase = Phase::Idle;
        a.rec.open = false;
        a.show_main(true);
        if let Some(w) = why { a.toasts.add(Tone::Bad, format!("Recording ended early: {w}. Everything up to then is saved.")); }
        a.library.refresh(&a.jobs, &a.settings.save_dir);
        match r { Ok(Some(d)) => a.open_project(d), Ok(None) => a.toasts.add(Tone::Info, "Recording discarded. It is in the recycle bin."), Err(e) => a.toasts.add(Tone::Bad, format!("Could not finish the recording: {e:#}")) }
    });
}
pub fn save_project(dir: &std::path::Path, name: &str, r: kc_core::Recording, ev: &kc_core::InputEvents, look: Option<Look>, extra: &kc_studio::Overlays) -> Result<()> {
    let mut p = Project::from_recording(name, r, ev);
    if let Some(l) = look { l.apply(&mut p); if p.zoom.auto { p.regenerate_auto_zooms(ev); } }
    extra.apply(&mut p, ev);
    Project::save_events(dir, ev)?;
    p.save(dir)
}

pub fn bar_ui(a: &mut App, ui: &mut Ui) {
    let t = t();
    let ctx = ui.ctx().clone();
    if !a.rec.open && !a.rec.busy() { ctx.request_repaint_of(egui::ViewportId::ROOT); return; }
    if !a.rec.dressed && !a.offline {
        if let Some(h) = platform::own_window(BAR_TITLE) { platform::dress_window(h, !t.dark); if let Err(e) = kc_capture::exclude_from_capture(h, true) { log::warn!("bar will be visible in recordings: {e:#}"); } a.rec.dressed = true; } else { crate::app::soon(&ctx, 30); }
    }
    let want = a.rec.want_size();
    if want != a.rec.size && !a.offline {
        // Keep the top edge and centre where they are.
        if let Some(o) = ctx.input(|i| i.viewport().outer_rect) { ctx.send_viewport_cmd(ViewportCommand::OuterPosition(pos2(o.center().x - want.x / 2.0, o.min.y))); }
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(want));
        a.rec.size = want;
    }
    let full = ui.max_rect();
    ui.painter().rect_filled(full, 0, t.panel);
    if ctx.input(|i| i.viewport().close_requested()) && !a.rec.busy() { close_bar(a); return; }
    if a.rec.busy() { pill(a, ui, full); } else { bar(a, ui, full); }
    // The main window may be hidden; it still owns this one.
    if !a.rec.open && !a.rec.busy() { ctx.request_repaint_of(egui::ViewportId::ROOT); }
}

fn drag_bg(ui: &mut Ui, r: Rect) { if ui.interact(r, Id::unique("bar-drag"), Sense::drag()).drag_started() { ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag); } }
fn flip(p: &mut Option<Panel>, to: Panel) { *p = if *p == Some(to) { None } else { Some(to) }; }

fn bar(a: &mut App, ui: &mut Ui, full: Rect) {
    let t = t();
    let row = full.with_max_y(full.min.y + BAR.y);
    drag_bg(ui, row);
    let mut c = ui.new_child(egui::UiBuilder::new().id_salt("bar").max_rect(row.shrink2(vec2(12.0, 0.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
    c.spacing_mut().item_spacing.x = 4.0;
    for (m, ic, n, tipx) in [(Some(Mode::Screen), Icon::Screen, "Screen", "Record a whole display"), (Some(Mode::Window), Icon::Window, "Window", "Record one window, even if something covers it"), (Some(Mode::Area), Icon::Area, "Area", "Record part of a display"), (None, Icon::Studio, "App studio", "Record a hidden copy of an app or website")] {
        if !mode_btn(&mut c, ic, n, m == Some(a.rec.mode), tipx).clicked() { continue; }
        a.rec.note = None;
        match m {
            None => { close_bar(a); a.screen = crate::app::Screen::Studio; return; }
            Some(Mode::Area) => { a.rec.mode = Mode::Area; a.rec.panel = None; if a.rec.area.is_none() { pick_area(a); } }
            Some(m) => {
                let same = a.rec.mode == m;
                a.rec.mode = m;
                let many = a.rec.sources.iter().filter(|s| matches!(s.id, SourceId::Monitor(_))).count() > 1;
                if same { flip(&mut a.rec.panel, Panel::Source) } else { a.rec.panel = (m == Mode::Window || many).then_some(Panel::Source) }
            }
        }
    }
    vline(&mut c, 36.0);
    let (title, sub) = match (a.rec.mode, a.rec.chosen()) {
        (Mode::Area, Some(s)) => { let x = a.rec.area.as_ref().unwrap(); (format!("{} × {}", (x.1.w * s.width as f32).round(), (x.1.h * s.height as f32).round()), format!("Area on {}", s.title)) }
        (_, Some(s)) => (if s.title.is_empty() { s.app.clone() } else { s.title.clone() }, format!("{} × {}", s.width, s.height)),
        (Mode::Area, None) => ("Choose an area".into(), "Drag on your screen".into()),
        (Mode::Window, None) => ("Choose a window".into(), "None picked yet".into()),
        _ => ("No display found".into(), String::new()),
    };
    if two_line(&mut c, &title, &sub, 176.0, a.rec.panel == Some(Panel::Source)).clicked() { if a.rec.mode == Mode::Area { pick_area(a); } else { flip(&mut a.rec.panel, Panel::Source) } }
    vline(&mut c, 36.0);
    let mic_on = a.settings.mic.is_some();
    if dev_btn(&mut c, if mic_on { Icon::Mic } else { Icon::MicOff }, mic_on, a.rec.panel == Some(Panel::Mic), if mic_on { "Microphone" } else { "Microphone is off" }).clicked() { flip(&mut a.rec.panel, Panel::Mic) }
    if mic_on {
        let b = c.min_rect();
        let lv = mic_level(a, c.ctx());
        let _ = b;
        let (m, mr) = c.allocate_exact_size(vec2(40.0, 40.0), Sense::hover());
        let dead = a.rec.monitor.as_ref().is_some_and(|m| m.failed());
        if dead { icons::at(c.painter(), m.center(), 16.0, Icon::Warn, t.rec); tip(mr, "The microphone could not be opened", ""); }
        else { meter(c.painter(), Rect::from_center_size(m.center(), vec2(36.0, 6.0)), lv); tip(mr, "Speak to test your microphone", ""); }
    } else { a.rec.monitor = None; }
    let cam_on = a.settings.webcam.is_some();
    if dev_btn(&mut c, if cam_on { Icon::Camera } else { Icon::CameraOff }, cam_on, a.rec.panel == Some(Panel::Webcam), if cam_on { "Webcam" } else { "Webcam is off" }).clicked() { flip(&mut a.rec.panel, Panel::Webcam) }
    let sys = a.settings.system_audio;
    if plain_toggle(&mut c, if sys { Icon::Speaker } else { Icon::SpeakerOff }, sys, if sys { "Computer sound is recorded" } else { "Computer sound is off" }).clicked() { a.settings.system_audio = !sys; a.save_settings(); }
    if btn("").icon(Icon::Sliders).ghost().h(40.0).w(36.0).on(a.rec.panel == Some(Panel::Options)).tip("Frame rate and countdown", "").show(&mut c).clicked() { flip(&mut a.rec.panel, Panel::Options) }
    vline(&mut c, 36.0);
    c.add_space(2.0);
    if btn("Record").icon(Icon::Record).kind(Kind::Record).h(40.0).w(104.0).tip("Start recording", &a.settings.hotkeys[0]).show(&mut c).clicked() { begin(a); }
    if btn("").icon(Icon::Close).ghost().h(40.0).w(32.0).tip("Close", "Esc").show(&mut c).clicked() { close_bar(a); return; }

    let mut y = row.max.y;
    if let Some(n) = a.rec.note.clone() {
        let r = Rect::from_min_size(pos2(full.min.x + 12.0, y), vec2(full.width() - 24.0, 34.0));
        ui.painter().rect_filled(r, theme::R, alpha(t.rec, 0.14));
        icons::at(ui.painter(), r.left_center() + vec2(18.0, 0.0), 16.0, Icon::Warn, t.rec);
        let mut room = 34.0;
        if let Some(sk) = a.rec.retry {
            let what: Vec<&str> = [(sk.mic, "microphone"), (sk.webcam, "webcam"), (sk.system, "computer sound")].into_iter().filter(|x| x.0).map(|x| x.1).collect();
            let mut b = ui.new_child(egui::UiBuilder::new().id_salt("retry").max_rect(r.with_max_x(r.max.x - 36.0)).layout(egui::Layout::right_to_left(egui::Align::Center)));
            let x = btn(&format!("Record without {}", what.join(" and "))).h(26.0).show(&mut b);
            room = r.max.x - x.rect.min.x + 8.0;
            if x.clicked() { a.rec.skip = sk; begin(a); return; }
        }
        let cut = text_in(ui.painter(), Rect::from_min_max(r.min + vec2(34.0, 0.0), r.max - vec2(room, 0.0)), &n, font(12.5), t.text);
        let _ = cut;
        tip(ui.interact(r.with_max_x(r.max.x - room), Id::unique("note-full"), Sense::hover()), &n, "");
        let mut x = ui.new_child(egui::UiBuilder::new().id_salt("note").max_rect(Rect::from_center_size(r.right_center() - vec2(18.0, 0.0), vec2(28.0, 28.0))));
        if icon_btn(&mut x, Icon::Close, "Dismiss", "").clicked() { a.rec.note = None; a.rec.retry = None; }
        y += 44.0;
    }
    if let Some(p) = a.rec.panel {
        ui.painter().hline(full.x_range(), y, Stroke::new(1.0, t.line));
        let mut c = ui.new_child(egui::UiBuilder::new().id_salt("panel").max_rect(Rect::from_min_max(pos2(full.min.x, y), full.max).shrink2(vec2(14.0, 12.0))));
        match p { Panel::Source => sources(a, &mut c), Panel::Mic => devices(a, &mut c, true), Panel::Webcam => devices(a, &mut c, false), Panel::Options => options(a, &mut c) }
    }
    if ui.input(|i| i.key_pressed(Key::Escape)) { if a.rec.panel.is_some() { a.rec.panel = None } else { close_bar(a) } }
}
fn mic_level(a: &mut App, ctx: &egui::Context) -> f32 {
    let Some(id) = a.settings.mic.clone().filter(|_| !a.offline) else { return a.rec.demo_level };
    if a.rec.monitor.as_ref().is_none_or(|m| m.id != id) { let c = ctx.clone(); a.rec.monitor = Some(crate::mic::Monitor::start(&id, move || crate::app::wake(&c, crate::app::bar_id()))); }
    a.rec.monitor.as_ref().unwrap().level()
}
fn vline(ui: &mut Ui, h: f32) { let (r, _) = ui.allocate_exact_size(vec2(9.0, h), Sense::hover()); ui.painter().vline(r.center().x, r.y_range(), Stroke::new(1.0, t().line_strong)); }
fn mode_btn(ui: &mut Ui, ic: Icon, name: &str, on: bool, tipx: &str) -> egui::Response {
    let t = t();
    let (r, resp) = ui.allocate_exact_size(vec2(66.0, 52.0), Sense::click());
    let a = anim(ui, &resp, on);
    let p = ui.painter();
    p.rect_filled(r, 8, mix(alpha(t.control_hover, a.hover), t.accent_soft, a.on));
    let c = mix(mix(t.text2, t.text, a.hover), t.accent_ink, a.on);
    icons::at(p, r.center() - vec2(0.0, 8.0), 21.0, ic, c);
    p.text(r.center() + vec2(0.0, 14.5), Align2::CENTER_CENTER, name, if on { bold(11.0) } else { font(11.0) }, c);
    focus_ring(ui, &resp, r, 8);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, on, name));
    tip(resp.on_hover_cursor(egui::CursorIcon::PointingHand), tipx, "")
}
fn two_line(ui: &mut Ui, title: &str, sub: &str, w: f32, open: bool) -> egui::Response {
    let t = t();
    let (r, resp) = ui.allocate_exact_size(vec2(w, 44.0), Sense::click());
    let a = anim(ui, &resp, open);
    let p = ui.painter();
    p.rect_filled(r, 8, mix(t.control, t.control_hover, a.hover.max(a.on)));
    text_in(p, Rect::from_min_size(r.min + vec2(11.0, 5.0), vec2(w - 36.0, 18.0)), title, bold(12.5), t.text);
    text_in(p, Rect::from_min_size(r.min + vec2(11.0, 22.0), vec2(w - 36.0, 16.0)), sub, font(11.0), t.text3);
    icons::at(p, r.right_center() - vec2(14.0, 0.0), 14.0, Icon::ChevronDown, t.text3);
    focus_ring(ui, &resp, r, 8);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, true, title));
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}
fn dev_btn(ui: &mut Ui, ic: Icon, on: bool, open: bool, tipx: &str) -> egui::Response {
    let t = t();
    let (r, resp) = ui.allocate_exact_size(vec2(50.0, 40.0), Sense::click());
    let a = anim(ui, &resp, open);
    let p = ui.painter();
    p.rect_filled(r, 8, alpha(t.control_hover, a.hover.max(a.on)));
    icons::at(p, r.center() - vec2(7.0, 0.0), 20.0, ic, if on { t.text } else { t.text3 });
    icons::at(p, r.center() + vec2(14.0, 0.0), 12.0, Icon::ChevronDown, t.text3);
    focus_ring(ui, &resp, r, 8);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tipx));
    tip(resp.on_hover_cursor(egui::CursorIcon::PointingHand), tipx, "")
}
fn plain_toggle(ui: &mut Ui, ic: Icon, on: bool, tipx: &str) -> egui::Response {
    let t = t();
    let (r, resp) = ui.allocate_exact_size(vec2(38.0, 40.0), Sense::click());
    let a = anim(ui, &resp, false);
    ui.painter().rect_filled(r, 8, alpha(t.control_hover, a.hover));
    icons::at(ui.painter(), r.center(), 20.0, ic, if on { t.text } else { t.text3 });
    focus_ring(ui, &resp, r, 8);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, on, tipx));
    tip(resp.on_hover_cursor(egui::CursorIcon::PointingHand), tipx, "")
}

fn sources(a: &mut App, ui: &mut Ui) {
    let t = t();
    let now = ui.input(|i| i.time);
    if now - a.rec.thumbs_at > 2.0 { refresh_sources(a); }
    crate::app::soon(ui.ctx(), 500);
    let want_win = a.rec.mode == Mode::Window;
    let list: Vec<Source> = a.rec.sources.iter().filter(|s| matches!(s.id, SourceId::Window(_)) == want_win).cloned().collect();
    if list.is_empty() { ui.centered_and_justified(|ui| hint(ui, if want_win { "No open windows to record" } else { "Looking for displays…" })); return; }
    if want_win {
        ui.spacing_mut().item_spacing.y = 2.0;
        if crate::widgets::toggle(ui, "Include menus and pop-ups", &mut a.settings.window_popups).changed() { a.save_settings(); }
        hint(ui, if a.settings.window_popups { "Films the window's place on your display. Anything that passes over it will be in the video." } else { "Only the window itself is filmed. Menus that open as separate windows are left out." });
        if a.rec.elevated && a.rec.window.is_some() { ui.horizontal(|ui| { let (r, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover()); icons::at(ui.painter(), r.center(), 14.0, Icon::Warn, t.accent_ink); hint(ui, "The chosen app runs as administrator, so clicks in it are not seen. Run Kustcast as administrator for auto zoom."); }); }
        ui.add_space(8.0);
    }
    let cur = if want_win { a.rec.window.clone() } else { a.rec.screen.clone() };
    egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        let gap = 12.0;
        let n = 4;
        let w = cols(ui, n, gap);
        ui.spacing_mut().item_spacing = vec2(gap, 12.0);
        for row in list.chunks(n) { ui.horizontal(|ui| for s in row {
            let on = cur.as_ref() == Some(&s.id);
            let (r, resp) = ui.allocate_exact_size(vec2(w, w * 0.6 + 38.0), Sense::click());
            let st = anim(ui, &resp, on);
            let pic = r.with_max_y(r.min.y + w * 0.6);
            let p = ui.painter();
            p.rect_filled(pic, 8, t.stage);
            if let Some(tex) = a.rec.thumbs.get(&key(&s.id)) {
                let sz = tex.resolution_vec2();
                let k = ((pic.width() - 12.0) / sz.x).min((pic.height() - 12.0) / sz.y);
                p.add(egui::epaint::RectShape::filled(Rect::from_center_size(pic.center(), sz * k), 3, Color32::WHITE).with_texture(tex.id(), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0))));
            } else { icons::at(p, pic.center(), 24.0, if want_win { Icon::Window } else { Icon::Screen }, t.line_strong); }
            p.rect_stroke(pic, 8, Stroke::new(1.0 + st.on.max(st.hover * 0.5), mix(mix(t.line_strong, t.text3, st.hover), t.accent, st.on)), StrokeKind::Inside);
            text_in(p, Rect::from_min_size(pos2(r.min.x + 1.0, pic.max.y + 5.0), vec2(w - 2.0, 17.0)), if s.title.is_empty() { &s.app } else { &s.title }, bold(12.0), t.text);
            let sub = if want_win { format!("{}  ·  {} × {}", s.app, s.width, s.height) } else { format!("{} × {}{}", s.width, s.height, if s.primary { "  ·  Main display" } else { "" }) };
            text_in(p, Rect::from_min_size(pos2(r.min.x + 1.0, pic.max.y + 21.0), vec2(w - 2.0, 15.0)), &sub, font(11.0), t.text3);
            focus_ring(ui, &resp, pic, 8);
            resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, on, &s.title));
            if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() { if want_win { a.rec.window = Some(s.id.clone()); a.rec.elevated = !a.offline && platform::elevated_above_us(key(&s.id)); if a.rec.elevated { a.rec.note = Some("This app runs as administrator, so its clicks are not seen. Run Kustcast as administrator for auto zoom.".into()); a.rec.retry = None; } } else { a.rec.screen = Some(s.id.clone()); } a.rec.panel = None; }
        }); }
    });
}
fn devices(a: &mut App, ui: &mut Ui, mic: bool) {
    ui.spacing_mut().item_spacing.y = 4.0;
    let list = if mic { a.rec.mics.clone() } else { a.rec.cams.clone() };
    let cur = if mic { a.settings.mic.clone() } else { a.settings.webcam.clone() };
    let mut pick = None;
    egui::ScrollArea::vertical().show(ui, |ui| {
        if menu_item(ui, Some(if mic { Icon::MicOff } else { Icon::CameraOff }), if mic { "No microphone" } else { "No webcam" }, "", cur.is_none()).clicked() { pick = Some(None); }
        for d in &list { if menu_item(ui, Some(if mic { Icon::Mic } else { Icon::Camera }), &if d.default { format!("{}  (Windows default)", d.name) } else { d.name.clone() }, "", cur.as_ref() == Some(&d.id)).clicked() { pick = Some(Some(d.id.clone())); } }
        if list.is_empty() { hint(ui, if mic { "No microphone is connected" } else { "No webcam is connected" }); }
    });
    if let Some(p) = pick { if mic { a.settings.mic = p } else { a.settings.webcam = p } a.rec.panel = None; a.save_settings(); }
}
fn options(a: &mut App, ui: &mut Ui) {
    let mut ch = false;
    ui.columns(2, |c| {
        label(&mut c[0], "Frames per second");
        ch |= segmented(&mut c[0], "fps", &mut a.settings.fps, &[(24, "24"), (30, "30"), (60, "60"), (120, "120")]);
        label(&mut c[1], "Countdown");
        ch |= segmented(&mut c[1], "cd", &mut a.settings.countdown, &[(0, "None"), (3, "3 s"), (5, "5 s"), (10, "10 s")]);
    });
    ui.add_space(10.0);
    let w = ui.available_width() / 3.0;
    let o = ui.cursor().min;
    for (i, n) in ["Start or stop", "Pause", "Mark a zoom"].iter().enumerate() {
        let mut c = ui.new_child(egui::UiBuilder::new().id_salt(i).max_rect(Rect::from_min_size(o + vec2(w * i as f32, 0.0), vec2(w - 8.0, 52.0))));
        label(&mut c, n);
        c.horizontal(|ui| keycaps(ui, &a.settings.hotkeys[i]));
    }
    if ch { a.save_settings(); }
}

fn pill(a: &mut App, ui: &mut Ui, whole: Rect) {
    let t = t();
    if let Phase::Live(l) = &mut a.rec.phase {
        if let Some(rec) = &l.rec { l.stats = rec.stats(); l.paused = rec.is_paused(); let w = rec.warnings(); if w.len() > l.warned { l.warned = w.len(); l.warn = w.last().cloned(); } }
        // Digital silence or a muted mic stays near zero; a quiet room does not.
        if l.stats.mic_level > 0.012 { l.mic_heard = true; }
    }
    let full = whole.with_max_y(whole.min.y + PILL.y);
    if let Some(w) = a.rec.pill_warning() {
        let r = Rect::from_min_max(pos2(whole.min.x + 8.0, full.max.y - 2.0), whole.max - vec2(8.0, 8.0));
        ui.painter().rect_filled(r, theme::R, alpha(t.rec, 0.16));
        icons::at(ui.painter(), r.left_center() + vec2(14.0, 0.0), 14.0, Icon::Warn, t.rec);
        text_in(ui.painter(), r.with_min_x(r.min.x + 27.0), &w, font(12.0), t.text);
        tip(ui.interact(r, Id::unique("pill-warn"), Sense::hover()), &w, "");
    }
    let now = ui.input(|i| i.time);
    drag_bg(ui, full);
    let p = ui.painter().clone();
    let c = full.center();
    let mut act = None;
    let mut r = ui.new_child(egui::UiBuilder::new().id_salt("pill").max_rect(full.shrink2(vec2(8.0, 0.0))).layout(egui::Layout::right_to_left(egui::Align::Center)));
    r.spacing_mut().item_spacing.x = 2.0;
    match &mut a.rec.phase {
        Phase::Countdown { ends } => {
            let left = *ends - now;
            let n = left.ceil().max(1.0);
            let k = (left - (n - 1.0)) as f32;
            let o = pos2(full.min.x + 26.0, c.y);
            p.circle_stroke(o, 14.0, Stroke::new(2.0, t.line_strong));
            let pts = (0..=32).map(|i| { let a = -std::f32::consts::FRAC_PI_2 + k * std::f32::consts::TAU * i as f32 / 32.0; o + vec2(a.cos(), a.sin()) * 14.0 }).collect();
            p.add(egui::Shape::line(pts, Stroke::new(2.0, t.accent)));
            p.text(o, Align2::CENTER_CENTER, format!("{n:.0}"), bold(14.0), t.text);
            p.text(pos2(full.min.x + 52.0, c.y), Align2::LEFT_CENTER, "Get ready…", bold(13.0), t.text);
            if btn("Cancel").show(&mut r).clicked() { act = Some(0); }
            if left <= 0.0 && !a.offline { act = Some(1); }
            ui.ctx().request_repaint();
        }
        ph @ (Phase::Starting | Phase::Stopping) => {
            spinner(ui, pos2(full.min.x + 24.0, c.y), 7.0, t.text2);
            p.text(pos2(full.min.x + 44.0, c.y), Align2::LEFT_CENTER, if matches!(ph, Phase::Starting) { "Starting…" } else { "Saving the recording…" }, bold(13.0), t.text);
        }
        Phase::Live(l) => {
            if let Some(f) = l.rec.as_ref().and_then(|r| r.failure()) { finish(a, false, Some(f)); return; }
            if l.ask_discard {
                p.text(pos2(full.min.x + 16.0, c.y), Align2::LEFT_CENTER, "Discard this recording?", bold(12.5), t.text);
                if btn("Discard").kind(Kind::Record).show(&mut r).clicked() { act = Some(4); }
                r.add_space(4.0);
                if btn("Keep").show(&mut r).clicked() { l.ask_discard = false; }
            } else {
                let on = 0.55 + 0.45 * (now * 3.2).cos() as f32;
                p.circle_filled(pos2(full.min.x + 20.0, c.y), 5.0, if l.paused { t.text3 } else { mix(alpha(t.rec, 0.45), t.rec, on) });
                let g = p.layout_no_wrap(clock(l.stats.elapsed, false), bold(15.0), t.text);
                let gx = full.min.x + 34.0 + g.size().x + 12.0;
                p.galley(pos2(full.min.x + 34.0, c.y - g.size().y / 2.0), g, t.text);
                if l.paused { p.text(pos2(gx, c.y), Align2::LEFT_CENTER, "Paused", font(12.0), t.accent_ink); }
                else {
                    let used: Vec<(f32, Icon)> = [(l.stats.mic_level, l.mic, Icon::Mic), (l.stats.system_level, l.system, Icon::Speaker)].into_iter().filter(|x| x.1).map(|x| (x.0, x.2)).collect();
                    for (i, (lv, ic)) in used.iter().enumerate() {
                        let y = c.y + 14.0 * (i as f32 - (used.len() as f32 - 1.0) / 2.0);
                        let quiet = *ic == Icon::Mic && !l.mic_heard && l.stats.elapsed > MIC_GRACE;
                        icons::at(&p, pos2(gx + 6.0, y), 12.0, *ic, if quiet { t.rec } else { t.text2 });
                        meter(&p, Rect::from_min_size(pos2(gx + 17.0, y - 3.0), vec2(72.0, 6.0)), *lv);
                    }
                }
                let b = |ui: &mut Ui, ic, n: &str, k: &str| btn("").icon(ic).ghost().h(34.0).w(34.0).tip(n, k).show(ui).clicked();
                if b(&mut r, Icon::Trash, "Discard", "") { act = Some(3); }
                if btn("").icon(Icon::Stop).kind(Kind::Record).h(32.0).w(40.0).tip("Stop and edit", &a.settings.hotkeys[0]).show(&mut r).clicked() { act = Some(2); }
                r.add_space(2.0);
                if btn("").icon(Icon::Zoom).ghost().h(34.0).w(34.0).on(now - l.marked < 0.6).tip("Zoom here", &a.settings.hotkeys[2]).show(&mut r).clicked() { act = Some(5); }
                if b(&mut r, if l.paused { Icon::Record } else { Icon::Pause }, if l.paused { "Resume" } else { "Pause" }, &a.settings.hotkeys[1]) { act = Some(6); }
            }
            crate::app::soon(ui.ctx(), 33);
        }
        Phase::Idle => {}
    }
    match act {
        Some(0) => a.rec.phase = Phase::Idle, Some(1) => start(a), Some(2) => finish(a, false, None),
        Some(3) => if let Phase::Live(l) = &mut a.rec.phase { l.ask_discard = true },
        Some(4) => finish(a, true, None), Some(5) => mark(a), Some(6) => toggle_pause(a), _ => {}
    }
}

/// Freeze the display under the pointer and let the user drag out an area on it.
pub fn pick_area(a: &mut App) {
    if a.offline { return; }
    let (x, y) = platform::cursor_pos();
    let mons: Vec<&Source> = a.rec.sources.iter().filter(|s| matches!(s.id, SourceId::Monitor(_))).collect();
    let Some(m) = mons.iter().find(|s| x >= s.x && x < s.x + s.width as i32 && y >= s.y && y < s.y + s.height as i32).or(mons.first()).map(|s| (*s).clone()) else { a.rec.note = Some("No display found".into()); return };
    let keep = a.rec.area.as_ref().filter(|x| x.0 == m.id).map(|x| x.1);
    a.jobs.run("area", move |j| -> Result<AreaPick> {
        #[cfg(not(test))]
        let i = kc_capture::thumbnail(&m.id, m.width)?;
        #[cfg(test)]
        let i = kc_capture::Image { width: 2, height: 2, rgba: vec![90; 16] };
        let tex = j.ctx.load_texture("area", egui::ColorImage::from_rgba_unmultiplied([i.width as _, i.height as _], &i.rgba), egui::TextureOptions::LINEAR);
        let rect = keep.map(|r| Rect::from_min_size(pos2(r.x, r.y), vec2(r.w, r.h)));
        Ok(AreaPick { monitor: m, tex, rect, drag: None })
    }, |a, r| match r { Ok(p) => { a.rec.pick = Some(p); a.ctx.request_repaint_of(egui::ViewportId::ROOT); } Err(e) => a.rec.note = Some(format!("Could not show the display: {e:#}")) });
}
impl AreaPick { pub fn demo(monitor: Source, tex: egui::TextureHandle, rect: Rect) -> Self { Self { monitor, tex, rect: Some(rect), drag: None } } }

/// Cover the display with the picker's window `h`, before it is shown.
pub fn place_area(a: &mut App, h: isize) {
    let Some(pk) = &a.rec.pick else { return };
    let m = &pk.monitor;
    let _ = kc_capture::exclude_from_capture(h, true);
    platform::place_window(h, m.x, m.y, m.width as i32, m.height as i32);
}
/// Full-screen picker over a frozen picture of the display.
pub fn area_ui(a: &mut App, ui: &mut Ui) {
    let t = t();
    let ctx = ui.ctx().clone();
    let Some(pk) = &mut a.rec.pick else { ctx.request_repaint_of(egui::ViewportId::ROOT); return };
    let full = ui.max_rect();
    let px = vec2(pk.monitor.width as f32, pk.monitor.height as f32);
    let uv = |r: Rect| Rect::from_min_max(((r.min - full.min) / full.size()).to_pos2(), ((r.max - full.min) / full.size()).to_pos2());
    let p = ui.painter().clone();
    p.image(pk.tex.id(), full, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
    p.rect_filled(full, 0, Color32::from_black_alpha(140));
    let to_pt = |r: Rect| Rect::from_min_max(full.min + r.min.to_vec2() * full.size(), full.min + r.max.to_vec2() * full.size());
    let resp = ui.interact(full, Id::unique("area"), Sense::click_and_drag());
    let cur = pk.rect.map(to_pt);
    let hit = |q: Pos2| -> Handle {
        let Some(r) = cur else { return Handle::New };
        let g = 9.0;
        if !r.expand(g).contains(q) { return Handle::New; }
        let ex = if (q.x - r.min.x).abs() < g { -1 } else if (q.x - r.max.x).abs() < g { 1 } else { 0 };
        let ey = if (q.y - r.min.y).abs() < g { -1 } else if (q.y - r.max.y).abs() < g { 1 } else { 0 };
        if ex == 0 && ey == 0 { Handle::Move } else { Handle::Edge(ex, ey) }
    };
    if resp.drag_started() { if let Some(q) = ui.input(|i| i.pointer.press_origin()) { pk.drag = Some((hit(q), q, cur.unwrap_or(Rect::from_min_max(q, q)))); } }
    let mut now = cur;
    if let (Some((h, from, r0)), Some(q)) = (pk.drag, resp.interact_pointer_pos()) {
        let d = q - from;
        let r = match h {
            Handle::New => Rect::from_two_pos(from, q),
            Handle::Move => r0.translate(vec2(d.x.clamp(full.min.x - r0.min.x, full.max.x - r0.max.x), d.y.clamp(full.min.y - r0.min.y, full.max.y - r0.max.y))),
            Handle::Edge(ex, ey) => { let mut r = r0; if ex < 0 { r.min.x += d.x } if ex > 0 { r.max.x += d.x } if ey < 0 { r.min.y += d.y } if ey > 0 { r.max.y += d.y } Rect::from_two_pos(r.min, r.max) }
        }.intersect(full);
        now = Some(r);
        pk.rect = Some(uv(r));
    }
    if resp.drag_stopped() { pk.drag = None; if now.is_some_and(|r| r.width() < 24.0 || r.height() < 24.0) { pk.rect = None; now = None; } }
    if let Some(q) = resp.hover_pos() {
        let h = pk.drag.map(|d| d.0).unwrap_or_else(|| hit(q));
        ctx.set_cursor_icon(match h { Handle::New => egui::CursorIcon::Crosshair, Handle::Move => egui::CursorIcon::Move, Handle::Edge(0, _) => egui::CursorIcon::ResizeVertical, Handle::Edge(_, 0) => egui::CursorIcon::ResizeHorizontal, Handle::Edge(a, b) if a == b => egui::CursorIcon::ResizeNwSe, _ => egui::CursorIcon::ResizeNeSw });
    }
    let mut use_it = false;
    let mut cancel = ui.input(|i| i.key_pressed(Key::Escape));
    if let (Some(r), Some(n)) = (now, pk.rect) {
        p.image(pk.tex.id(), r, uv(r), Color32::WHITE);
        p.rect_stroke(r, 0, Stroke::new(1.5, t.accent), StrokeKind::Outside);
        for (x, y) in [(0., 0.), (0.5, 0.), (1., 0.), (0., 0.5), (1., 0.5), (0., 1.), (0.5, 1.), (1., 1.)] { p.rect(Rect::from_center_size(r.min + r.size() * vec2(x, y), Vec2::splat(8.0)), 2, Color32::WHITE, Stroke::new(1.0, Color32::from_black_alpha(120)), StrokeKind::Outside); }
        let g = p.layout_no_wrap(format!("{} × {}", (n.width() * px.x).round(), (n.height() * px.y).round()), bold(13.0), Color32::WHITE);
        let y = if r.min.y > 40.0 { r.min.y - 34.0 } else { r.min.y + 10.0 };
        let b = Rect::from_min_size(pos2(r.min.x, y), g.size() + vec2(16.0, 8.0));
        p.rect_filled(b, 6, Color32::from_rgb(23, 24, 27));
        p.galley(b.min + vec2(8.0, 4.0), g, Color32::WHITE);
        if pk.drag.is_none() {
            let w = vec2(440.0, 48.0);
            let y = if r.max.y + 64.0 < full.max.y { r.max.y + 14.0 } else { r.max.y - 62.0 };
            let b = Rect::from_min_size(pos2((r.center().x - w.x / 2.0).clamp(full.min.x + 8.0, (full.max.x - w.x - 8.0).max(full.min.x + 8.0)), y), w);
            ui.interact(b, Id::unique("area-bar"), Sense::click_and_drag());
            p.rect(b, 10, t.panel, Stroke::new(1.0, t.line_strong), StrokeKind::Inside);
            let mut c = ui.new_child(egui::UiBuilder::new().id_salt("areabar").max_rect(b.shrink2(vec2(8.0, 0.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
            c.spacing_mut().item_spacing.x = 4.0;
            for (n, k) in [("16:9", 16.0 / 9.0), ("4:3", 4.0 / 3.0), ("1:1", 1.0), ("9:16", 9.0 / 16.0)] {
                if btn(n).ghost().h(32.0).w(50.0).show(&mut c).clicked() { pk.rect = Some(uv(fit_ratio(r, k, full))); }
            }
            let mut c = ui.new_child(egui::UiBuilder::new().id_salt("areabar2").max_rect(b.shrink2(vec2(8.0, 0.0))).layout(egui::Layout::right_to_left(egui::Align::Center)));
            use_it = btn("Use this area").primary().h(32.0).tip("Use this area", "Enter").show(&mut c).clicked();
            cancel |= btn("Cancel").h(32.0).show(&mut c).clicked();
        }
    } else {
        let b = Rect::from_center_size(full.center(), vec2(330.0, 64.0));
        p.rect(b, 10, t.panel, Stroke::new(1.0, t.line_strong), StrokeKind::Inside);
        p.text(b.center() - vec2(0.0, 10.0), Align2::CENTER_CENTER, "Drag to choose the area to record", bold(14.0), t.text);
        p.text(b.center() + vec2(0.0, 12.0), Align2::CENTER_CENTER, "Esc to cancel", font(12.0), t.text2);
    }
    use_it |= ui.input(|i| i.key_pressed(Key::Enter));
    if use_it { if let Some(r) = pk.rect { a.rec.area = Some((pk.monitor.id.clone(), kc_core::Rect { x: r.min.x, y: r.min.y, w: r.width(), h: r.height() })); } else { use_it = false } }
    if use_it || cancel { a.rec.pick = None; ctx.request_repaint_of(egui::ViewportId::ROOT); }
    ctx.request_repaint_after(Duration::from_millis(250));
}
/// Rect of ratio `k` around the same centre with about the same area, kept on screen.
pub fn fit_ratio(r: Rect, k: f32, full: Rect) -> Rect {
    let area = r.area().max(1.0);
    let (w, h) = ((area * k).sqrt(), (area / k).sqrt());
    let s = (full.width() / w).min(full.height() / h).min(1.0);
    let (w, h) = (w * s, h * s);
    let mid = |c: f32, lo: f32, hi: f32| if lo > hi { (lo + hi) / 2.0 } else { c.clamp(lo, hi) };
    Rect::from_center_size(pos2(mid(r.center().x, full.min.x + w / 2.0, full.max.x - w / 2.0), mid(r.center().y, full.min.y + h / 2.0, full.max.y - h / 2.0)), vec2(w, h))
}
#[cfg(test)]
mod tests {
    use super::*;
    fn src(id: SourceId, x: i32, y: i32, w: u32, h: u32) -> Source { Source { id, title: String::new(), app: String::new(), exe: None, width: w, height: h, x, y, primary: false } }
    #[test]
    fn window_lands_on_its_display() {
        let m = [src(SourceId::Monitor(1), 0, 0, 1920, 1080), src(SourceId::Monitor(2), 1920, 0, 2560, 1440)];
        let (d, r) = place_on(&src(SourceId::Window(3), 1820, 144, 740, 720), m.iter()).unwrap();
        assert_eq!(d.id, SourceId::Monitor(2));
        assert!(r.x == 0.0 && (r.y - 0.1).abs() < 1e-6 && (r.w - 0.25).abs() < 1e-6 && (r.h - 0.5).abs() < 1e-6);
        assert!(place_on(&src(SourceId::Window(3), -900, 0, 300, 300), m.iter()).is_none());
    }
    #[test]
    fn errors_name_the_device() {
        let all = Skip { mic: true, webcam: true, system: true };
        assert_eq!(blame("The microphone did not start", all), Some(Skip { mic: true, ..Default::default() }));
        assert_eq!(blame("The webcam did not start", Skip { webcam: false, ..all }), None);
        assert_eq!(blame("Screen capture did not start", all), None);
    }
    #[test]
    fn ratios_fit_screen() {
        let full = Rect::from_min_size(Pos2::ZERO, vec2(1920.0, 1080.0));
        for k in [16.0 / 9.0, 1.0, 9.0 / 16.0] { for r in [Rect::from_min_size(pos2(0.0, 0.0), vec2(300.0, 200.0)), full, Rect::from_min_size(pos2(1700.0, 900.0), vec2(220.0, 180.0))] {
            let o = fit_ratio(r, k, full);
            assert!((o.width() / o.height() - k).abs() < 1e-3 && full.expand(0.01).contains_rect(o), "{o:?}");
        } }
    }
}
