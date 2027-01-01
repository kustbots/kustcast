//! The project file. A project is a folder `<name>.kustcast/` holding project.json, events.json and media.
//! Everything placed on the timeline (zooms, annotations, captions) is in SOURCE time, so cutting or
//! re-speeding clips never moves it relative to the footage.
use crate::events::{InputEvents, Rect};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub type Color = [f32; 4]; // straight-alpha sRGB, 0..1

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Recording {
    pub video: String, // file names relative to the project folder
    pub width: u32,
    pub height: u32,
    pub fps: f32,
    pub duration: f64,
    pub dpi_scale: f32,
    pub source_name: String,
    pub mic: Option<String>,
    pub system_audio: Option<String>,
    pub webcam: Option<String>,
    /// Add to a source time to get that track's own time.
    pub mic_offset: f64,
    pub system_offset: f64,
    pub webcam_offset: f64,
    /// True when the OS cursor is already baked into the video (imported files): do not draw ours.
    pub cursor_in_video: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Clip { pub id: u64, pub start: f64, pub end: f64, pub speed: f64, pub muted: bool }

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum ZoomFocus { FollowCursor, Fixed { x: f32, y: f32 } }

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Zoom { pub id: u64, pub start: f64, pub end: f64, pub scale: f32, pub focus: ZoomFocus, pub auto: bool, pub enabled: bool, /// Cut straight to the zoom with no animation.
    pub instant: bool }

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ZoomSettings {
    pub auto: bool,
    pub scale: f32,
    /// Seconds the camera begins moving BEFORE the click, so it arrives as the click lands.
    pub lead: f64,
    pub hold: f64,
    /// Clicks closer than this join one zoom.
    pub merge_gap: f64,
    pub transition: f64,
    /// 0 lazy .. 1 tight.
    pub follow: f32,
    /// Fraction of the view the cursor can roam before the camera follows.
    pub dead_zone: f32,
    pub zoom_on_typing: bool,
}
impl Default for ZoomSettings { fn default() -> Self { Self { auto: true, scale: 2.0, lead: 0.45, hold: 1.6, merge_gap: 2.5, transition: 0.8, follow: 0.5, dead_zone: 0.35, zoom_on_typing: true } } }

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Background {
    Transparent,
    Solid(Color),
    Gradient { stops: Vec<(f32, Color)>, angle: f32 },
    /// Animated procedural mesh gradient; four colours, speed 0 = still.
    Mesh { colors: [Color; 4], speed: f32 },
    /// Absolute path, or a name relative to the project folder.
    Image { path: String, blur: f32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Aspect { Source, Wide16x9, Tall9x16, Square, Classic4x3, Portrait4x5, Custom(u32, u32) }

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum WindowFrame { None, MacDark, MacLight, WindowsDark, Browser }

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FrameStyle {
    pub background: Background,
    pub aspect: Aspect,
    pub padding: f32, // fraction of the shorter canvas side, 0..0.3
    pub radius: f32,  // px at 1080p canvas height
    pub shadow: f32,  // 0..1
    pub border: f32,  // px at 1080p
    pub border_color: Color,
    pub crop: Rect,
    pub window_frame: WindowFrame,
    pub title: String,
    /// 0..1 camera motion blur.
    pub motion_blur: f32,
    /// Degrees of 3D tilt towards the cursor while zoomed. 0 = off.
    pub tilt: f32,
}
impl Default for FrameStyle { fn default() -> Self { Self {
    background: Background::Mesh { colors: [[0.36, 0.20, 0.95, 1.0], [0.95, 0.35, 0.55, 1.0], [0.10, 0.55, 0.95, 1.0], [0.07, 0.06, 0.18, 1.0]], speed: 0.0 },
    aspect: Aspect::Wide16x9, padding: 0.07, radius: 14.0, shadow: 0.6, border: 1.0, border_color: [1.0, 1.0, 1.0, 0.12],
    crop: Rect { x: 0.0, y: 0.0, w: 1.0, h: 1.0 }, window_frame: WindowFrame::None, title: String::new(), motion_blur: 0.4, tilt: 0.0 } } }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CursorTheme { MacDark, MacLight, Windows, Dot, Ring, Neon, Hand, Hidden }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClickEffect { None, Ripple, DoubleRing, Burst, Spotlight, Pulse, Confetti, Shockwave }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CursorTrail { None, Fade, Comet, Sparkle }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClickSound { None, Soft, Mechanical, Pop }

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CursorStyle {
    pub theme: CursorTheme,
    pub size: f32, // 1.0 = normal
    /// 0 raw .. 1 very smooth. Always passes exactly through click positions at click time.
    pub smoothing: f32,
    pub constant_size: bool, // do not grow with zoom
    pub hide_when_idle: bool,
    pub idle_after: f64,
    pub click_bounce: f32,
    pub sway: f32,
    pub motion_blur: f32,
    pub trail: CursorTrail,
    /// Darken everything except a circle round the cursor, 0..1.
    pub spotlight: f32,
    pub effect: ClickEffect,
    pub effect_color: Color,
    pub effect_size: f32,
    pub effect_duration: f64,
    pub click_sound: ClickSound,
    pub click_volume: f32,
    /// Return to the first position at the end, for looping GIFs.
    pub loop_back: bool,
}
impl Default for CursorStyle { fn default() -> Self { Self { theme: CursorTheme::MacDark, size: 1.6, smoothing: 0.5, constant_size: false, hide_when_idle: true, idle_after: 2.5, click_bounce: 0.6, sway: 0.25, motion_blur: 0.4, trail: CursorTrail::None, spotlight: 0.0, effect: ClickEffect::Ripple, effect_color: [1.0, 1.0, 1.0, 0.9], effect_size: 1.0, effect_duration: 0.55, click_sound: ClickSound::None, click_volume: 0.5, loop_back: false } } }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Corner { TopLeft, TopRight, BottomLeft, BottomRight }

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WebcamStyle { pub enabled: bool, pub corner: Corner, pub size: f32, /// 0 square .. 1 circle
    pub roundness: f32, pub mirror: bool, pub shadow: f32, pub margin: f32, /// Shrink while the camera is zoomed in.
    pub shrink_on_zoom: bool }
impl Default for WebcamStyle { fn default() -> Self { Self { enabled: true, corner: Corner::BottomRight, size: 0.24, roundness: 1.0, mirror: true, shadow: 0.5, margin: 0.03, shrink_on_zoom: true } } }

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct KeyOverlay { pub enabled: bool, pub size: f32, pub duration: f64, pub shortcuts_only: bool, pub at_top: bool }
impl Default for KeyOverlay { fn default() -> Self { Self { enabled: true, size: 1.0, duration: 1.4, shortcuts_only: true, at_top: false } } }

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CaptionWord { pub start: f64, pub end: f64, pub text: String }
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Caption { pub id: u64, pub start: f64, pub end: f64, pub text: String, pub words: Vec<CaptionWord> }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CaptionAnim { None, Fade, Rise, Pop, Karaoke }
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CaptionStyle { pub enabled: bool, pub size: f32, pub color: Color, pub highlight: Color, pub background: Color, pub anim: CaptionAnim, /// 0 top .. 1 bottom
    pub y: f32 }
impl Default for CaptionStyle { fn default() -> Self { Self { enabled: true, size: 1.0, color: [1.0; 4], highlight: [1.0, 0.82, 0.25, 1.0], background: [0.0, 0.0, 0.0, 0.65], anim: CaptionAnim::Fade, y: 0.9 } } }

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum AnnotationKind {
    Text { text: String, size: f32 },
    /// From the rect's top-left to its bottom-right (w/h may be negative).
    Arrow { thickness: f32 },
    Box { thickness: f32, filled: bool },
    Highlight,            // dim everything outside the rect
    Blur { strength: f32 },
    Pixelate { strength: f32 },
}
/// `rect` is normalised to the source video, so annotations stick to the content through zooms.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Annotation { pub id: u64, pub start: f64, pub end: f64, pub rect: Rect, pub color: Color, pub kind: AnnotationKind }

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioSettings { pub mic_gain: f32, pub system_gain: f32, pub denoise: bool, pub normalize: bool, pub music: Option<String>, pub music_gain: f32, /// Lower music while the mic is speaking.
    pub duck: bool }
impl Default for AudioSettings { fn default() -> Self { Self { mic_gain: 1.0, system_gain: 1.0, denoise: false, normalize: true, music: None, music_gain: 0.25, duck: true } } }

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Project {
    pub version: u32,
    pub name: String,
    pub recording: Recording,
    pub clips: Vec<Clip>,
    pub zooms: Vec<Zoom>,
    pub zoom: ZoomSettings,
    pub frame: FrameStyle,
    pub cursor: CursorStyle,
    pub webcam: WebcamStyle,
    pub keys: KeyOverlay,
    pub captions: Vec<Caption>,
    pub caption_style: CaptionStyle,
    pub annotations: Vec<Annotation>,
    pub audio: AudioSettings,
    pub next_id: u64,
}
impl Default for Project { fn default() -> Self { Self { version: 1, name: "Untitled".into(), recording: Default::default(), clips: vec![], zooms: vec![], zoom: Default::default(), frame: Default::default(), cursor: Default::default(), webcam: Default::default(), keys: Default::default(), captions: vec![], caption_style: Default::default(), annotations: vec![], audio: Default::default(), next_id: 1 } } }

impl Project {
    /// New project over a finished recording: one clip covering everything, auto zooms generated.
    pub fn from_recording(name: &str, recording: Recording, events: &InputEvents) -> Self {
        let mut p = Project { name: name.into(), recording, ..Default::default() };
        let id = p.new_id();
        p.clips.push(Clip { id, start: 0.0, end: p.recording.duration, speed: 1.0, muted: false });
        if p.zoom.auto { p.regenerate_auto_zooms(events); }
        p
    }
    pub fn new_id(&mut self) -> u64 { let id = self.next_id; self.next_id += 1; id }
    /// Replaces zooms flagged `auto`; zooms the user made or edited (auto = false) stay.
    pub fn regenerate_auto_zooms(&mut self, events: &InputEvents) {
        self.zooms.retain(|z| !z.auto);
        let manual = self.zooms.clone();
        for mut z in crate::autozoom::suggest(events, &self.zoom, self.recording.duration) {
            if manual.iter().any(|m| m.start < z.end && z.start < m.end) { continue; }
            z.id = self.new_id();
            self.zooms.push(z);
        }
        self.zooms.sort_by(|a, b| a.start.total_cmp(&b.start));
    }
    /// Atomic save (temp file then rename).
    pub fn save(&self, dir: &Path) -> Result<()> {
        std::fs::create_dir_all(dir)?;
        let tmp = dir.join("project.json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(&tmp, dir.join("project.json"))?;
        Ok(())
    }
    pub fn load(dir: &Path) -> Result<(Self, InputEvents)> {
        let p = serde_json::from_slice(&std::fs::read(dir.join("project.json")).context("project.json missing")?)?;
        let ev = match std::fs::read(dir.join("events.json")) { Ok(b) => serde_json::from_slice(&b)?, Err(_) => InputEvents::default() };
        Ok((p, ev))
    }
    pub fn save_events(dir: &Path, ev: &InputEvents) -> Result<()> { std::fs::write(dir.join("events.json"), serde_json::to_vec(ev)?)?; Ok(()) }
    pub fn media(&self, dir: &Path, file: &str) -> PathBuf { let p = Path::new(file); if p.is_absolute() { p.into() } else { dir.join(p) } }

    pub fn output_duration(&self) -> f64 { self.clips.iter().map(|c| (c.end - c.start).max(0.0) / c.speed.max(0.01)).sum() }
    /// Output time -> (clip index, source time). Clamps to the ends.
    pub fn to_source(&self, t_out: f64) -> (usize, f64) {
        let mut t = t_out.max(0.0);
        for (i, c) in self.clips.iter().enumerate() {
            let d = (c.end - c.start).max(0.0) / c.speed.max(0.01);
            if t < d { return (i, c.start + t * c.speed); }
            t -= d;
        }
        self.clips.last().map(|c| (self.clips.len() - 1, c.end)).unwrap_or((0, 0.0))
    }
    /// First output time showing this source time; None if it was cut out.
    pub fn to_output(&self, src: f64) -> Option<f64> {
        let mut acc = 0.0;
        for c in &self.clips {
            if src >= c.start && src <= c.end { return Some(acc + (src - c.start) / c.speed.max(0.01)); }
            acc += (c.end - c.start).max(0.0) / c.speed.max(0.01);
        }
        None
    }
    /// Canvas size in pixels for a target height-like resolution (`short_side`, e.g. 1080). Always even.
    pub fn canvas_size(&self, short_side: u32) -> (u32, u32) {
        let c = self.frame.crop;
        let (a, b) = match self.frame.aspect {
            Aspect::Source => ((self.recording.width.max(1) as f32 * c.w) as f64, (self.recording.height.max(1) as f32 * c.h) as f64),
            Aspect::Wide16x9 => (16.0, 9.0), Aspect::Tall9x16 => (9.0, 16.0), Aspect::Square => (1.0, 1.0),
            Aspect::Classic4x3 => (4.0, 3.0), Aspect::Portrait4x5 => (4.0, 5.0), Aspect::Custom(w, h) => (w.max(1) as f64, h.max(1) as f64),
        };
        let s = short_side as f64 / a.min(b);
        let even = |v: f64| ((v / 2.0).round() as u32 * 2).max(2);
        (even(a * s), even(b * s))
    }
}
