//! Keeps a folder recoverable while it is being recorded, and recovers it. `recording.json` exists from the
//! first moment and says whether the recording was finished; events are saved beside it every second or so.
use crate::input::Tap;
use crate::{audio, mf, mp4, Shared};
use anyhow::{bail, Context, Result};
use kc_core::{InputEvents, Recording};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub const STATE: &str = "recording.json";
const EVENTS: &str = "events.json";

#[derive(Serialize, Deserialize)]
struct State { complete: bool, recording: Recording }

/// Write beside, then swap in, so a reader or a crash never sees half a file.
fn replace(p: &Path, b: &[u8]) -> Result<()> {
    let tmp = p.with_extension("json.part");
    std::fs::write(&tmp, b).and_then(|_| std::fs::rename(&tmp, p)).with_context(|| format!("Cannot write {}", p.display()))
}
pub fn save_state(dir: &Path, r: &Recording, complete: bool) -> Result<()> { replace(&dir.join(STATE), &serde_json::to_vec_pretty(&State { complete, recording: r.clone() })?) }
pub fn save_events(dir: &Path, e: &InputEvents) -> Result<()> { replace(&dir.join(EVENTS), &serde_json::to_vec(e)?) }

/// Saves progress until the recording stops.
pub fn start(dir: std::path::PathBuf, mut rec: Recording, tap: Option<Arc<Tap>>, s: Arc<Shared>) -> Result<JoinHandle<()>> {
    save_state(&dir, &rec, false)?;
    Ok(std::thread::Builder::new().name("kc-journal".into()).spawn(move || {
        let (mut next, mut webcam_known, mut warned) = (Instant::now() + Duration::from_secs(1), false, false);
        while !s.stop.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(50));
            if Instant::now() < next { continue; }
            let t = Instant::now();
            let mut r = Ok(());
            if let (false, Some(t0)) = (webcam_known, *s.webcam_start.lock().unwrap_or_else(|e| e.into_inner())) { rec.webcam_offset = -t0; r = save_state(&dir, &rec, false); webcam_known = r.is_ok(); }
            if let Some(mut e) = tap.as_ref().and_then(|t| t.ask()) { e.markers = s.markers.lock().unwrap_or_else(|e| e.into_inner()).clone(); r = r.and(save_events(&dir, &e)); }
            if let Err(e) = r { if !warned { warned = true; s.warn(&format!("Progress could not be saved: {e:#}")); } }
            // The file is rewritten whole, so let very long recordings do it less often.
            next = Instant::now() + (t.elapsed() * 20).clamp(Duration::from_secs(1), Duration::from_secs(15));
        }
    })?)
}

/// Exclusive, so a recording that is still running (here or in another process) is never touched.
fn lock(p: &Path) -> Result<Option<File>> {
    match std::fs::OpenOptions::new().read(true).write(true).share_mode(0).open(p) {
        Ok(f) => Ok(Some(f)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) if e.raw_os_error() == Some(32) => bail!("{} is still in use; the recording may be running", p.display()),
        Err(e) => Err(e).with_context(|| format!("Cannot open {}", p.display())),
    }
}
fn settle(p: &Path) -> Result<Option<mp4::Info>> {
    let Some(mut f) = lock(p)? else { return Ok(None) };
    let i = mp4::settle(&mut f, |_| Ok(()))?;
    drop(f);
    if let Some(i) = &i { let _com = crate::win::Com::new(); if let Err(e) = mf::verify(p, i.duration) { log::warn!("{} recovered, but Windows could not play it back: {e:#}", p.display()); } }
    Ok(i)
}

/// Rebuild a usable recording from a folder whose recording was interrupted by a crash.
///
/// None when there is nothing to do: not a recording folder, already saved as a project, or nothing had
/// reached the disk yet. A finished recording that never became a project is returned as it is. Fails if the
/// recording is still running. Safe to call again.
pub fn recover(dir: &Path) -> Result<Option<(Recording, InputEvents)>> {
    let b = match std::fs::read(dir.join(STATE)) { Ok(b) => b, Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None), Err(e) => return Err(e).context("recording.json cannot be read") };
    let State { complete, recording: mut r } = serde_json::from_slice(&b).context("recording.json is damaged")?;
    let mut ev: InputEvents = match std::fs::read(dir.join(EVENTS)) { Ok(b) => serde_json::from_slice(&b).unwrap_or_else(|e| { log::warn!("events.json is damaged: {e}"); Default::default() }), Err(_) => Default::default() };
    if complete { return Ok(if dir.join("project.json").exists() { None } else { Some((r, ev)) }); }
    let Some(i) = settle(&dir.join(&r.video))? else { return Ok(None) };
    r.duration = i.duration;
    for (name, what) in [(&mut r.mic, "microphone"), (&mut r.system_audio, "system sound")] {
        if let Some(n) = name { if let Err(e) = audio::repair(&dir.join(&*n), i.duration) { log::warn!("no {what} track recovered: {e:#}"); *name = None; } }
    }
    if let Some(n) = &r.webcam {
        // Written only once the first picture's time was known; NaN is not valid JSON, so unknown is above zero.
        let ok = r.webcam_offset <= 0.0 && settle(&dir.join(n)).unwrap_or_else(|e| { log::warn!("no webcam recovered: {e:#}"); None }).is_some();
        if !ok { r.webcam = None; r.webcam_offset = 0.0; }
    }
    trim(&mut ev, i.duration);
    save_events(dir, &ev)?;
    save_state(dir, &r, true)?;
    Ok(Some((r, ev)))
}
fn trim(e: &mut InputEvents, end: f64) {
    e.moves.retain(|x| x.t <= end); e.clicks.retain(|x| x.t <= end); e.scrolls.retain(|x| x.t <= end); e.keys.retain(|x| x.t <= end); e.focus.retain(|x| x.t <= end); e.markers.retain(|x| *x <= end);
    for c in &mut e.clicks { c.up_t = c.up_t.min(end); }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_touches_what_needs_it() {
        let d = std::env::temp_dir().join(format!("kc-journal-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        assert!(recover(&d).unwrap().is_none());
        let r = Recording { video: "screen.mp4".into(), duration: 3.0, ..Default::default() };
        save_state(&d, &r, false).unwrap();
        assert!(recover(&d).unwrap().is_none(), "no video yet");
        std::fs::write(d.join("screen.mp4"), b"").unwrap();
        assert!(recover(&d).unwrap().is_none(), "empty video");
        let held = File::options().append(true).open(d.join("screen.mp4")).unwrap();
        assert!(recover(&d).is_err(), "still being written");
        drop(held);
        save_state(&d, &r, true).unwrap();
        assert_eq!(recover(&d).unwrap().unwrap().0.duration, 3.0);
        std::fs::write(d.join("project.json"), b"{}").unwrap();
        assert!(recover(&d).unwrap().is_none(), "already a project");
        let _ = std::fs::remove_dir_all(&d);
    }
}
