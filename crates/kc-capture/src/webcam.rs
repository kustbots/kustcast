//! Webcam to its own MP4 through Media Foundation.
use crate::clock::{qpc, SEC};
use crate::{mf, win, Device, Shared};
use anyhow::{anyhow, bail, Context, Result};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{mpsc::SyncSender, Arc, Mutex};
use windows::core::{GUID, PWSTR};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::CoTaskMemFree;

fn activates() -> Result<Vec<IMFActivate>> {
    mf::startup()?;
    unsafe {
        let mut a = None;
        MFCreateAttributes(&mut a, 1)?;
        let a = a.unwrap();
        a.SetGUID(&MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE, &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID)?;
        let (mut p, mut n) = (std::ptr::null_mut(), 0);
        MFEnumDeviceSources(&a, &mut p, &mut n)?;
        if p.is_null() { return Ok(vec![]); }
        let v = (0..n as usize).filter_map(|i| p.add(i).read()).collect();
        CoTaskMemFree(Some(p as *const _));
        Ok(v)
    }
}
fn text(a: &IMFActivate, k: &GUID) -> String { unsafe { let (mut p, mut n) = (PWSTR::null(), 0); if a.GetAllocatedString(k, &mut p, &mut n).is_ok() { win::take_pwstr(p) } else { String::new() } } }
fn link(a: &IMFActivate) -> String { text(a, &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK) }

pub fn list() -> Result<Vec<Device>> {
    let _com = win::Com::new();
    Ok(activates()?.iter().enumerate().map(|(i, a)| Device { id: link(a), name: text(a, &MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME), default: i == 0 }).collect())
}

/// Lets `stop` pull the plug if a driver hangs inside a read. Media sources are free-threaded.
#[derive(Default)]
pub struct Plug(Mutex<Option<IMFMediaSource>>);
unsafe impl Send for Plug {}
unsafe impl Sync for Plug {}
impl Plug {
    pub fn pull(&self) { let s = self.0.lock().unwrap_or_else(|e| e.into_inner()).take(); if let Some(s) = s { unsafe { let _ = s.Shutdown(); } } }
}
/// Turns the camera (and its light) off however the thread ends.
struct Off { plug: Arc<Plug>, act: Option<IMFActivate> }
impl Drop for Off { fn drop(&mut self) { self.plug.pull(); if let Some(a) = &self.act { unsafe { let _ = a.ShutdownObject(); } } } }

fn open(id: &str, plug: &Arc<Plug>) -> Result<(IMFMediaSource, Off)> {
    #[cfg(test)]
    if let Some(f) = id.strip_prefix("file:") { let s = tests::file_source(f)?; *plug.0.lock().unwrap() = Some(s.clone()); return Ok((s, Off { plug: plug.clone(), act: None })); }
    let act = activates()?.into_iter().find(|a| id.is_empty() || id == "default" || link(a) == id).context("That webcam is not connected")?;
    let src: IMFMediaSource = unsafe { act.ActivateObject() }.context("The webcam could not be opened. Another app may be using it, or Windows is blocking camera access.")?;
    *plug.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(src.clone());
    Ok((src, Off { plug: plug.clone(), act: Some(act) }))
}

pub struct WebcamJob { pub id: String, pub path: PathBuf, pub shared: Arc<Shared>, pub plug: Arc<Plug> }

/// Prefer up to 1080p at 24+ fps, then the larger picture.
fn score(w: u32, h: u32, fps: f64) -> f64 {
    let px = w as f64 * h as f64;
    (if fps >= 23.9 { 1e9 } else { 0.0 }) + (if h <= 1080 && w <= 1920 { 1e8 } else { 0.0 }) + px + fps.min(60.0)
}

/// Returns the source time at which the webcam file begins.
pub fn run(job: WebcamJob, ready: SyncSender<Result<()>>) -> Result<f64> {
    let _com = win::Com::new();
    let s = job.shared.clone();
    let setup = || -> Result<_> {
        let (src, off) = open(&job.id, &job.plug)?;
        unsafe {
            let mut a = None;
            MFCreateAttributes(&mut a, 2)?;
            let a = a.unwrap();
            a.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)?;
            a.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
            let reader = MFCreateSourceReaderFromMediaSource(&src, &a)?;
            let stream = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
            let mut best: Option<(f64, IMFMediaType, u32, u32, f64)> = None;
            for i in 0.. {
                let Ok(t) = reader.GetNativeMediaType(stream, i) else { break };
                let (Ok(sz), Ok(r)) = (t.GetUINT64(&MF_MT_FRAME_SIZE), t.GetUINT64(&MF_MT_FRAME_RATE)) else { continue };
                let (w, h, fps) = ((sz >> 32) as u32, sz as u32, (r >> 32) as f64 / (r as u32).max(1) as f64);
                let sc = score(w, h, fps);
                if best.as_ref().is_none_or(|b| sc > b.0) { best = Some((sc, t, w, h, fps)); }
            }
            let (_, native, w, h, fps) = best.context("The webcam offers no usable picture format")?;
            reader.SetCurrentMediaType(stream, None, &native)?;
            let (w, h, fps) = (w & !1, h & !1, (fps.round() as u32).clamp(1, 120));
            reader.SetCurrentMediaType(stream, None, &mf::nv12(w, h, fps)?).context("The webcam's picture format cannot be converted")?;
            let input = reader.GetCurrentMediaType(stream)?;
            // Wait for a real picture so the recording does not open on a black webcam.
            let mut got = false;
            for _ in 0..200 { if s.stop.load(Ordering::SeqCst) { bail!("cancelled"); } if read(&reader, stream)?.is_some() { got = true; break; } }
            if !got { bail!("The webcam sends no pictures"); }
            let writer = mf::Writer::create(&job.path, (w, h), fps, ((w * h) as f64 * fps as f64 * 0.15).clamp(3e6, 16e6) as u32, &input, None)?;
            Ok((off, reader, stream, writer, fps))
        }
    };
    let (off, reader, stream, writer, fps) = match setup() { Ok(v) => { let _ = ready.send(Ok(())); v } Err(e) => { let _ = ready.send(Err(anyhow!("{e:#}"))); return Err(e); } };
    let (mut first, mut last) = (None, -1i64);
    while !s.stop.load(Ordering::SeqCst) && !s.clock.finished() {
        let (sample, q) = match read(&reader, stream) { Ok(Some(v)) => v, Ok(None) => continue, Err(e) => { if !s.stop.load(Ordering::SeqCst) { s.warn(&format!("Webcam stopped: {e:#}")); } break; } };
        let Some(t) = s.clock.at(q) else { continue };
        let t0 = *first.get_or_insert(t);
        s.webcam_start.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert(t0);
        let pts = ((t - t0) * SEC as f64) as i64;
        if pts <= last { continue; }
        last = pts;
        unsafe {
            sample.SetSampleTime(pts)?;
            sample.SetSampleDuration(SEC / fps as i64)?;
            if let Err(e) = writer.write(&sample) { s.warn(&format!("Webcam stopped: {e}")); break; }
        }
    }
    drop(reader);
    drop(off); // Light off before the slower work of finishing the file.
    let first = first.ok_or_else(|| anyhow!("The webcam recorded nothing"))?;
    writer.finish()?;
    Ok(first)
}

fn read(r: &IMFSourceReader, stream: u32) -> Result<Option<(IMFSample, i64)>> {
    let (mut flags, mut s) = (0u32, None);
    unsafe { r.ReadSample(stream, 0, None, Some(&mut flags), None, Some(&mut s))?; }
    if flags & (MF_SOURCE_READERF_ERROR.0 | MF_SOURCE_READERF_ENDOFSTREAM.0) as u32 != 0 { bail!("the camera was disconnected"); }
    let now = qpc();
    Ok(s.map(|s: IMFSample| {
        // The driver's own exposure time where it is given and believable.
        let q = unsafe { s.GetUINT64(&MFSampleExtension_DeviceTimestamp) }.map(|v| v as i64).ok().filter(|q| (0..SEC).contains(&(now - q))).unwrap_or(now);
        (s, q)
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::core::{Interface, HSTRING};
    #[test]
    fn prefers_smooth_1080p() {
        assert!(score(1920, 1080, 30.0) > score(3840, 2160, 30.0));
        assert!(score(1280, 720, 30.0) > score(1920, 1080, 5.0));
        assert!(score(1920, 1080, 60.0) > score(1920, 1080, 30.0));
    }
    pub fn file_source(f: &str) -> Result<IMFMediaSource> {
        mf::startup()?;
        unsafe {
            let (mut kind, mut o) = (MF_OBJECT_TYPE::default(), None);
            MFCreateSourceResolver()?.CreateObjectFromURL(&HSTRING::from(f), MF_RESOLUTION_MEDIASOURCE.0 as u32, None, &mut kind, &mut o)?;
            Ok(o.unwrap().cast()?)
        }
    }
    /// The whole webcam path with a video file standing in for the camera. Needs ffmpeg: `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn records_a_stand_in_camera() {
        let d = std::env::temp_dir().join(format!("kc-cam-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let input = d.join("in.mp4");
        assert!(std::process::Command::new("ffmpeg").args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc=s=1280x720:r=30:d=60", "-pix_fmt", "yuv420p"]).arg(&input).status().unwrap().success());
        let shared = Arc::new(Shared::default());
        let plug = Arc::new(Plug::default());
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let job = WebcamJob { id: format!("file:{}", input.display()), path: d.join("webcam.mp4"), shared: shared.clone(), plug: plug.clone() };
        let h = std::thread::spawn(move || run(job, tx));
        rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap().unwrap();
        shared.clock.begin(qpc());
        std::thread::sleep(std::time::Duration::from_secs(1));
        shared.stop.store(true, Ordering::SeqCst);
        let t0 = h.join().unwrap().unwrap();
        assert!((0.0..0.3).contains(&t0), "{t0}");
        assert!(plug.0.lock().unwrap().is_none(), "camera left on");
        let o = std::process::Command::new("ffprobe").args(["-v", "error", "-select_streams", "v", "-show_entries", "stream=codec_name,width,height,duration", "-of", "csv=p=0"]).arg(d.join("webcam.mp4")).output().unwrap();
        println!("offset {t0:.4}, {}", String::from_utf8_lossy(&o.stdout));
        let _ = std::fs::remove_dir_all(&d);
        assert!(String::from_utf8_lossy(&o.stdout).starts_with("h264,1280,720,"));
    }
}
