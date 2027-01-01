//! Everything about finding, launching and watching ffmpeg. No console windows, no orphans:
//! each child sits in a job object that Windows kills when we exit for any reason.
use anyhow::{anyhow, bail, Context, Result};
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

const NO_FFMPEG: &str = "ffmpeg was not found. Put ffmpeg.exe beside Kustcast, or install it and add it to PATH.";

fn find(name: &str) -> Option<PathBuf> {
    let exe = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    let mut dirs = vec![];
    if let Ok(p) = std::env::current_exe() { if let Some(d) = p.parent() { dirs.push(d.to_path_buf()); } }
    if let Some(l) = std::env::var_os("LOCALAPPDATA") { dirs.push(Path::new(&l).join("Kustcast").join("bin")); }
    if let Some(p) = std::env::var_os("PATH") { dirs.extend(std::env::split_paths(&p)); }
    dirs.into_iter().map(|d| d.join(&exe)).find(|p| p.is_file())
}

/// ffmpeg.exe: next to our exe, then %LOCALAPPDATA%/Kustcast/bin, then PATH.
pub fn ffmpeg_path() -> Option<PathBuf> {
    static P: Mutex<Option<PathBuf>> = Mutex::new(None);
    let mut g = P.lock().unwrap_or_else(|e| e.into_inner());
    if g.as_ref().is_some_and(|p| p.is_file()) { return g.clone(); }
    *g = find("ffmpeg"); // looked up again each time until found: the app may install it while running
    g.clone()
}
fn ffprobe_path() -> Option<PathBuf> {
    let beside = ffmpeg_path()?.with_file_name(format!("ffprobe{}", std::env::consts::EXE_SUFFIX));
    if beside.is_file() { Some(beside) } else { find("ffprobe") }
}

fn quiet(exe: &Path) -> Command {
    #[allow(unused_mut)]
    let mut c = Command::new(exe);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    c
}
pub fn ffmpeg() -> Result<Command> {
    let mut c = quiet(&ffmpeg_path().ok_or_else(|| anyhow!(NO_FFMPEG))?);
    c.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y"]);
    Ok(c)
}
pub fn tool(exe: &Path) -> Command { quiet(exe) }

#[cfg(windows)]
fn adopt(child: &Child) {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::JobObjects::*;
    static JOB: OnceLock<usize> = OnceLock::new();
    unsafe {
        let job = *JOB.get_or_init(|| {
            let j = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            let mut i: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            i.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(j, JobObjectExtendedLimitInformation, &i as *const _ as _, std::mem::size_of_val(&i) as u32);
            j as usize
        });
        if job != 0 { AssignProcessToJobObject(job as _, child.as_raw_handle() as _); }
    }
}
#[cfg(not(windows))]
fn adopt(_: &Child) {}

/// A running ffmpeg. Dropping it kills and reaps it.
pub struct Proc { pub child: Child, tail: Arc<Mutex<VecDeque<String>>>, reader: Option<std::thread::JoinHandle<()>> }
impl Proc {
    pub fn spawn(mut cmd: Command) -> Result<Self> {
        cmd.stderr(Stdio::piped());
        let mut child = cmd.spawn().context("could not start ffmpeg")?;
        adopt(&child);
        let tail = Arc::new(Mutex::new(VecDeque::new()));
        let (t, err) = (tail.clone(), child.stderr.take().unwrap());
        let reader = std::thread::Builder::new().name("ffmpeg-stderr".into()).spawn(move || {
            let mut r = BufReader::new(err);
            let mut line = vec![];
            loop {
                line.clear();
                if !matches!(r.by_ref().take(4096).read_until(b'\n', &mut line), Ok(n) if n > 0) { break; }
                let s = String::from_utf8_lossy(&line).trim().to_string();
                if s.is_empty() { continue; }
                let mut g = t.lock().unwrap();
                if g.len() >= 24 { g.pop_front(); }
                g.push_back(s);
            }
        })?;
        Ok(Proc { child, tail, reader: Some(reader) })
    }
    pub fn kill(&mut self) { let _ = self.child.kill(); let _ = self.child.wait(); }
    /// Last stderr lines, once the process has finished writing them.
    pub fn stderr(&mut self) -> String {
        if matches!(self.child.try_wait(), Ok(Some(_))) { if let Some(r) = self.reader.take() { let _ = r.join(); } }
        self.tail.lock().unwrap().iter().cloned().collect::<Vec<_>>().join("\n")
    }
    /// Waits for exit, calling `tick` often; `tick` false cancels. Errors carry ffmpeg's own words.
    pub fn finish(&mut self, limit: Duration, mut tick: impl FnMut() -> bool) -> Result<()> {
        let t0 = Instant::now();
        loop {
            if let Some(s) = self.child.try_wait()? {
                if s.success() { return Ok(()); }
                bail!("{}", explain(&self.stderr()));
            }
            if !tick() { self.kill(); bail!(CANCELLED); }
            if t0.elapsed() > limit { self.kill(); bail!("ffmpeg stopped responding.\n{}", self.stderr()); }
            std::thread::sleep(Duration::from_millis(15));
        }
    }
}
impl Drop for Proc { fn drop(&mut self) { self.kill(); } }

pub const CANCELLED: &str = "Cancelled";

/// Turns ffmpeg's stderr into something a person can act on, keeping the original underneath.
pub fn explain(stderr: &str) -> String {
    let s = stderr.to_lowercase();
    let hint = if s.contains("no space left") { "The disk is full. Free some space or choose another folder." }
        else if s.contains("permission denied") { "Windows would not let us write there. The file may be open in another program, or the folder is protected." }
        else if s.contains("no such file") { "A file this project needs is missing." }
        else if s.contains("moov atom not found") || s.contains("invalid data found") { "The recording is damaged or incomplete and cannot be read." }
        else { "The video tool (ffmpeg) reported a problem." };
    let t = stderr.trim();
    if t.is_empty() { hint.into() } else { format!("{hint}\n{t}") }
}

/// Runs to completion and returns stdout.
pub fn output(mut cmd: Command, limit: Duration) -> Result<Vec<u8>> {
    cmd.stdin(Stdio::null()).stdout(Stdio::piped());
    let mut p = Proc::spawn(cmd)?;
    let mut so = p.child.stdout.take().unwrap();
    let h = std::thread::spawn(move || { let mut v = vec![]; let _ = so.read_to_end(&mut v); v });
    p.finish(limit, || true)?;
    Ok(h.join().unwrap_or_default())
}

#[derive(Clone, Debug, Default)]
pub struct Media {
    pub duration: f64, pub video: bool, pub audio: bool, pub channels: u32,
    pub width: u32, pub height: u32, pub fps: f64, pub frames: u64,
    pub codec: String, pub pix_fmt: String, pub matrix: String, pub range: String, pub alpha: bool,
}
/// Reads a media file's facts with ffprobe.
pub fn probe(file: &Path) -> Result<Media> {
    if !file.is_file() { bail!("{} is missing.", file.display()); }
    let mut c = quiet(&ffprobe_path().ok_or_else(|| anyhow!("ffprobe was not found beside ffmpeg. Install the full ffmpeg package."))?);
    c.args(["-v", "error", "-show_streams", "-show_format", "-of", "json"]).arg(file);
    let j: serde_json::Value = serde_json::from_slice(&output(c, Duration::from_secs(30)).with_context(|| format!("could not read {}", file.display()))?)?;
    let num = |v: &serde_json::Value| v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok())).unwrap_or(0.0);
    let text = |v: &serde_json::Value| v.as_str().unwrap_or("").to_string();
    let mut m = Media { duration: num(&j["format"]["duration"]), ..Default::default() };
    for s in j["streams"].as_array().into_iter().flatten() {
        match s["codec_type"].as_str() {
            Some("video") if !m.video => {
                m.video = true;
                m.width = num(&s["width"]) as u32;
                m.height = num(&s["height"]) as u32;
                let rot = s["side_data_list"].as_array().into_iter().flatten().map(|d| num(&d["rotation"])).find(|r| *r != 0.0).unwrap_or(0.0);
                if (rot.abs() as i32) % 180 == 90 { std::mem::swap(&mut m.width, &mut m.height); }
                let ratio = |s: &str| { let (a, b) = s.split_once('/').unwrap_or((s, "1")); a.parse::<f64>().unwrap_or(0.0) / b.parse::<f64>().unwrap_or(1.0).max(1e-9) };
                m.fps = ratio(s["avg_frame_rate"].as_str().unwrap_or("0/1"));
                m.frames = num(&s["nb_frames"]) as u64;
                m.codec = text(&s["codec_name"]);
                m.pix_fmt = text(&s["pix_fmt"]);
                m.matrix = text(&s["color_space"]);
                m.range = text(&s["color_range"]);
                m.alpha = num(&s["tags"]["alpha_mode"]) == 1.0 || num(&s["tags"]["ALPHA_MODE"]) == 1.0 || m.pix_fmt.contains("yuva") || m.pix_fmt.contains("rgba") || m.pix_fmt.contains("bgra");
                if m.duration <= 0.0 { m.duration = num(&s["duration"]); }
            }
            Some("audio") => { m.audio = true; m.channels = m.channels.max(num(&s["channels"]) as u32); }
            _ => {}
        }
    }
    Ok(m)
}
