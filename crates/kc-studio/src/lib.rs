//! Studio mode: run a private copy of an app off-screen, drive it, and record it without
//! touching the user's own mouse, keyboard or open windows.
pub mod script;
use anyhow::{bail, Result};
use kc_capture::SourceId;
use kc_core::{InputEvents, MouseButton, Recording};
use std::path::{Path, PathBuf};
pub use script::*;

#[derive(Clone, Debug)]
pub enum Target {
    /// A website, in a private Chrome/Edge profile driven over the DevTools protocol.
    Web { url: String },
    /// A second instance of a desktop program. `isolated` gives it throwaway APPDATA/LOCALAPPDATA/TEMP
    /// (and --user-data-dir for Chromium/Electron apps) so it starts as a clean copy.
    App { exe: PathBuf, args: Vec<String>, isolated: bool },
}
#[derive(Clone, Debug)]
pub struct StudioOptions { pub target: Target, pub width: u32, pub height: u32, /// false = visible window
    pub headless: bool }

#[derive(Clone, Debug)]
pub enum InputAction {
    Move { x: f32, y: f32 }, // normalised
    Down { button: MouseButton }, Up { button: MouseButton },
    Scroll { dx: f32, dy: f32 }, // wheel notches, +dy = down
    Text(String),
    /// Physical names, e.g. ["Ctrl","S"].
    Keys(Vec<String>),
}
/// One running app copy. Send inputs by hand (mirror view) or with `run_script`. Dropping it closes the copy
/// and deletes its throwaway profile.
pub struct Session { _p: () }
impl Session {
    pub fn launch(_o: StudioOptions) -> Result<Self> { bail!("not implemented") }
    pub fn source(&self) -> SourceId { SourceId::Window(0) }
    /// Queue an input; returns at once. Logged as telemetry while recording.
    pub fn input(&self, _a: InputAction) {}
    pub fn start_recording(&mut self, _out_dir: &Path, _fps: u32) -> Result<()> { bail!("not implemented") }
    pub fn is_recording(&self) -> bool { false }
    pub fn stop_recording(&mut self) -> Result<(Recording, InputEvents)> { bail!("not implemented") }
    /// Blocking; run it on a worker thread. `progress(step index, description)`; return false to cancel.
    pub fn run_script(&mut self, _s: &Script, _progress: &mut dyn FnMut(usize, &str) -> bool) -> Result<()> { bail!("not implemented") }
    /// Names/roles of things that can be clicked, for writing scripts.
    pub fn elements(&self) -> Result<Vec<Element>> { Ok(vec![]) }
}
#[derive(Clone, Debug, serde::Serialize)]
pub struct Element { pub role: String, pub name: String, pub selector: String, pub rect: kc_core::Rect }
