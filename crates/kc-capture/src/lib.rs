//! Screen, audio, webcam and input capture for Windows.
use anyhow::{bail, Result};
use kc_core::{InputEvents, Rect, Recording};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq)]
pub enum SourceId { Monitor(isize), Window(isize) } // HMONITOR / HWND
#[derive(Clone, Debug)]
pub struct Source { pub id: SourceId, pub title: String, pub app: String, pub exe: Option<PathBuf>, pub width: u32, pub height: u32, pub x: i32, pub y: i32, pub primary: bool }
/// RGBA8 image.
#[derive(Clone, Debug)]
pub struct Image { pub width: u32, pub height: u32, pub rgba: Vec<u8> }
#[derive(Clone, Debug)]
pub struct Device { pub id: String, pub name: String, pub default: bool }

#[derive(Clone, Debug)]
pub struct RecordOptions {
    pub source: SourceId,
    /// Normalised sub-area of a monitor.
    pub area: Option<Rect>,
    pub fps: u32,
    pub mic: Option<String>,
    pub system_audio: bool,
    pub webcam: Option<String>,
    pub out_dir: PathBuf,
    /// False for studio runs, where kc-studio supplies events itself.
    pub record_input: bool,
}
#[derive(Clone, Copy, Debug, Default)]
pub struct Stats { pub elapsed: f64, pub frames: u64, pub dropped: u64, pub mic_level: f32, pub system_level: f32 }

pub fn list_sources() -> Result<Vec<Source>> { Ok(vec![]) }
pub fn thumbnail(_id: &SourceId, _max_width: u32) -> Result<Image> { bail!("not implemented") }
pub fn list_mics() -> Result<Vec<Device>> { Ok(vec![]) }
pub fn list_webcams() -> Result<Vec<Device>> { Ok(vec![]) }

/// A running recording. All calls are non-blocking except `stop`.
pub struct Recorder { _p: () }
impl Recorder {
    pub fn start(_o: RecordOptions) -> Result<Self> { bail!("not implemented") }
    pub fn pause(&self) {}
    pub fn resume(&self) {}
    pub fn is_paused(&self) -> bool { false }
    /// "Zoom here" marker at the current time.
    pub fn mark(&self) {}
    pub fn stats(&self) -> Stats { Stats::default() }
    /// Instant of source time 0; events made elsewhere use it as their clock.
    pub fn clock(&self) -> RecClock { RecClock { start: std::time::Instant::now() } }
    /// Set when capture died on its own (window closed, device lost). Data so far is still finalised by `stop`.
    pub fn failure(&self) -> Option<String> { None }
    /// Finalise media. Writes events.json when record_input. Returns paths relative to out_dir.
    pub fn stop(self) -> Result<(Recording, InputEvents)> { bail!("not implemented") }
}
#[derive(Clone, Copy, Debug)]
pub struct RecClock { pub start: std::time::Instant }

/// Live frames of one source, for the studio mirror view.
pub struct LiveView { _p: () }
impl LiveView {
    pub fn open(_id: &SourceId, _fps: u32) -> Result<Self> { bail!("not implemented") }
    /// Newest frame since the last call.
    pub fn latest(&mut self) -> Option<Image> { None }
}
/// Keep one of our own windows out of every capture.
pub fn exclude_from_capture(_hwnd: isize, _exclude: bool) -> Result<()> { Ok(()) }
/// Import an existing video as a project folder (probes it, cursor_in_video = true).
pub fn import_video(_file: &Path, _out_dir: &Path) -> Result<Recording> { bail!("not implemented") }
