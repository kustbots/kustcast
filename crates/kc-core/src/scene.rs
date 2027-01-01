//! Turns a project into what one output frame looks like. Deterministic: preview and export share it.
use crate::{events::*, project::*};

#[derive(Clone, Copy, Debug, PartialEq)]
/// `x,y` = point of the video (normalised, after crop is ignored) at the view centre. `scale` 1 = whole frame.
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

/// Precomputed tracks. Rebuild after the project or events change; must stay cheap (<10 ms per 10 min).
pub struct Scene { _p: () }
impl Scene {
    pub fn new(_project: &Project, _events: &InputEvents) -> Self { Scene { _p: () } }
    pub fn frame(&self, project: &Project, t_out: f64) -> FrameState {
        let (clip, t_src) = project.to_source(t_out);
        FrameState { t_out, t_src, clip, ..Default::default() }
    }
}
