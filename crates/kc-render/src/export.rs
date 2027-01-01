use anyhow::{bail, Result};
use kc_core::Project;
use std::path::{Path, PathBuf};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format { Mp4H264, Mp4Hevc, Mp4Av1, Gif, WebmAlpha, ProRes4444 }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layer { All, ScreenOnly, WebcamOnly }
#[derive(Clone, Debug)]
pub struct ExportSettings { pub format: Format, pub short_side: u32, pub fps: u32, /// 0..1
    pub quality: f32, pub hardware: bool, pub layer: Layer, pub out: PathBuf, /// Also write .srt beside the video
    pub srt: bool }
#[derive(Clone, Copy, Debug, Default)]
pub struct ExportProgress { pub fraction: f32, pub fps: f32, pub eta_seconds: f32, pub bytes: u64 }
/// Blocking. `progress` returns false to cancel (partial file is removed). Creates its own GPU device.
/// Writes to a temp name and renames only after the result is checked to have the expected duration.
pub fn export(_p: &Project, _dir: &Path, _s: &ExportSettings, _progress: &mut dyn FnMut(ExportProgress) -> bool) -> Result<()> { bail!("not implemented") }
