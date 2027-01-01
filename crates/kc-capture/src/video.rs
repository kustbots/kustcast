//! Screen video. WGC only delivers a picture when something changes, so a paced loop writes one frame
//! per 1/fps slot on the recording clock and repeats the last picture when there is nothing new. A
//! still screen therefore gives a full-length video, and the repeats cost almost nothing in H.264.
use crate::clock::{frame_count, qpc, SEC};
use crate::geometry::{self, Fit};
use crate::gfx::{Capture, Frame, Gpu};
use crate::{mf, win, Shared, SourceId};
use anyhow::{anyhow, bail, Context, Result};
use kc_core::Rect;
use std::collections::VecDeque;
use std::mem::ManuallyDrop;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{mpsc::SyncSender, Arc};
use windows::core::Interface;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Power::*;
use windows::Win32::System::Threading::*;

/// Draws BGRA frames into an NV12 texture on the GPU: crop, scale, letterbox, BT.709.
struct Converter {
    vdev: ID3D11VideoDevice, vctx: ID3D11VideoContext1, canvas: ID3D11Texture2D, out: (u32, u32), fps: u32,
    proc: Option<(ID3D11VideoProcessorEnumerator, ID3D11VideoProcessor, ID3D11VideoProcessorOutputView, (u32, u32))>,
}
impl Converter {
    fn new(gpu: &Gpu, out: (u32, u32), fps: u32) -> Result<Self> {
        Ok(Self { vdev: gpu.device.cast()?, vctx: gpu.ctx.cast()?, canvas: gpu.texture(out.0, out.1, DXGI_FORMAT_NV12, D3D11_USAGE_DEFAULT, D3D11_BIND_RENDER_TARGET.0 as u32, 0)?, out, fps, proc: None })
    }
    fn draw(&mut self, f: &Frame, fit: &Fit) -> Result<()> {
        unsafe {
            let mut td = D3D11_TEXTURE2D_DESC::default();
            f.tex.GetDesc(&mut td);
            let size = (td.Width, td.Height);
            if !matches!(&self.proc, Some(p) if p.3 == size) {
                let r = DXGI_RATIONAL { Numerator: self.fps, Denominator: 1 };
                let d = D3D11_VIDEO_PROCESSOR_CONTENT_DESC { InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE, InputFrameRate: r, InputWidth: size.0, InputHeight: size.1, OutputFrameRate: r, OutputWidth: self.out.0, OutputHeight: self.out.1, Usage: D3D11_VIDEO_USAGE_OPTIMAL_QUALITY };
                let en = self.vdev.CreateVideoProcessorEnumerator(&d)?;
                let p = self.vdev.CreateVideoProcessor(&en, 0)?;
                let od = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC { ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D, Anonymous: Default::default() };
                let mut ov = None;
                self.vdev.CreateVideoProcessorOutputView(&self.canvas, &en, &od, Some(&mut ov))?;
                self.vctx.VideoProcessorSetStreamAutoProcessingMode(&p, 0, false);
                self.vctx.VideoProcessorSetStreamFrameFormat(&p, 0, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE);
                self.vctx.VideoProcessorSetStreamColorSpace1(&p, 0, DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709);
                self.vctx.VideoProcessorSetOutputColorSpace1(&p, DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709);
                let black = D3D11_VIDEO_COLOR { Anonymous: D3D11_VIDEO_COLOR_0 { RGBA: D3D11_VIDEO_COLOR_RGBA { R: 0.0, G: 0.0, B: 0.0, A: 1.0 } } };
                self.vctx.VideoProcessorSetOutputBackgroundColor(&p, false, &black);
                self.proc = Some((en, p, ov.ok_or_else(|| anyhow!("no output view"))?, size));
            }
            let (en, p, ov, _) = self.proc.as_ref().unwrap();
            let rect = |p: geometry::Px| RECT { left: p.x, top: p.y, right: p.x + p.w, bottom: p.y + p.h };
            self.vctx.VideoProcessorSetStreamSourceRect(p, 0, true, Some(&rect(fit.src)));
            self.vctx.VideoProcessorSetStreamDestRect(p, 0, true, Some(&rect(fit.dst)));
            self.vctx.VideoProcessorSetOutputTargetRect(p, true, Some(&RECT { left: 0, top: 0, right: self.out.0 as i32, bottom: self.out.1 as i32 }));
            let id = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC { FourCC: 0, ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D, Anonymous: Default::default() };
            let mut iv = None;
            self.vdev.CreateVideoProcessorInputView(&f.tex, en, &id, Some(&mut iv))?;
            let mut s = [D3D11_VIDEO_PROCESSOR_STREAM { Enable: true.into(), pInputSurface: ManuallyDrop::new(iv), ..Default::default() }];
            let r = self.vctx.VideoProcessorBlt(p, ov, 0, &s);
            ManuallyDrop::drop(&mut s[0].pInputSurface);
            Ok(r?)
        }
    }
}

/// Which of the queued frames belongs to the slot ending at `end`: returns how many to throw away before
/// taking one, or None to repeat the old picture. A frame that lands just before the slot boundary while
/// an earlier one is waiting is left for the next slot; otherwise a 60 Hz screen recorded at 60 fps would
/// randomly drop and repeat frames whenever the two drift past each other.
fn pick(times: &[f64], end: f64, slot: f64) -> Option<usize> {
    let n = times.iter().take_while(|t| **t <= end).count();
    match n {
        0 => None,
        1 => Some(0),
        _ if times[n - 1] > end - 0.2 * slot => Some(n - 2),
        _ => Some(n - 1),
    }
}

/// Generous: this is the master that gets zoomed into. VBR spends little of it on still screens.
pub fn bitrate(w: u32, h: u32, fps: u32) -> u32 {
    let px = w as f64 * h as f64;
    (px * (fps as f64).powf(0.75) * 0.9).clamp(6e6, 120e6) as u32
}

pub struct VideoJob { pub id: SourceId, pub area: Option<Rect>, pub fps: u32, pub path: PathBuf, pub shared: Arc<Shared> }

struct Encoder { writer: mf::Writer, alloc: IMFVideoSampleAllocatorEx, _manager: IMFDXGIDeviceManager }

/// Runs until the clock is finished. Returns the number of frames in the file.
pub fn run(job: VideoJob, ready: SyncSender<Result<(u32, u32)>>) -> Result<u64> {
    let _dpi = win::DpiScope::new();
    let _com = win::Com::new();
    let s = job.shared.clone();
    let fps = job.fps;
    let setup = || -> Result<_> {
        mf::startup()?;
        let gpu = Gpu::new()?;
        let mut cap = Capture::open(&gpu, &job.id, SEC / fps as i64 / 2)?;
        let first = cap.first(&job.id, 3000)?;
        let out = geometry::output_size(geometry::crop_px(first.size, job.area));
        let mut conv = Converter::new(&gpu, out, fps)?;
        conv.draw(&first, &geometry::fit(first.size, job.area, out)).context("The graphics driver could not convert the picture")?;
        let enc = unsafe {
            let (mut token, mut m) = (0, None);
            MFCreateDXGIDeviceManager(&mut token, &mut m)?;
            let m = m.unwrap();
            m.ResetDevice(&gpu.device, token)?;
            let input = mf::nv12(out.0, out.1, fps)?;
            let writer = mf::Writer::create(&job.path, out, fps, bitrate(out.0, out.1, fps), &input, Some(&m))?;
            let mut p = std::ptr::null_mut();
            MFCreateVideoSampleAllocatorEx(&IMFVideoSampleAllocatorEx::IID, &mut p)?;
            let alloc = IMFVideoSampleAllocatorEx::from_raw(p);
            alloc.SetDirectXManager(&m)?;
            let mut a = None;
            MFCreateAttributes(&mut a, 2)?;
            let a = a.unwrap();
            a.SetUINT32(&MF_SA_D3D11_BINDFLAGS, D3D11_BIND_RENDER_TARGET.0 as u32)?;
            alloc.InitializeSampleAllocatorEx(4, 24, &a, &input)?;
            Encoder { writer, alloc, _manager: m }
        };
        Ok((gpu, cap, conv, enc, out))
    };
    let (gpu, mut cap, mut conv, enc, out) = match setup() {
        Ok(v) => { let _ = ready.send(Ok(v.4)); v }
        Err(e) => { let _ = ready.send(Err(anyhow!("{e:#}"))); return Err(e); }
    };
    log::info!("video {}x{} @ {fps}, hardware encoder: {}", out.0, out.1, enc.writer.hardware);
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
        SetThreadExecutionState(ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED);
    }
    let timer = win::Timer::new();
    let slot = 1.0 / fps as f64;
    let mut queue: VecDeque<Frame> = VecDeque::new();
    let (mut k, mut written, mut last_written) = (0u64, 0u64, 0u64);
    let mut write_errors = 0;
    let result: Result<()> = (|| loop {
        while let Some(f) = cap.next() {
            queue.push_back(f);
            // Hold at most two, so the capture API never runs out of buffers and drops the newest picture.
            while queue.len() > 2 { queue.pop_front(); }
        }
        if s.stop.load(Ordering::SeqCst) { s.clock.finish(qpc()); }
        if cap.closed() && !s.clock.finished() { s.clock.finish(qpc()); s.fail(if matches!(job.id, SourceId::Window(_)) { "The recorded window was closed" } else { "The recorded display was disconnected" }); }
        let done = s.clock.finished();
        if !s.clock.started() { if done { return Ok(()); } timer.sleep(SEC / 1000); continue; }
        let now = s.clock.clamped(qpc());
        if done && k >= frame_count(now, fps) { return Ok(()); }
        // Slot k collects what appeared within half a slot either side of k/fps.
        let end = (k as f64 + 0.5) * slot;
        if !done && now < end {
            let wait = if s.clock.paused() { SEC / 250 } else { ((end - now) * SEC as f64) as i64 + 1000 };
            timer.sleep(wait.min(SEC / 250));
            continue;
        }
        // After a long stall (sleep, hung driver) skip ahead rather than burst; timestamps stay right.
        let behind = ((now - end) / slot) as u64;
        if !done && behind > fps as u64 { s.dropped.fetch_add(behind, Ordering::Relaxed); k += behind; }
        let end = (k as f64 + 0.5) * slot;
        let times: Vec<f64> = queue.iter().map(|f| s.clock.clamped(f.q)).collect();
        if let Some(i) = pick(&times, end, slot) {
            queue.drain(..i);
            let f = queue.pop_front().unwrap();
            if let Err(e) = conv.draw(&f, &geometry::fit(f.size, job.area, out)) {
                if let Some(l) = gpu.lost() { bail!(l); }
                log::warn!("frame skipped: {e:#}");
            }
        }
        match write_frame(&gpu, &enc, &conv.canvas, k, fps) {
            Ok(true) => { written += 1; last_written = k; write_errors = 0; s.frames.store(written, Ordering::Relaxed); }
            Ok(false) => { s.dropped.fetch_add(1, Ordering::Relaxed); }
            Err(e) => {
                if let Some(l) = gpu.lost() { bail!(l); }
                write_errors += 1;
                log::warn!("encoder: {e:#}");
                if write_errors > 10 { return Err(e.context("The video encoder stopped working")); }
            }
        }
        k += 1;
    })();
    unsafe { SetThreadExecutionState(ES_CONTINUOUS); }
    if let Err(e) = result { s.clock.finish(qpc()); s.fail(&format!("{e:#}")); }
    drop(queue);
    drop(cap);
    if written == 0 { bail!("Nothing was recorded"); }
    enc.writer.finish()?;
    Ok(last_written + 1)
}

/// False when the encoder is too far behind to take another frame.
fn write_frame(gpu: &Gpu, enc: &Encoder, canvas: &ID3D11Texture2D, k: u64, fps: u32) -> Result<bool> {
    unsafe {
        let sample = match enc.alloc.AllocateSample() {
            Ok(s) => s,
            Err(e) if e.code() == MF_E_SAMPLEALLOCATOR_EMPTY => return Ok(false),
            Err(e) => return Err(e.into()),
        };
        let buf = sample.GetBufferByIndex(0)?;
        let dx: IMFDXGIBuffer = buf.cast()?;
        let mut p = std::ptr::null_mut();
        dx.GetResource(&ID3D11Texture2D::IID, &mut p)?;
        let tex = ID3D11Texture2D::from_raw(p);
        gpu.ctx.CopySubresourceRegion(&tex, dx.GetSubresourceIndex()?, 0, 0, 0, canvas, 0, None);
        buf.SetCurrentLength(buf.cast::<IMF2DBuffer>()?.GetContiguousLength()?)?;
        let at = |k: u64| (k as i64) * SEC / fps as i64;
        sample.SetSampleTime(at(k))?;
        sample.SetSampleDuration(at(k + 1) - at(k))?;
        enc.writer.write(&sample)?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn picks_frames() {
        assert_eq!(pick(&[], 1.0, 0.1), None);
        assert_eq!(pick(&[1.05], 1.0, 0.1), None);
        assert_eq!(pick(&[0.99], 1.0, 0.1), Some(0));
        assert_eq!(pick(&[0.92, 0.95], 1.0, 0.1), Some(1));
        assert_eq!(pick(&[0.91, 0.99], 1.0, 0.1), Some(0));
        assert_eq!(pick(&[0.95, 1.01], 1.0, 0.1), Some(0));
    }
    #[test]
    fn matched_rates_never_drop() {
        // 60 Hz source, 60 fps slots, phase crossing the boundary with jitter.
        let slot = 1.0 / 60.0;
        let src: Vec<f64> = (0..600).map(|i| i as f64 * slot * 0.9995 + if i % 2 == 0 { 0.0006 } else { -0.0006 }).collect();
        let (mut q, mut next, mut dropped): (Vec<f64>, usize, usize) = (vec![], 0, 0);
        for k in 0..600 {
            let end = (k as f64 + 0.5) * slot;
            while next < src.len() && src[next] <= end { q.push(src[next]); next += 1; }
            if let Some(i) = pick(&q, end, slot) { dropped += i; q.drain(..=i); }
        }
        assert!(dropped <= 1, "{dropped}");
    }
}
