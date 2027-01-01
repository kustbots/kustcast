//! Microphone and system sound. Each goes to its own 48 kHz WAV, placed sample by sample on the recording
//! clock using the capture time WASAPI gives every packet: gaps (nothing playing, device unplugged) become
//! silence, and slow drift between the sound card's clock and ours is corrected a sample at a time.
use crate::clock::{frame_count, qpc, Clock, SEC};
use crate::{win, Device, Shared};
use anyhow::{anyhow, Context, Result};
use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{mpsc::SyncSender, Arc};
use std::time::Duration;
use windows::core::HSTRING;
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::*;

pub const RATE: u32 = 48_000;
/// A jump larger than this is a real gap; anything smaller is drift or jitter.
const GAP: i64 = RATE as i64 * 30 / 1000;
const GAP_FLAGGED: i64 = RATE as i64 * 3 / 1000;

/// Interleaved f32 in, 16-bit PCM out.
pub struct Wav { f: BufWriter<File>, ch: usize, pub frames: u64, since_header: u64 }
impl Wav {
    pub fn create(p: &Path, ch: usize) -> Result<Self> {
        let mut w = Self { f: BufWriter::new(File::create(p).with_context(|| format!("Cannot write {}", p.display()))?), ch, frames: 0, since_header: 0 };
        w.header()?;
        Ok(w)
    }
    fn header(&mut self) -> Result<()> {
        let bytes = (self.frames * self.ch as u64 * 2).min(u32::MAX as u64 - 36) as u32;
        let block = self.ch as u16 * 2;
        let mut h = Vec::with_capacity(44);
        h.extend(b"RIFF"); h.extend((bytes + 36).to_le_bytes()); h.extend(b"WAVEfmt "); h.extend(16u32.to_le_bytes());
        h.extend(1u16.to_le_bytes()); h.extend((self.ch as u16).to_le_bytes()); h.extend(RATE.to_le_bytes()); h.extend((RATE * block as u32).to_le_bytes());
        h.extend(block.to_le_bytes()); h.extend(16u16.to_le_bytes()); h.extend(b"data"); h.extend(bytes.to_le_bytes());
        self.f.seek(SeekFrom::Start(0))?;
        self.f.write_all(&h)?;
        self.f.seek(SeekFrom::End(0))?;
        Ok(())
    }
    pub fn write(&mut self, s: &[f32]) -> Result<()> {
        for v in s { self.f.write_all(&((v.clamp(-1.0, 1.0) * 32767.0).round() as i16).to_le_bytes())?; }
        let n = (s.len() / self.ch) as u64;
        self.frames += n;
        self.since_header += n;
        // A crash must leave a playable file.
        if self.since_header > RATE as u64 / 2 { self.since_header = 0; self.header()?; self.f.flush()?; }
        Ok(())
    }
    pub fn silence(&mut self, mut frames: u64) -> Result<()> {
        let z = vec![0.0; 4800 * self.ch];
        while frames > 0 { let n = frames.min(4800); self.write(&z[..n as usize * self.ch])?; frames -= n; }
        Ok(())
    }
    /// Cut or pad to exactly `frames`.
    pub fn finish(mut self, frames: u64) -> Result<()> {
        if frames > self.frames { self.silence(frames - self.frames)?; }
        self.frames = frames;
        self.header()?;
        self.f.flush()?;
        self.f.get_ref().set_len(44 + frames * self.ch as u64 * 2)?;
        Ok(())
    }
}

/// Make an interrupted WAV exactly `secs` long, whatever its header says.
pub fn repair(p: &Path, secs: f64) -> Result<()> {
    let mut f = File::options().read(true).write(true).open(p)?;
    let mut h = [0u8; 44];
    std::io::Read::read_exact(&mut f, &mut h).context("nothing was recorded")?;
    let ch = u16::from_le_bytes([h[22], h[23]]) as usize;
    anyhow::ensure!(&h[..4] == b"RIFF" && (1..=2).contains(&ch), "not one of our files");
    let frames = (f.metadata()?.len() - 44) / (ch as u64 * 2);
    f.set_len(44 + frames * ch as u64 * 2)?;
    f.seek(SeekFrom::End(0))?;
    Wav { f: BufWriter::new(f), ch, frames, since_header: 0 }.finish((secs * RATE as f64).round() as u64)
}

/// What to do with a packet that should start at frame `expected` when `written` frames exist.
#[derive(Debug, PartialEq)]
pub enum Place { /// Insert this much silence first.
    Gap(u64), /// Discard this many frames from its start.
    Overlap(u64), /// Stretch it by this many frames (-1, 0, 1).
    Nudge(i64) }
pub fn place(expected: i64, written: i64, flagged: bool, avg_err: &mut f64) -> Place {
    let err = expected - written;
    let limit = if flagged || written == 0 { GAP_FLAGGED } else { GAP };
    if err > limit { *avg_err = 0.0; return Place::Gap(err as u64); }
    if err < -limit { *avg_err = 0.0; return Place::Overlap(-err as u64); }
    *avg_err += (err as f64 - *avg_err) * 0.05;
    Place::Nudge(if *avg_err > 48.0 { 1 } else if *avg_err < -48.0 { -1 } else { 0 })
}
/// Resample a packet to `out` frames. Used for +-1 frame, which is inaudible.
pub fn stretch(s: &[f32], ch: usize, out: usize) -> Vec<f32> {
    let n = s.len() / ch;
    if n < 4 || out == n || out == 0 { return s.to_vec(); }
    let at = |i: i64, c: usize| s[i.clamp(0, n as i64 - 1) as usize * ch + c];
    let mut o = Vec::with_capacity(out * ch);
    for j in 0..out {
        let p = j as f64 * n as f64 / out as f64;
        let (i, t) = (p as i64, p.fract() as f32);
        for c in 0..ch {
            let (a, b, d, e) = (at(i - 1, c), at(i, c), at(i + 1, c), at(i + 2, c));
            o.push(b + 0.5 * t * (d - a + t * (2.0 * a - 5.0 * b + 4.0 * d - e + t * (3.0 * (b - d) + e - a))));
        }
    }
    o
}

/// Lays packets on the timeline.
pub struct Track { wav: Wav, avg_err: f64, ch: usize }
impl Track {
    pub fn new(p: &Path, ch: usize) -> Result<Self> { Ok(Self { wav: Wav::create(p, ch)?, avg_err: 0.0, ch }) }
    /// `q` is the raw time of the packet's first sample.
    pub fn push(&mut self, clock: &Clock, q: i64, data: &[f32], flagged: bool) -> Result<()> {
        let n = (data.len() / self.ch) as i64;
        let q1 = q + n * SEC / RATE as i64;
        for (a, b, t) in clock.running(q, q1) {
            let idx = |x: i64| (((x - q) * RATE as i64 + SEC / 2) / SEC).clamp(0, n) as usize;
            let mut part = &data[idx(a) * self.ch..idx(b) * self.ch];
            if part.is_empty() { continue; }
            match place((t * RATE as f64).round() as i64, self.wav.frames as i64, flagged, &mut self.avg_err) {
                Place::Gap(g) => self.wav.silence(g)?,
                Place::Overlap(o) => part = &part[(o as usize * self.ch).min(part.len())..],
                Place::Nudge(0) => {}
                Place::Nudge(d) => { let n = (part.len() / self.ch) as i64 + d; self.wav.write(&stretch(part, self.ch, n as usize))?; self.avg_err -= d as f64; continue; }
            }
            self.wav.write(part)?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Input { Mic(String), System }

fn enumerator() -> Result<IMMDeviceEnumerator> { Ok(unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? }) }
fn device_id(d: &IMMDevice) -> String { unsafe { d.GetId() }.map(win::take_pwstr).unwrap_or_default() }
fn device_name(d: &IMMDevice) -> String { unsafe { d.OpenPropertyStore(STGM_READ).and_then(|s| s.GetValue(&PKEY_Device_FriendlyName)) }.map(|v| v.to_string()).unwrap_or_default() }

pub fn list_mics() -> Result<Vec<Device>> {
    let _com = win::Com::new();
    unsafe {
        let e = enumerator()?;
        let def = e.GetDefaultAudioEndpoint(eCapture, eConsole).map(|d| device_id(&d)).unwrap_or_default();
        let c = e.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)?;
        let mut v: Vec<Device> = (0..c.GetCount()?).filter_map(|i| c.Item(i).ok()).map(|d| { let id = device_id(&d); Device { default: id == def, name: device_name(&d), id } }).collect();
        v.sort_by_key(|d| !d.default);
        Ok(v)
    }
}

struct Stream { client: IAudioClient, cap: IAudioCaptureClient, id: String, ch: usize }
impl Stream {
    fn open(input: &Input, ch: usize) -> Result<Self> {
        unsafe {
            let e = enumerator()?;
            let dev = match input {
                Input::System => e.GetDefaultAudioEndpoint(eRender, eConsole).context("No sound output device")?,
                Input::Mic(id) if id.is_empty() || id == "default" => e.GetDefaultAudioEndpoint(eCapture, eConsole).context("No microphone found")?,
                Input::Mic(id) => e.GetDevice(&HSTRING::from(id.as_str())).context("That microphone is not connected")?,
            };
            let client: IAudioClient = dev.Activate(CLSCTX_ALL, None).context("The sound device could not be opened")?;
            let block = ch as u16 * 4;
            let fmt = WAVEFORMATEX { wFormatTag: 3, nChannels: ch as u16, nSamplesPerSec: RATE, nAvgBytesPerSec: RATE * block as u32, nBlockAlign: block, wBitsPerSample: 32, cbSize: 0 };
            let mut flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
            if *input == Input::System { flags |= AUDCLNT_STREAMFLAGS_LOOPBACK; }
            // One second of buffer survives any scheduling hiccup.
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, SEC, 0, &fmt, None).map_err(|e| match e.code().0 as u32 {
                0x80070005 => anyhow!("Windows is blocking microphone access. Allow it in Settings > Privacy & security > Microphone."),
                0x8889000A => anyhow!("Another app is using that sound device exclusively"),
                _ => anyhow!("The sound device would not start: {}", e.message()),
            })?;
            let cap = client.GetService()?;
            client.Start()?;
            Ok(Self { client, cap, id: device_id(&dev), ch })
        }
    }
    /// Hands over every waiting packet as (raw time, samples, discontinuity).
    fn drain(&self, mut f: impl FnMut(i64, &[f32], bool) -> Result<()>) -> Result<()> {
        unsafe {
            while self.cap.GetNextPacketSize()? > 0 {
                let (mut p, mut n, mut flags, mut q) = (std::ptr::null_mut(), 0, 0, 0u64);
                self.cap.GetBuffer(&mut p, &mut n, &mut flags, None, Some(&mut q))?;
                let len = n as usize * self.ch;
                let silent;
                let data: &[f32] = if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || p.is_null() { silent = vec![0.0; len]; &silent } else { std::slice::from_raw_parts(p as *const f32, len) };
                let q = if flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 != 0 || q == 0 { qpc() - n as i64 * SEC / RATE as i64 } else { q as i64 };
                let r = f(q, data, flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 != 0);
                self.cap.ReleaseBuffer(n)?;
                r?;
            }
        }
        Ok(())
    }
}
impl Drop for Stream { fn drop(&mut self) { unsafe { let _ = self.client.Stop(); } } }

fn default_output() -> Option<String> { unsafe { enumerator().ok()?.GetDefaultAudioEndpoint(eRender, eConsole).ok().map(|d| device_id(&d)) } }

pub struct AudioJob { pub input: Input, pub path: PathBuf, pub fps: u32, pub shared: Arc<Shared> }
impl AudioJob { fn level(&self) -> &AtomicU32 { if self.input == Input::System { &self.shared.system_level } else { &self.shared.mic_level } } }

pub fn run(job: AudioJob, ready: SyncSender<Result<()>>) -> Result<()> {
    let _com = win::Com::new();
    let s = job.shared.clone();
    let ch = if job.input == Input::System { 2 } else { 1 };
    let opened = Track::new(&job.path, ch).and_then(|t| Ok((t, Stream::open(&job.input, ch)?)));
    let (mut track, first) = match opened { Ok(v) => { let _ = ready.send(Ok(())); v } Err(e) => { let _ = ready.send(Err(anyhow!("{e:#}"))); return Err(e); } };
    let mut stream = Some(first);
    let (mut level, mut tick, mut disk_error) = (0f32, 0u32, None);
    let mut finished_at = None;
    loop {
        let mut peak = 0f32;
        let mut lost = None;
        if let Some(st) = &stream {
            let r = st.drain(|q, d, flagged| {
                peak = d.iter().fold(peak, |a, v| a.max(v.abs()));
                if disk_error.is_none() { if let Err(e) = track.push(&s.clock, q, d, flagged) { disk_error = Some(format!("{e:#}")); } }
                Ok(())
            });
            if let Err(e) = r { lost = Some(format!("{e:#}")); }
            // Plugging in headphones moves the sound elsewhere without any error here.
            else if job.input == Input::System && tick % 100 == 99 && default_output().is_some_and(|d| d != st.id) { lost = Some("output device changed".into()); }
        } else if tick % 50 == 0 {
            // Device lost: the gap becomes silence, and recording continues when it (or a new default) is back.
            stream = Stream::open(&job.input, ch).ok();
            if stream.is_some() { s.warn(&format!("{} is back", if ch == 2 { "System sound" } else { "Microphone" })); }
        }
        if let Some(e) = lost { s.warn(&format!("{} interrupted: {e}", if ch == 2 { "System sound" } else { "Microphone" })); stream = None; }
        level = if peak > level { peak } else { level * 0.85 };
        job.level().store(level.to_bits(), Ordering::Relaxed);
        if s.stop.load(Ordering::SeqCst) {
            // The last samples are still in flight when stop is pressed.
            let at = *finished_at.get_or_insert_with(qpc);
            if qpc() - at > SEC / 20 && s.clock.finished() { break; }
        }
        tick += 1;
        std::thread::sleep(Duration::from_millis(10));
    }
    drop(stream);
    if let Some(e) = disk_error { s.warn(&format!("Sound could not be written: {e}")); }
    let secs = frame_count(s.clock.clamped(i64::MAX / 4), job.fps) as f64 / job.fps as f64;
    track.wav.finish((secs * RATE as f64).round() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn samples(p: &Path) -> Vec<i16> { std::fs::read(p).unwrap()[44..].chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect() }
    fn tmp(n: &str) -> PathBuf { std::env::temp_dir().join(format!("kc-cap-{}-{n}.wav", std::process::id())) }

    #[test]
    fn gaps_become_silence_and_pauses_vanish() {
        let p = tmp("gap");
        let c = Clock::default();
        c.begin(SEC);
        let mut t = Track::new(&p, 1).unwrap();
        let pk = vec![0.5f32; 480];
        // Starts half before time 0.
        t.push(&c, SEC - SEC / 200, &pk, false).unwrap();
        assert_eq!(t.wav.frames, 240);
        // Nothing for a second, then sound again.
        t.push(&c, 2 * SEC, &pk, false).unwrap();
        assert_eq!(t.wav.frames, 48_480);
        // Pause 5 ms into a packet and resume 10 s later.
        c.pause(2 * SEC + SEC / 100 + SEC / 200);
        t.push(&c, 2 * SEC + SEC / 100, &pk, false).unwrap();
        t.push(&c, 5 * SEC, &pk, false).unwrap();
        assert_eq!(t.wav.frames, 48_720);
        c.resume(12 * SEC);
        t.push(&c, 12 * SEC, &pk, false).unwrap();
        assert_eq!(t.wav.frames, 49_200);
        t.wav.finish(96_000).unwrap();
        let s = samples(&p);
        let _ = std::fs::remove_file(&p);
        assert_eq!(s.len(), 96_000);
        assert!(s[100] > 16_000 && s[1000] == 0 && s[47_999] == 0 && s[48_000] > 16_000 && s[49_199] > 16_000 && s[49_200] == 0);
    }
    #[test]
    fn drift_is_corrected_without_gaps() {
        // A card running 300 ppm slow for 60 s: 864 samples short if uncorrected.
        let p = tmp("drift");
        let c = Clock::default();
        c.begin(0);
        let mut t = Track::new(&p, 2).unwrap();
        let pk = vec![0.1f32; 960];
        let mut q = 0.0;
        while q < 60.0 * SEC as f64 { t.push(&c, q as i64, &pk, false).unwrap(); q += SEC as f64 / 100.0 * 1.0003; }
        let err = t.wav.frames as i64 - (q / SEC as f64 * RATE as f64) as i64;
        drop(t);
        let _ = std::fs::remove_file(&p);
        assert!(err.abs() < 150, "{err}");
    }
    #[test]
    fn repairs_a_cut_file() {
        let p = tmp("cut");
        let mut w = Wav::create(&p, 2).unwrap();
        w.write(&[0.5; 9600]).unwrap();
        w.f.flush().unwrap();
        drop(w); // Header still says 0 frames.
        let n = std::fs::metadata(&p).unwrap().len();
        File::options().write(true).open(&p).unwrap().set_len(n - 3).unwrap();
        repair(&p, 0.2).unwrap();
        let s = samples(&p);
        let b = std::fs::read(&p).unwrap();
        let _ = std::fs::remove_file(&p);
        assert_eq!((s.len(), u32::from_le_bytes(b[40..44].try_into().unwrap())), (19_200, 38_400));
        assert!(s[9_500] > 16_000 && s[9_700] == 0);
    }
    #[test]
    fn placing() {
        let mut a = 0.0;
        assert_eq!(place(48_000, 0, false, &mut a), Place::Gap(48_000));
        assert_eq!(place(100, 5_000, false, &mut a), Place::Overlap(4_900));
        assert_eq!(place(5_010, 5_000, false, &mut a), Place::Nudge(0));
    }
    #[test]
    fn stretching_keeps_shape() {
        let s: Vec<f32> = (0..480).map(|i| (i as f32 * 0.1).sin()).collect();
        let o = stretch(&s, 1, 481);
        assert_eq!(o.len(), 481);
        for j in 2..478 { assert!((o[j] - (j as f32 * 480.0 / 481.0 * 0.1).sin()).abs() < 2e-3); }
    }
}
