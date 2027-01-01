//! Sound: one mixer feeds both live playback and export, so what you hear is what you get.
//! Tracks are decoded once to a temporary PCM file (not RAM) and mixed on demand.
use crate::ff::{self, Proc};
use anyhow::{bail, Result};
use kc_core::*;
use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::*};
use std::sync::{Arc, Condvar, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

pub const RATE: f64 = 48000.0;

// ---------- decoded tracks
struct Store { path: PathBuf, file: std::fs::File, ch: usize, frames: AtomicU64, done: AtomicBool, cancel: AtomicBool, loud: Mutex<Loudness>, err: Mutex<Option<String>> }
impl Drop for Store { fn drop(&mut self) { let _ = std::fs::remove_file(&self.path); } }
/// A track as 48 kHz PCM in a temp file that disappears with the last user.
pub struct Pcm(Arc<Store>);
impl Drop for Pcm { fn drop(&mut self) { self.0.cancel.store(true, Relaxed); } }

type Key = (PathBuf, u64, Option<std::time::SystemTime>, bool);
fn registry() -> &'static Mutex<HashMap<Key, Weak<Pcm>>> { static R: OnceLock<Mutex<HashMap<Key, Weak<Pcm>>>> = OnceLock::new(); R.get_or_init(Default::default) }

impl Pcm {
    pub fn open(file: &Path, denoise: bool) -> Result<Arc<Pcm>> {
        let Ok(md) = std::fs::metadata(file) else { bail!("The audio file {} is missing.", file.display()) };
        let key = (file.to_path_buf(), md.len(), md.modified().ok(), denoise);
        let mut reg = registry().lock().unwrap();
        reg.retain(|_, w| w.strong_count() > 0);
        if let Some(p) = reg.get(&key).and_then(Weak::upgrade) { return Ok(p); }
        let m = ff::probe(file)?;
        if !m.audio { bail!("{} has no sound in it.", file.display()); }
        let ch = m.channels.clamp(1, 2) as usize;
        let dir = std::env::temp_dir().join("Kustcast");
        std::fs::create_dir_all(&dir)?;
        static SWEEP: std::sync::Once = std::sync::Once::new();
        SWEEP.call_once(|| for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            // Left behind by a crash.
            if e.path().extension().is_some_and(|x| x == "pcm") && e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|a| a > Duration::from_secs(86400)) { let _ = std::fs::remove_file(e.path()); }
        });
        static N: AtomicU64 = AtomicU64::new(0);
        let path = dir.join(format!("{}-{}.pcm", std::process::id(), N.fetch_add(1, Relaxed)));
        let f = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(true).open(&path)?;
        let st = Arc::new(Store { path, file: f, ch, frames: AtomicU64::new(0), done: AtomicBool::new(false), cancel: AtomicBool::new(false), loud: Mutex::new(Loudness::new(ch)), err: Mutex::new(None) });
        let (s, src) = (st.clone(), file.to_path_buf());
        std::thread::Builder::new().name("audio-decode".into()).spawn(move || {
            if let Err(e) = decode(&s, &src, denoise) { *s.err.lock().unwrap() = Some(e.to_string()); }
            s.done.store(true, Release);
        })?;
        let p = Arc::new(Pcm(st));
        reg.insert(key, Arc::downgrade(&p));
        Ok(p)
    }
    fn done(&self) -> bool { self.0.done.load(Acquire) }
    /// Blocks until fully decoded.
    pub fn ready(&self, mut tick: impl FnMut() -> bool) -> Result<()> {
        while !self.done() { if !tick() { bail!(ff::CANCELLED); } std::thread::sleep(Duration::from_millis(5)); }
        if let Some(e) = self.0.err.lock().unwrap().clone() { bail!("{e}"); }
        Ok(())
    }
    fn lufs(&self) -> Option<f64> { self.0.loud.lock().unwrap().integrated() }
    /// Stereo frames starting at `at`; silence outside the file (or not decoded yet).
    fn read(&self, at: i64, out: &mut [f32]) {
        out.fill(0.0);
        let have = self.0.frames.load(Acquire) as i64;
        let n = out.len() as i64 / 2;
        let (a, b) = (at.max(0), (at + n).min(have));
        if b <= a { return; }
        let ch = self.0.ch;
        let mut raw = vec![0u8; (b - a) as usize * ch * 2];
        if read_at(&self.0.file, &mut raw, a as u64 * ch as u64 * 2).is_err() { return; }
        let o = &mut out[((a - at) * 2) as usize..];
        for (d, s) in o.chunks_exact_mut(2).zip(raw.chunks_exact(ch * 2)) {
            let l = i16::from_le_bytes([s[0], s[1]]) as f32 / 32768.0;
            d[0] = l;
            d[1] = if ch == 2 { i16::from_le_bytes([s[2], s[3]]) as f32 / 32768.0 } else { l };
        }
    }
}
#[cfg(windows)]
fn read_at(f: &std::fs::File, mut b: &mut [u8], mut at: u64) -> std::io::Result<()> {
    use std::os::windows::fs::FileExt;
    while !b.is_empty() { let n = f.seek_read(b, at)?; if n == 0 { return Err(std::io::ErrorKind::UnexpectedEof.into()); } b = &mut b[n..]; at += n as u64; }
    Ok(())
}
#[cfg(unix)]
fn read_at(f: &std::fs::File, b: &mut [u8], at: u64) -> std::io::Result<()> { std::os::unix::fs::FileExt::read_exact_at(f, b, at) }
#[cfg(windows)]
fn write_at(f: &std::fs::File, mut b: &[u8], mut at: u64) -> std::io::Result<()> {
    use std::os::windows::fs::FileExt;
    while !b.is_empty() { let n = f.seek_write(b, at)?; b = &b[n..]; at += n as u64; }
    Ok(())
}
#[cfg(unix)]
fn write_at(f: &std::fs::File, b: &[u8], at: u64) -> std::io::Result<()> { std::os::unix::fs::FileExt::write_all_at(f, b, at) }

fn decode(s: &Store, src: &Path, denoise: bool) -> Result<()> {
    let mut c = ff::ffmpeg()?;
    c.arg("-i").arg(src).args(["-map", "0:a:0", "-vn"]);
    // Rumble out first, then a tracking spectral denoiser gentle enough to keep the voice natural.
    c.args(["-af", if denoise { "aresample=48000:async=1:first_pts=0,highpass=f=75,afftdn=nr=16:nf=-42:tn=1" } else { "aresample=48000:async=1:first_pts=0" }]);
    c.args(["-ac", &s.ch.to_string(), "-ar", "48000", "-f", "s16le", "pipe:1"]).stdin(Stdio::null()).stdout(Stdio::piped());
    let mut p = Proc::spawn(c)?;
    let mut out = p.child.stdout.take().unwrap();
    let (mut buf, mut have, fb) = (vec![0u8; 1 << 17], 0usize, s.ch * 2);
    let mut total = 0u64;
    loop {
        if s.cancel.load(Relaxed) { return Ok(()); }
        let n = out.read(&mut buf[have..])?;
        have += n;
        let whole = have / fb * fb;
        if whole > 0 {
            write_at(&s.file, &buf[..whole], total * fb as u64)?;
            let v: Vec<f32> = buf[..whole].chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0).collect();
            s.loud.lock().unwrap().push(&v);
            total += (whole / fb) as u64;
            s.frames.store(total, Release);
            buf.copy_within(whole..have, 0);
            have -= whole;
        }
        if n == 0 { break; }
    }
    p.finish(Duration::from_secs(20), || true)
}

/// ITU-R BS.1770 loudness with gating.
struct Loudness { ch: usize, z: Vec<[f64; 4]>, sum: f64, n: usize, tenths: Vec<f64> }
impl Loudness {
    fn new(ch: usize) -> Self { Loudness { ch, z: vec![[0.0; 4]; ch], sum: 0.0, n: 0, tenths: vec![] } }
    fn push(&mut self, v: &[f32]) {
        for f in v.chunks_exact(self.ch) {
            for (c, x) in f.iter().enumerate() {
                let z = &mut self.z[c];
                let w = *x as f64 + 1.69065929318241 * z[0] - 0.73248077421585 * z[1];
                let y = 1.53512485958697 * w - 2.69169618940638 * z[0] + 1.19839281085285 * z[1];
                z[1] = z[0]; z[0] = w;
                let w2 = y + 1.99004745483398 * z[2] - 0.99007225036621 * z[3];
                let o = w2 - 2.0 * z[2] + z[3];
                z[3] = z[2]; z[2] = w2;
                // A mono file plays from both speakers.
                self.sum += o * o * if self.ch == 1 { 2.0 } else { 1.0 };
            }
            self.n += 1;
            if self.n == 4800 { self.tenths.push(self.sum / 4800.0); self.sum = 0.0; self.n = 0; }
        }
    }
    fn integrated(&self) -> Option<f64> {
        let db = |e: f64| -0.691 + 10.0 * e.max(1e-15).log10();
        let b: Vec<f64> = self.tenths.windows(4).map(|w| w.iter().sum::<f64>() / 4.0).filter(|e| db(*e) > -70.0).collect();
        if b.is_empty() { return None; }
        let rel = db(b.iter().sum::<f64>() / b.len() as f64) - 10.0;
        let g: Vec<f64> = b.into_iter().filter(|e| db(*e) > rel).collect();
        (!g.is_empty()).then(|| db(g.iter().sum::<f64>() / g.len() as f64))
    }
}

// ---------- speed change that keeps the pitch (waveform-similarity overlap-add)
const HOP: usize = 960;
const SEEK: i64 = 480;
struct Stretch { from: f64, speed: f64, k: u64, prev: i64, tail: Vec<f32>, out: VecDeque<f32> }
impl Stretch {
    fn new(from: f64, speed: f64) -> Self { Stretch { from, speed, k: 0, prev: 0, tail: vec![0.0; HOP * 2], out: VecDeque::new() } }
    fn fill(&mut self, p: &Pcm, out: &mut [f32]) {
        while self.out.len() < out.len() { self.step(p); }
        let n = out.len();
        for (o, v) in out.iter_mut().zip(self.out.drain(..n)) { *o = v; }
    }
    fn step(&mut self, p: &Pcm) {
        let ideal = (self.from + self.k as f64 * HOP as f64 * self.speed).round() as i64;
        let span = HOP * 2 + 2 * SEEK as usize;
        let mut src = vec![0.0; span * 2];
        p.read(ideal - SEEK, &mut src);
        let mut best = SEEK as usize;
        if self.k > 0 {
            // Find where the source best continues what was just played.
            let mut want = vec![0.0; HOP * 2];
            p.read(self.prev + HOP as i64, &mut want);
            let mono = |v: &[f32]| v.chunks_exact(2).map(|c| c[0] + c[1]).collect::<Vec<f32>>();
            let (w, s) = (mono(&want), mono(&src));
            let score = |o: usize, step: usize| {
                let (mut xy, mut yy) = (0f32, 1e-6f32);
                let mut i = 0;
                while i < HOP { let y = s[o + i]; xy += w[i] * y; yy += y * y; i += step; }
                xy / yy.sqrt()
            };
            let pick = |it: &mut dyn Iterator<Item = usize>, step| { let (mut b, mut m) = (SEEK as usize, f32::MIN); for o in it { let v = score(o, step); if v > m { m = v; b = o; } } b };
            let c = pick(&mut (0..=2 * SEEK as usize).step_by(6), 4);
            best = pick(&mut (c.saturating_sub(6)..=(c + 6).min(2 * SEEK as usize)), 2);
        }
        for i in 0..HOP {
            let w = if self.k == 0 { 1.0 } else { 0.5 - 0.5 * (std::f32::consts::PI * (i as f32 + 0.5) / HOP as f32).cos() };
            for c in 0..2 {
                self.out.push_back(self.tail[i * 2 + c] + src[(best + i) * 2 + c] * w);
                self.tail[i * 2 + c] = src[(best + HOP + i) * 2 + c] * (0.5 + 0.5 * (std::f32::consts::PI * (i as f32 + 0.5) / HOP as f32).cos());
            }
        }
        self.prev = ideal - SEEK + best as i64;
        self.k += 1;
    }
}

// ---------- click sounds, synthesised
fn click_sounds(kind: ClickSound) -> [Vec<f32>; 2] {
    let noise = |i: usize| { let mut x = (i as u32).wrapping_mul(0x9E37_79B1) ^ 0x5bd1_e995; x ^= x >> 13; x = x.wrapping_mul(0x85EB_CA6B); ((x ^ (x >> 16)) as f32 / u32::MAX as f32) * 2.0 - 1.0 };
    let tau = std::f32::consts::TAU;
    let make = |ms: f32, f: &dyn Fn(f32, f32) -> f32| {
        let n = (ms * 48.0) as usize;
        let (mut lp, mut v) = (0f32, Vec::with_capacity(n));
        for i in 0..n {
            let t = i as f32 / 48000.0;
            lp += (noise(i) - lp) * 0.38; // soften the hiss
            v.push(f(t, lp) * (i as f32 / 20.0).min(1.0) * ((n - i) as f32 / 96.0).min(1.0));
        }
        v
    };
    match kind {
        ClickSound::None => [vec![], vec![]],
        ClickSound::Soft => [make(60.0, &|t, n| 0.55 * (tau * 210.0 * t).sin() * (-t * 95.0).exp() + 0.50 * n * (-t * 330.0).exp()), make(40.0, &|t, n| 0.12 * (tau * 290.0 * t).sin() * (-t * 130.0).exp() + 0.16 * n * (-t * 420.0).exp())],
        ClickSound::Mechanical => [
            make(70.0, &|t, n| 1.15 * n * (-t * 420.0).exp() + 0.35 * (tau * 2350.0 * t).sin() * (-t * 300.0).exp() + 0.42 * (tau * 165.0 * t).sin() * (-t * 75.0).exp()),
            make(55.0, &|t, n| 0.62 * n * (-t * 520.0).exp() + 0.24 * (tau * 3100.0 * t).sin() * (-t * 380.0).exp() + 0.15 * (tau * 230.0 * t).sin() * (-t * 110.0).exp())],
        ClickSound::Pop => [make(85.0, &|t, _| { let p = 430.0 * t + 620.0 / 38.0 * (1.0 - (-t * 38.0).exp()); 0.78 * (tau * p).sin() * (-t * 52.0).exp() }), vec![]],
    }
}

// ---------- mixer
#[derive(Clone, Copy, PartialEq)]
enum Role { Mic, System, Music }
struct Track { pcm: Arc<Pcm>, role: Role, offset: f64, gain: f32, auto: f32, known: bool, stretch: Option<(usize, Stretch)> }
struct Span { start: u64, end: u64, src: f64, speed: f64, muted: bool, fade_in: bool, fade_out: bool }

/// Peaks are turned down 5 ms before they arrive, so loudness can be raised without clipping.
struct Limiter { line: VecDeque<[f32; 2]>, need: f32, hold: u32, g: f32 }
const AHEAD: usize = 240;
impl Limiter {
    fn new() -> Self { Limiter { line: VecDeque::from(vec![[0.0; 2]; AHEAD]), need: 1.0, hold: 0, g: 1.0 } }
    fn run(&mut self, x: [f32; 2]) -> [f32; 2] {
        let want = (0.89 / x[0].abs().max(x[1].abs()).max(1e-6)).min(1.0);
        if want <= self.need { self.need = want; self.hold = AHEAD as u32 * 2; } else if self.hold > 0 { self.hold -= 1; } else { self.need += (want - self.need) * 0.00035; }
        self.g += (self.need - self.g) * if self.need < self.g { 0.022 } else { 0.002 };
        self.line.push_back(x);
        let o = self.line.pop_front().unwrap();
        [(o[0] * self.g).clamp(-0.97, 0.97), (o[1] * self.g).clamp(-0.97, 0.97)]
    }
}

pub struct Mixer { tracks: Vec<Track>, spans: Vec<Span>, normalize: bool, duck: bool, clicks: Vec<(u64, usize)>, sounds: [Vec<f32>; 2], click_gain: f32, pos: u64, lim: Limiter, duck_g: f32, voice: f32, voice_hold: u32, pub total: u64 }

impl Mixer {
    /// Missing or silent files become warnings, so a lost music file never blocks an export.
    pub fn new(p: &Project, dir: &Path, ev: &InputEvents) -> (Self, Vec<String>) {
        let (mut tracks, mut warn) = (vec![], vec![]);
        let a = &p.audio;
        let r = &p.recording;
        for (f, role, offset, gain) in [(&r.mic, Role::Mic, r.mic_offset, a.mic_gain), (&r.system_audio, Role::System, r.system_offset, a.system_gain), (&a.music, Role::Music, 0.0, a.music_gain)] {
            let Some(f) = f.as_ref().filter(|f| !f.is_empty() && gain > 0.0) else { continue };
            match Pcm::open(&p.media(dir, f), a.denoise && role == Role::Mic) {
                Ok(pcm) => tracks.push(Track { pcm, role, offset, gain: gain.min(10.0), auto: 1.0, known: false, stretch: None }),
                Err(e) => warn.push(e.to_string()),
            }
        }
        let (mut spans, mut at) = (Vec::<Span>::new(), 0f64);
        for c in &p.clips {
            let speed = c.speed.max(0.01);
            let len = (c.end - c.start).max(0.0) / speed * RATE;
            let (s, e) = (at.round() as u64, (at + len).round() as u64);
            at += len;
            if e <= s { continue; }
            // A cut that only splits the recording must stay seamless.
            let joined = spans.last().is_some_and(|l| (l.src + (l.end - l.start) as f64 / RATE * l.speed - c.start).abs() < 0.002 && l.speed == speed && l.muted == c.muted);
            if let (true, Some(l)) = (joined, spans.last_mut()) { l.end = e; continue; }
            spans.push(Span { start: s, end: e, src: c.start, speed, muted: c.muted, fade_in: true, fade_out: true });
        }
        let total = at.round() as u64;
        let mut clicks = vec![];
        if p.cursor.click_sound != ClickSound::None && p.cursor.click_volume > 0.0 {
            for c in &ev.clicks {
                if let Some(t) = p.to_output(c.t) { clicks.push(((t * RATE) as u64, 0)); }
                if c.up_t > c.t + 0.03 { if let Some(t) = p.to_output(c.up_t) { clicks.push(((t * RATE) as u64, 1)); } }
            }
            clicks.sort();
        }
        (Mixer { tracks, spans, normalize: a.normalize, duck: a.duck, clicks, sounds: click_sounds(p.cursor.click_sound), click_gain: p.cursor.click_volume.clamp(0.0, 2.0) * 0.55, pos: 0, lim: Limiter::new(), duck_g: 1.0, voice: 0.0, voice_hold: 0, total }, warn)
    }
    pub fn silent(&self) -> bool { self.tracks.is_empty() && self.clicks.is_empty() }
    pub fn ready(&self, mut tick: impl FnMut() -> bool) -> Result<()> { for t in &self.tracks { t.pcm.ready(&mut tick)?; } Ok(()) }

    pub fn seek(&mut self, frame: u64) {
        self.pos = frame;
        self.lim = Limiter::new();
        self.duck_g = 1.0;
        self.voice = 0.0;
        self.voice_hold = 0;
        for t in &mut self.tracks { t.stretch = None; }
        let mut pre = vec![0.0; AHEAD * 2];
        self.raw(&mut pre);
        for c in pre.chunks_exact(2) { self.lim.run([c[0], c[1]]); }
    }
    /// Next stereo frames in output time.
    pub fn render(&mut self, out: &mut [f32]) {
        self.raw(out);
        for c in out.chunks_exact_mut(2) { let o = self.lim.run([c[0], c[1]]); c.copy_from_slice(&o); }
    }

    fn levels(&mut self) {
        if !self.normalize { return; }
        let mic = self.tracks.iter().any(|t| t.role == Role::Mic);
        for t in self.tracks.iter_mut().filter(|t| !t.known) {
            // System sound under a voice keeps its own level: boosting it would only raise its noise.
            if t.role == Role::System && mic { t.known = true; continue; }
            let done = t.pcm.done();
            if let Some(l) = t.pcm.lufs() {
                let want = 10f64.powf((-16.0 - l).clamp(-18.0, 20.0) / 20.0) as f32;
                if done || (t.auto / want).log2().abs() > 0.5 { t.auto = want; }
            }
            t.known = done;
        }
    }

    fn raw(&mut self, out: &mut [f32]) {
        self.levels();
        let mut at = 0;
        // Small blocks keep ducking smooth.
        while at < out.len() {
            let n = (out.len() - at).min(960);
            self.block(&mut out[at..at + n]);
            at += n;
        }
    }
    fn block(&mut self, out: &mut [f32]) {
        out.fill(0.0);
        let n = out.len() / 2;
        let pos = self.pos;
        self.pos += n as u64;
        let mut tmp = vec![0.0; out.len()];
        let mut voice = 0f32;
        let i0 = self.spans.partition_point(|s| s.end <= pos);
        for (i, s) in self.spans.iter().enumerate().skip(i0) {
            if s.start >= pos + n as u64 { break; }
            if s.muted { continue; }
            let (a, b) = (s.start.max(pos), s.end.min(pos + n as u64));
            let o0 = (a - pos) as usize * 2;
            let o1 = (b - pos) as usize * 2;
            for t in self.tracks.iter_mut().filter(|t| t.role != Role::Music) {
                let src = (s.src + t.offset + (a - s.start) as f64 / RATE * s.speed) * RATE;
                let buf = &mut tmp[o0..o1];
                if (s.speed - 1.0).abs() < 1e-4 { t.pcm.read(src.round() as i64, buf); }
                else {
                    if t.stretch.as_ref().is_none_or(|x| x.0 != i) { t.stretch = Some((i, Stretch::new(src, s.speed))); }
                    t.stretch.as_mut().unwrap().1.fill(&t.pcm, buf);
                }
                let g = t.gain * t.auto;
                for (k, f) in buf.chunks_exact_mut(2).enumerate() {
                    let q = a + k as u64;
                    let mut e = g;
                    if s.fade_in && q - s.start < 192 { e *= (q - s.start) as f32 / 192.0; }
                    if s.fade_out && s.end - q < 192 { e *= (s.end - q) as f32 / 192.0; }
                    f[0] *= e; f[1] *= e;
                    if t.role == Role::Mic { voice += f[0] * f[0]; }
                }
                for (o, v) in out[o0..o1].iter_mut().zip(buf.iter()) { *o += v; }
            }
        }
        // Music dips while someone is talking, and comes back gently.
        self.voice += ((voice / n.max(1) as f32).sqrt() - self.voice) * 0.6;
        if self.voice > 0.012 { self.voice_hold = 22_000; } else { self.voice_hold = self.voice_hold.saturating_sub(n as u32); }
        let goal = if self.duck && self.voice_hold > 0 { 0.28 } else { 1.0 };
        let k = if goal < self.duck_g { 0.00025 } else { 0.00004 };
        if let Some(t) = self.tracks.iter().find(|t| t.role == Role::Music) {
            t.pcm.read(pos as i64, &mut tmp);
            let end = self.total;
            for (j, (o, f)) in out.chunks_exact_mut(2).zip(tmp.chunks_exact(2)).enumerate() {
                self.duck_g += (goal - self.duck_g) * k;
                let q = pos + j as u64;
                // Fades out over the last 1.5 s instead of stopping dead.
                let e = t.gain * t.auto * self.duck_g * (end.saturating_sub(q) as f32 / 72_000.0).min(1.0) * (q as f32 / 4800.0).min(1.0);
                o[0] += f[0] * e; o[1] += f[1] * e;
            }
        }
        let longest = self.sounds[0].len().max(self.sounds[1].len()) as u64;
        let c0 = self.clicks.partition_point(|c| c.0 + longest <= pos);
        for (t, which) in self.clicks[c0..].iter().take_while(|c| c.0 < pos + n as u64) {
            let s = &self.sounds[*which];
            for j in 0..n as u64 {
                let Some(v) = (pos + j).checked_sub(*t).and_then(|x| s.get(x as usize)) else { continue };
                out[j as usize * 2] += v * self.click_gain;
                out[j as usize * 2 + 1] += v * self.click_gain;
            }
        }
    }

    /// Writes the whole mix as a 16-bit WAV.
    pub fn write_wav(&mut self, to: &Path, frames: u64, mut tick: impl FnMut(f32) -> bool) -> Result<()> {
        let mut f = std::io::BufWriter::with_capacity(1 << 18, std::fs::File::create(to)?);
        let bytes = (frames * 4).min(u32::MAX as u64 - 64) as u32;
        f.write_all(b"RIFF")?; f.write_all(&(36 + bytes).to_le_bytes())?; f.write_all(b"WAVEfmt ")?;
        f.write_all(&16u32.to_le_bytes())?; f.write_all(&1u16.to_le_bytes())?; f.write_all(&2u16.to_le_bytes())?;
        f.write_all(&48000u32.to_le_bytes())?; f.write_all(&192000u32.to_le_bytes())?; f.write_all(&4u16.to_le_bytes())?; f.write_all(&16u16.to_le_bytes())?;
        f.write_all(b"data")?; f.write_all(&bytes.to_le_bytes())?;
        self.seek(0);
        let (mut left, mut b) = (frames, vec![0f32; 48000]);
        while left > 0 {
            let n = left.min(24000) as usize;
            self.render(&mut b[..n * 2]);
            let raw: Vec<u8> = b[..n * 2].iter().flat_map(|v| ((v * 32767.0).round() as i16).to_le_bytes()).collect();
            f.write_all(&raw)?;
            left -= n as u64;
            if !tick(1.0 - left as f32 / frames as f32) { bail!(ff::CANCELLED); }
        }
        f.flush()?;
        Ok(())
    }
}

// ---------- live playback
#[derive(Default)]
struct Ctl { play: Option<f64>, pause: bool, update: Option<Box<Project>>, stop: bool }
#[derive(Default)]
struct Ring { q: VecDeque<f32>, on: bool }
/// Output time `base` is heard at instant `at`; `live` once sound is coming out.
struct Clock { start: f64, base: f64, at: Instant, end: f64, device: bool, live: bool }
struct Shared { ctl: Mutex<Ctl>, cv: Condvar, ring: Mutex<Ring>, clock: Mutex<Option<Clock>>, broken: AtomicBool }

/// Live playback of mic/system/music through the default output, following clips and speeds.
pub struct AudioPlayer { sh: Arc<Shared>, thread: Option<std::thread::JoinHandle<()>> }
impl AudioPlayer {
    pub fn new(project: &Project, dir: &Path) -> Result<Self> {
        let sh = Arc::new(Shared { ctl: Mutex::new(Ctl { update: Some(Box::new(project.clone())), ..Default::default() }), cv: Condvar::new(), ring: Default::default(), clock: Mutex::new(None), broken: AtomicBool::new(false) });
        let (s, d) = (sh.clone(), dir.to_path_buf());
        let thread = std::thread::Builder::new().name("audio".into()).spawn(move || player(&s, &d))?;
        Ok(AudioPlayer { sh, thread: Some(thread) })
    }
    fn tell(&self, f: impl FnOnce(&mut Ctl)) { f(&mut self.sh.ctl.lock().unwrap()); self.sh.cv.notify_all(); }
    /// Call after edits that change audio.
    pub fn update(&mut self, project: &Project) { let p = Box::new(project.clone()); self.tell(|c| c.update = Some(p)); }
    pub fn play(&mut self, t_out: f64) {
        self.sh.ring.lock().unwrap().on = false;
        // The clock answers at once; it locks onto the sound card as soon as sound comes out.
        *self.sh.clock.lock().unwrap() = Some(Clock { start: t_out.max(0.0), base: t_out.max(0.0), at: Instant::now(), end: f64::MAX, device: true, live: false });
        self.tell(|c| { c.play = Some(t_out.max(0.0)); c.pause = false; });
    }
    pub fn pause(&mut self) {
        self.sh.ring.lock().unwrap().on = false;
        *self.sh.clock.lock().unwrap() = None;
        self.tell(|c| { c.pause = true; c.play = None; });
    }
    /// Output-time position of what is being heard: the master clock for preview. None while paused.
    /// Keeps running on the system clock when there is no sound device.
    pub fn position(&self) -> Option<f64> {
        let g = self.sh.clock.lock().unwrap();
        let c = g.as_ref()?;
        let now = Instant::now();
        let t = if !c.live { c.base }
            else if now < c.at { c.base - (c.at - now).as_secs_f64() }
            // If the card stops asking for sound, stop too rather than run away.
            else { c.base + (now - c.at).as_secs_f64().min(if c.device { 0.25 } else { f64::MAX }) };
        Some(t.clamp(c.start, c.end.max(c.start)))
    }
}
impl Drop for AudioPlayer { fn drop(&mut self) { self.tell(|c| c.stop = true); if let Some(t) = self.thread.take() { let _ = t.join(); } } }

fn open_device(sh: &Arc<Shared>) -> Option<(cpal::Stream, f64)> {
    use cpal::traits::*;
    let dev = cpal::default_host().default_output_device()?;
    let cfg = dev.default_output_config().ok()?;
    let sc: cpal::StreamConfig = cfg.clone().into();
    let (ch, rate) = (sc.channels as usize, sc.sample_rate as f64);
    fn run<T: cpal::SizedSample + cpal::FromSample<f32> + Send + 'static>(dev: &cpal::Device, sc: cpal::StreamConfig, ch: usize, rate: f64, sh: &Arc<Shared>) -> Option<cpal::Stream> {
        let (s, e) = (sh.clone(), sh.clone());
        dev.build_output_stream::<T, _, _>(sc, move |out, info| {
            let mut r = s.ring.lock().unwrap();
            let mut n = 0u64;
            for f in out.chunks_mut(ch) {
                let (a, b) = if r.on && r.q.len() >= 2 { n += 1; (r.q.pop_front().unwrap(), r.q.pop_front().unwrap()) } else { (0.0, 0.0) };
                for (i, o) in f.iter_mut().enumerate() { *o = T::from_sample(match (ch, i) { (1, _) => (a + b) * 0.5, (_, 0) => a, (_, 1) => b, _ => 0.0 }); }
            }
            let on = r.on;
            drop(r);
            if let (true, Some(c)) = (on && n > 0, s.clock.lock().unwrap().as_mut()) {
                let ts = info.timestamp();
                let lag = ts.playback.duration_since(ts.callback).min(Duration::from_millis(250));
                c.base += n as f64 / rate;
                c.at = Instant::now() + lag + Duration::from_secs_f64(n as f64 / rate);
                c.live = true;
            }
        }, move |err| { log::warn!("audio device: {err}"); if !matches!(err.kind(), cpal::ErrorKind::Xrun | cpal::ErrorKind::RealtimeDenied) { e.broken.store(true, Relaxed); } }, None).ok()
    }
    use cpal::SampleFormat as F;
    let st = match cfg.sample_format() { F::F32 => run::<f32>(&dev, sc, ch, rate, sh), F::I16 => run::<i16>(&dev, sc, ch, rate, sh), F::I32 => run::<i32>(&dev, sc, ch, rate, sh), F::U8 => run::<u8>(&dev, sc, ch, rate, sh), _ => None }?;
    st.play().ok()?;
    Some((st, rate))
}

fn player(sh: &Arc<Shared>, dir: &Path) {
    let mut mixer: Option<Mixer> = None;
    let mut dev: Option<(cpal::Stream, f64)> = None;
    let mut playing = false;
    let mut idle = Instant::now();
    let (mut frac, mut last) = (0f64, [[0f32; 2]; 4]);
    let mut pend: VecDeque<[f32; 2]> = VecDeque::new();
    loop {
        let c = {
            let mut g = sh.ctl.lock().unwrap();
            if g.play.is_none() && !g.pause && g.update.is_none() && !g.stop { g = sh.cv.wait_timeout(g, Duration::from_millis(if playing { 8 } else { 500 })).unwrap().0; }
            std::mem::take(&mut *g)
        };
        if c.stop { return; }
        if let Some(p) = c.update {
            let ev = crate::export::events(dir).unwrap_or_else(|e| { log::warn!("{e:#}"); Default::default() });
            let (mut m, warn) = Mixer::new(&p, dir, &ev);
            for w in warn { log::warn!("{w}"); }
            if let Some(old) = &mixer { if playing { m.seek(old.pos.saturating_sub(AHEAD as u64)); } }
            if let Some(k) = sh.clock.lock().unwrap().as_mut() { k.end = m.total as f64 / RATE; }
            mixer = Some(m);
        }
        if c.pause { playing = false; idle = Instant::now(); }
        if sh.broken.swap(false, Relaxed) { dev = None; }
        if let (Some(t), Some(m)) = (c.play, mixer.as_mut()) {
            if dev.is_none() { dev = open_device(sh); }
            m.seek((t * RATE) as u64);
            (frac, last) = (0.0, [[0.0; 2]; 4]);
            pend.clear();
            sh.ring.lock().unwrap().q.clear();
            if let Some(k) = sh.clock.lock().unwrap().as_mut() { k.start = t; k.base = t; k.at = Instant::now(); k.end = m.total as f64 / RATE; k.device = dev.is_some(); k.live = !k.device; }
            playing = true;
        }
        if !playing { if idle.elapsed() > Duration::from_secs(8) { dev = None; } continue; }
        let Some(m) = mixer.as_mut() else { continue };
        if dev.is_none() {
            // Lost the device (unplugged): carry on silently, try the new default one.
            if let Some(k) = sh.clock.lock().unwrap().as_mut() { if k.device { k.device = false; k.live = true; k.at = Instant::now(); } }
            continue;
        }
        let rate = dev.as_ref().unwrap().1;
        let target = (rate * 0.12) as usize * 2;
        // Keep 120 ms queued; mix outside the lock.
        while sh.ring.lock().unwrap().q.len() < target && m.pos < m.total + AHEAD as u64 {
            let mut b = vec![0f32; 960];
            m.render(&mut b);
            let out: Vec<f32> = if rate == RATE { b } else {
                pend.extend(b.chunks_exact(2).map(|c| [c[0], c[1]]));
                let (step, mut o) = (RATE / rate, vec![]);
                loop {
                    while frac >= 1.0 { let Some(x) = pend.pop_front() else { break }; last = [last[1], last[2], last[3], x]; frac -= 1.0; }
                    if frac >= 1.0 { break; }
                    let t = frac as f32;
                    for c in 0..2 { let [a, b, d, e] = last.map(|l| l[c]); o.push(b + 0.5 * t * (d - a + t * (2.0 * a - 5.0 * b + 4.0 * d - e + t * (3.0 * (b - d) + e - a)))); }
                    frac += step;
                }
                o
            };
            sh.ring.lock().unwrap().q.extend(out);
        }
        sh.ring.lock().unwrap().on = true;
    }
}

/// Peak envelope (0..1) for drawing a waveform, `per_second` buckets.
pub fn waveform(file: &Path, per_second: u32) -> Result<Vec<f32>> {
    let per = per_second.clamp(1, 1000) as usize;
    let mut c = ff::ffmpeg()?;
    c.arg("-i").arg(file).args(["-map", "0:a:0", "-vn", "-ac", "1", "-ar", "8000", "-f", "s16le", "pipe:1"]).stdin(Stdio::null()).stdout(Stdio::piped());
    let mut p = Proc::spawn(c)?;
    let mut r = std::io::BufReader::with_capacity(1 << 16, p.child.stdout.take().unwrap());
    let (mut out, mut i, mut b) = (Vec::<f32>::new(), 0usize, [0u8; 2]);
    while r.read_exact(&mut b).is_ok() {
        let k = i * per / 8000;
        if k >= out.len() { out.push(0.0); }
        out[k] = out[k].max((i16::from_le_bytes(b) as f32 / 32767.0).abs().min(1.0));
        i += 1;
    }
    p.finish(Duration::from_secs(10), || true)?;
    Ok(out)
}
