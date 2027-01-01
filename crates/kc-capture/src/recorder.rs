//! Ties the capture threads together.
use crate::audio::{self, AudioJob, Input};
use crate::clock::{frame_count, qpc, Clock, SEC};
use crate::input::InputRecorder;
use crate::video::{self, VideoJob};
use crate::webcam::{self, Plug, WebcamJob};
use crate::{journal, win, RecClock, RecordOptions, SourceId, Stats};
use anyhow::{anyhow, Context, Result};
use kc_core::{InputEvents, Recording};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// State every capture thread sees.
#[derive(Default)]
pub struct Shared {
    pub clock: Clock, pub stop: AtomicBool, pub frames: AtomicU64, pub dropped: AtomicU64,
    /// f32 bits.
    pub mic_level: AtomicU32, pub system_level: AtomicU32,
    pub markers: Mutex<Vec<f64>>,
    /// Source time of the webcam's first picture.
    pub webcam_start: Mutex<Option<f64>>,
    failure: Mutex<Option<String>>, warnings: Mutex<Vec<String>>,
}
impl Shared {
    pub fn fail(&self, m: &str) { log::error!("{m}"); self.failure.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(|| m.to_string()); }
    pub fn warn(&self, m: &str) { log::warn!("{m}"); self.warnings.lock().unwrap_or_else(|e| e.into_inner()).push(m.to_string()); }
}

/// Wait for a thread, but never for ever: None if it is stuck (it is left behind) or panicked.
pub fn join_within<T>(h: JoinHandle<T>, d: Duration) -> Option<T> {
    let until = Instant::now() + d;
    while !h.is_finished() { if Instant::now() > until { log::warn!("a capture thread did not stop in time"); return None; } std::thread::sleep(Duration::from_millis(2)); }
    h.join().ok()
}

fn spawn<T: Send + 'static, R: Send + 'static>(name: &str, f: impl FnOnce(SyncSender<Result<R>>) -> Result<T> + Send + 'static) -> Result<(JoinHandle<Result<T>>, Receiver<Result<R>>)> {
    let (tx, rx) = sync_channel(1);
    Ok((std::thread::Builder::new().name(name.into()).spawn(move || f(tx))?, rx))
}
fn wait<R>(rx: Receiver<Result<R>>, secs: u64, what: &str) -> Result<R> { rx.recv_timeout(Duration::from_secs(secs)).map_err(|_| anyhow!("{what} did not start"))? }

/// A running recording. All calls are non-blocking except `stop`.
pub struct Recorder {
    s: Arc<Shared>, o: RecordOptions, size: (u32, u32), dpi: f32, name: String,
    video: Option<JoinHandle<Result<u64>>>, mic: Option<JoinHandle<Result<()>>>, system: Option<JoinHandle<Result<()>>>, webcam: Option<JoinHandle<Result<f64>>>,
    plug: Arc<Plug>, input: Option<InputRecorder>, journal: Option<JoinHandle<()>>,
}
const FILES: [&str; 4] = ["screen.mp4", "mic.wav", "system.wav", "webcam.mp4"];

impl Recorder {
    /// Opens everything first and only then starts the clock, so all tracks begin at source time 0.
    /// Takes a few hundred milliseconds, longer with a webcam that is slow to wake.
    pub fn start(mut o: RecordOptions) -> Result<Self> {
        let _dpi = win::DpiScope::new();
        o.fps = o.fps.clamp(1, 240);
        if matches!(o.source, SourceId::Window(_)) { o.area = None; }
        std::fs::create_dir_all(&o.out_dir).with_context(|| format!("Cannot create {}", o.out_dir.display()))?;
        if let SourceId::Window(w) = o.source { restore(w); }
        let name = match o.source { SourceId::Window(w) => win::window_title(win::hwnd(w)), SourceId::Monitor(_) => crate::list_sources().ok().and_then(|l| l.into_iter().find(|x| x.id == o.source)).map(|x| x.title).unwrap_or_else(|| "Display".into()) };
        let mut r = Recorder { s: Arc::new(Shared::default()), size: (0, 0), dpi: win::dpi_scale(&o.source), name, o, video: None, mic: None, system: None, webcam: None, plug: Default::default(), input: None, journal: None };
        match r.open() {
            Ok(()) => { r.s.clock.begin(qpc()); Ok(r) }
            Err(e) => {
                let _ = r.shutdown();
                for f in FILES.into_iter().chain([journal::STATE]) { let _ = std::fs::remove_file(r.o.out_dir.join(f)); }
                Err(e)
            }
        }
    }
    fn open(&mut self) -> Result<()> {
        let (o, s) = (self.o.clone(), self.s.clone());
        let file = |i: usize| -> PathBuf { o.out_dir.join(FILES[i]) };
        let job = VideoJob { id: o.source.clone(), area: o.area, fps: o.fps, path: file(0), shared: s.clone() };
        let (h, video) = spawn("kc-video", move |tx| video::run(job, tx))?;
        self.video = Some(h);
        let mut waits = vec![];
        if let Some(id) = o.mic.clone() {
            let job = AudioJob { input: Input::Mic(id), path: file(1), fps: o.fps, shared: s.clone() };
            let (h, rx) = spawn("kc-mic", move |tx| audio::run(job, tx))?;
            self.mic = Some(h);
            waits.push((rx, 6, "The microphone"));
        }
        if o.system_audio {
            let job = AudioJob { input: Input::System, path: file(2), fps: o.fps, shared: s.clone() };
            let (h, rx) = spawn("kc-system", move |tx| audio::run(job, tx))?;
            self.system = Some(h);
            waits.push((rx, 6, "System sound"));
        }
        if let Some(id) = o.webcam.clone() {
            let job = WebcamJob { id, path: file(3), shared: s.clone(), plug: self.plug.clone() };
            let (h, rx) = spawn("kc-webcam", move |tx| webcam::run(job, tx))?;
            self.webcam = Some(h);
            waits.push((rx, 12, "The webcam"));
        }
        self.size = wait(video, 12, "Screen capture")?;
        for (rx, secs, what) in waits { wait(rx, secs, what)?; }
        if o.record_input { self.input = Some(InputRecorder::start(o.source.clone(), o.area, self.size, s.clone())?); }
        // From here on a crash can be undone. An offset above zero means "not known yet".
        let mut rec = self.describe(0.0, o.mic.is_some(), o.system_audio, o.webcam.is_some());
        if o.webcam.is_some() { rec.webcam_offset = 1.0; }
        self.journal = Some(journal::start(o.out_dir.clone(), rec, self.input.as_ref().map(|i| i.tap.clone()), s)?);
        Ok(())
    }
    fn describe(&self, duration: f64, mic: bool, system: bool, webcam: bool) -> Recording {
        let keep = |ok: bool, i: usize| ok.then(|| FILES[i].to_string());
        Recording {
            video: FILES[0].into(), width: self.size.0, height: self.size.1, fps: self.o.fps as f32, duration, dpi_scale: self.dpi, source_name: self.name.clone(),
            mic: keep(mic, 1), system_audio: keep(system, 2), webcam: keep(webcam, 3), ..Default::default()
        }
    }
    pub fn pause(&self) { self.s.clock.pause(qpc()); }
    pub fn resume(&self) { self.s.clock.resume(qpc()); }
    pub fn is_paused(&self) -> bool { self.s.clock.paused() }
    /// "Zoom here" marker at the current time.
    pub fn mark(&self) { self.s.markers.lock().unwrap_or_else(|e| e.into_inner()).push(self.time()); }
    /// Current source time in seconds; holds still while paused.
    pub fn time(&self) -> f64 { self.s.clock.clamped(qpc()) }
    /// Size of the video being written.
    pub fn video_size(&self) -> (u32, u32) { self.size }
    pub fn stats(&self) -> Stats {
        let l = |a: &AtomicU32| f32::from_bits(a.load(Ordering::Relaxed));
        Stats { elapsed: self.time(), frames: self.s.frames.load(Ordering::Relaxed), dropped: self.s.dropped.load(Ordering::Relaxed), mic_level: l(&self.s.mic_level), system_level: l(&self.s.system_level) }
    }
    /// Instant of source time 0; events made elsewhere use it as their clock. Pausing moves it, so after
    /// `resume` ask again (or use `time`).
    pub fn clock(&self) -> RecClock {
        let now = Instant::now();
        RecClock { start: now.checked_sub(Duration::from_secs_f64(self.time())).unwrap_or(now) }
    }
    /// Set when capture died on its own (window closed, device lost). Data so far is still finalised by `stop`.
    pub fn failure(&self) -> Option<String> { self.s.failure.lock().unwrap_or_else(|e| e.into_inner()).clone() }
    /// Things that went wrong without ending the recording, such as a microphone being unplugged.
    pub fn warnings(&self) -> Vec<String> { self.s.warnings.lock().unwrap_or_else(|e| e.into_inner()).clone() }

    /// Finalise media. Writes events.json when record_input. Returns paths relative to out_dir.
    pub fn stop(mut self) -> Result<(Recording, InputEvents)> {
        let (frames, mic, system, webcam, mut ev) = self.shutdown();
        if let Err(e) = frames {
            // What was written up to the failure is as good as after a crash.
            return match journal::recover(&self.o.out_dir) { Ok(Some(r)) => { log::warn!("recovered after: {e:#}"); Ok(r) } _ => Err(e) };
        }
        let duration = frame_count(self.s.clock.clamped(i64::MAX / 4), self.o.fps) as f64 / self.o.fps as f64;
        ev.markers = self.s.markers.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if self.o.record_input { journal::save_events(&self.o.out_dir, &ev)?; }
        let rec = Recording { webcam_offset: webcam.map_or(0.0, |t| -t), ..self.describe(duration, mic, system, webcam.is_some()) };
        journal::save_state(&self.o.out_dir, &rec, true)?;
        Ok((rec, ev))
    }

    /// Every wait here has a limit, so a broken driver cannot hang the app.
    fn shutdown(&mut self) -> (Result<u64>, bool, bool, Option<f64>, InputEvents) {
        self.s.clock.finish(qpc());
        self.s.stop.store(true, Ordering::SeqCst);
        if let Some(j) = self.journal.take() { join_within(j, Duration::from_secs(2)); }
        let ev = self.input.take().map(InputRecorder::stop).unwrap_or_default();
        let s = self.s.clone();
        let webcam = self.webcam.take().and_then(|h| {
            let until = qpc() + 3 * SEC;
            while !h.is_finished() && qpc() < until { std::thread::sleep(Duration::from_millis(5)); }
            // Stuck or not, the camera must be off now.
            self.plug.pull();
            match join_within(h, Duration::from_secs(10)) { Some(Ok(t)) => Some(t), Some(Err(e)) => { s.warn(&format!("No webcam video: {e:#}")); None } None => { s.warn("No webcam video: the camera driver hung"); None } }
        });
        let sound = |h: Option<JoinHandle<Result<()>>>, what: &str| h.is_some_and(|h| match join_within(h, Duration::from_secs(10)) { Some(Ok(())) => true, Some(Err(e)) => { s.warn(&format!("No {what}: {e:#}")); false } None => { s.warn(&format!("No {what}: the sound driver hung")); false } });
        let (mic, system) = (sound(self.mic.take(), "microphone track"), sound(self.system.take(), "system sound track"));
        let frames = match self.video.take() { Some(h) => join_within(h, Duration::from_secs(60)).unwrap_or_else(|| Err(anyhow!("The video encoder hung while finishing"))), None => Err(anyhow!("not recording")) };
        (frames, mic, system, webcam, ev)
    }
}
impl Drop for Recorder { fn drop(&mut self) { if self.video.is_some() { let _ = self.shutdown(); } } }

/// A minimised window has no picture; bring it back without taking focus.
fn restore(w: isize) {
    use windows::Win32::UI::WindowsAndMessaging::*;
    unsafe {
        let h = win::hwnd(w);
        if !IsIconic(h).as_bool() { return; }
        let _ = ShowWindowAsync(h, SW_SHOWNOACTIVATE);
        for _ in 0..50 { if !IsIconic(h).as_bool() { break; } std::thread::sleep(Duration::from_millis(20)); }
        // Let the restore animation finish so the first frame has the real size.
        std::thread::sleep(Duration::from_millis(300));
    }
}
