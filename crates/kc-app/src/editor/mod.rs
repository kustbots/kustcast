//! The editor: project state, playback and layout. Panels live in the sibling modules.
pub mod history;
pub mod inspector;
pub mod layout;
pub mod minis;
pub mod preview;
pub mod timeline;
pub mod tl;

use crate::{app::{App, Jobs}, icons::Icon, looks::Look, theme::{self, bold, font, t}, widgets::*};
use eframe::egui::{self, pos2, vec2, Id, Key, Rect, Sense, Stroke, Ui};
use history::History;
use kc_core::*;
use kc_render::{AudioPlayer, VideoFrame, VideoReader};
use std::{path::{Path, PathBuf}, sync::{atomic::{AtomicU64, Ordering}, Arc}};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Sel { Clip(u64), Zoom(u64), Note(u64), Caption(u64) }
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab { Looks, Background, Frame, Zoom, Cursor, Keys, Webcam, Captions, Audio }
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NoteKind { Text, Arrow, Box, Highlight, Blur, Pixelate }
pub const NOTE_KINDS: [(NoteKind, &str, Icon); 6] = [(NoteKind::Text, "Text", Icon::Text), (NoteKind::Arrow, "Arrow", Icon::Arrow), (NoteKind::Box, "Box", Icon::Box), (NoteKind::Highlight, "Highlight", Icon::Highlight), (NoteKind::Blur, "Blur", Icon::Blur), (NoteKind::Pixelate, "Pixelate", Icon::Pixelate)];
impl NoteKind {
    pub fn of(k: &AnnotationKind) -> Self { match k { AnnotationKind::Text { .. } => Self::Text, AnnotationKind::Arrow { .. } => Self::Arrow, AnnotationKind::Box { .. } => Self::Box, AnnotationKind::Highlight => Self::Highlight, AnnotationKind::Blur { .. } => Self::Blur, AnnotationKind::Pixelate { .. } => Self::Pixelate } }
    pub fn make(self) -> AnnotationKind { match self { Self::Text => AnnotationKind::Text { text: "Your text".into(), size: 1.0 }, Self::Arrow => AnnotationKind::Arrow { thickness: 1.0 }, Self::Box => AnnotationKind::Box { thickness: 1.0, filled: false }, Self::Highlight => AnnotationKind::Highlight, Self::Blur => AnnotationKind::Blur { strength: 0.6 }, Self::Pixelate => AnnotationKind::Pixelate { strength: 0.5 } } }
    pub fn info(self) -> (&'static str, Icon) { let n = NOTE_KINDS.iter().find(|n| n.0 == self).unwrap(); (n.1, n.2) }
}

/// Peaks per second in the waveform caches.
pub const WAVE_RATE: u32 = 50;
#[derive(Default)]
pub struct Media {
    pub screen: Option<VideoReader>, pub webcam: Option<VideoReader>,
    pub last: Option<VideoFrame>, pub last_cam: Option<VideoFrame>,
    pub mic: Arc<Vec<f32>>, pub system: Arc<Vec<f32>>,
    /// Small frames along the recording: (source time, picture).
    pub strip: Vec<(f64, egui::TextureHandle)>,
    /// Untouched frame for the zoom focus pad.
    pub raw: Option<(f64, egui::TextureHandle)>,
    pub error: Option<String>,
}
#[derive(Default)]
pub struct Player { pub playing: bool, pub t: f64, pub rate: f64, audio: Option<AudioPlayer>, sounding: bool, last: f64, audio_dirty: bool }

pub struct Editor {
    pub dir: PathBuf, pub p: Project, pub ev: Arc<InputEvents>, hist: History<Project>, pub scene: Scene, scene_dirty: bool,
    rev: u64, saved: Arc<AtomicU64>, saving: u64, dirty_at: f64, save_error: Arc<std::sync::Mutex<Option<String>>>,
    pub tab: Tab, pub sel: Vec<Sel>, pub show_sel: bool, pub view: Option<tl::View>, pub player: Player, pub media: Media,
    pub frame: FrameState, pub tool: Option<NoteKind>, pub drag: Option<timeline::Drag>, pub grab: Option<preview::Grab>, pub snap_line: Option<f64>,
    shown: Option<(u64, u64, u64, (u32, u32))>, pub tex: Option<egui::TextureId>, pub gpu_error: Option<String>,
    pub transcribing: Option<(f32, String)>, /// Asking before the speech model is downloaded.
    pub ask_model: bool, pub look_name: String, pub looks: Option<Vec<(PathBuf, Look)>>, token: u64, pub cap_scroll: Option<u64>,
}
static TOKEN: AtomicU64 = AtomicU64::new(1);

impl Editor {
    pub fn new(dir: PathBuf, p: Project, ev: InputEvents, jobs: &Jobs) -> Self {
        let e = Self::bare(dir, p, ev);
        e.load_media(jobs);
        e
    }
    /// Without background loading, for offscreen rendering.
    pub fn bare(dir: PathBuf, mut p: Project, ev: InputEvents) -> Self {
        if p.clips.is_empty() { let id = p.new_id(); p.clips.push(Clip { id, start: 0.0, end: p.recording.duration, speed: 1.0, muted: false }); }
        let scene = Scene::new(&p, &ev);
        Self {
            hist: History::new(p.clone()), scene, scene_dirty: false, rev: 0, saved: Default::default(), saving: 0, dirty_at: 0.0, save_error: Default::default(), tab: Tab::Looks, sel: vec![], show_sel: false, view: None,
            player: Player { rate: 1.0, ..Default::default() }, media: Default::default(), frame: Default::default(), tool: None, drag: None, grab: None, snap_line: None, shown: None, tex: None, gpu_error: None, transcribing: None, ask_model: false, look_name: String::new(), looks: None,
            token: TOKEN.fetch_add(1, Ordering::Relaxed), cap_scroll: None, dir, p, ev: Arc::new(ev),
        }
    }
    fn load_media(&self, jobs: &Jobs) {
        let (tok, p, dir) = (self.token, self.p.clone(), self.dir.clone());
        let put = move |j: &Jobs, f: Box<dyn FnOnce(&mut Editor) + Send>| j.post(move |a| if let Some(e) = a.editor.as_mut().filter(|e| e.token == tok) { f(e); e.shown = None; });
        let fps = (p.recording.fps as f64).clamp(1.0, 60.0);
        let open = |jobs: &Jobs, file: String, h: u32, cam: bool| {
            let path = p.media(&dir, &file);
            jobs.run("open video", move |j| {
                let r = VideoReader::open(&path, fps, h);
                put(j, Box::new(move |e| match r { Ok(v) => if cam { e.media.webcam = Some(v) } else { e.media.screen = Some(v) }, Err(x) => if cam { log::warn!("webcam: {x:#}") } else { e.media.error = Some(format!("{x:#}")) } }));
            }, |_, _| {});
        };
        open(jobs, p.recording.video.clone(), 1080, false);
        if let Some(c) = &p.recording.webcam { open(jobs, c.clone(), 480, true); }
        let (pp, d) = (p.clone(), dir.clone());
        jobs.run("audio", move |j| {
            match AudioPlayer::new(&pp, &d) { Ok(a) => put(j, Box::new(move |e| { e.player.audio = Some(a); e.player.audio_dirty = true; })), Err(x) => log::warn!("no sound preview: {x:#}") }
            for (f, mic) in [(&pp.recording.mic, true), (&pp.recording.system_audio, false)] {
                let Some(f) = f else { continue };
                match kc_render::waveform(&pp.media(&d, f), WAVE_RATE) { Ok(w) => put(j, Box::new(move |e| if mic { e.media.mic = Arc::new(w) } else { e.media.system = Arc::new(w) })), Err(x) => log::warn!("waveform: {x:#}") }
            }
        }, |_, _| {});
        jobs.run("filmstrip", move |j| {
            let dur = p.recording.duration.max(0.1);
            let n = (dur / 1.5).ceil().clamp(8.0, 90.0);
            let Ok(mut r) = VideoReader::open(&p.media(&dir, &p.recording.video), n / dur, 64) else { return };
            for i in 0..n as usize {
                let at = (i as f64 + 0.5) * dur / n;
                let Ok(f) = r.wait(at) else { break };
                let tex = j.ctx.load_texture("strip", egui::ColorImage::from_rgba_unmultiplied([f.width as _, f.height as _], &f.data), egui::TextureOptions::LINEAR);
                put(j, Box::new(move |e| e.media.strip.push((at, tex))));
            }
        }, |_, _| {});
    }

    // ---- editing ----
    /// Call after any change to `p`. Same-key calls in quick succession are one undo step; "" is always its own step.
    pub fn touch(&mut self, key: &str) { let (now, down) = CLOCK.with(|c| c.get()); self.hist.record(key, &self.p, now, down); self.changed(now); if key.starts_with("audio") || key.starts_with("clip") || key.is_empty() { self.player.audio_dirty = true; } }
    fn changed(&mut self, now: f64) { self.scene_dirty = true; self.rev += 1; self.dirty_at = now; }
    pub fn undo(&mut self) -> bool { let r = self.hist.undo(); self.restore(r) }
    pub fn redo(&mut self) -> bool { let r = self.hist.redo(); self.restore(r) }
    fn restore(&mut self, s: Option<Project>) -> bool {
        let Some(s) = s else { return false };
        // The name is set from the library, outside the edit history.
        let name = std::mem::take(&mut self.p.name);
        self.p = s;
        self.p.name = name;
        self.changed(CLOCK.with(|c| c.get().0));
        self.player.audio_dirty = true;
        let p = &self.p;
        self.sel.retain(|s| match s { Sel::Clip(i) => p.clips.iter().any(|x| x.id == *i), Sel::Zoom(i) => p.zooms.iter().any(|x| x.id == *i), Sel::Note(i) => p.annotations.iter().any(|x| x.id == *i), Sel::Caption(i) => p.captions.iter().any(|x| x.id == *i) });
        self.player.t = self.player.t.min(self.p.output_duration());
        true
    }
    pub fn select(&mut self, s: Sel, add: bool) {
        if add { if let Some(i) = self.sel.iter().position(|x| *x == s) { self.sel.remove(i); } else { self.sel.push(s); } } else if !self.sel.contains(&s) || self.sel.len() > 1 { self.sel = vec![s]; }
        self.show_sel = true;
        self.tool = None;
        if let Sel::Caption(i) = s { self.cap_scroll = Some(i); }
    }
    pub fn dur(&self) -> f64 { self.p.output_duration() }
    pub fn src(&self) -> f64 { self.p.to_source(self.player.t).1 }
    pub fn seek(&mut self, t: f64) {
        self.player.t = t.clamp(0.0, self.dur());
        if self.player.sounding { let t = self.player.t; if let Some(a) = &mut self.player.audio { a.play(t); } }
    }
    pub fn delete_selection(&mut self, toasts: &mut Toasts) {
        let sel = std::mem::take(&mut self.sel);
        if sel.is_empty() { return; }
        let n = self.p.clips.len() + self.p.zooms.len() + self.p.annotations.len() + self.p.captions.len();
        for s in sel { match s {
            Sel::Clip(i) => if !self.p.delete_clip(i) { toasts.add(Tone::Info, "The last clip stays, so the video is never empty"); },
            Sel::Zoom(i) => self.p.zooms.retain(|z| z.id != i),
            Sel::Note(i) => self.p.annotations.retain(|z| z.id != i),
            Sel::Caption(i) => self.p.captions.retain(|z| z.id != i),
        } }
        if n != self.p.clips.len() + self.p.zooms.len() + self.p.annotations.len() + self.p.captions.len() { self.touch(""); self.player.t = self.player.t.min(self.dur()); }
    }
    pub fn split(&mut self, toasts: &mut Toasts) {
        match self.p.split_at(self.player.t) { Some(id) => { self.sel = vec![Sel::Clip(id)]; self.touch(""); } None => toasts.add(Tone::Info, "Move the playhead away from the clip's edge to split it") }
    }
    pub fn add_zoom(&mut self, at: f64, toasts: &mut Toasts) {
        let it: Vec<_> = self.p.zooms.iter().map(|z| (z.start, z.end)).collect();
        let Some((start, end)) = tl::free_gap(&it, at, 2.6, 0.5, self.p.recording.duration) else { toasts.add(Tone::Info, "There is already a zoom here"); return };
        let id = self.p.new_id();
        self.p.zooms.push(Zoom { id, start, end, scale: self.p.zoom.scale, focus: ZoomFocus::FollowCursor, auto: false, enabled: true, instant: false });
        self.p.zooms.sort_by(|a, b| a.start.total_cmp(&b.start));
        self.select(Sel::Zoom(id), false);
        self.touch("");
    }
    pub fn add_note(&mut self, k: NoteKind, rect: kc_core::Rect) {
        let s = self.src().min(self.p.recording.duration - 0.3).max(0.0);
        let id = self.p.new_id();
        let color = match k { NoteKind::Text => [1.0; 4], NoteKind::Arrow | NoteKind::Box => [0.96, 0.70, 0.17, 1.0], _ => [0.0, 0.0, 0.0, 0.6] };
        self.p.annotations.push(Annotation { id, start: s, end: (s + 3.0).min(self.p.recording.duration), rect, color, kind: k.make() });
        self.select(Sel::Note(id), false);
        self.touch("");
    }
    pub fn set_auto_zooms(&mut self) { if self.p.zoom.auto { let ev = self.ev.clone(); self.p.regenerate_auto_zooms(&ev); } else { self.p.zooms.retain(|z| !z.auto); } }
    /// Cut quiet stretches of the microphone.
    pub fn remove_silence(&mut self, toasts: &mut Toasts) {
        if self.media.mic.is_empty() { toasts.add(Tone::Info, if self.p.recording.mic.is_some() { "The sound is still loading. Try again in a moment." } else { "This recording has no microphone track" }); return; }
        let off = self.p.recording.mic_offset;
        let r: Vec<_> = silent_ranges(&self.media.mic, WAVE_RATE, 0.5, 0.15).into_iter().map(|(a, b)| (a - off, b - off)).collect();
        let saved = self.p.remove_silence(&r);
        if saved > 0.05 { self.touch(""); self.player.t = self.player.t.min(self.dur()); toasts.add(Tone::Good, format!("Removed {saved:.1} s of silence")); } else { toasts.add(Tone::Info, "No long pauses found"); }
    }
    /// Speed up stretches without input, except where someone is talking.
    pub fn speed_idle(&mut self, toasts: &mut Toasts) {
        if self.p.recording.mic.is_some() && self.media.mic.is_empty() { toasts.add(Tone::Info, "The sound is still loading. Try again in a moment."); return; }
        let mut ev = (*self.ev).clone();
        let off = self.p.recording.mic_offset;
        // Speech counts as activity.
        for (a, b) in speech_ranges(&self.media.mic, WAVE_RATE) { let mut t = a; while t < b { ev.scrolls.push(Scroll { t: t - off, x: 0.5, y: 0.5, dx: 0.0, dy: 0.0 }); t += 0.5; } }
        ev.scrolls.sort_by(|a, b| a.t.total_cmp(&b.t));
        let before = self.dur();
        let n = self.p.speed_up_idle(&ev, 2.0, 4.0);
        if n > 0 { self.touch(""); self.player.t = self.player.t.min(self.dur()); toasts.add(Tone::Good, format!("Sped up {n} idle {}, {:.1} s shorter", if n == 1 { "part" } else { "parts" }, before - self.dur())); } else { toasts.add(Tone::Info, "No idle parts longer than 2 s found"); }
    }

    // ---- saving ----
    pub fn save_state(&self) -> &'static str { if self.save_error.lock().unwrap().is_some() { "Not saved" } else if self.saved.load(Ordering::Acquire) == self.rev { if self.rev == 0 { "" } else { "Saved" } } else { "Saving…" } }
    fn autosave(&mut self, jobs: &Jobs, now: f64) {
        if self.saving == self.rev || now - self.dirty_at < 0.8 { return; }
        self.saving = self.rev;
        let (p, d, r, s, er) = (self.p.clone(), self.dir.clone(), self.rev, self.saved.clone(), self.save_error.clone());
        jobs.run("save", move |_| p.save(&d), move |a, x| match x {
            Ok(()) => { s.fetch_max(r, Ordering::AcqRel); *er.lock().unwrap() = None; }
            Err(e) => { if er.lock().unwrap().replace(format!("{e:#}")).is_none() { a.toasts.add(Tone::Bad, format!("Could not save the project: {e:#}")); } }
        });
    }
    pub fn save_now(&mut self) { if self.saved.load(Ordering::Acquire) != self.rev { match self.p.save(&self.dir) { Ok(()) => { self.saved.store(self.rev, Ordering::Release); self.saving = self.rev; *self.save_error.lock().unwrap() = None; } Err(e) => *self.save_error.lock().unwrap() = Some(format!("Could not save the project: {e:#}")) } } }
    pub fn save_result(&self) -> Result<(), String> { match &*self.save_error.lock().unwrap() { Some(e) => Err(e.clone()), None => Ok(()) } }

    // ---- playback ----
    pub fn toggle_play(&mut self) { if self.player.playing { self.player.playing = false; } else { self.player.rate = 1.0; if self.player.t >= self.dur() - 0.02 { self.player.t = 0.0; } self.player.playing = true; } }
    fn tick(&mut self, now: f64) {
        let dt = (now - self.player.last).clamp(0.0, 0.25);
        self.player.last = now;
        let dur = self.dur();
        if self.player.audio_dirty && self.drag.is_none() { self.player.audio_dirty = false; let (p, t) = (&self.p, self.player.t); let s = self.player.sounding; if let Some(a) = &mut self.player.audio { a.update(p); if s { a.play(t); } } }
        let want = self.player.playing && self.player.rate == 1.0;
        if want != self.player.sounding { let t = self.player.t; if let Some(a) = &mut self.player.audio { if want { a.play(t) } else { a.pause() } } self.player.sounding = want; }
        if !self.player.playing { return; }
        let heard = if want { self.player.audio.as_ref().and_then(|a| a.position()) } else { None };
        self.player.t = match heard { Some(t) => t, None => self.player.t + dt * self.player.rate };
        if self.player.t >= dur || self.player.t < 0.0 { self.player.t = self.player.t.clamp(0.0, dur); self.player.playing = false; }
    }
    /// Advance time, refresh the scene and fetch pictures. Returns true while something still moves.
    fn update(&mut self, now: f64) -> bool {
        self.tick(now);
        if self.scene_dirty { self.scene = Scene::new(&self.p, &self.ev); self.scene_dirty = false; }
        self.frame = self.scene.frame(&self.p, self.player.t);
        if !self.player.playing { still(&mut self.frame); }
        let ts = self.frame.t_src;
        let step = 1.5 / self.p.recording.fps.clamp(1.0, 60.0) as f64;
        let m = &mut self.media;
        let mut wait = false;
        if let Some(r) = &mut m.screen { if let Some(f) = r.poll(ts) { m.last = Some(f); } wait |= m.last.as_ref().is_none_or(|f| (f.t - ts).abs() > step) && ts < self.p.recording.duration - 0.1; }
        if let Some(r) = &mut m.webcam { let tc = ts + self.p.recording.webcam_offset; if let Some(f) = r.poll(tc.max(0.0)) { m.last_cam = Some(f); } wait |= m.last_cam.is_none(); }
        self.player.playing || wait
    }
}
thread_local! { static CLOCK: std::cell::Cell<(f64, bool)> = const { std::cell::Cell::new((0.0, false)) }; }

/// Level above which a peak counts as speech: well over the noise floor.
fn speech_level(w: &[f32]) -> f32 {
    if w.is_empty() { return 1.0; }
    let mut s = w.to_vec();
    s.sort_by(f32::total_cmp);
    let (floor, loud) = (s[s.len() / 10], s[s.len() * 95 / 100]);
    (floor * 3.0).clamp(0.015, 0.12).min((floor + loud) / 2.0).max(0.006)
}
/// Spans with sound; gaps under 0.3 s are bridged, clicks under 60 ms ignored.
pub fn speech_ranges(w: &[f32], rate: u32) -> Vec<(f64, f64)> {
    let lv = speech_level(w);
    let r = rate as f64;
    let mut v: Vec<(f64, f64)> = vec![];
    let mut from = None;
    for i in 0..=w.len() {
        let on = i < w.len() && w[i] >= lv;
        match (on, from) { (true, None) => from = Some(i), (false, Some(a)) => { let (a, b) = (a as f64 / r, i as f64 / r); if b - a >= 0.06 { match v.last_mut() { Some(l) if a - l.1 < 0.3 => l.1 = b, _ => v.push((a, b)) } } from = None; } _ => {} }
    }
    v
}
/// Quiet spans at least `min` long after leaving `pad` seconds next to speech.
pub fn silent_ranges(w: &[f32], rate: u32, min: f64, pad: f64) -> Vec<(f64, f64)> {
    let end = w.len() as f64 / rate as f64;
    let sp = speech_ranges(w, rate);
    if sp.is_empty() { return vec![]; } // all quiet: nobody spoke, so there is nothing to trim around
    let mut v = vec![];
    let mut at = 0.0;
    for (i, &(a, b)) in sp.iter().enumerate() { let s = if i == 0 { 0.0 } else { at + pad }; if a - pad - s >= min { v.push((s, a - pad)); } at = b; }
    if end - (at + pad) >= min { v.push((at + pad, end)); }
    v
}

pub fn ui(a: &mut App, ui: &mut Ui) {
    let t = t();
    let full = ui.max_rect();
    let (now, down) = ui.input(|i| (i.time, i.pointer.any_down()));
    CLOCK.with(|c| c.set((now, down)));
    keys(a, ui);
    let Some(e) = &mut a.editor else { return };
    let moving = e.update(now);
    if moving { ui.ctx().request_repaint(); }
    if !a.offline { e.autosave(&a.jobs, now); if e.saved.load(Ordering::Acquire) != e.rev { crate::app::soon(ui.ctx(), 300); } }

    // Panels
    let insp_w = if a.export.open { 344.0 } else { 320.0 + 60.0 };
    let max_tl = (full.height() - 260.0).max(190.0);
    let tl_h = a.settings.timeline_h.clamp(190.0, max_tl);
    let bottom = full.with_min_y(full.max.y - tl_h);
    let top = full.with_max_y(bottom.min.y);
    let side = top.with_min_x(top.max.x - insp_w);
    let mid = top.with_max_x(side.min.x);
    let transport = mid.with_min_y(mid.max.y - 48.0);
    let stage = mid.with_max_y(transport.min.y);
    ui.painter().rect_filled(stage, 0, t.stage);
    for r in [side, transport, bottom] { ui.painter().rect_filled(r, 0, t.panel); }
    ui.painter().hline(mid.x_range(), transport.min.y + 0.5, Stroke::new(1.0, t.line));
    ui.painter().vline(side.min.x + 0.5, side.y_range(), Stroke::new(1.0, t.line));

    preview::ui(a, &mut ui.new_child(egui::UiBuilder::new().id_salt("stage").max_rect(stage)), stage);
    transport_ui(a, &mut ui.new_child(egui::UiBuilder::new().id_salt("transport").max_rect(transport.shrink2(vec2(12.0, 0.0)))));
    let mut s = ui.new_child(egui::UiBuilder::new().id_salt("side").max_rect(side));
    s.set_clip_rect(side);
    if a.export.open { crate::export::ui(a, &mut s, side); } else { inspector::ui(a, &mut s, side); }
    let mut b = ui.new_child(egui::UiBuilder::new().id_salt("timeline").max_rect(bottom));
    b.set_clip_rect(bottom);
    timeline::ui(a, &mut b, bottom);

    // Splitter between preview and timeline
    let sp = Rect::from_min_max(pos2(full.min.x, bottom.min.y - 3.0), pos2(full.max.x, bottom.min.y + 4.0));
    let r = ui.interact(sp, Id::unique("tl-split"), Sense::drag()).on_hover_cursor(egui::CursorIcon::ResizeVertical);
    let an = anim(ui, &r, false);
    ui.painter().hline(full.x_range(), bottom.min.y + 0.5, Stroke::new(1.0 + an.hover, theme::mix(t.line, t.accent, an.hover)));
    if r.dragged() { a.settings.timeline_h = (tl_h - r.drag_delta().y).clamp(190.0, max_tl); }
    if r.drag_stopped() { a.save_settings(); }
    if !down { if let Some(e) = &mut a.editor { if e.grab.is_none() && e.drag.is_none() && ui.input(|i| i.pointer.any_released()) { e.hist.seal(); } } }
}

fn transport_ui(a: &mut App, ui: &mut Ui) {
    let t = t();
    let full = ui.max_rect();
    let Some(e) = &mut a.editor else { return };
    let mut l = ui.new_child(egui::UiBuilder::new().id_salt("l").max_rect(full).layout(egui::Layout::left_to_right(egui::Align::Center)));
    l.spacing_mut().item_spacing.x = 2.0;
    l.add_enabled_ui(e.hist.can_undo(), |ui| if icon_btn(ui, Icon::Undo, "Undo", "Ctrl+Z").clicked() { e.undo(); });
    l.add_enabled_ui(e.hist.can_redo(), |ui| if icon_btn(ui, Icon::Redo, "Redo", "Ctrl+Y").clicked() { e.redo(); });
    let (r, _) = l.allocate_exact_size(vec2(9.0, 20.0), Sense::hover());
    l.painter().vline(r.center().x, r.y_range(), Stroke::new(1.0, t.line_strong));
    let wide = full.width() > 820.0;
    if btn(if wide { "Split" } else { "" }).icon(Icon::Split).ghost().tip("Split at the playhead", "S").show(&mut l).clicked() { e.split(&mut a.toasts); }
    if btn(if wide { "Zoom" } else { "" }).icon(Icon::Zoom).ghost().tip("Add a zoom at the playhead", "Z").show(&mut l).clicked() { let s = e.src(); e.add_zoom(s, &mut a.toasts); }
    let n = btn(if wide { "Annotate" } else { "" }).icon(Icon::Pencil).ghost().on(e.tool.is_some()).tip("Add text, arrows, boxes or blur", "").show(&mut l);
    menu(&n, Id::unique("note-menu"), 180.0, |ui| { ui.spacing_mut().item_spacing.y = 1.0; for (k, n, ic) in NOTE_KINDS { if menu_item(ui, Some(ic), n, "", e.tool == Some(k)).clicked() { e.tool = Some(k); e.sel.clear(); e.player.playing = false; } } });
    let m = btn("").icon(Icon::Wand).ghost().tip("Clean up", "").show(&mut l);
    menu(&m, Id::unique("clean-menu"), 220.0, |ui| {
        ui.spacing_mut().item_spacing.y = 1.0;
        if menu_item(ui, Some(Icon::Silence), "Remove silence", "", false).clicked() { e.remove_silence(&mut a.toasts); }
        if menu_item(ui, Some(Icon::Speed), "Speed up idle parts", "", false).clicked() { e.speed_idle(&mut a.toasts); }
    });
    // Playback, always centred
    let w = 236.0;
    let mut c = ui.new_child(egui::UiBuilder::new().id_salt("c").max_rect(Rect::from_center_size(pos2(full.center().x.max(full.min.x + if wide { 460.0 } else { 330.0 }), full.center().y), vec2(w, 40.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
    c.spacing_mut().item_spacing.x = 2.0;
    if icon_btn(&mut c, Icon::SkipStart, "To the start", "Home").clicked() { e.seek(0.0); }
    let pr = btn("").icon(if e.player.playing { Icon::Pause } else { Icon::Play }).h(34.0).w(44.0).tip(if e.player.playing { "Pause" } else { "Play" }, "Space").show(&mut c);
    if pr.clicked() { e.toggle_play(); }
    if icon_btn(&mut c, Icon::SkipEnd, "To the end", "End").clicked() { let d = e.dur(); e.seek(d); }
    c.add_space(6.0);
    let g = c.painter().layout_no_wrap(clock(e.player.t, true), bold(13.0), t.text);
    let g2 = c.painter().layout_no_wrap(format!("/ {}", clock(e.dur(), true)), font(13.0), t.text3);
    let (r, _) = c.allocate_exact_size(vec2(100.0, 20.0), Sense::hover());
    let x = r.min.x + g.size().x + 5.0;
    c.painter().galley(pos2(r.min.x, r.center().y - g.size().y / 2.0), g, t.text);
    c.painter().galley(pos2(x, r.center().y - g2.size().y / 2.0), g2, t.text3);
    if e.player.playing && e.player.rate != 1.0 { c.label(egui::RichText::new(format!("{}×", e.player.rate)).font(bold(12.0)).color(t.accent_ink)); }
    // Right side
    let mut r = ui.new_child(egui::UiBuilder::new().id_salt("r").max_rect(full).layout(egui::Layout::right_to_left(egui::Align::Center)));
    r.spacing_mut().item_spacing.x = 4.0;
    let mut asp = e.p.frame.aspect;
    let mut o: Vec<(Aspect, String)> = ASPECTS.iter().map(|x| (x.0, x.1.to_owned())).collect();
    if let Aspect::Custom(w, h) = asp { o.push((asp, format!("{w}:{h}"))); }
    if dropdown(&mut r, "aspect", &mut asp, &o, 112.0) { e.p.frame.aspect = asp; e.touch(""); }
}
pub const ASPECTS: [(Aspect, &str); 6] = [(Aspect::Source, "Original"), (Aspect::Wide16x9, "16:9 Wide"), (Aspect::Classic4x3, "4:3 Classic"), (Aspect::Square, "1:1 Square"), (Aspect::Portrait4x5, "4:5 Portrait"), (Aspect::Tall9x16, "9:16 Tall")];

fn keys(a: &mut App, ui: &Ui) {
    let ctx = ui.ctx().clone();
    if a.sheet.is_some() || ctx.text_edit_focused() { return; }
    // Widgets with keyboard focus keep arrows, Space and Enter.
    let held = ctx.memory(|m| m.focused().is_some());
    use egui::Modifiers as M;
    let hit = |m: M, k: Key| ctx.input_mut(|i| i.consume_key(m, k));
    if hit(M::CTRL, Key::E) { a.export.open = !a.export.open; }
    let Some(e) = &mut a.editor else { return };
    let fps = e.p.recording.fps.clamp(1.0, 240.0) as f64;
    if hit(M::CTRL | M::SHIFT, Key::Z) || hit(M::CTRL, Key::Y) { e.redo(); }
    if hit(M::CTRL, Key::Z) { e.undo(); }
    if hit(M::CTRL, Key::A) { e.select_track(); }
    if hit(M::SHIFT, Key::F) { e.view = None; }
    if hit(M::NONE, Key::Delete) || hit(M::NONE, Key::Backspace) { e.delete_selection(&mut a.toasts); }
    if ctx.input(|i| !i.modifiers.any()) {
        if hit(M::NONE, Key::S) { e.split(&mut a.toasts); }
        if hit(M::NONE, Key::Z) { let s = e.src(); e.add_zoom(s, &mut a.toasts); }
        if hit(M::NONE, Key::K) { e.player.playing = false; }
        for (k, dir) in [(Key::J, -1.0), (Key::L, 1.0)] { if hit(M::NONE, k) { let p = &mut e.player; p.rate = if p.playing && p.rate * dir > 0.0 { (p.rate * 2.0).clamp(-8.0, 8.0) } else { dir }; if p.t >= 1e9 { p.t = 0.0; } p.playing = true; } }
        if hit(M::NONE, Key::Escape) { if e.tool.is_some() { e.tool = None; } else if !e.sel.is_empty() { e.sel.clear(); e.show_sel = false; } else if a.export.open { a.export.open = false; } }
    }
    if held { return; }
    if hit(M::NONE, Key::Space) { e.toggle_play(); }
    for (k, d) in [(Key::ArrowLeft, -1.0), (Key::ArrowRight, 1.0)] {
        if hit(M::SHIFT, k) { e.player.playing = false; let t = e.player.t + d; e.seek(t); }
        if hit(M::NONE, k) { e.player.playing = false; let t = e.player.t + d / fps; e.seek(t); }
    }
    if hit(M::NONE, Key::Home) { e.seek(0.0); }
    if hit(M::NONE, Key::End) { let d = e.dur(); e.seek(d); }
}
impl Editor {
    /// Everything on the track of the first selected item, or all zooms.
    fn select_track(&mut self) {
        self.sel = match self.sel.first() {
            Some(Sel::Clip(_)) => self.p.clips.iter().map(|c| Sel::Clip(c.id)).collect(),
            Some(Sel::Note(_)) => self.p.annotations.iter().map(|c| Sel::Note(c.id)).collect(),
            Some(Sel::Caption(_)) => self.p.captions.iter().map(|c| Sel::Caption(c.id)).collect(),
            _ => self.p.zooms.iter().map(|c| Sel::Zoom(c.id)).collect(),
        };
        self.show_sel = true;
    }
}
pub fn same_dir(a: &Option<Editor>, d: &Path) -> bool { a.as_ref().is_some_and(|e| e.dir == d) }

/// A stopped picture shows no motion blur, so text can be read while editing. Exports are not touched.
fn still(f: &mut kc_core::FrameState) { f.prev_camera = f.camera; f.cursor.vx = 0.0; f.cursor.vy = 0.0; }

#[cfg(test)]
mod tests {
    use super::*;
    fn wave(spans: &[(f64, f64)], dur: f64) -> Vec<f32> { (0..(dur * 50.0) as usize).map(|i| { let t = i as f64 / 50.0; if spans.iter().any(|s| t >= s.0 && t < s.1) { 0.4 } else { 0.004 } }).collect() }
    #[test]
    fn silence_keeps_padding() {
        let w = wave(&[(1.0, 2.0), (4.0, 5.0), (5.2, 6.0)], 8.0);
        let s = silent_ranges(&w, 50, 0.5, 0.15);
        let want = [(0.0, 0.85), (2.15, 3.85), (6.15, 8.0)];
        assert_eq!(s.len(), 3, "{s:?}");
        for (a, b) in s.iter().zip(want) { assert!((a.0 - b.0).abs() < 0.03 && (a.1 - b.1).abs() < 0.03, "{a:?} {b:?}"); }
    }
    #[test]
    fn all_quiet_is_left_alone() { assert!(silent_ranges(&wave(&[], 5.0), 50, 0.5, 0.15).is_empty()); assert!(silent_ranges(&[], 50, 0.5, 0.15).is_empty()); }
    fn editor() -> Editor {
        let rec = Recording { duration: 20.0, fps: 60.0, width: 1920, height: 1080, mic: Some("m".into()), ..Default::default() };
        let ev = InputEvents { moves: vec![CursorSample { t: 0.5, x: 0.5, y: 0.5, shape: CursorShape::Arrow }, CursorSample { t: 19.0, x: 0.6, y: 0.5, shape: CursorShape::Arrow }], ..Default::default() };
        Editor::bare(PathBuf::new(), Project::from_recording("t", rec, &ev), ev)
    }
    #[test]
    fn idle_skips_speech() {
        let mut ts = Toasts::default();
        let mut e = editor();
        e.media.mic = Arc::new(wave(&[(1.0, 19.0)], 20.0));
        e.speed_idle(&mut ts);
        assert!((e.dur() - 20.0).abs() < 1e-6, "talking is never sped up, got {}", e.dur());
        let mut e = editor();
        e.media.mic = Arc::new(wave(&[(1.0, 5.0)], 20.0));
        e.speed_idle(&mut ts);
        assert!(e.dur() < 14.0);
        assert!(e.p.clips.iter().filter(|c| c.speed > 1.0).all(|c| c.start > 4.5));
    }
    #[test]
    fn undo_restores_and_prunes_selection() {
        let mut ts = Toasts::default();
        let mut e = editor();
        e.add_zoom(3.0, &mut ts);
        assert_eq!(e.sel.len(), 1);
        e.add_zoom(3.5, &mut ts);
        assert_eq!(e.p.zooms.iter().filter(|z| !z.auto).count(), 1);
        e.player.t = 10.0;
        e.split(&mut ts);
        assert_eq!(e.p.clips.len(), 2);
        e.undo();
        assert_eq!((e.p.clips.len(), e.sel.len()), (1, 0));
        e.undo();
        assert!(e.p.zooms.iter().all(|z| z.auto));
        e.redo(); e.redo();
        assert_eq!(e.p.clips.len(), 2);
        e.sel = e.p.clips.iter().map(|c| Sel::Clip(c.id)).collect();
        e.delete_selection(&mut ts);
        assert_eq!(e.p.clips.len(), 1, "the last clip stays");
    }

    /// Drives the real UI without a GPU or window.
    struct Sim { ctx: egui::Context, a: App, t: f64, rect: Rect }
    impl Sim {
        fn new() -> Self {
            let ctx = egui::Context::default();
            let mut a = App::new(ctx.clone(), None, Default::default(), true);
            let ev = crate::demo::events();
            a.editor = Some(Editor::bare("x".into(), crate::demo::project(&ev), ev));
            a.screen = crate::app::Screen::Editor;
            let mut s = Self { ctx, a, t: 1.0, rect: Rect::from_min_size(pos2(0.0, 0.0), vec2(1440.0, 900.0)) };
            for _ in 0..3 { s.step(vec![]); }
            s
        }
        fn step(&mut self, events: Vec<egui::Event>) {
            self.t += 0.05;
            let i = egui::RawInput { screen_rect: Some(self.rect), max_texture_side: Some(8192), time: Some(self.t), focused: true, events, ..Default::default() };
            let a = &mut self.a;
            let mut o = self.ctx.run_ui(i, |ui| { a.pump(); a.main_ui(ui) });
            o.textures_delta.clear();
        }
        fn e(&mut self) -> &mut Editor { self.a.editor.as_mut().unwrap() }
        fn button(&mut self, p: egui::Pos2, pressed: bool) { self.step(vec![egui::Event::PointerMoved(p)]); self.step(vec![egui::Event::PointerButton { pos: p, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() }]); }
        fn click(&mut self, p: egui::Pos2) { self.button(p, true); self.button(p, false); }
        fn drag(&mut self, a: egui::Pos2, b: egui::Pos2) { self.button(a, true); for i in 1..=8 { self.step(vec![egui::Event::PointerMoved(a + (b - a) * (i as f32 / 8.0))]); } self.button(b, false); }
        fn key(&mut self, key: Key, m: egui::Modifiers) { for pressed in [true, false] { self.step(vec![egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: m }]); } }
        /// Centre of a widget as the last pass placed it.
        fn at(&self, id: Id) -> egui::Pos2 { self.ctx.read_response(id).unwrap_or_else(|| panic!("{id:?} is not on screen")).rect.center() }
    }
    fn tl_id(kind: u8, id: u64) -> Id { Id::unique(("tl", (kind, id), 0usize)) }
    #[test]
    fn dragging_a_zoom_moves_it_in_one_undo_step() {
        let mut s = Sim::new();
        s.e().player.t = 0.2;
        let z = s.e().p.zooms[0].clone();
        s.e().p.zooms.truncate(1); s.e().touch("");
        let p = s.at(tl_id(1, z.id));
        s.drag(p, p + vec2(160.0, 0.0));
        let n = s.e().p.zooms[0].clone();
        assert!(n.start > z.start + 1.0 && !n.auto, "{n:?}");
        assert!(((n.end - n.start) - (z.end - z.start)).abs() < 1e-6);
        s.key(Key::Z, egui::Modifiers::CTRL);
        assert_eq!(s.e().p.zooms[0], z);
        s.key(Key::Y, egui::Modifiers::CTRL);
        assert_eq!(s.e().p.zooms[0], n);
    }
    #[test]
    fn zoom_edges_trim_and_stop_at_neighbours() {
        let mut s = Sim::new();
        let (a, b) = (s.e().p.zooms[0].clone(), s.e().p.zooms[1].clone());
        let r = s.at(tl_id(1, a.id).with(timeline::Part::R as u8));
        s.drag(r, r + vec2(400.0, 0.0));
        let n = s.e().p.zooms[0].clone();
        assert!(n.end <= b.start + 1e-6 && n.start == a.start, "{n:?} {b:?}");
    }
    #[test]
    fn keys_split_delete_and_play() {
        let mut s = Sim::new();
        let n = s.e().p.clips.len();
        s.e().player.t = 2.0;
        s.key(Key::S, Default::default());
        assert_eq!(s.e().p.clips.len(), n + 1);
        s.key(Key::Delete, Default::default());
        assert_eq!(s.e().p.clips.len(), n);
        s.key(Key::Space, Default::default());
        assert!(s.e().player.playing);
        let t = s.e().player.t;
        s.step(vec![]); s.step(vec![]);
        assert!(s.e().player.t > t);
    }
    #[test]
    fn ruler_seeks_and_webcam_snaps_to_corners() {
        let mut s = Sim::new();
        let top = s.rect.max.y - s.a.settings.timeline_h;
        s.click(pos2(900.0, top + 12.0));
        let want = s.e().dur() * (900.0 - 104.0) / (1440.0 - 104.0);
        let t = s.e().player.t;
        assert!((t - want).abs() < 0.6, "{t} {want}");
        // Preview: drag the webcam to the other side.
        assert_eq!(s.e().p.webcam.corner, Corner::BottomRight);
        s.drag(pos2(925.0, 510.0), pos2(140.0, 120.0));
        assert_eq!(s.e().p.webcam.corner, Corner::TopLeft);
    }
    #[test]
    fn dragging_the_picture_moves_the_zoom() {
        let mut s = Sim::new();
        let z = s.e().p.zooms[0].clone();
        s.e().select(Sel::Zoom(z.id), false);
        s.e().player.t = (z.start + z.end) / 2.0 + 0.3;
        s.step(vec![]);
        s.drag(pos2(500.0, 300.0), pos2(700.0, 200.0));
        let ZoomFocus::Fixed { x, y } = s.e().p.zooms[0].focus else { panic!("still following") };
        assert!((0.0..1.0).contains(&x) && (0.0..1.0).contains(&y));
    }
    #[test]
    fn paused_pictures_are_sharp_and_only_the_preview_is() {
        let mut s = Sim::new();
        // Half-way into the first zoom's move.
        let t = s.e().p.zooms[0].start + 0.3;
        s.e().seek(t); s.step(vec![]);
        let out = { let e = s.e(); let t = e.player.t; e.scene.frame(&e.p, t) };
        assert!(out.prev_camera != out.camera, "pick a moment that moves");
        let f = s.e().frame.clone();
        assert!(f.camera == out.camera && f.prev_camera == out.camera && f.cursor.vx == 0.0);
        s.key(Key::Space, Default::default()); s.step(vec![]);
        let (f, on) = (s.e().frame.clone(), s.e().player.playing);
        assert!(on && f.prev_camera != f.camera);
    }
    #[test]
    fn every_tab_and_sheet_draws() {
        let mut s = Sim::new();
        for t in [Tab::Looks, Tab::Background, Tab::Frame, Tab::Zoom, Tab::Cursor, Tab::Keys, Tab::Webcam, Tab::Captions, Tab::Audio] { s.e().tab = t; s.step(vec![]); s.step(vec![]); }
        s.a.export.open = true; s.step(vec![]);
        for (w, h) in [(1000.0, 640.0), (2200.0, 640.0), (160.0, 28.0), (0.0, 0.0), (400.0, 300.0)] { s.rect.max = pos2(w, h); for o in [false, true] { s.a.export.open = o; s.step(vec![]); s.step(vec![]); } }
        for v in [crate::app::Screen::Library, crate::app::Screen::Studio] { s.a.screen = v; s.step(vec![]); s.step(vec![]); }
    }

    /// The whole path with real files: open a project, load media, compose, export. Needs ffmpeg and a GPU.
    #[test]
    #[ignore]
    fn opens_and_exports_a_real_project() {
        let dir = std::env::temp_dir().join(format!("kc-app-{}.kustcast", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ff = |a: &[&str]| assert!(std::process::Command::new(kc_render::ffmpeg_path().unwrap()).args(["-v", "error", "-y"]).args(a).current_dir(&dir).status().unwrap().success());
        ff(&["-f", "lavfi", "-i", "testsrc2=s=1280x720:r=30:d=6", "-pix_fmt", "yuv420p", "screen.mp4"]);
        ff(&["-f", "lavfi", "-i", "sine=f=300:d=6,volume='lt(mod(t,3),1.5)':eval=frame", "-ar", "48000", "mic.wav"]);
        let rec = Recording { video: "screen.mp4".into(), width: 1280, height: 720, fps: 30.0, duration: 6.0, mic: Some("mic.wav".into()), ..Default::default() };
        let mut ev = crate::demo::events();
        ev.clicks.truncate(1); ev.keys.clear(); ev.moves.retain(|m| m.t < 6.0); ev.markers.clear();
        crate::recorder::save_project(&dir, "Real", rec, &ev, None, &Default::default()).unwrap();

        let ctx = egui::Context::default();
        let (d, q) = kc_render::headless().unwrap();
        let r = Arc::new(egui::mutex::RwLock::new(eframe::egui_wgpu::Renderer::new(&d, eframe::wgpu::TextureFormat::Rgba8Unorm, Default::default())));
        let mut a = App::new(ctx.clone(), Some(crate::app::Gpu::new(d, q, r)), Default::default(), true);
        a.open_project(dir.clone());
        let mut s = Sim { ctx, a, t: 1.0, rect: Rect::from_min_size(pos2(0.0, 0.0), vec2(1440.0, 900.0)) };
        let wait = |s: &mut Sim, what: &str, ok: &dyn Fn(&App) -> bool| { let t0 = std::time::Instant::now(); while !ok(&s.a) { assert!(t0.elapsed().as_secs() < 60, "timed out: {what}; toasts {:?}; export {:?}", s.a.toasts.texts(), s.a.export.failed); s.step(vec![]); std::thread::sleep(std::time::Duration::from_millis(10)); } };
        wait(&mut s, "opening", &|a| a.editor.is_some());
        wait(&mut s, "media", &|a| a.editor.as_ref().is_some_and(|e| e.media.last.is_some() && !e.media.mic.is_empty() && e.media.strip.len() >= 4 && e.tex.is_some()));
        assert!(s.e().gpu_error.is_none() && s.e().media.error.is_none());
        s.e().seek(3.0);
        wait(&mut s, "seek", &|a| a.editor.as_ref().unwrap().media.last.as_ref().is_some_and(|f| (f.t - 3.0).abs() < 0.1));
        let before = s.e().dur();
        { let mut t = Toasts::default(); s.e().remove_silence(&mut t); }
        assert!(s.e().dur() < before - 1.0, "{} {}", s.e().dur(), before);
        s.a.export.aim(&dir, "out", 720, 30);
        crate::export::start(&mut s.a);
        // Editing goes on meanwhile.
        s.e().p.frame.radius = 30.0; s.e().touch("frame.radius");
        wait(&mut s, "export", &|a| a.export.done.is_some() || a.export.failed.is_some());
        assert_eq!(s.a.export.failed, None);
        let out = dir.join("out.mp4");
        let mut v = VideoReader::open(&out, 30.0, 720).unwrap();
        let f = v.wait(1.0).unwrap();
        assert_eq!((f.width, f.height), (1280, 720));
        drop(v);
        let Sim { mut a, .. } = s;
        a.close_editor();
        assert_eq!(Project::load(&dir).unwrap().0.frame.radius, 30.0);
        drop(a);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A hidden copy of a local page, scripted and recorded through the app's own code. Needs Chrome or Edge, ffmpeg and a GPU.
    #[test]
    #[ignore]
    fn studio_script_becomes_a_project() {
        crate::platform::keep_com_alive();
        let dir = std::env::temp_dir().join(format!("kc-app-studio-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let page = dir.join("page.html");
        std::fs::write(&page, "<title>Test page</title><body style='background:#eef'><button onclick=\"document.body.style.background='#fc8'\">Go</button><input aria-label=Name>").unwrap();
        let mut s = Sim::new();
        s.a.settings.save_dir = dir.join("out");
        s.a.close_editor();
        s.a.screen = crate::app::Screen::Studio;
        let script: kc_studio::Script = serde_json::from_value(serde_json::json!({ "name": "Tour", "url": page, "width": 1280, "height": 720, "steps": [
            { "do": "say", "text": "Here is the page", "seconds": 1 }, { "do": "click", "on": "Go" }, { "do": "wait", "seconds": 1 }] })).unwrap();
        crate::studio::launch(&mut s.a, Some((script, true)));
        let t0 = std::time::Instant::now();
        let mut live = false;
        while s.a.editor.is_none() { assert!(t0.elapsed().as_secs() < 90, "toasts {:?}", s.a.toasts.texts()); s.step(vec![]); live |= s.a.studio.tex.is_some(); std::thread::sleep(std::time::Duration::from_millis(15)); }
        let texts: Vec<String> = s.a.toasts.texts().iter().map(|t| t.to_string()).collect();
        let e = s.e();
        assert!(e.p.captions.iter().any(|c| c.text == "Here is the page"), "{:?} {texts:?}", e.p.captions);
        assert_eq!(e.ev.clicks.len(), 1);
        assert!(e.p.recording.duration > 2.0 && live, "{} {live} {texts:?}", e.p.recording.duration);
        let Sim { mut a, .. } = s;
        a.close_editor(); crate::studio::close(&mut a); a.studio.shutdown(); drop(a);
        std::thread::sleep(std::time::Duration::from_secs(3));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A project recorded by Kustcast itself: KUSTCAST_TEST_PROJECT names a folder, which is copied and left alone.
    #[test]
    #[ignore]
    fn a_recorded_project_end_to_end() {
        let js = |p: &Project| serde_json::to_value(p).unwrap();
        let Some(src) = std::env::var_os("KUSTCAST_TEST_PROJECT").map(PathBuf::from) else { return };
        let dir = std::env::temp_dir().join(format!("kc-app-real-{}.kustcast", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for f in std::fs::read_dir(&src).unwrap().flatten() { std::fs::copy(f.path(), dir.join(f.file_name())).unwrap(); }
        let ctx = egui::Context::default();
        let (d, q) = kc_render::headless().unwrap();
        let r = Arc::new(egui::mutex::RwLock::new(eframe::egui_wgpu::Renderer::new(&d, eframe::wgpu::TextureFormat::Rgba8Unorm, Default::default())));
        let mut a = App::new(ctx.clone(), Some(crate::app::Gpu::new(d, q, r)), Default::default(), true);
        a.open_project(dir.clone());
        let mut s = Sim { ctx, a, t: 1.0, rect: Rect::from_min_size(pos2(0.0, 0.0), vec2(1440.0, 900.0)) };
        let wait = |s: &mut Sim, what: &str, ok: &dyn Fn(&App) -> bool| { let t0 = std::time::Instant::now(); while !ok(&s.a) { assert!(t0.elapsed().as_secs() < 90, "timed out: {what}; {:?} {:?}", s.a.toasts.texts(), s.a.export.failed); s.step(vec![]); std::thread::sleep(std::time::Duration::from_millis(8)); } };
        wait(&mut s, "opening", &|a| a.editor.as_ref().is_some_and(|e| e.media.last.is_some() && e.tex.is_some() && e.media.strip.len() > 3));
        let first = s.e().p.clone();
        println!("{} x {}, {:.1} s, {} zooms, {} clicks", first.recording.width, first.recording.height, s.e().dur(), first.zooms.len(), s.e().ev.clicks.len());

        // Play for a second and count new pictures.
        s.key(Key::Space, Default::default());
        let (t0, mut frames, mut seen, mut slow) = (std::time::Instant::now(), 0, -1.0, 0.0f32);
        while t0.elapsed().as_secs_f32() < 1.5 {
            let k = std::time::Instant::now(); s.step(vec![]); slow = slow.max(k.elapsed().as_secs_f32());
            let t = s.e().media.last.as_ref().unwrap().t; if t != seen { seen = t; frames += 1; }
            std::thread::sleep(std::time::Duration::from_millis(4));
        }
        s.key(Key::Space, Default::default());
        println!("played {frames} pictures in 1.5 s, slowest pass {:.1} ms", slow * 1e3);
        assert!(!s.e().player.playing && frames > 15);

        // Edit: split, delete, add a zoom, a look; undo all, redo all.
        let at = s.e().dur() * 0.5; s.e().seek(at);
        s.key(Key::S, Default::default());
        assert_eq!(s.e().p.clips.len(), first.clips.len() + 1);
        s.key(Key::Delete, Default::default());
        s.e().p.frame.radius = 33.0; s.e().touch("frame.radius");
        let edited = s.e().p.clone();
        assert!(edited.output_duration() < first.output_duration());
        for _ in 0..3 { s.key(Key::Z, egui::Modifiers::CTRL); }
        assert_eq!(js(&s.e().p), js(&first));
        for _ in 0..3 { s.key(Key::Y, egui::Modifiers::CTRL); }
        assert_eq!(js(&s.e().p), js(&edited));

        // Export, and change the length meanwhile: the file must follow the snapshot.
        s.a.export.aim(&dir, "out", 1080, 30);
        s.e().save_now();
        crate::export::start(&mut s.a);
        s.key(Key::Z, egui::Modifiers::CTRL); s.key(Key::Z, egui::Modifiers::CTRL);
        wait(&mut s, "export", &|a| a.export.done.is_some() || a.export.failed.is_some());
        assert_eq!(s.a.export.failed, None);
        let o = std::process::Command::new(kc_render::ffmpeg_path().unwrap().with_file_name("ffprobe.exe")).args(["-v", "error", "-show_entries", "stream=codec_name,width,height:format=duration", "-of", "csv=p=0"]).arg(dir.join("out.mp4")).output().unwrap();
        let o = String::from_utf8_lossy(&o.stdout).into_owned();
        println!("exported {}", o.replace(['\r', '\n'], " "));
        let len: f64 = o.trim().lines().last().unwrap().trim().parse().unwrap();
        assert!((len - edited.output_duration()).abs() < 0.15, "{len} {}", edited.output_duration());
        let Sim { mut a, .. } = s;
        let want = a.editor.as_ref().unwrap().p.clone();
        a.close_editor();
        assert_eq!(js(&Project::load(&dir).unwrap().0), js(&want));
        drop(a);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
