//! Media Foundation: shared start-up and an H.264 MP4 writer.
use crate::mp4;
use anyhow::{ensure, Context, Result};
use std::fs::File;
use std::path::{Path, PathBuf};
use windows::core::{GUID, PCWSTR};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;

pub fn startup() -> Result<()> {
    static ONCE: std::sync::OnceLock<Result<(), String>> = std::sync::OnceLock::new();
    ONCE.get_or_init(|| unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL) }.map_err(|e| e.to_string())).clone()
        .map_err(|e| anyhow::anyhow!("Media Foundation is not available ({e}). On Windows N editions, install the Media Feature Pack."))
}
pub fn pack(hi: u32, lo: u32) -> u64 { ((hi as u64) << 32) | lo as u64 }

pub struct Writer { w: IMFSinkWriter, stream: u32, path: PathBuf, pub hardware: bool }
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
            // Fragments reach the disk several times a second, so a crash loses almost nothing. See mp4.rs.
            a.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_FMPEG4)?;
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
            Ok(Self { w, stream, path: path.into(), hardware: hw })
        }
    }
    pub fn write(&self, s: &IMFSample) -> windows::core::Result<()> { unsafe { self.w.WriteSample(self.stream, s) } }
    pub(crate) fn finalize_only(self) -> Result<PathBuf> { unsafe { self.w.Finalize() }.context("Could not finish the video file")?; Ok(self.path) }
    /// Ends the file and makes it seekable. If the second part fails the fragmented file is still good.
    pub fn finish(self) -> Result<()> {
        let p = self.finalize_only()?;
        let r = File::options().read(true).write(true).open(&p).map_err(Into::into).and_then(|mut f| mp4::settle(&mut f, |i| verify(&p, i.duration)));
        if let Err(e) = r { log::warn!("{} left fragmented: {e:#}", p.display()); }
        Ok(())
    }
}

/// Ask Windows' own reader, which shares no code with ours, to open the file and decode its end.
pub fn verify(path: &Path, duration: f64) -> Result<()> {
    startup()?;
    unsafe {
        let p = crate::win::wide(path.as_os_str());
        let r = MFCreateSourceReaderFromURL(PCWSTR(p.as_ptr()), None)?;
        let d = u64::try_from(&r.GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)?)? as f64 / 1e7;
        ensure!((d - duration).abs() < 0.1, "it says {d:.3} s, expected {duration:.3} s");
        r.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from(((duration - 0.05).max(0.0) * 1e7) as i64))?;
        let (mut flags, mut s) = (0, None);
        r.ReadSample(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32, 0, None, Some(&mut flags), None, Some(&mut s))?;
        ensure!(s.is_some() && flags & MF_SOURCE_READERF_ERROR.0 as u32 == 0, "its last second cannot be read");
    }
    Ok(())
}
