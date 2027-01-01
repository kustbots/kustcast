//! Turns a project into what one output frame looks like. Deterministic: preview and export share it.
use crate::{events::*, motion::*, project::*};

/// `x,y` = point of the video (normalised, after crop is ignored) at the view centre. `scale` 1 = whole frame.
/// With a crop, `x,y` are still in full-video units, "whole frame" means the crop rectangle, and the view
/// (`crop.w/scale` by `crop.h/scale`) never leaves it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera { pub x: f32, pub y: f32, pub scale: f32 }
impl Default for Camera { fn default() -> Self { Self { x: 0.5, y: 0.5, scale: 1.0 } } }

#[derive(Clone, Copy, Debug, Default)]
pub struct CursorState {
    pub x: f32, pub y: f32, pub shape: CursorShape,
    /// Multiplier from click bounce. Style size is not included.
    pub scale: f32,
    pub rotation: f32, // radians, from sway
    pub opacity: f32,
    /// Normalised units per second.
    pub vx: f32, pub vy: f32,
}
#[derive(Clone, Copy, Debug)]
pub struct ActiveClick { pub x: f32, pub y: f32, pub progress: f32, pub button: MouseButton, pub seed: u32 }
#[derive(Clone, Debug)]
pub struct ActiveKeys { pub keys: Vec<String>, pub opacity: f32, pub progress: f32 }
#[derive(Clone, Debug)]
pub struct ActiveCaption { pub index: usize, pub progress_in: f32, pub opacity: f32, pub word: Option<usize> }

#[derive(Clone, Debug, Default)]
pub struct FrameState {
    pub t_out: f64,
    pub t_src: f64,
    pub clip: usize,
    pub camera: Camera,
    /// Camera one output frame (1/60 s) earlier, for motion blur. Equal to `camera` right after a cut.
    pub prev_camera: Camera,
    /// 0..1 how zoomed in we are, for webcam shrink and tilt.
    pub zoom_amount: f32,
    pub cursor: CursorState,
    /// Recent smoothed positions, newest first, for trails.
    pub trail: Vec<(f32, f32)>,
    pub clicks: Vec<ActiveClick>,
    pub keys: Option<ActiveKeys>,
    pub caption: Option<ActiveCaption>,
    /// (index into project.annotations, opacity)
    pub annotations: Vec<(usize, f32)>,
}

/// How long a pointer takes to sink before a click, so that it is fully pressed as the click lands.
const PRESS_IN: f64 = 0.07;
const PRESS_OUT: f64 = 0.8;
const MAX_ACTIVE_CLICKS: usize = 32;

/// A click placed on the output timeline.
#[derive(Clone, Copy, Debug)]
struct OutClick { t: f64, up: f64, x: f32, y: f32, button: MouseButton, seed: u32, run0: f64, run1: f64 }

/// Precomputed tracks. Rebuild after the project or events change; must stay cheap (<10 ms per 10 min).
pub struct Scene {
    tl: Timeline,
    cursor: CursorTrack,
    camera: CameraTrack,
    clicks: Vec<OutClick>,
    keys: Vec<(f64, Vec<String>)>,
    captions: Ranges,
    annotations: Ranges,
    /// Output time at which the pointer starts gliding home, and where home is (x, y, opacity).
    home: Option<(f64, f64, f64, f64)>,
}
impl Scene {
    pub fn new(project: &Project, events: &InputEvents) -> Self {
        let tl = Timeline::new(&project.clips);
        let cursor = CursorTrack::new(events, project.cursor.smoothing, project.recording.duration);
        let camera = CameraTrack::new(project, events, &tl, &cursor);

        let mut src_clicks: Vec<(usize, &Click)> = events.clicks.iter().enumerate().filter(|(_, c)| c.t.is_finite() && c.x.is_finite() && c.y.is_finite()).collect();
        src_clicks.sort_by(|a, b| a.1.t.total_cmp(&b.1.t));
        let mut src_keys: Vec<&KeyPress> = events.keys.iter().filter(|k| k.t.is_finite() && shown(k, project.keys.shortcuts_only)).collect();
        src_keys.sort_by(|a, b| a.t.total_cmp(&b.t));
        let (mut clicks, mut keys) = (Vec::new(), Vec::new());
        for s in &tl.segs {
            let out = |t: f64| s.t0 + (t.min(s.src_end) - s.src) / s.speed;
            let from = src_clicks.partition_point(|c| c.1.t < s.src);
            for &(i, c) in src_clicks[from..].iter().take_while(|c| c.1.t < s.src_end) {
                let up = if c.up_t.is_finite() { c.up_t.max(c.t) } else { c.t };
                clicks.push(OutClick { t: out(c.t), up: out(up).max(out(c.t) + 0.05), x: c.x, y: c.y, button: c.button, seed: (i as u32 + 1).wrapping_mul(0x9E37_79B1), run0: s.run0, run1: s.run1 });
            }
            if project.keys.enabled {
                let from = src_keys.partition_point(|k| k.t < s.src);
                keys.extend(src_keys[from..].iter().take_while(|k| k.t < s.src_end).map(|k| (out(k.t), k.keys.clone())));
            }
        }

        let captions = if project.caption_style.enabled { Ranges::new(project.captions.iter().enumerate().map(|(i, c)| (c.start, c.end, i))) } else { Ranges::default() };
        let annotations = Ranges::new(project.annotations.iter().enumerate().map(|(i, a)| (a.start, a.end, i)));
        let mut scene = Scene { tl, cursor, camera, clicks, keys, captions, annotations, home: None };
        if project.cursor.loop_back && !scene.cursor.is_empty() {
            // Leave only once the last click is done, so the pointer is still on it when it lands.
            let end = scene.tl.end;
            let free = scene.clicks.last().map_or(end, |c| end - c.up - 0.1);
            let glide = free.min(0.8).min(end * 0.3);
            if glide >= 0.15 {
                let (_, src) = scene.tl.source(0.0);
                let p = scene.cursor.pos(src);
                scene.home = Some((end - glide, p.0, p.1, scene.cursor_opacity(project, 0.0)));
            }
        }
        scene
    }

    pub fn frame(&self, project: &Project, t_out: f64) -> FrameState {
        let t = if t_out.is_finite() { t_out.max(0.0) } else { 0.0 };
        let (clip, t_src) = self.tl.source(t);
        let (camera, prev_camera) = self.camera.at(t);
        let full = (project.zoom.scale - 1.0).max(0.2);
        let (speed, run0, run1) = self.tl.seg(t).map_or((1.0, 0.0, 0.0), |s| (s.speed, s.run0, s.run1));
        FrameState {
            t_out, t_src, clip, camera, prev_camera,
            zoom_amount: ((camera.scale - 1.0) / full).clamp(0.0, 1.0),
            cursor: self.cursor_state(project, t, t_src, run0, run1),
            trail: self.trail(project, t, run0),
            clicks: self.active_clicks(project, t),
            keys: self.active_keys(project, t),
            caption: self.active_caption(project, t_src, speed),
            annotations: self.active_annotations(project, t_src, speed),
        }
    }

    fn cursor_pos(&self, t: f64) -> (f64, f64) {
        let p = self.cursor.pos(self.tl.source(t).1);
        match self.home {
            Some((from, x, y, _)) if t > from => { let k = smoothstep((t - from) / (self.tl.end - from)); (p.0 + (x - p.0) * k, p.1 + (y - p.1) * k) }
            _ => p,
        }
    }
    fn cursor_opacity(&self, project: &Project, t: f64) -> f64 {
        if project.recording.cursor_in_video { return 0.0; }
        let c = &project.cursor;
        let o = self.cursor.opacity(self.tl.source(t).1, c.hide_when_idle.then_some(c.idle_after));
        match self.home {
            Some((from, _, _, first)) if t > from => o + (first - o) * smoothstep((t - from) / (self.tl.end - from)),
            _ => o,
        }
    }
    fn cursor_state(&self, project: &Project, t: f64, src: f64, run0: f64, run1: f64) -> CursorState {
        let (x, y) = self.cursor_pos(t);
        let (a, b) = ((t - 1.0 / 120.0).max(run0), (t + 1.0 / 120.0).min(run1 - 1e-9));
        let (vx, vy) = if b - a > 1e-4 {
            let (p, q) = (self.cursor_pos(a), self.cursor_pos(b));
            ((q.0 - p.0) / (b - a), (q.1 - p.1) / (b - a))
        } else { (0.0, 0.0) };
        // Sum the recent presses so that quick double clicks blend instead of popping.
        let k = self.clicks.partition_point(|c| c.t - PRESS_IN <= t);
        let press: f64 = self.clicks[k.saturating_sub(6)..k].iter().filter(|c| t >= c.run0 && t < c.run1).map(|c| {
            if t < c.t { smoothstep(1.0 - (c.t - t) / PRESS_IN) } else if t <= c.up { 1.0 } else {
                let s = t - c.up;
                if s >= PRESS_OUT { 0.0 } else { (-8.0 * s).exp() * (14.0 * s).cos() * (1.0 - s / PRESS_OUT) }
            }
        }).sum();
        CursorState {
            x: x as f32, y: y as f32, shape: self.cursor.shape(src),
            scale: 1.0 - 0.3 * project.cursor.click_bounce.clamp(0.0, 1.5) * press.clamp(-0.5, 1.0) as f32,
            rotation: 0.45 * project.cursor.sway.clamp(0.0, 2.0) * self.cursor.lean(src) as f32,
            opacity: self.cursor_opacity(project, t).clamp(0.0, 1.0) as f32,
            vx: vx as f32, vy: vy as f32,
        }
    }
    fn trail(&self, project: &Project, t: f64, run0: f64) -> Vec<(f32, f32)> {
        if project.cursor.trail == CursorTrail::None || self.cursor.is_empty() { return vec![]; }
        let t = t.min(self.tl.end);
        (0..24).map(|i| t - i as f64 / 60.0).take_while(|&t| t >= run0).map(|t| { let p = self.cursor_pos(t); (p.0 as f32, p.1 as f32) }).collect()
    }
    fn active_clicks(&self, project: &Project, t: f64) -> Vec<ActiveClick> {
        let len = project.cursor.effect_duration.max(0.05);
        let k = self.clicks.partition_point(|c| c.t <= t);
        let mut v: Vec<ActiveClick> = self.clicks[..k].iter().rev().take_while(|c| t - c.t < len).filter(|c| t < c.run1).take(MAX_ACTIVE_CLICKS)
            .map(|c| ActiveClick { x: c.x, y: c.y, progress: ((t - c.t) / len) as f32, button: c.button, seed: c.seed }).collect();
        v.reverse();
        v
    }
    fn active_keys(&self, project: &Project, t: f64) -> Option<ActiveKeys> {
        let len = project.keys.duration.max(0.1);
        let k = self.keys.partition_point(|k| k.0 <= t).checked_sub(1)?;
        let since = t - self.keys[k].0;
        if since >= len { return None; }
        // Take over from a chip that is still up rather than blinking.
        let taking_over = k > 0 && self.keys[k].0 - self.keys[k - 1].0 < len;
        let fade_in = if taking_over { 1.0 } else { smoothstep(since / (0.12f64).min(len / 2.0)) };
        let fade_out = smoothstep((len - since) / (0.25f64).min(len / 2.0));
        Some(ActiveKeys { keys: self.keys[k].1.clone(), opacity: fade_in.min(fade_out) as f32, progress: (since / len) as f32 })
    }
    fn active_caption(&self, project: &Project, src: f64, speed: f64) -> Option<ActiveCaption> {
        let (start, end, index) = self.captions.at(src).next()?;
        let c = project.captions.get(index)?;
        let still = project.caption_style.anim == CaptionAnim::None;
        Some(ActiveCaption {
            index,
            progress_in: if still { 1.0 } else { ((src - start) / speed / 0.25).clamp(0.0, 1.0) as f32 },
            opacity: if still { 1.0 } else { fade(src, start, end, speed, 0.12) },
            word: c.words.partition_point(|w| w.start <= src).checked_sub(1),
        })
    }
    fn active_annotations(&self, project: &Project, src: f64, speed: f64) -> Vec<(usize, f32)> {
        let mut v: Vec<(usize, f32)> = self.annotations.at(src).filter(|r| r.2 < project.annotations.len()).map(|(a, b, i)| (i, fade(src, a, b, speed, 0.18))).collect();
        v.sort_by_key(|a| a.0); // project order is drawing order
        v
    }
}

/// Opacity of something shown from `a` to `b` (source time), fading over `len` output seconds.
fn fade(src: f64, a: f64, b: f64, speed: f64, len: f64) -> f32 {
    let len = len.min((b - a) / speed / 2.0).max(1e-6);
    smoothstep((src - a).min(b - src) / speed / len) as f32
}

fn shown(k: &KeyPress, shortcuts_only: bool) -> bool {
    if k.text_entry || k.keys.is_empty() { return false; }
    let strip = |s: &str| { let s = s.to_ascii_lowercase(); s.trim_start_matches("left").trim_start_matches("right").trim().to_string() };
    let command = |s: &str| matches!(strip(s).as_str(), "ctrl" | "control" | "alt" | "altgr" | "win" | "windows" | "meta" | "super" | "cmd");
    let modifier = |s: &str| command(s) || strip(s) == "shift";
    let function = |s: &str| s.len() > 1 && s.starts_with(['F', 'f']) && s[1..].parse::<u8>().is_ok();
    if k.keys.iter().all(|s| modifier(s)) { return false; }
    !shortcuts_only || k.keys.iter().any(|s| command(s) || function(s))
}
