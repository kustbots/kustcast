//! Input telemetry recorded beside the video. Times are seconds from the first video frame.
//! Positions are normalised to the captured video (0..1, origin top-left; may fall outside).
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CursorShape { #[default] Arrow, Hand, IBeam, Cross, ResizeH, ResizeV, ResizeNwse, ResizeNesw, Move, Wait, NotAllowed, Hidden }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum MouseButton { #[default] Left, Right, Middle }

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct CursorSample { pub t: f64, pub x: f32, pub y: f32, pub shape: CursorShape }

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct Click { pub t: f64, pub up_t: f64, pub x: f32, pub y: f32, pub button: MouseButton, pub double: bool }

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct Scroll { pub t: f64, pub x: f32, pub y: f32, pub dx: f32, pub dy: f32 }

/// `keys` holds physical key names in press order, e.g. ["Ctrl","Shift","P"].
/// `text_entry` marks plain typing (no Ctrl/Alt/Win); its keys are NOT recorded (left empty) for privacy.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct KeyPress { pub t: f64, pub keys: Vec<String>, pub text_entry: bool }

/// Normalised rectangle.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Rect { pub x: f32, pub y: f32, pub w: f32, pub h: f32 }

/// Bounds of the UI element under a click or holding the caret, if known. Improves auto-zoom framing.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct FocusRect { pub t: f64, pub rect: Rect }

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct InputEvents {
    pub moves: Vec<CursorSample>,
    pub clicks: Vec<Click>,
    pub scrolls: Vec<Scroll>,
    pub keys: Vec<KeyPress>,
    pub focus: Vec<FocusRect>,
    /// Times where the user pressed the "zoom here" hotkey.
    pub markers: Vec<f64>,
}
