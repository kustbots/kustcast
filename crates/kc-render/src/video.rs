//! Read-ahead video decoding through an ffmpeg child process.
use crate::ff::{self, Proc};
use anyhow::{anyhow, bail, Result};
use std::collections::VecDeque;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// One decoded picture, tightly packed RGBA8.
#[derive(Clone)]
pub struct VideoFrame { pub width: u32, pub height: u32, pub t: f64, pub data: Arc<Vec<u8>> }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pix { Rgba, Nv12 }

struct Spec { file: PathBuf, fps: f64, origin: f64, w: u32, h: u32, src: (u32, u32), pix: Pix, matrix: &'static str, full: bool, hw: bool, cap: usize }
impl Spec {
    fn bytes(&self) -> usize { let n = self.w as usize * self.h as usize; match self.pix { Pix::Rgba => n * 4, Pix::Nv12 => n * 3 / 2 } }
    fn spawn(&self, k: i64, hw: bool) -> Result<Proc> {
        let t = self.origin + k as f64 / self.fps;
        let mut c = ff::ffmpeg()?;
        if hw { c.args(["-hwaccel", "d3d11va"]); }
        // Start from the keyframe at or before t and let the fps filter pick the picture on screen at t. (A plain
        // accurate seek drops it when the recording is variable-rate and nothing changed for a while.)
        c.args(["-noaccurate_seek", "-ss", &format!("{t:.6}"), "-copyts", "-start_at_zero", "-i"]).arg(&self.file);
        let range = if self.full { "pc" } else { "tv" };
        let mut vf = format!("setpts=PTS-{:.6}/TB,fps=fps={:.6}:start_time={:.6}", self.origin, self.fps, k as f64 / self.fps);
        let size = if (self.w, self.h) != self.src { format!("{}:{}:flags=bicubic:", self.w, self.h) } else { String::new() };
        match self.pix {
            // Resize in YUV, then convert with full chroma: quicker than both at once, and colours match the export.
            Pix::Rgba => {
                if !size.is_empty() { vf += &format!(",scale={size}in_range={range}:out_range={range},format=yuv444p"); }
                vf += &format!(",scale=in_color_matrix={}:in_range={range}:out_range=pc:flags=accurate_rnd+full_chroma_int,format=rgba", self.matrix);
            }
            Pix::Nv12 if !size.is_empty() => vf += &format!(",scale={size}in_range={range}:out_range={range},format=nv12"),
            Pix::Nv12 => vf += ",format=nv12",
        }
        c.args(["-map", "0:v:0", "-vf", &vf, "-fps_mode", "passthrough", "-f", "rawvideo", "pipe:1"]);
        c.stdin(Stdio::null()).stdout(Stdio::piped());
        Proc::spawn(c)
    }
}

#[derive(Default)]
struct State {
    buf: VecDeque<(i64, Arc<Vec<u8>>)>,
    last: Option<(i64, Arc<Vec<u8>>)>,
    want: i64, next: i64,
    restart: Option<i64>,
    starting: bool, eof: bool, stop: bool,
    err: Option<String>,
    pool: Vec<Vec<u8>>,
    child: Option<Proc>,
}
impl State {
    fn recycle(&mut self, a: Arc<Vec<u8>>) { if self.pool.len() < 3 { if let Ok(v) = Arc::try_unwrap(a) { self.pool.push(v); } } }
    /// Drops pictures behind `want`, keeping two for small steps back.
    fn prune(&mut self) { while self.buf.len() > 3 && self.buf[3].0 <= self.want { let f = self.buf.pop_front().unwrap(); self.recycle(f.1); } }
    fn pick(&self) -> Option<&(i64, Arc<Vec<u8>>)> { self.buf.iter().rev().find(|f| f.0 <= self.want) }
}
struct Shared { spec: Spec, st: Mutex<State>, cv: Condvar }

/// Background-threaded decoder. Sequential reads are fast; a jump restarts decoding there.
pub struct VideoReader { sh: Arc<Shared>, thread: Option<std::thread::JoinHandle<()>> }

/// Read-ahead never holds more than this, whatever the resolution.
const MAX_BUFFER: usize = 160 << 20;

impl VideoReader {
    /// Decodes at constant `fps`, scaled so the height is at most `max_height`.
    pub fn open(file: &Path, fps: f64, max_height: u32) -> Result<Self> { Self::open_at(file, &ff::probe(file)?, fps, max_height, 0.0, Pix::Rgba, 0.0) }

    /// `origin` is the source time of picture 0, so odd clip starts and speeds land exactly on frames.
    pub(crate) fn open_at(file: &Path, m: &ff::Media, fps: f64, max_height: u32, origin: f64, pix: Pix, start: f64) -> Result<Self> {
        if !m.video || m.width == 0 || m.height == 0 { bail!("{} has no video in it.", file.display()); }
        let fps = if fps.is_finite() && fps > 0.0 { fps.min(480.0) } else { 60.0 };
        let even = |v: f64| ((v / 2.0).round() as u32 * 2).max(2);
        let k = (max_height.max(2) as f64 / m.height as f64).min(1.0);
        // RGBA keeps odd sizes exactly; 4:2:0 cannot.
        let (w, h) = if k < 1.0 || pix == Pix::Nv12 { (even(m.width as f64 * k), even(m.height as f64 * k)) } else { (m.width, m.height) };
        let matrix = match m.matrix.as_str() {
            "bt709" => "bt709", "smpte170m" | "bt470bg" | "fcc" => "bt601", "bt2020nc" => "bt2020",
            _ if m.height >= 720 => "bt709", _ => "bt601",
        };
        let mut spec = Spec { file: file.into(), fps, origin, w, h, src: (m.width, m.height), pix, matrix, full: m.range == "pc", hw: m.width * m.height >= 1280 * 720 && cfg!(windows), cap: 0 };
        spec.cap = (MAX_BUFFER / spec.bytes()).clamp(4, 24);
        let first = (((start - origin) * fps) + 0.01).floor().max(0.0) as i64;
        let sh = Arc::new(Shared { spec, st: Mutex::new(State { restart: Some(first), want: first, starting: true, ..Default::default() }), cv: Condvar::new() });
        let s2 = sh.clone();
        let thread = std::thread::Builder::new().name("video-decode".into()).spawn(move || worker(&s2))?;
        Ok(VideoReader { sh, thread: Some(thread) })
    }
    /// Decoded picture size.
    pub fn size(&self) -> (u32, u32) { (self.sh.spec.w, self.sh.spec.h) }
    pub(crate) fn colour(&self) -> (&'static str, bool) { (self.sh.spec.matrix, self.sh.spec.full) }

    fn frame(&self, f: &(i64, Arc<Vec<u8>>)) -> VideoFrame { VideoFrame { width: self.sh.spec.w, height: self.sh.spec.h, t: self.sh.spec.origin + f.0 as f64 / self.sh.spec.fps, data: f.1.clone() } }

    fn seek(&self, st: &mut State, t: f64) {
        let sp = &self.sh.spec;
        let k = ((t - sp.origin) * sp.fps + 0.01).floor().max(0.0) as i64;
        if st.want == k { return; }
        st.want = k;
        let lo = st.buf.front().map(|f| f.0).unwrap_or(st.next);
        let ahead = (sp.fps * 2.0) as i64 + sp.cap as i64;
        let ok = k >= lo && (st.eof || k <= st.next + ahead);
        if !ok && st.starting && st.restart.is_none() && st.err.is_none() { return; } // let the jump in progress land first; scrubbing then shows pictures
        if !ok {
            st.restart = Some(k);
            st.starting = true;
            st.eof = false;
            st.err = None;
            while let Some(f) = st.buf.pop_front() { st.recycle(f.1); }
            if let Some(c) = &mut st.child { let _ = c.child.kill(); }
        }
        st.prune();
        self.sh.cv.notify_all();
    }

    /// Never blocks: the best frame available for `t`, or None before the first one arrives.
    pub fn poll(&mut self, t: f64) -> Option<VideoFrame> {
        let mut st = self.sh.st.lock().unwrap();
        self.seek(&mut st, t);
        // A jump that landed somewhere else while the user kept scrubbing: go again from the newest position.
        if !st.starting && st.pick().is_none() && !st.buf.is_empty() { st.want = -1; self.seek(&mut st, t); }
        if let Some(f) = st.pick().cloned() { st.last = Some(f); }
        else if st.last.is_none() { st.last = st.buf.front().cloned(); }
        st.last.clone().map(|f| self.frame(&f))
    }

    /// Why decoding stopped, if it failed.
    pub fn error(&self) -> Option<String> { self.sh.st.lock().unwrap().err.clone() }

    /// Blocks until the exact frame for `t` is ready (export).
    pub fn wait(&mut self, t: f64) -> Result<VideoFrame> {
        let mut st = self.sh.st.lock().unwrap();
        let (mut mark, mut since) = (-1i64, Instant::now());
        loop {
            self.seek(&mut st, t);
            let want = st.want;
            if let Some(f) = st.pick() {
                if f.0 == want || st.eof { let f = f.clone(); return Ok(self.frame(&f)); }
            } else if !st.starting && !st.buf.is_empty() { st.want = -1; continue; } // landed in the wrong place: seek again
            if let Some(e) = &st.err { bail!("{}", e); }
            if st.next != mark { mark = st.next; since = Instant::now(); }
            if since.elapsed() > Duration::from_secs(45) { return Err(anyhow!("Reading the recording got stuck at {t:.1} s ({}).", self.sh.spec.file.display())); }
            st = self.sh.cv.wait_timeout(st, Duration::from_millis(500)).unwrap().0;
        }
    }
}
impl Drop for VideoReader {
    fn drop(&mut self) {
        {
            let mut st = self.sh.st.lock().unwrap_or_else(|e| e.into_inner());
            st.stop = true;
            if let Some(c) = &mut st.child { let _ = c.child.kill(); }
            self.sh.cv.notify_all();
        }
        if let Some(t) = self.thread.take() { let _ = t.join(); }
    }
}

fn worker(sh: &Shared) {
    let size = sh.spec.bytes();
    let mut hw = sh.spec.hw;
    'jobs: loop {
        let mut start = {
            let mut st = sh.st.lock().unwrap();
            loop {
                if st.stop { return; }
                if let Some(k) = st.restart.take() { st.next = k; break k; }
                st = sh.cv.wait(st).unwrap();
            }
        };
        let asked = start;
        // Retries: without hardware decoding, then from earlier on when asked for a time past the last picture.
        loop {
            let mut out = match sh.spec.spawn(start, hw) {
                Ok(mut p) => {
                    let so = p.child.stdout.take().unwrap();
                    let mut st = sh.st.lock().unwrap();
                    if st.stop { return; }
                    if st.restart.is_some() { continue 'jobs; }
                    st.child = Some(p);
                    so
                }
                Err(e) => { let mut st = sh.st.lock().unwrap(); st.err = Some(e.to_string()); st.starting = false; sh.cv.notify_all(); continue 'jobs; }
            };
            let mut k = start;
            loop {
                let mut b = { let mut st = sh.st.lock().unwrap(); st.pool.pop() }.unwrap_or_default();
                b.resize(size, 0);
                let ok = out.read_exact(&mut b).is_ok();
                let mut st = sh.st.lock().unwrap();
                if st.stop { let c = st.child.take(); drop(st); drop(c); return; }
                if st.restart.is_some() { st.pool.push(b); let c = st.child.take(); drop(st); drop(c); continue 'jobs; }
                if !ok { break; }
                if start < asked { st.buf.clear(); } // only the last picture matters here
                st.buf.push_back((k, Arc::new(b)));
                k += 1;
                st.next = k;
                if start >= asked { st.starting = false; }
                st.prune();
                sh.cv.notify_all();
                while !st.stop && st.restart.is_none() && st.buf.len() >= sh.spec.cap && st.buf[st.buf.len() - 3].0 > st.want { st = sh.cv.wait(st).unwrap(); }
            }
            // The child closed its output: finished, or failed.
            let child = sh.st.lock().unwrap().child.take();
            let (mut fine, mut msg) = (true, String::new());
            if let Some(mut c) = child { fine = c.child.wait().map(|s| s.success()).unwrap_or(false); msg = c.stderr(); }
            if k == start {
                if hw && !fine { hw = false; continue; }
                if start > 0 && fine { start = (start - (sh.spec.fps * 4.0) as i64).max(0).min(start - 1); if asked - start > (sh.spec.fps * 60.0) as i64 { start = 0; } continue; }
            }
            let mut st = sh.st.lock().unwrap();
            if st.restart.is_some() { continue 'jobs; }
            st.starting = false;
            if st.buf.is_empty() && st.last.is_none() { st.err = Some(ff::explain(&msg)); } else { st.eof = true; }
            sh.cv.notify_all();
            continue 'jobs;
        }
    }
}
