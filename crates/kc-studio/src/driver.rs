//! What the engine needs from an app, whether it is a web page or a native window.
use crate::matcher::Candidate;
use anyhow::{bail, Result};
use kc_core::{CursorShape, MouseButton, Rect};

/// What is under the cursor.
#[derive(Clone, Copy, Debug)]
pub struct Hover { pub shape: CursorShape, pub rect: Option<Rect> }

/// All positions are normalised to the recorded picture.
pub trait Driver: Send {
    /// Size in the units a person perceives (CSS px / window px). Distances and speeds use it.
    fn size(&self) -> (f32, f32);
    /// A recording starts: its picture has the window's size of now.
    fn begin(&mut self) {}
    fn mouse_move(&mut self, x: f32, y: f32, held: Option<MouseButton>) -> Result<()>;
    fn mouse_button(&mut self, x: f32, y: f32, button: MouseButton, down: bool, clicks: u32) -> Result<()>;
    /// Wheel notches, +dy = down.
    fn wheel(&mut self, x: f32, y: f32, dx: f32, dy: f32) -> Result<()>;
    fn type_char(&mut self, c: char) -> Result<()>;
    fn chord(&mut self, c: &crate::keys::Chord) -> Result<()>;
    fn goto(&mut self, _url: &str) -> Result<()> { bail!("`goto` only works for websites") }
    /// Everything that text could refer to.
    fn all(&mut self) -> Result<Vec<Candidate>>;
    fn by_selector(&mut self, selector: &str) -> Result<Vec<Candidate>>;
    /// Starts scrolling it into the picture.
    fn reveal(&mut self, c: &Candidate) -> Result<()>;
    /// Tells which element the coming click is meant for.
    fn aim(&mut self, _c: &Candidate) {}
    /// May answer from a moment ago so that motion never stutters.
    fn hover(&mut self, x: f32, y: f32) -> Option<Hover>;
    fn focused(&mut self) -> Option<Rect>;
    /// Only things that can be used, with selectors.
    fn interactive(&mut self) -> Result<Vec<Candidate>>;
}

pub fn shape_from_css(c: &str) -> CursorShape {
    use CursorShape::*;
    match c {
        "pointer" => Hand,
        "text" | "vertical-text" => IBeam,
        "crosshair" | "cell" => Cross,
        "ew-resize" | "e-resize" | "w-resize" | "col-resize" => ResizeH,
        "ns-resize" | "n-resize" | "s-resize" | "row-resize" => ResizeV,
        "nwse-resize" | "nw-resize" | "se-resize" => ResizeNwse,
        "nesw-resize" | "ne-resize" | "sw-resize" => ResizeNesw,
        "move" | "all-scroll" => Move,
        "grab" | "grabbing" => Hand,
        "wait" => Wait,
        "not-allowed" | "no-drop" => NotAllowed,
        "none" => Hidden,
        _ => Arrow,
    }
}
