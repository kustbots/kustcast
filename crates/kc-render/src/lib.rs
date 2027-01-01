//! GPU compositor, video decode and export. Preview and export use the same compositor.
pub mod export;
use anyhow::{bail, Result};
use kc_core::{FrameState, Project};
use std::path::{Path, PathBuf};
pub use export::*;

/// One decoded picture, tightly packed RGBA8.
#[derive(Clone)]
pub struct VideoFrame { pub width: u32, pub height: u32, pub t: f64, pub data: std::sync::Arc<Vec<u8>> }

/// Background-threaded decoder. Sequential reads are fast; a jump restarts decoding there.
pub struct VideoReader { _p: () }
impl VideoReader {
    /// Decodes at constant `fps`, scaled so the height is at most `max_height`.
    pub fn open(_file: &Path, _fps: f64, _max_height: u32) -> Result<Self> { bail!("not implemented") }
    /// Never blocks: the best frame available for `t`, or None before the first one arrives.
    pub fn poll(&mut self, _t: f64) -> Option<VideoFrame> { None }
    /// Blocks until the exact frame for `t` is ready (export).
    pub fn wait(&mut self, _t: f64) -> Result<VideoFrame> { bail!("not implemented") }
}

pub struct Compositor { _p: () }
impl Compositor {
    pub fn new(_device: &wgpu::Device, _queue: &wgpu::Queue) -> Result<Self> { bail!("not implemented") }
    /// Draws into an internal Rgba8Unorm (sRGB-encoded values, premultiplied alpha) texture of `size` and returns its
    /// view. The view is replaced only when `size` changes.
    pub fn render(&mut self, _device: &wgpu::Device, _queue: &wgpu::Queue, _project: &Project, _dir: &Path, _frame: &FrameState, _screen: Option<&VideoFrame>, _webcam: Option<&VideoFrame>, _size: (u32, u32)) -> Result<&wgpu::TextureView> { bail!("not implemented") }
}

/// Live playback of mic/system/music through the default output, following clips and speeds.
pub struct AudioPlayer { _p: () }
impl AudioPlayer {
    pub fn new(_project: &Project, _dir: &Path) -> Result<Self> { bail!("not implemented") }
    /// Call after edits that change audio.
    pub fn update(&mut self, _project: &Project) {}
    pub fn play(&mut self, _t_out: f64) {}
    pub fn pause(&mut self) {}
    /// Output-time position of what is being heard: the master clock for preview.
    pub fn position(&self) -> Option<f64> { None }
}
/// Peak envelope (0..1) for drawing a waveform, `per_second` buckets.
pub fn waveform(_file: &Path, _per_second: u32) -> Result<Vec<f32>> { Ok(vec![]) }
/// Local speech-to-text. Downloads the model once into `model_dir`. progress 0..1.
pub fn transcribe(_audio: &Path, _model_dir: &Path, _language: &str, _progress: &mut dyn FnMut(f32, &str)) -> Result<Vec<kc_core::CaptionWord>> { bail!("not implemented") }
/// ffmpeg.exe: next to our exe, then %LOCALAPPDATA%/Kustcast/bin, then PATH.
pub fn ffmpeg_path() -> Option<PathBuf> { None }
