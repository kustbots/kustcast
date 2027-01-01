//! App studio: run a hidden copy of a site or program, drive it from a mirror or a script, and record it.
use crate::{app::App, icons::{self, Icon}, platform, theme::{self, alpha, bold, font, mix, mono, t}, widgets::*};
use anyhow::{Context as _, Result};
use eframe::egui::{self, pos2, vec2, Align2, Color32, Event, Id, Key, PointerButton, Rect, Sense, Stroke, StrokeKind, Ui};
use kc_capture::LiveView;
use kc_core::MouseButton;
use kc_studio::{InputAction as In, Script, Session, StudioOptions, Target};
use std::{path::PathBuf, sync::{atomic::{AtomicBool, Ordering}, Arc}};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum What { Web, App }
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Drive { Hand, Script }
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum State { Off, Launching, On }
pub struct Run { pub step: usize, pub desc: String, pub cancel: Arc<AtomicBool>, pub record: bool }

pub struct StudioUi {
    pub what: What, pub url: String, pub exe: String, pub args: String, pub size: (u32, u32), pub isolated: bool,
    pub state: State, pub session: Option<Session>, live: Option<LiveView>, pub tex: Option<egui::TextureHandle>,
    pub drive: Drive, pub script: String, pub script_path: Option<PathBuf>, pub parsed: Option<Result<Script, String>>,
    pub run: Option<Run>, pub recording: Option<(PathBuf, String, f64)>, saving: bool,
    pub running: Vec<(String, PathBuf)>, /// Why the last launch failed, and the program it was.
    pub failed: Option<(String, Option<PathBuf>)>, focus: bool, last_move: (f32, f32), epoch: u64,
}
pub const SAMPLE: &str = r#"{
  "name": "Product tour",
  "url": "https://example.com",
  "steps": [
    { "do": "wait", "seconds": 1 },
    { "do": "say", "text": "Here is the home page", "seconds": 2.5 },
    { "do": "click", "on": "Learn more" },
    { "do": "wait", "seconds": 1.5 },
    { "do": "scroll", "dy": 4 }
  ]
}"#;
impl Default for StudioUi {
    fn default() -> Self { Self { what: What::Web, url: String::new(), exe: String::new(), args: String::new(), size: (1440, 900), isolated: true, state: State::Off, session: None, live: None, tex: None, drive: Drive::Hand, script: SAMPLE.into(), script_path: None, parsed: None, run: None, recording: None, saving: false, failed: None, running: vec![], focus: false, last_move: (-1.0, -1.0), epoch: 0 } }
}
impl StudioUi { pub fn shutdown(&mut self) { if let Some(r) = &self.run { r.cancel.store(true, Ordering::Relaxed); } self.live = None; self.session = None; } }

const SIZES: [((u32, u32), &str); 6] = [((1280, 720), "1280 × 720"), ((1440, 900), "1440 × 900"), ((1920, 1080), "1920 × 1080"), ((2560, 1440), "2560 × 1440"), ((1024, 768), "1024 × 768"), ((430, 932), "430 × 932, phone")];

/// Split a command line, honouring double quotes.
pub fn split_args(s: &str) -> Vec<String> {
    let (mut out, mut cur, mut q, mut any) = (vec![], String::new(), false, false);
    for c in s.chars() { match c { '"' => { q = !q; any = true; } c if c.is_whitespace() && !q => { if any || !cur.is_empty() { out.push(std::mem::take(&mut cur)); any = false; } } c => cur.push(c) } }
    if any || !cur.is_empty() { out.push(cur); }
    out
}
fn target(a: &App, s: Option<&Script>) -> Result<Target> {
    if let Some(s) = s {
        if let Some(u) = &s.url { return Ok(Target::Web { url: kc_studio::normalise_url(u)? }); }
        if let Some(e) = &s.app { return Ok(Target::App { exe: kc_studio::resolve_exe(e)?, args: s.args.clone(), isolated: a.studio.isolated }); }
    }
    Ok(match a.studio.what {
        What::Web => Target::Web { url: kc_studio::normalise_url(&a.studio.url)? },
        What::App => {
            let e = kc_studio::resolve_exe(&a.studio.exe)?;
            Target::App { exe: e, args: split_args(&a.studio.args), isolated: a.studio.isolated }
        }
    })
}
pub fn launch(a: &mut App, then: Option<(Script, bool)>) {
    let tg = match target(a, then.as_ref().map(|t| &t.0)) { Ok(t) => t, Err(e) => { a.toasts.add(Tone::Bad, format!("{e:#}")); return } };
    let (w, h) = then.as_ref().and_then(|t| Some((t.0.width?, t.0.height?))).unwrap_or(a.studio.size);
    if then.is_none() {
        match &tg {
            Target::Web { .. } => { let u = a.studio.url.trim().to_owned(); let r = &mut a.settings.recent_urls; r.retain(|x| *x != u); r.insert(0, u); r.truncate(6); }
            Target::App { exe, .. } => { let e = exe.clone(); let r = &mut a.settings.recent_exes; r.retain(|x| *x != e); r.insert(0, e); r.truncate(6); }
        }
        a.save_settings();
    }
    let exe = match &tg { Target::App { exe, .. } => Some(exe.clone()), _ => None };
    let s = &mut a.studio;
    s.failed = None;
    s.state = State::Launching; s.session = None; s.live = None; s.tex = None; s.epoch += 1;
    let epoch = s.epoch;
    a.jobs.run("app studio", move |_| -> Result<(Session, LiveView)> {
        let s = Session::launch(StudioOptions { target: tg, width: w, height: h, headless: true })?;
        let l = LiveView::open(&s.source(), 60)?;
        Ok((s, l))
    }, move |a, r| {
        if a.studio.epoch != epoch { return; }
        match r {
            Ok((s, l)) => { a.studio.state = State::On; a.studio.session = Some(s); a.studio.live = Some(l); if let Some((s, rec)) = then { run_script(a, s, rec); } }
            Err(e) => { a.studio.state = State::Off; log::warn!("studio launch: {e:#}"); a.studio.failed = Some((format!("{e:#}"), exe)); }
        }
    });
}
pub fn close(a: &mut App) {
    let s = &mut a.studio;
    s.epoch += 1; s.state = State::Off; s.tex = None; s.recording = None;
    if let Some(r) = s.run.take() { r.cancel.store(true, Ordering::Relaxed); }
    let (x, l) = (s.session.take(), s.live.take());
    // Closing waits for the program to exit.
    std::thread::spawn(move || { drop(l); drop(x); });
}
fn new_take(a: &App, name: &str) -> (PathBuf, String) { let n = format!("{name} {}", platform::stamp()); (crate::library::fresh_dir(&a.settings.save_dir, &n), n) }
fn source_name(a: &App) -> String {
    match a.studio.what { What::Web => a.studio.url.trim().trim_start_matches("https://").trim_start_matches("http://").split('/').next().filter(|s| !s.is_empty()).unwrap_or("Website").to_owned(), What::App => PathBuf::from(&a.studio.exe).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or("App".into()) }
}
pub fn record(a: &mut App) {
    let (dir, name) = new_take(a, &source_name(a));
    let fps = a.settings.fps;
    let Some(mut s) = a.studio.session.take() else { return };
    let d = dir.clone();
    a.jobs.run("start studio recording", move |_| { let r = std::fs::create_dir_all(&d).map_err(anyhow::Error::from).and_then(|_| s.start_recording(&d, fps)); if r.is_err() { let _ = std::fs::remove_dir(&d); } (s, r) }, move |a, (s, r)| {
        if a.studio.state != State::On { std::thread::spawn(move || drop(s)); return }
        a.studio.session = Some(s);
        match r { Ok(()) => { let now = a.ctx.time(); a.studio.recording = Some((dir, name, now)); } Err(e) => a.toasts.add(Tone::Bad, format!("Recording did not start: {e:#}")) }
    });
}
pub fn stop(a: &mut App) {
    let (Some((dir, name, _)), Some(mut s)) = (a.studio.recording.take(), a.studio.session.take()) else { return };
    a.studio.saving = true;
    let look = crate::recorder::default_look(&a.settings);
    a.jobs.run("save studio recording", move |_| { let r = s.stop_recording().and_then(|(r, ev)| crate::recorder::save_project(&dir, &name, r, &ev, look, &s.overlays())); (s, r.map(|_| dir)) }, |a, (s, r)| { a.studio.session = Some(s); done(a, r); });
}
fn done(a: &mut App, r: Result<PathBuf>) {
    a.studio.saving = false;
    a.library.refresh(&a.jobs, &a.settings.save_dir);
    match r { Ok(d) => a.open_project(d), Err(e) => a.toasts.add(Tone::Bad, format!("Could not save the recording: {e:#}")) }
}
pub fn run_script(a: &mut App, script: Script, rec: bool) {
    let Some(mut s) = a.studio.session.take() else { return };
    let cancel = s.cancel_handle();
    cancel.store(false, Ordering::Relaxed);
    a.studio.run = Some(Run { step: 0, desc: "Starting".into(), cancel: cancel.clone(), record: rec });
    let (dir, name) = new_take(a, if script.name.is_empty() { "Demo" } else { &script.name });
    let fps = a.settings.fps;
    let look = crate::recorder::default_look(&a.settings);
    a.jobs.run("demo script", move |j| {
        let go = || -> Result<(Option<PathBuf>, Option<String>)> {
            if rec { std::fs::create_dir_all(&dir)?; s.start_recording(&dir, fps)?; }
            let r = s.run_script(&script, &mut |i, d| { let d = d.to_owned(); j.post(move |a| if let Some(r) = &mut a.studio.run { r.step = i; r.desc = d; }); !cancel.load(Ordering::Relaxed) });
            let stopped = cancel.load(Ordering::Relaxed);
            if !rec { if stopped { return Ok((None, Some("Script stopped".into()))) } return r.map(|_| (None, None)); }
            // Keep whatever was recorded, even when a step failed.
            let (m, ev) = s.stop_recording().context("could not finish the recording")?;
            crate::recorder::save_project(&dir, &name, m, &ev, look, &s.overlays())?;
            Ok((Some(dir), r.err().map(|e| if stopped { "Script stopped. What was recorded is saved.".into() } else { format!("The script failed: {e:#}. What was recorded is saved.") })))
        };
        let go = go;
        let r = go();
        (s, r)
    }, |a, (s, r)| {
        for w in s.warnings().into_iter().take(3) { a.toasts.add(Tone::Info, w); }
        // The copy was closed meanwhile: let this one go.
        if a.studio.state == State::On { a.studio.session = Some(s); } else { std::thread::spawn(move || drop(s)); }
        a.studio.run = None;
        match r {
            Ok((d, note)) => { if let Some(n) = note { a.toasts.add(Tone::Bad, n); } else if d.is_none() { a.toasts.add(Tone::Good, "Script finished"); } if let Some(d) = d { done(a, Ok(d)); } }
            Err(e) => a.toasts.add(Tone::Bad, format!("The script failed: {e:#}")),
        }
    });
}

pub fn ui(a: &mut App, ui: &mut Ui) {
    // The copy can quit by itself, for example from its own menu.
    if a.studio.state == State::On {
        let alive = a.studio.session.as_ref().is_none_or(|s| s.is_alive());
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(700));
        if !alive {
            if a.studio.recording.is_some() { stop(a); } else if !a.studio.saving { close(a); a.toasts.add(Tone::Info, "The copy closed itself"); }
        }
    }
    let t = t();
    let full = ui.max_rect();
    let side = full.with_max_x(full.min.x + 348.0);
    let stage = full.with_min_x(side.max.x);
    ui.painter().rect_filled(side, 0, t.panel);
    ui.painter().rect_filled(stage, 0, t.stage);
    ui.painter().vline(side.max.x - 0.5, side.y_range(), Stroke::new(1.0, t.line));
    let foot = 64.0;
    let mut c = ui.new_child(egui::UiBuilder::new().id_salt("st-side").max_rect(Rect::from_min_max(side.min + vec2(20.0, 20.0), side.max - vec2(20.0, foot))));
    egui::ScrollArea::vertical().auto_shrink(false).show(&mut c, |ui| form(a, ui));
    let f = side.with_min_y(side.max.y - foot);
    ui.painter().hline(f.x_range().shrink(0.5), f.min.y, Stroke::new(1.0, t.line));
    let mut c = ui.new_child(egui::UiBuilder::new().id_salt("st-foot").max_rect(f.shrink2(vec2(20.0, 0.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
    footer(a, &mut c);
    mirror(a, ui, stage);
}
fn form(a: &mut App, ui: &mut Ui) {
    let t = t();
    ui.spacing_mut().item_spacing.y = 8.0;
    ui.label(egui::RichText::new("App studio").font(bold(18.0)));
    hint(ui, "The copy runs hidden in the background and never touches your mouse, keyboard or open windows. Only the clipboard is shared.");
    ui.add_space(6.0);
    let off = a.studio.state == State::Off;
    segmented_h(ui, "drive", &mut a.studio.drive, &[(Drive::Hand, "Drive by hand"), (Drive::Script, "Run a script")], 32.0);
    ui.add_space(4.0);
    let script = a.studio.drive == Drive::Script;
    if script { script_ui(a, ui); ui.add_space(4.0); }
    else {
        ui.add_enabled_ui(off, |ui| {
            segmented(ui, "what", &mut a.studio.what, &[(What::Web, "Website"), (What::App, "Program")]);
            match a.studio.what {
                What::Web => {
                    let r = input(ui, &mut a.studio.url, "example.com or localhost:3000", f32::INFINITY);
                    if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) { launch(a, None); }
                    let cur = a.studio.url.clone();
                    for u in a.settings.recent_urls.clone().into_iter().filter(|u| *u != cur).take(3) { if menu_item(ui, Some(Icon::Globe), &u, "", false).clicked() { a.studio.url = u; } }
                }
                What::App => {
                    ui.horizontal(|ui| {
                        input(ui, &mut a.studio.exe, "Path to an .exe", ui.available_width() - 84.0);
                        if btn("Browse…").w(76.0).show(ui).clicked() { a.jobs.run("choose program", |_| rfd::FileDialog::new().add_filter("Program", &["exe"]).pick_file(), |a, f| if let Some(f) = f { a.studio.exe = f.display().to_string() }); }
                    });
                    let r = btn("From a running app").icon(Icon::App).trailing(Icon::ChevronDown).w(ui.available_width()).show(ui);
                    if r.clicked() { a.jobs.run("running apps", |_| kc_capture::list_sources().unwrap_or_default(), |a, s| { let mut v: Vec<(String, PathBuf)> = s.into_iter().filter_map(|s| Some((if s.app.is_empty() { s.title } else { s.app }, s.exe?))).collect(); v.sort_by_key(|x| x.0.to_lowercase()); v.dedup_by(|a, b| a.1 == b.1); a.studio.running = v; }); }
                    menu(&r, Id::unique("running"), 300.0, |ui| egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                        if a.studio.running.is_empty() { hint(ui, "Looking for running apps…"); }
                        for (n, e) in a.studio.running.clone() { if menu_item(ui, Some(Icon::App), &n, "", a.studio.exe == e.display().to_string()).on_hover_text(e.display().to_string()).clicked() { a.studio.exe = e.display().to_string(); } }
                    }));
                    hint(ui, "A separate copy is started. The one you have open is left alone. Native menus and dialogs are not in the video.");
                    input(ui, &mut a.studio.args, "Arguments (optional)", f32::INFINITY);
                    let cur = a.studio.exe.clone();
                    for e in a.settings.recent_exes.clone().into_iter().filter(|e| e.display().to_string() != cur).take(3) { if menu_item(ui, Some(Icon::Window), &e.file_stem().unwrap_or_default().to_string_lossy(), "", false).clicked() { a.studio.exe = e.display().to_string(); } }
                }
            }
        });
    }
    section(ui, "Window", false);
    ui.add_enabled_ui(off, |ui| {
        let o: Vec<_> = SIZES.iter().map(|s| (s.0, s.1.to_owned())).collect();
        field(ui, "Size", |ui| dropdown(ui, "size", &mut a.studio.size, &o, ui.available_width()));
        let app = a.studio.what == What::App && !script;
        if app || script {
            toggle(ui, "Start as a clean copy", &mut a.studio.isolated);
            hint(ui, if a.studio.isolated { "Uses empty, temporary settings, so your accounts and files stay out of the video." } else { "Uses your real settings and sign-ins. Some programs refuse to run twice this way." });
        } else { hint(ui, "Opens in a private browser profile with no history or sign-ins. It is deleted when you close it."); }
    });
    let _ = t;
}
fn script_ui(a: &mut App, ui: &mut Ui) {
    let t = t();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        if btn("Open").icon(Icon::Folder).show(ui).clicked() { a.jobs.run("open script", |_| -> Option<Result<(PathBuf, String)>> { let f = rfd::FileDialog::new().add_filter("Demo script", &["json"]).pick_file()?; Some(std::fs::read_to_string(&f).map(|s| (f, s)).map_err(Into::into)) }, |a, r| match r { Some(Ok((f, s))) => { a.studio.script = s; a.studio.script_path = Some(f); a.studio.parsed = None; } Some(Err(e)) => a.toasts.add(Tone::Bad, format!("Could not open the script: {e:#}")), None => {} }); }
        if btn("Save").icon(Icon::Save).show(ui).clicked() {
            let (s, p) = (a.studio.script.clone(), a.studio.script_path.clone());
            a.jobs.run("save script", move |_| -> Option<Result<PathBuf>> { let f = match p { Some(p) => p, None => rfd::FileDialog::new().add_filter("Demo script", &["json"]).set_file_name("demo.json").save_file()? }; Some(std::fs::write(&f, s).map(|_| f).map_err(Into::into)) }, |a, r| match r { Some(Ok(f)) => { a.studio.script_path = Some(f); a.toasts.add(Tone::Good, "Script saved"); } Some(Err(e)) => a.toasts.add(Tone::Bad, format!("Could not save the script: {e:#}")), None => {} });
        }
        if let Some(p) = &a.studio.script_path { ui.label(egui::RichText::new(p.file_name().unwrap_or_default().to_string_lossy()).font(font(12.0)).color(t.text3)); }
    });
    let busy = a.studio.run.is_some();
    let r = egui::Frame::new().fill(t.control).corner_radius(theme::R).inner_margin(2).show(ui, |ui| egui::ScrollArea::both().id_salt("script").max_height(250.0).auto_shrink([false, true]).show(ui, |ui| {
        ui.add_enabled(!busy, egui::TextEdit::multiline(&mut a.studio.script).font(mono(11.5)).desired_width(f32::INFINITY).desired_rows(14).frame(egui::Frame::NONE.inner_margin(egui::Margin::same(9))).lock_focus(true))
    }).inner).inner;
    if r.changed() || a.studio.parsed.is_none() { a.studio.parsed = Some(Script::parse(&a.studio.script).map_err(|e| format!("{e:#}"))); }
    match a.studio.parsed.as_ref().unwrap() {
        Err(e) => { ui.horizontal_top(|ui| { let (r, _) = ui.allocate_exact_size(vec2(16.0, 16.0), Sense::hover()); icons::at(ui.painter(), r.center(), 15.0, Icon::Warn, t.rec); ui.add(egui::Label::new(egui::RichText::new(e).font(font(12.0)).color(t.text2)).wrap()); }); }
        Ok(s) => {
            section(ui, &format!("{} steps", s.steps.len()), false);
            ui.spacing_mut().item_spacing.y = 0.0;
            let cur = a.studio.run.as_ref().map(|r| r.step);
            for (i, st) in s.steps.iter().enumerate() {
                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
                let c = pos2(r.min.x + 8.0, r.center().y);
                let done = cur.is_some_and(|c| i < c);
                let now = cur == Some(i);
                if i + 1 < s.steps.len() { ui.painter().vline(c.x, egui::Rangef::new(c.y + 7.0, c.y + 17.0), Stroke::new(1.0, t.line_strong)); }
                if done { icons::at(ui.painter(), c, 14.0, Icon::Check, t.ok); } else if now { ui.painter().circle_filled(c, 4.5, t.accent); } else { ui.painter().circle_stroke(c, 3.5, Stroke::new(1.2, t.text3)); }
                let d = st.describe();
                let mut ch = d.chars();
                let d = ch.next().map(|f| f.to_uppercase().collect::<String>() + ch.as_str()).unwrap_or_default();
                text_in(ui.painter(), r.with_min_x(r.min.x + 24.0), &d, if now { bold(12.0) } else { font(12.0) }, if done { t.text3 } else if now { t.text } else { t.text2 });
            }
            ui.spacing_mut().item_spacing.y = 8.0;
        }
    }
}
fn footer(a: &mut App, ui: &mut Ui) {
    let w = ui.available_width();
    let half = (w - 8.0) / 2.0;
    let script = a.studio.drive == Drive::Script;
    if let Some(r) = &a.studio.run {
        let n = a.studio.parsed.as_ref().and_then(|p| p.as_ref().ok()).map(|s| s.steps.len()).unwrap_or(1).max(1);
        let (k, rec) = ((r.step as f32 / n as f32).min(1.0), r.record);
        ui.vertical(|ui| {
            ui.set_width(w - 84.0);
            ui.add_space(14.0);
            label(ui, &format!("{} step {} of {n}", if rec { "Recording" } else { "Running" }, (r.step + 1).min(n)));
            progress(ui, k, 4.0);
        });
        if btn("Stop").icon(Icon::Stop).h(36.0).w(76.0).show(ui).clicked() { r.cancel.store(true, Ordering::Relaxed); }
        return;
    }
    if a.studio.saving { let (r, _) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::hover()); spinner(ui, r.center(), 7.0, t().text2); label(ui, "Saving the recording…"); return; }
    let on = a.studio.state == State::On;
    if script {
        let s = a.studio.parsed.as_ref().and_then(|p| p.as_ref().ok()).cloned();
        ui.add_enabled_ui(s.is_some() && a.studio.state != State::Launching, |ui| {
            let go = |a: &mut App, rec: bool| { let s = s.clone().unwrap(); if on { run_script(a, s, rec) } else { launch(a, Some((s, rec))) } };
            if btn("Rehearse").icon(Icon::Play).h(36.0).w(half).tip("Run it without recording", "").show(ui).clicked() { go(a, false); }
            if btn("Run and record").icon(Icon::Record).kind(Kind::Record).h(36.0).w(half).show(ui).clicked() { go(a, true); }
        });
        return;
    }
    match a.studio.state {
        State::Off => {
            let ready = match a.studio.what { What::Web => !a.studio.url.trim().is_empty(), What::App => !a.studio.exe.trim().is_empty() };
            ui.add_enabled_ui(ready, |ui| if btn("Start the copy").icon(Icon::Play).primary().h(36.0).w(w).show(ui).clicked() { launch(a, None); });
        }
        State::Launching => { if btn("Cancel").h(36.0).w(w).show(ui).clicked() { close(a); } }
        State::On => {
            if a.studio.recording.is_some() { if btn("Stop and edit").icon(Icon::Stop).kind(Kind::Record).h(36.0).w(w).show(ui).clicked() { stop(a); } }
            else {
                if btn("Close the copy").h(36.0).w(half).show(ui).clicked() { close(a); }
                ui.add_enabled_ui(a.studio.session.is_some() || a.offline, |ui| if btn("Record").icon(Icon::Record).kind(Kind::Record).h(36.0).w(half).show(ui).clicked() { record(a); });
            }
        }
    }
}

/// The launch error in full, with a way on.
fn failed(a: &mut App, ui: &mut Ui, c: egui::Pos2) {
    let t = t();
    let Some((why, exe)) = a.studio.failed.clone() else { return };
    let r = Rect::from_center_size(c, vec2(440.0, 260.0));
    icons::at(ui.painter(), pos2(c.x, r.min.y + 14.0), 30.0, Icon::Warn, t.rec);
    ui.painter().text(pos2(c.x, r.min.y + 52.0), Align2::CENTER_CENTER, "The copy did not start", bold(17.0), t.text);
    let g = ui.painter().layout(why, font(13.0), t.text2, r.width());
    let y = r.min.y + 74.0;
    ui.painter().galley(pos2(c.x - g.size().x / 2.0, y), g.clone(), t.text2);
    let w = if exe.is_some() { 330.0 } else { 100.0 };
    let b = Rect::from_min_size(pos2(c.x - w / 2.0, y + g.size().y + 18.0), vec2(w, 36.0));
    let mut ui = ui.new_child(egui::UiBuilder::new().id_salt("st-failed").max_rect(b).layout(egui::Layout::left_to_right(egui::Align::Center)));
    ui.spacing_mut().item_spacing.x = 8.0;
    if let Some(e) = exe { if btn("Record it as a normal window").primary().h(36.0).w(222.0).show(&mut ui).clicked() { as_window(a, e); return; } }
    if a.studio.drive == Drive::Hand && btn("Try again").h(36.0).w(100.0).show(&mut ui).clicked() { launch(a, None); }
}
/// Hand over to the recorder bar with the program's open window chosen.
fn as_window(a: &mut App, exe: PathBuf) {
    a.jobs.run("find the window", move |_| {
        let same = |p: &PathBuf| p.as_os_str().eq_ignore_ascii_case(exe.as_os_str());
        kc_capture::list_sources().unwrap_or_default().into_iter().find(|s| matches!(s.id, kc_capture::SourceId::Window(_)) && s.exe.as_ref().is_some_and(same)).map(|s| s.id)
    }, |a, id| match id {
        Some(id) => { a.studio.failed = None; a.rec.mode = crate::recorder::Mode::Window; a.rec.window = Some(id); crate::recorder::open_bar(a); }
        None => a.toasts.add(Tone::Info, "Open the program first, then choose this again."),
    });
}

fn mirror(a: &mut App, ui: &mut Ui, stage: Rect) {
    let t = t();
    if let Some(l) = &mut a.studio.live { if let Some(i) = l.latest() {
        let img = egui::ColorImage::from_rgba_unmultiplied([i.width as _, i.height as _], &i.rgba);
        match &mut a.studio.tex { Some(x) => x.set(img, egui::TextureOptions::LINEAR), None => a.studio.tex = Some(ui.ctx().load_texture("mirror", img, egui::TextureOptions::LINEAR)) }
    } ui.ctx().request_repaint(); }
    let p = ui.painter().clone();
    let c = stage.center();
    let Some(tex) = a.studio.tex.clone() else {
        match a.studio.state {
            State::Off if a.studio.failed.is_some() => failed(a, ui, c),
            State::Off => {
                let r = Rect::from_center_size(c - vec2(0.0, 50.0), vec2(212.0, 128.0));
                // Two windows: yours, and its hidden copy behind glass.
                let back = r.translate(vec2(-26.0, -18.0));
                p.rect(back, 9, t.panel, Stroke::new(1.0, t.line_strong), StrokeKind::Inside);
                for s in egui::Shape::dashed_line(&[r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom(), r.left_top()], Stroke::new(1.5, t.accent), 6.0, 5.0) { p.add(s); }
                p.rect_filled(r, 0, alpha(t.accent, 0.06));
                icons::at(&p, r.center(), 34.0, Icon::Play, t.accent_ink);
                p.text(c + vec2(0.0, 44.0), Align2::CENTER_CENTER, if a.studio.drive == Drive::Script { "Your script plays here" } else { "Your copy shows up here" }, bold(17.0), t.text);
                p.text(c + vec2(0.0, 68.0), Align2::CENTER_CENTER, if a.studio.drive == Drive::Script { "Rehearse it first, then record it in one take." } else { "Click, type and scroll in the mirror. Record when you are ready." }, font(13.0), t.text2);
            }
            _ => { spinner(ui, c - vec2(0.0, 16.0), 11.0, t.text2); p.text(c + vec2(0.0, 18.0), Align2::CENTER_CENTER, "Starting the hidden copy…", font(13.0), t.text2); }
        }
        return;
    };
    let sz = tex.resolution_vec2();
    let area = Rect::from_min_max(stage.min + vec2(28.0, 52.0), stage.max - vec2(28.0, 28.0));
    let k = (area.width() / sz.x).min(area.height() / sz.y).min(1.0);
    let r = Rect::from_center_size(area.center(), sz * k);
    p.add(egui::Shadow { offset: [0, 10], blur: 36, spread: 0, color: Color32::from_black_alpha(if t.dark { 130 } else { 50 }) }.as_shape(r, 4));
    p.image(tex.id(), r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
    let id = Id::unique("mirror");
    let resp = ui.interact(r, id, Sense::click_and_drag());
    let focused = resp.has_focus();
    p.rect_stroke(r, 0, Stroke::new(if focused { 2.0 } else { 1.0 }, if focused { t.accent } else { t.line_strong }), StrokeKind::Outside);
    // Status line above the picture
    let top = pos2(stage.min.x + 28.0, stage.min.y + 26.0);
    let now = ui.input(|i| i.time);
    let (dot, s) = match (&a.studio.recording, &a.studio.run) {
        (Some((_, _, t0)), _) => (t.rec, format!("Recording  {}", clock(now - t0, false))),
        (_, Some(x)) => (if x.record { t.rec } else { t.accent }, { let mut c = x.desc.chars(); c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default() }),
        _ => (t.ok, if focused { "Keyboard goes to the copy. Click outside to release it.".into() } else { "Live. Click in the picture to control it.".into() }),
    };
    p.circle_filled(top + vec2(4.0, 0.0), 4.0, if a.studio.recording.is_some() { mix(alpha(dot, 0.5), dot, 0.5 + 0.5 * (now * 3.2).cos() as f32) } else { dot });
    p.text(top + vec2(16.0, 0.0), Align2::LEFT_CENTER, s, bold(12.5), t.text);
    p.text(pos2(stage.max.x - 28.0, top.y), Align2::RIGHT_CENTER, format!("{} × {} video  ·  {:.0}%", sz.x, sz.y, k * ui.ctx().pixels_per_point() * 100.0), font(12.0), t.text3);
    forward(a, ui, &resp, r, id);
}
/// Pass mouse and keyboard over the mirror on to the hidden copy.
fn forward(a: &mut App, ui: &mut Ui, resp: &egui::Response, r: Rect, id: Id) {
    let Some(s) = &a.studio.session else { return };
    if resp.clicked() || resp.drag_started() { resp.request_focus(); }
    let held = a.studio.focus;
    let inside = resp.contains_pointer();
    let norm = |p: egui::Pos2| (((p.x - r.min.x) / r.width()).clamp(0.0, 1.0), ((p.y - r.min.y) / r.height()).clamp(0.0, 1.0));
    let mut send = vec![];
    let mut down = held;
    let focused = resp.has_focus();
    if focused { ui.memory_mut(|m| m.set_focus_lock_filter(id, egui::EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true })); }
    ui.input(|i| for e in &i.events { match e {
        Event::PointerMoved(p) if inside || down => { let (x, y) = norm(*p); if (x, y) != a.studio.last_move { a.studio.last_move = (x, y); send.push(In::Move { x, y }); } }
        Event::PointerButton { button, pressed, pos, .. } if (*pressed && inside) || (!*pressed && down) => {
            let b = match button { PointerButton::Primary => MouseButton::Left, PointerButton::Secondary => MouseButton::Right, PointerButton::Middle => MouseButton::Middle, _ => continue };
            let (x, y) = norm(*pos);
            send.push(In::Move { x, y });
            send.push(if *pressed { In::Down { button: b } } else { In::Up { button: b } });
            down = *pressed;
        }
        Event::MouseWheel { unit, delta, .. } if inside => { let k = match unit { egui::MouseWheelUnit::Line => 1.0, egui::MouseWheelUnit::Point => 1.0 / 50.0, egui::MouseWheelUnit::Page => 8.0 }; send.push(In::Scroll { dx: -delta.x * k, dy: -delta.y * k }); }
        Event::Text(x) if focused => send.push(In::Text(x.clone())),
        Event::Copy if focused => send.push(In::Keys(vec!["Ctrl".into(), "C".into()])),
        Event::Cut if focused => send.push(In::Keys(vec!["Ctrl".into(), "X".into()])),
        Event::Paste(_) if focused => send.push(In::Keys(vec!["Ctrl".into(), "V".into()])),
        Event::Key { key, pressed: true, modifiers: m, .. } if focused => if let Some(k) = key_combo(*key, *m) { send.push(In::Keys(k)) },
        _ => {}
    } });
    a.studio.focus = down;
    for x in send { s.input(x); }
}
/// Keys that do not arrive as text: shortcuts and editing keys.
pub fn key_combo(k: Key, m: egui::Modifiers) -> Option<Vec<String>> {
    let plain = !m.ctrl && !m.alt;
    let named = matches!(k, Key::Enter | Key::Tab | Key::Backspace | Key::Delete | Key::Escape | Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::ArrowDown | Key::Home | Key::End | Key::PageUp | Key::PageDown | Key::Insert) || (k >= Key::F1 && k <= Key::F12);
    if plain && !named { return None; }
    let mut v = vec![];
    if m.ctrl { v.push("Ctrl".to_owned()); } if m.alt { v.push("Alt".into()); } if m.shift { v.push("Shift".into()); }
    v.push(match k { Key::ArrowLeft => "Left".into(), Key::ArrowRight => "Right".into(), Key::ArrowUp => "Up".into(), Key::ArrowDown => "Down".into(), Key::Escape => "Esc".into(), Key::Equals => "=".into(), Key::Minus => "-".into(), Key::Comma => ",".into(), Key::Period => ".".into(), Key::Slash => "/".into(), k => k.name().to_owned() });
    Some(v)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn args() { assert_eq!(split_args(r#"--a "b c" d"" """#), vec!["--a", "b c", "d", ""]); assert!(split_args("  ").is_empty()); }
    #[test]
    fn keys() {
        let n = egui::Modifiers::NONE;
        assert_eq!(key_combo(Key::A, n), None);
        assert_eq!(key_combo(Key::A, egui::Modifiers { ctrl: true, shift: true, ..n }), Some(vec!["Ctrl".into(), "Shift".into(), "A".into()]));
        for k in [Key::Enter, Key::Tab, Key::Backspace, Key::Delete, Key::Escape, Key::ArrowLeft, Key::Home, Key::PageDown, Key::F5] {
            let j = serde_json::json!({ "steps": [{ "do": "keys", "keys": key_combo(k, n).unwrap() }] });
            Script::from_value(j).unwrap_or_else(|e| panic!("{k:?}: {e:#}"));
        }
    }
    #[test]
    fn sample_is_valid() { Script::parse(SAMPLE).unwrap(); }
}
