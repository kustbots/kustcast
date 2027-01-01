//! Screen, audio, webcam and input capture for Windows.
//!
//! Every stream is stamped with QPC time and placed on one recording clock (`clock`), which starts only
//! once all devices are running and has pauses cut out. That is what keeps tracks in step.
use anyhow::{bail, Result};
use kc_core::{Rect, Recording};
use std::path::{Path, PathBuf};

mod audio;
mod clock;
mod geometry;
mod gfx;
mod import;
mod input;
mod journal;
mod keys;
mod live;
mod mf;
mod mp4;
mod nudge;
mod recorder;
mod sources;
mod video;
mod webcam;
mod win;

pub use clock::RecClock;
pub use journal::recover;
pub use live::LiveView;
pub use recorder::Recorder;
pub(crate) use recorder::{join_within, Shared};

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
    /// Device id from `list_mics`, or "default".
    pub mic: Option<String>,
    pub system_audio: bool,
    /// Device id from `list_webcams`, or "default".
    pub webcam: Option<String>,
    pub out_dir: PathBuf,
    /// False for studio runs, where kc-studio supplies events itself.
    pub record_input: bool,
}
#[derive(Clone, Copy, Debug, Default)]
pub struct Stats { pub elapsed: f64, pub frames: u64, pub dropped: u64, pub mic_level: f32, pub system_level: f32 }

/// Displays first (primary first), then windows from front to back. Minimised windows are included;
/// recording one restores it.
pub fn list_sources() -> Result<Vec<Source>> { sources::list() }
pub fn thumbnail(id: &SourceId, max_width: u32) -> Result<Image> { sources::thumbnail(id, max_width) }
pub fn list_mics() -> Result<Vec<Device>> { audio::list_mics() }
pub fn list_webcams() -> Result<Vec<Device>> { webcam::list() }

/// Keep one of our own windows out of every capture.
pub fn exclude_from_capture(hwnd: isize, exclude: bool) -> Result<()> {
    use windows::Win32::UI::WindowsAndMessaging::*;
    let h = win::hwnd(hwnd);
    if win::window_pid(h) != std::process::id() { bail!("Only our own windows can be hidden from capture"); }
    unsafe {
        if !exclude { SetWindowDisplayAffinity(h, WDA_NONE)?; }
        // Before Windows 10 2004 the best available is showing it as a black box.
        else if SetWindowDisplayAffinity(h, WDA_EXCLUDEFROMCAPTURE).is_err() { SetWindowDisplayAffinity(h, WDA_MONITOR)?; }
    }
    Ok(())
}
/// Import an existing video as a project folder (probes it, cursor_in_video = true).
pub fn import_video(file: &Path, out_dir: &Path) -> Result<Recording> { import::import(file, out_dir) }
