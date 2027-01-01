//! Export: decode -> composite on the GPU -> convert on the GPU -> read back -> ffmpeg.
use crate::audio::{Mixer, RATE};
use crate::compositor::{Compositor, Input};
use crate::ff::{self, Proc, CANCELLED};
use crate::stage::Stage;
use crate::video::{Pix, VideoFrame, VideoReader};
use anyhow::{anyhow, bail, Context, Result};
use kc_core::{Background, Project, Scene};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering::*};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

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

/// Pointer, clicks and keys recorded beside the video. A project without any is fine; unreadable ones are an
/// error, because the alternative is a video whose cursor has silently gone missing.
pub(crate) fn events(dir: &Path) -> Result<kc_core::InputEvents> {
    match std::fs::read(dir.join("events.json")) {
        Ok(b) => serde_json::from_slice(&b).context("The recorded pointer data (events.json) is damaged, so the cursor and clicks cannot be drawn."),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Default::default()),
        Err(e) => Err(e).context("The recorded pointer data (events.json) cannot be read."),
    }
}

/// Files to delete however the export ends.
struct Temp(Vec<PathBuf>);
impl Drop for Temp { fn drop(&mut self) { for f in &self.0 { let _ = std::fs::remove_file(f); } } }

fn alpha_format(f: Format) -> bool { matches!(f, Format::WebmAlpha | Format::ProRes4444) }

/// One way of encoding, tried in order of preference.
#[derive(Clone, Debug)]
struct Encoder { name: &'static str, args: Vec<String>, hw: bool }

fn encoders(f: Format, q: f32, hardware: bool) -> Vec<Encoder> {
    let q = q.clamp(0.0, 1.0);
    let s = |name, hw, a: String| Encoder { name, hw, args: a.split_whitespace().map(String::from).collect() };
    let qp = (33.0 - 17.0 * q).round() as i32; // 0.7 gives 21: visually clean for screen content
    let mut v = vec![];
    match f {
        Format::Mp4H264 => {
            if hardware {
                v.push(s("h264_nvenc", true, format!("-preset p4 -tune hq -rc vbr -cq {qp} -b:v 0 -spatial-aq 1 -profile:v high")));
                v.push(s("h264_amf", true, format!("-usage transcoding -quality balanced -rc cqp -qp_i {qp} -qp_p {} -qp_b {} -profile:v high", qp + 1, qp + 3)));
                v.push(s("h264_qsv", true, format!("-preset medium -global_quality {qp} -profile:v high")));
                v.push(s("h264_mf", true, format!("-hw_encoding 1 -rate_control quality -quality {}", (55.0 + 40.0 * q) as i32)));
            }
            v.push(s("libx264", false, format!("-preset veryfast -crf {} -profile:v high", (31.0 - 16.0 * q).round())));
        }
        Format::Mp4Hevc => {
            if hardware {
                v.push(s("hevc_nvenc", true, format!("-preset p4 -tune hq -rc vbr -cq {} -b:v 0 -spatial-aq 1", qp + 2)));
                v.push(s("hevc_amf", true, format!("-usage transcoding -quality balanced -rc cqp -qp_i {} -qp_p {}", qp + 1, qp + 2)));
                v.push(s("hevc_qsv", true, format!("-preset medium -global_quality {}", qp + 2)));
                v.push(s("hevc_mf", true, format!("-hw_encoding 1 -rate_control quality -quality {}", (55.0 + 40.0 * q) as i32)));
            }
            v.push(s("libx265", false, format!("-preset fast -crf {} -x265-params log-level=error", (33.0 - 15.0 * q).round())));
        }
        Format::Mp4Av1 => {
            if hardware {
                v.push(s("av1_nvenc", true, format!("-preset p4 -tune hq -rc vbr -cq {} -b:v 0", (48.0 - 26.0 * q).round())));
                let a = (190.0 - 120.0 * q).round(); // AV1 quantiser index, 0..255
                v.push(s("av1_amf", true, format!("-usage transcoding -quality balanced -rc cqp -qp_i {a} -qp_p {}", a + 12.0)));
                v.push(s("av1_qsv", true, format!("-preset medium -global_quality {}", (44.0 - 22.0 * q).round())));
            }
            v.push(s("libsvtav1", false, format!("-preset 9 -crf {}", (50.0 - 26.0 * q).round())));
        }
        Format::WebmAlpha => v.push(s("libvpx-vp9", false, format!("-crf {} -b:v 0 -deadline realtime -cpu-used 5 -row-mt 1 -tile-columns 2 -auto-alt-ref 0 -pix_fmt yuva420p", (44.0 - 26.0 * q).round()))),
        Format::ProRes4444 => v.push(s("prores_ks", false, format!("-profile:v 4444 -vendor apl0 -alpha_bits 16 -qscale:v {} -pix_fmt yuva444p10le", (16.0 - 12.0 * q).round()))),
        Format::Gif => v.push(s("ffv1", false, "-level 3 -coder 1 -context 0 -g 1 -slices 12 -pix_fmt bgra".into())),
    }
    v
}

/// Really encodes a few frames at the real size: drivers advertise encoders that then fail.
fn works(e: &Encoder, size: (u32, u32), fps: f64) -> bool {
    type Seen = Mutex<HashMap<(&'static str, u32, u32, u32), bool>>;
    static SEEN: OnceLock<Seen> = OnceLock::new();
    let key = (e.name, size.0, size.1, fps.round() as u32);
    let seen = SEEN.get_or_init(Default::default);
    if let Some(k) = seen.lock().unwrap().get(&key) { return *k; }
    let ok = (|| -> Result<()> {
        let mut c = ff::ffmpeg()?;
        c.args(["-f", "lavfi", "-i", &format!("testsrc2=s={}x{}:r={fps}", size.0, size.1), "-frames:v", "8", "-vf", "format=nv12", "-c:v", e.name]).args(&e.args).args(["-f", "null", "-"]);
        c.stdin(Stdio::null()).stdout(Stdio::null());
        Proc::spawn(c)?.finish(Duration::from_secs(12), || true)
    })();
    if let Err(x) = &ok { log::info!("encoder {} is not usable here: {x}", e.name); }
    seen.lock().unwrap().insert(key, ok.is_ok());
    ok.is_ok()
}

/// The encoders that work on this PC for a format, best first, e.g. ["h264_amf", "libx264"].
pub fn available_encoders(f: Format, short_side: u32) -> Vec<String> {
    let size = (short_side * 16 / 9 / 2 * 2, short_side);
    encoders(f, 0.7, true).into_iter().filter(|e| !e.hw || works(e, size, 60.0)).map(|e| e.name.to_string()).collect()
}

/// Blocking. `progress` returns false to cancel (partial file is removed). Creates its own GPU device.
/// Writes to a temp name and renames only after the result is checked to have the expected duration.
pub fn export(p: &Project, dir: &Path, s: &ExportSettings, progress: &mut dyn FnMut(ExportProgress) -> bool) -> Result<()> {
    let duration = p.output_duration();
    if duration <= 0.001 { bail!("There is nothing to export: the timeline is empty."); }
    if s.layer == Layer::WebcamOnly && p.recording.webcam.is_none() { bail!("This recording has no webcam, so there is no webcam layer to export."); }
    if ff::ffmpeg_path().is_none() { ff::ffmpeg()?; }
    let fps = s.fps.clamp(1, 240) as f64;
    // GIF delays are whole hundredths of a second; anything else plays at the wrong speed.
    let fps = if s.format == Format::Gif { 100.0 / (100.0 / fps).round().max(2.0) } else { fps };
    let frames = ((duration * fps).round() as u64).max(1);
    let size = p.canvas_size(s.short_side.clamp(16, 8192));
    let folder = s.out.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    std::fs::create_dir_all(folder).with_context(|| format!("Cannot create the folder {}.", folder.display()))?;
    let stem = s.out.file_stem().map(|x| x.to_string_lossy().into_owned()).unwrap_or_else(|| "video".into());
    let ext = match s.format { Format::Mp4H264 | Format::Mp4Hevc | Format::Mp4Av1 => "mp4", Format::Gif => "gif", Format::WebmAlpha => "webm", Format::ProRes4444 => "mov" };
    let tmp = |what: &str, e: &str| folder.join(format!(".{stem}-{}{what}.part.{e}", std::process::id()));
    let part = tmp("", ext);
    let mut temps = Temp(vec![part.clone()]);
    let events = events(dir)?;
    if !progress(ExportProgress::default()) { bail!(CANCELLED); }

    let mut wav = None;
    if s.format != Format::Gif {
        let (mut mix, warnings) = Mixer::new(p, dir, &events);
        for w in warnings { log::warn!("{w}"); }
        if !mix.silent() {
            let f = tmp("-audio", "wav");
            temps.0.push(f.clone());
            let mut tick = || progress(ExportProgress::default());
            mix.ready(&mut tick)?;
            mix.write_wav(&f, (frames as f64 / fps * RATE).round() as u64, |_| tick())?;
            wav = Some(f);
        }
    }

    let (device, queue) = headless()?;
    let scene = Scene::new(p, &events);
    let job = Job { p, dir, s, scene: &scene, device: &device, queue: &queue, size, fps, frames, wav: wav.as_deref() };
    let gif = s.format == Format::Gif;
    let first = if gif { tmp("-frames", "mkv") } else { part.clone() };
    if gif { temps.0.push(first.clone()); }
    let share = if gif { 0.72 } else { 1.0 };
    let list = encoders(s.format, s.quality, s.hardware);
    if list.is_empty() { bail!("No video encoder supports this format."); }
    let mut last = anyhow!("No working video encoder was found.");
    let mut done = false;
    for (i, e) in list.iter().enumerate() {
        // Tried one at a time: the first that works is used, the rest are never started.
        if e.hw && !works(e, size, fps) { continue; }
        log::info!("exporting {}x{} at {fps} fps with {}", size.0, size.1, e.name);
        match job.run(e, &first, &mut |mut x| { x.fraction *= share; progress(x) }) {
            Ok(()) => { done = true; break; }
            Err(Fail::Encoder(x)) if e.hw && i + 1 < list.len() => { log::warn!("{} failed, trying the next encoder: {x}", e.name); last = x; }
            Err(Fail::Encoder(x) | Fail::Other(x)) => return Err(x),
        }
    }
    if !done { return Err(last); }
    if gif {
        let clear = p.frame.background == Background::Transparent || s.layer == Layer::WebcamOnly;
        let pal = tmp("-palette", "png");
        temps.0.push(pal.clone());
        let t0 = Instant::now();
        let mut stage = |cmd: std::process::Command, a: f32, b: f32, file: &Path| -> Result<()> {
            let mut proc = Proc::spawn(cmd)?;
            let guess = (frames as f32 * size.0 as f32 * size.1 as f32 / 4.0e7).max(0.3);
            let t = Instant::now();
            proc.finish(Duration::from_secs(3600), || {
                let k = 1.0 - (-t.elapsed().as_secs_f32() / guess).exp();
                let fraction = a + (b - a) * k;
                progress(ExportProgress { fraction, fps: 0.0, eta_seconds: (t0.elapsed().as_secs_f32() / k.max(0.05) * (1.0 - k)).min(600.0), bytes: std::fs::metadata(file).map_or(0, |m| m.len()) })
            })
        };
        let mut c = ff::ffmpeg()?;
        // Colours are chosen over the whole clip; a handful of pictures a second is plenty.
        c.arg("-i").arg(&first).args(["-vf", &format!("fps={},palettegen=max_colors=256:stats_mode=full:reserve_transparent={}", fps.min(8.0), clear as u8), "-frames:v", "1", "-update", "1"]).arg(&pal).stdin(Stdio::null()).stdout(Stdio::null());
        stage(c, 0.72, 0.80, &pal)?;
        let dither = if s.quality >= 0.5 { "sierra2_4a" } else { "bayer:bayer_scale=3" };
        let mut c = ff::ffmpeg()?;
        c.arg("-i").arg(&first).arg("-i").arg(&pal).args(["-lavfi", &format!("[0:v][1:v]paletteuse=dither={dither}:diff_mode=rectangle:alpha_threshold=128"), "-loop", "0"]).arg(&part).stdin(Stdio::null()).stdout(Stdio::null());
        stage(c, 0.80, 0.99, &part)?;
    }
    let want = frames as f64 / fps;
    let got = ff::probe(&part).context("The finished file could not be read back.")?;
    if !got.video || (got.duration - want).abs() > (want * 0.01).max(0.25 + 2.0 / fps) {
        bail!("The export came out {:.1} s long instead of {want:.1} s, so it was discarded. Please try again, or turn off hardware encoding.", got.duration);
    }
    if wav.is_some() && !got.audio { bail!("The export came out without sound, so it was discarded. Please try again."); }
    std::fs::rename(&part, &s.out).with_context(|| format!("The video is ready but could not be saved as {}. Close any program that has that file open and try again.", s.out.display()))?;
    if s.srt { std::fs::write(s.out.with_extension("srt"), kc_core::captions::to_srt(p)).context("The captions file could not be saved.")?; }
    progress(ExportProgress { fraction: 1.0, bytes: std::fs::metadata(&s.out).map_or(0, |m| m.len()), ..Default::default() });
    Ok(())
}

enum Fail { Encoder(anyhow::Error), Other(anyhow::Error) }
impl<E: Into<anyhow::Error>> From<E> for Fail { fn from(e: E) -> Self { Fail::Other(e.into()) } }

struct Job<'a> { p: &'a Project, dir: &'a Path, s: &'a ExportSettings, scene: &'a Scene, device: &'a wgpu::Device, queue: &'a wgpu::Queue, size: (u32, u32), fps: f64, frames: u64, wav: Option<&'a Path> }

/// Readback buffers in flight. Three keeps the GPU, the bus and the encoder all busy.
const RING: usize = 4;

impl Job<'_> {
    fn command(&self, e: &Encoder, to: &Path, pix: Pix, stride: u32) -> Result<std::process::Command> {
        let (w, h) = self.size;
        let mut c = ff::ffmpeg()?;
        c.args(["-f", "rawvideo", "-pix_fmt", if pix == Pix::Nv12 { "nv12" } else { "rgba" }, "-video_size", &format!("{stride}x{h}"), "-framerate", &format!("{}", self.fps), "-thread_queue_size", "4", "-i", "pipe:0"]);
        if let Some(a) = self.wav { c.arg("-i").arg(a); }
        let mut vf = vec![];
        if stride != w { vf.push(format!("crop={w}:{h}:0:0")); }
        if self.s.format == Format::Gif { vf.push("format=bgra".into()); }
        else {
            if pix == Pix::Rgba { vf.push(format!("scale=out_color_matrix=bt709:out_range=tv,format={}", if self.s.format == Format::WebmAlpha { "yuva420p" } else { "yuva444p10le" })); }
            vf.push("setparams=range=tv:colorspace=bt709:color_primaries=bt709:color_trc=bt709".into());
        }
        c.args(["-map", "0:v"]).args(["-vf", &vf.join(",")]).args(["-c:v", e.name]).args(&e.args);
        if pix == Pix::Nv12 { c.args(["-g", &format!("{}", (self.fps * 2.0).round())]); }
        if self.s.format != Format::Gif { c.args(["-color_range", "tv", "-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709"]); }
        if self.s.format == Format::Mp4Hevc { c.args(["-tag:v", "hvc1"]); }
        if self.wav.is_some() {
            c.args(["-map", "1:a"]);
            c.args(match self.s.format { Format::WebmAlpha => &["-c:a", "libopus", "-b:a", "160k"][..], Format::ProRes4444 => &["-c:a", "pcm_s16le"], _ => &["-c:a", "aac", "-b:a", "192k"] });
        }
        if to.extension().is_some_and(|x| x == "mp4" || x == "mov") { c.args(["-movflags", "+faststart"]); }
        c.arg(to).stdin(Stdio::piped()).stdout(Stdio::null());
        Ok(c)
    }

    fn run(&self, e: &Encoder, to: &Path, progress: &mut dyn FnMut(ExportProgress) -> bool) -> Result<(), Fail> {
        let (w, h) = self.size;
        let pix = if alpha_format(self.s.format) || self.s.format == Format::Gif { Pix::Rgba } else { Pix::Nv12 };
        let stride = if pix == Pix::Nv12 { w.next_multiple_of(4) } else { w };
        let bytes = if pix == Pix::Nv12 { stride as u64 * h as u64 * 3 / 2 } else { stride as u64 * h as u64 * 4 };
        let mut comp = Compositor::new(self.device, self.queue)?;
        let conv = Convert::new(self.device, pix, bytes);
        let mut media = Media::new(self)?;
        let mut enc = Proc::spawn(self.command(e, to, pix, stride)?)?;
        let mut stdin = enc.child.stdin.take().unwrap();

        let (free_tx, free_rx) = channel::<usize>();
        let (full_tx, full_rx) = channel::<(usize, wgpu::SubmissionIndex, std::sync::mpsc::Receiver<bool>)>();
        for i in 0..RING { let _ = free_tx.send(i); }
        let written = Arc::new(AtomicU64::new(0));
        let (wr, bufs, dev) = (written.clone(), conv.read.clone(), self.device.clone());
        // The writer waits for the GPU and feeds ffmpeg straight from mapped memory.
        let writer = std::thread::Builder::new().name("export-write".into()).spawn(move || -> Result<(), String> {
            for (i, sub, mapped) in full_rx {
                dev.poll(wgpu::PollType::Wait { submission_index: Some(sub), timeout: Some(Duration::from_secs(20)) }).map_err(|e| format!("gpu:{e}"))?;
                if !mapped.recv_timeout(Duration::from_secs(5)).unwrap_or(false) { return Err("gpu:the picture could not be read back".into()); }
                {
                    let m = bufs[i].get_mapped_range(..).map_err(|e| format!("gpu:{e}"))?;
                    stdin.write_all(&m).map_err(|e| e.to_string())?;
                }
                bufs[i].unmap();
                wr.fetch_add(1, Relaxed);
                if free_tx.send(i).is_err() { break; }
            }
            Ok(())
        })?;

        let t0 = Instant::now();
        let (mut seen, mut seen_at, mut told) = (0u64, Instant::now(), Instant::now() - Duration::from_secs(1));
        let mut size_now = 0;
        let (mut rate, mut mark) = (0f32, (0u64, Instant::now()));
        let total = self.frames;
        // Reports progress; Err ends the export.
        let mut tick = |enc: &mut Proc, force: bool| -> Result<(), Fail> {
            let n = written.load(Relaxed);
            if n != seen { seen = n; seen_at = Instant::now(); }
            if seen_at.elapsed() > Duration::from_secs(60) { enc.kill(); return Err(Fail::Encoder(anyhow!("The video encoder stopped responding.\n{}", enc.stderr()))); }
            if !force && told.elapsed() < Duration::from_millis(80) { return Ok(()); }
            told = Instant::now();
            let dt = mark.1.elapsed().as_secs_f32();
            if dt > 0.4 {
                let now = (n - mark.0) as f32 / dt;
                rate = if rate == 0.0 { now } else { rate * 0.7 + now * 0.3 };
                mark = (n, Instant::now());
                size_now = std::fs::metadata(to).map_or(0, |m| m.len());
            }
            let avg = n as f32 / t0.elapsed().as_secs_f32().max(0.01);
            let pace = (rate * 0.5 + avg * 0.5).max(0.01);
            let go = progress(ExportProgress { fraction: n as f32 / total as f32 * 0.995, fps: if rate > 0.0 { rate } else { avg }, eta_seconds: (total - n) as f32 / pace, bytes: size_now });
            if go { Ok(()) } else { enc.kill(); Err(Fail::Other(anyhow!(CANCELLED))) }
        };

        let mut body = || -> Result<(), Fail> {
            for n in 0..total {
                tick(&mut enc, false)?;
                let f = self.scene.frame(self.p, n as f64 / self.fps);
                let (screen, webcam) = media.at(self, &f)?;
                let i = loop {
                    match free_rx.recv_timeout(Duration::from_millis(20)) {
                        Ok(i) => break i,
                        Err(RecvTimeoutError::Timeout) => tick(&mut enc, false)?,
                        Err(_) => return Err(Fail::Encoder(anyhow!(""))), // the writer stopped; its reason is collected below
                    }
                };
                let si = screen.as_ref().map(|(f, m, full)| Input { w: f.width, h: f.height, data: &f.data, pix: media.pix, matrix: m, full: *full });
                let wi = webcam.as_ref().map(|f| Input { w: f.width, h: f.height, data: &f.data, pix: Pix::Rgba, matrix: "bt709", full: true });
                comp.draw(self.device, self.queue, self.p, self.dir, &f, si.as_ref(), wi.as_ref(), self.size, self.s.layer, self.s.layer == Layer::WebcamOnly && !alpha_format(self.s.format))?;
                let (sub, rx) = conv.go(self.device, self.queue, comp.texture().unwrap(), i);
                if full_tx.send((i, sub, rx)).is_err() { return Err(Fail::Encoder(anyhow!(""))); }
            }
            Ok(())
        };
        let r = body();
        drop(full_tx); // lets the writer finish and close ffmpeg's input
        if let Err(Fail::Other(x)) = r { enc.kill(); let _ = writer.join(); return Err(Fail::Other(x)); }
        while !writer.is_finished() { if let Err(x) = tick(&mut enc, false) { enc.kill(); let _ = writer.join(); return Err(x); } std::thread::sleep(Duration::from_millis(4)); }
        let wrote = writer.join().unwrap_or_else(|_| Err("gpu:the writer crashed".into()));
        if let Err(x) = &wrote { if let Some(g) = x.strip_prefix("gpu:") { enc.kill(); return Err(Fail::Other(anyhow!("The graphics card stopped responding during the export ({g}). Close other heavy programs and try again."))); } }
        let end = enc.finish(Duration::from_secs(600), || progress(ExportProgress { fraction: 0.997, fps: rate, eta_seconds: 1.0, bytes: size_now }));
        match (r, wrote, end) {
            (Ok(()), Ok(()), Ok(())) => Ok(()),
            (_, _, Err(x)) if x.to_string() == CANCELLED => Err(Fail::Other(x)),
            (_, _, Err(x)) => Err(Fail::Encoder(x)),
            (Err(x), _, _) => Err(x),
            (_, Err(x), _) => Err(Fail::Encoder(anyhow!("The video encoder closed early: {x}"))),
        }
    }
}

/// Canvas texture -> encoder bytes in a mappable buffer.
struct Convert { pipe: wgpu::ComputePipeline, bgl: wgpu::BindGroupLayout, store: wgpu::Buffer, read: Vec<wgpu::Buffer>, pix: Pix, bytes: u64 }
impl Convert {
    fn new(d: &wgpu::Device, pix: Pix, bytes: u64) -> Self {
        use wgpu::*;
        let bgl = d.create_bind_group_layout(&BindGroupLayoutDescriptor { label: None, entries: &[
            BindGroupLayoutEntry { binding: 0, visibility: ShaderStages::COMPUTE, ty: BindingType::Texture { sample_type: TextureSampleType::Float { filterable: false }, view_dimension: TextureViewDimension::D2, multisampled: false }, count: None },
            BindGroupLayoutEntry { binding: 1, visibility: ShaderStages::COMPUTE, ty: BindingType::Buffer { ty: BufferBindingType::Storage { read_only: false }, has_dynamic_offset: false, min_binding_size: None }, count: None }] });
        let module = d.create_shader_module(ShaderModuleDescriptor { label: Some("convert"), source: ShaderSource::Wgsl(include_str!("convert.wgsl").into()) });
        let pipe = d.create_compute_pipeline(&ComputePipelineDescriptor { label: Some("convert"), layout: Some(&d.create_pipeline_layout(&PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&bgl)], immediate_size: 0 })), module: &module, entry_point: Some(if pix == Pix::Nv12 { "nv12" } else { "rgba" }), compilation_options: Default::default(), cache: None });
        let buf = |usage| d.create_buffer(&BufferDescriptor { label: Some("frame out"), size: bytes, usage, mapped_at_creation: false });
        Convert { pipe, bgl, store: buf(BufferUsages::STORAGE | BufferUsages::COPY_SRC), read: (0..RING).map(|_| buf(BufferUsages::MAP_READ | BufferUsages::COPY_DST)).collect(), pix, bytes }
    }
    fn go(&self, d: &wgpu::Device, q: &wgpu::Queue, t: &wgpu::Texture, i: usize) -> (wgpu::SubmissionIndex, std::sync::mpsc::Receiver<bool>) {
        let b = d.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout: &self.bgl, entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&t.create_view(&Default::default())) }, wgpu::BindGroupEntry { binding: 1, resource: self.store.as_entire_binding() }] });
        let mut e = d.create_command_encoder(&Default::default());
        {
            let mut c = e.begin_compute_pass(&Default::default());
            c.set_pipeline(&self.pipe);
            c.set_bind_group(0, &b, &[]);
            let (x, y) = if self.pix == Pix::Nv12 { (t.width().div_ceil(4), t.height() / 2) } else { (t.width(), t.height()) };
            c.dispatch_workgroups(x.div_ceil(16), y.div_ceil(16), 1);
        }
        e.copy_buffer_to_buffer(&self.store, 0, &self.read[i], 0, self.bytes);
        let s = q.submit([e.finish()]);
        let (tx, rx) = channel();
        self.read[i].map_async(wgpu::MapMode::Read, .., move |r| { let _ = tx.send(r.is_ok()); });
        (s, rx)
    }
}

/// The recording and webcam, clip by clip, with the next clip's decoder opened early so cuts cost nothing.
struct Media { file: PathBuf, info: ff::Media, pix: Pix, src_fps: f64, now: Option<(usize, VideoReader)>, next: Option<(usize, VideoReader)>, starts: Vec<f64>, cam: Option<(PathBuf, ff::Media, f64, u32)>, cam_now: Option<(usize, VideoReader)> }
impl Media {
    fn new(j: &Job) -> Result<Self> {
        let r = &j.p.recording;
        let need = j.s.layer != Layer::WebcamOnly;
        let file = j.p.media(j.dir, &r.video);
        let info = if need { ff::probe(&file).with_context(|| format!("The screen recording cannot be opened ({}).", file.display()))? } else { Default::default() };
        // 4:2:0 recordings stay in their own format all the way to the GPU; richer ones keep full colour.
        let plain = ["yuv420p", "yuvj420p", "nv12"].contains(&info.pix_fmt.as_str());
        let mut cam = None;
        if let Some(f) = r.webcam.as_ref().filter(|f| !f.is_empty() && j.s.layer != Layer::ScreenOnly && (j.p.webcam.enabled || !need)) {
            let f = j.p.media(j.dir, f);
            match ff::probe(&f) {
                Ok(m) => {
                    let bubble = Stage::new(j.p, &Default::default(), j.size).webcam_rect(j.p, &Default::default(), j.size)[3];
                    let px = if need || alpha_format(j.s.format) { bubble * 1.5 } else { j.size.1 as f32 };
                    let fps = if m.fps > 1.0 { m.fps.min(j.fps) } else { 30.0 };
                    cam = Some((f, m, fps, (px.ceil() as u32).max(64)));
                }
                Err(e) if need => log::warn!("webcam left out: {e}"),
                Err(e) => return Err(e.context("The webcam recording cannot be opened.")),
            }
        }
        let mut at = 0.0;
        let starts = j.p.clips.iter().map(|c| { let s = at; at += (c.end - c.start).max(0.0) / c.speed.max(0.01); s }).collect();
        Ok(Media { file, src_fps: info.fps.max(r.fps as f64), info, pix: if plain { Pix::Nv12 } else { Pix::Rgba }, now: None, next: None, starts, cam, cam_now: None })
    }
    fn open(&self, j: &Job, i: usize) -> Result<VideoReader> {
        let c = &j.p.clips[i];
        // Ask for exactly the pictures this clip's speed needs, never more than were recorded.
        let fps = (j.fps / c.speed.max(0.01)).min(if self.src_fps > 1.0 { self.src_fps.max(j.fps.min(self.src_fps * 2.0)) } else { 60.0 });
        VideoReader::open_at(&self.file, &self.info, fps, u32::MAX, c.start, self.pix, c.start)
    }
    #[allow(clippy::type_complexity)]
    fn at(&mut self, j: &Job, f: &kc_core::FrameState) -> Result<(Option<(VideoFrame, &'static str, bool)>, Option<VideoFrame>)> {
        let i = f.clip.min(j.p.clips.len() - 1);
        let mut screen = None;
        if j.s.layer != Layer::WebcamOnly {
            if self.now.as_ref().is_none_or(|n| n.0 != i) {
                self.now = None;
                self.now = Some(match self.next.take() { Some(n) if n.0 == i => n, _ => (i, self.open(j, i)?) });
            }
            if self.next.is_none() && i + 1 < j.p.clips.len() && self.starts[i + 1] - f.t_out < 1.0 { self.next = Some((i + 1, self.open(j, i + 1)?)); }
            let r = &mut self.now.as_mut().unwrap().1;
            let (m, full) = r.colour();
            screen = Some((r.wait(f.t_src)?, m, full));
        }
        let mut webcam = None;
        if let Some((file, m, fps, h)) = &self.cam {
            let t = f.t_src + j.p.recording.webcam_offset;
            let speed = j.p.clips[i].speed.max(0.01);
            if t >= 0.0 && t <= m.duration + 1.0 {
                if self.cam_now.as_ref().is_none_or(|n| n.0 != i) { self.cam_now = None; self.cam_now = Some((i, VideoReader::open_at(file, m, (fps / speed.max(1.0)).max(1.0), *h, 0.0, Pix::Rgba, t)?)); }
                webcam = Some(self.cam_now.as_mut().unwrap().1.wait(t)?);
            }
        }
        Ok((screen, webcam))
    }
}

/// A GPU device of our own, for work without a window. Prefers the fast adapter; falls back to software.
pub fn headless() -> Result<(wgpu::Device, wgpu::Queue)> {
    let mut last = String::new();
    // Never probe OpenGL: on some AMD drivers that hangs.
    for backends in [wgpu::Backends::DX12, wgpu::Backends::VULKAN] {
        let inst = wgpu::Instance::new(wgpu::InstanceDescriptor { backends, ..wgpu::InstanceDescriptor::new_without_display_handle() });
        for force_fallback_adapter in [false, true] {
            let a = match pollster::block_on(inst.request_adapter(&wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::HighPerformance, force_fallback_adapter, ..Default::default() })) { Ok(a) => a, Err(e) => { last = e.to_string(); continue } };
            let lim = a.limits();
            let required_limits = wgpu::Limits { max_texture_dimension_2d: lim.max_texture_dimension_2d, max_buffer_size: lim.max_buffer_size, max_storage_buffer_binding_size: lim.max_storage_buffer_binding_size, ..Default::default() };
            match pollster::block_on(a.request_device(&wgpu::DeviceDescriptor { label: Some("kustcast"), required_limits, ..Default::default() })) {
                Ok(d) => { log::info!("rendering on {} ({:?})", a.get_info().name, a.get_info().backend); return Ok(d); }
                Err(e) => last = e.to_string(),
            }
        }
    }
    bail!("No graphics device is available for rendering: {last}")
}
