//! Media Foundation: shared start-up and an H.264 MP4 writer.
use anyhow::{Context, Result};
use std::path::Path;
use windows::core::{GUID, PCWSTR};
use windows::Win32::Media::MediaFoundation::*;

pub fn startup() -> Result<()> {
    static ONCE: std::sync::OnceLock<Result<(), String>> = std::sync::OnceLock::new();
    ONCE.get_or_init(|| unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL) }.map_err(|e| e.to_string())).clone()
        .map_err(|e| anyhow::anyhow!("Media Foundation is not available ({e}). On Windows N editions, install the Media Feature Pack."))
}
pub fn pack(hi: u32, lo: u32) -> u64 { ((hi as u64) << 32) | lo as u64 }

pub struct Writer { w: IMFSinkWriter, stream: u32, pub hardware: bool }
unsafe impl Send for Writer {}

fn media_type(sub: &GUID, w: u32, h: u32, fps: u32) -> windows::core::Result<IMFMediaType> {
    unsafe {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        t.SetGUID(&MF_MT_SUBTYPE, sub)?;
        t.SetUINT64(&MF_MT_FRAME_SIZE, pack(w, h))?;
        t.SetUINT64(&MF_MT_FRAME_RATE, pack(fps, 1))?;
        t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))?;
        t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        t.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
        t.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
        t.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
        t.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
        Ok(t)
    }
}
pub fn nv12(w: u32, h: u32, fps: u32) -> windows::core::Result<IMFMediaType> { media_type(&MFVideoFormat_NV12, w, h, fps) }

impl Writer {
    /// Hardware encoder first, Microsoft's software one if there is none. `input` is an NV12 type.
    pub fn create(path: &Path, size: (u32, u32), fps: u32, bitrate: u32, input: &IMFMediaType, manager: Option<&IMFDXGIDeviceManager>) -> Result<Self> {
        startup()?;
        let force_sw = std::env::var_os("KUSTCAST_SOFTWARE_ENCODER").is_some();
        let mut last = None;
        for (hw, tuned) in [(true, true), (true, false), (false, true), (false, false)] {
            if hw && force_sw { continue; }
            match Self::attempt(path, size, fps, bitrate, input, manager, hw, tuned) {
                Ok(w) => return Ok(w),
                Err(e) => { log::info!("encoder (hardware {hw}, tuned {tuned}): {e}"); last = Some(e); }
            }
        }
        Err(last.unwrap()).context("No H.264 encoder would start")
    }
    #[allow(clippy::too_many_arguments)]
    fn attempt(path: &Path, size: (u32, u32), fps: u32, bitrate: u32, input: &IMFMediaType, manager: Option<&IMFDXGIDeviceManager>, hw: bool, tuned: bool) -> windows::core::Result<Self> {
        unsafe {
            let mut a = None;
            MFCreateAttributes(&mut a, 4)?;
            let a = a.unwrap();
            a.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, hw as u32)?;
            a.SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1)?;
            if let Some(m) = manager { a.SetUnknown(&MF_SINK_WRITER_D3D_MANAGER, m)?; }
            let p = crate::win::wide(path.as_os_str());
            let w = MFCreateSinkWriterFromURL(PCWSTR(p.as_ptr()), None, &a)?;
            let out = media_type(&MFVideoFormat_H264, size.0, size.1, fps)?;
            out.SetUINT32(&MF_MT_AVG_BITRATE, bitrate)?;
            out.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
            let stream = w.AddStream(&out)?;
            let mut enc = None;
            if tuned {
                MFCreateAttributes(&mut enc, 6)?;
                let e = enc.as_ref().unwrap();
                e.SetUINT32(&CODECAPI_AVEncCommonRateControlMode, eAVEncCommonRateControlMode_PeakConstrainedVBR.0 as u32)?;
                e.SetUINT32(&CODECAPI_AVEncCommonMeanBitRate, bitrate)?;
                e.SetUINT32(&CODECAPI_AVEncCommonMaxBitRate, bitrate.saturating_mul(2))?;
                // Two keyframes a second keep scrubbing in the editor quick; no B-frames keeps timestamps simple.
                e.SetUINT32(&CODECAPI_AVEncMPVGOPSize, (fps / 2).max(1))?;
                e.SetUINT32(&CODECAPI_AVEncMPVDefaultBPictureCount, 0)?;
            }
            w.SetInputMediaType(stream, input, enc.as_ref())?;
            w.BeginWriting()?;
            Ok(Self { w, stream, hardware: hw })
        }
    }
    pub fn write(&self, s: &IMFSample) -> windows::core::Result<()> { unsafe { self.w.WriteSample(self.stream, s) } }
    pub fn finish(self) -> Result<()> { unsafe { self.w.Finalize() }.context("Could not finish the video file") }
}
