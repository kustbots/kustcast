//! The work behind the commands, shared by the command line and the MCP server.
use anyhow::{bail, Context, Result};
use kc_core::{InputEvents, Project, Recording};
use kc_render::{ExportSettings, Format, Layer};
use kc_studio::{Script, Session, StudioOptions, Target};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Arc;

/// Receives (stage, 0..1 if known).
pub type Progress<'a> = &'a mut dyn FnMut(&str, Option<f32>);

#[derive(Clone, Debug)]
pub struct Output { pub format: Format, pub size: u32, pub fps: u32, pub quality: f32, pub hardware: bool, pub layer: Layer, pub srt: bool, pub overwrite: bool }
impl Default for Output { fn default() -> Self { Self { format: Format::Mp4H264, size: 1080, fps: 60, quality: 0.8, hardware: true, layer: Layer::All, srt: false, overwrite: false } } }

pub const FORMATS: [(&str, Format, &str); 6] = [("mp4", Format::Mp4H264, "mp4"), ("hevc", Format::Mp4Hevc, "mp4"), ("av1", Format::Mp4Av1, "mp4"), ("gif", Format::Gif, "gif"), ("webm", Format::WebmAlpha, "webm"), ("prores", Format::ProRes4444, "mov")];
pub fn format(name: &str) -> Result<Format> { FORMATS.iter().find(|f| f.0 == name.to_lowercase()).map(|f| f.1).with_context(|| format!("Unknown format {name}. Use {}", FORMATS.map(|f| f.0).join(", "))) }
pub fn extension(f: Format) -> &'static str { FORMATS.iter().find(|x| x.1 == f).map_or("mp4", |x| x.2) }

pub struct DemoOptions { pub out: PathBuf, pub project: Option<PathBuf>, pub export: bool, pub auto_zoom: bool, pub visible: bool, pub own_profile: bool, pub record_fps: u32, pub output: Output }

/// Says early, before minutes of work, that the result could not be written.
pub fn check_out(out: &Path, o: &Output) -> Result<PathBuf> {
    let out = std::path::absolute(out)?;
    let want = extension(o.format);
    let got = out.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    if got != want { bail!("The output for this format must end in .{want}, got {}", out.display()); }
    if out.is_dir() { bail!("{} is a folder", out.display()); }
    if out.exists() && !o.overwrite { bail!("{} already exists. Pick another name or allow overwriting", out.display()); }
    std::fs::create_dir_all(out.parent().unwrap_or(Path::new("."))).with_context(|| format!("Cannot create the folder for {}", out.display()))?;
    Ok(out)
}
/// `name.kustcast`, or `name-2.kustcast` and so on: projects are never replaced.
pub fn free_project(base: &Path) -> PathBuf {
    let stem = base.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "recording".into());
    let dir = base.parent().map(Path::to_path_buf).unwrap_or_default();
    (1..).map(|n| dir.join(if n == 1 { format!("{stem}.kustcast") } else { format!("{stem}-{n}.kustcast") })).find(|p| !p.exists()).unwrap()
}
/// Folder that disappears again unless the recording succeeds.
struct Fresh { dir: PathBuf, keep: bool }
impl Fresh {
    fn new(dir: PathBuf) -> Result<Self> {
        if let Some(p) = dir.parent() { std::fs::create_dir_all(p)?; }
        std::fs::create_dir(&dir).with_context(|| format!("Cannot create the project folder {}", dir.display()))?;
        Ok(Self { dir, keep: false })
    }
}
impl Drop for Fresh { fn drop(&mut self) { if !self.keep { let _ = std::fs::remove_dir_all(&self.dir); } } }

pub fn stop_requested(cancel: &AtomicBool) -> Result<()> { if cancel.load(Relaxed) { bail!("Cancelled") } Ok(()) }

/// Ties the command's cancel flag to the session's for as long as this lives.
struct Link(Arc<AtomicBool>);
impl Link {
    fn new(from: &Arc<AtomicBool>, s: &Session) -> Self {
        let (done, from, to) = (Arc::new(AtomicBool::new(false)), from.clone(), s.cancel_handle());
        let d = done.clone();
        std::thread::spawn(move || while !d.load(Relaxed) { if from.load(Relaxed) { to.store(true, Relaxed); } std::thread::sleep(std::time::Duration::from_millis(30)); });
        Link(done)
    }
}
impl Drop for Link { fn drop(&mut self) { self.0.store(true, Relaxed); } }

/// Launch, act out, record, build the project, export.
pub fn demo(script: &Script, o: &DemoOptions, cancel: &Arc<AtomicBool>, progress: Progress) -> Result<Value> {
    if script.steps.is_empty() { bail!("The script has no steps"); }
    let out = if o.export { Some(check_out(&o.out, &o.output)?) } else { None };
    let mut opts = StudioOptions::from_script(script)?;
    opts.headless = !o.visible;
    if let (Target::App { isolated, .. }, true) = (&mut opts.target, o.own_profile) { *isolated = false; }
    let dir = match &o.project { Some(p) => std::path::absolute(p)?, None => free_project(&std::path::absolute(&o.out)?) };
    if dir.exists() { bail!("{} already exists", dir.display()); }
    progress("Starting a private copy", None);
    let mut s = Session::launch(opts)?;
    stop_requested(cancel)?;
    let _link = Link::new(cancel, &s);
    let mut fresh = Fresh::new(dir.clone())?;
    s.start_recording(&dir, o.record_fps)?;
    let n = script.steps.len();
    let run = s.run_script(script, &mut |i, what| { progress(&format!("Step {} of {n}: {what}", i + 1), Some(i as f32 / n as f32)); !cancel.load(Relaxed) });
    let recorded = s.stop_recording();
    let (overlays, steals, warnings) = (s.overlays(), s.focus_steals(), s.warnings());
    drop(s);
    run?;
    let (rec, ev) = recorded?;
    let name = if script.name.is_empty() { dir.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default() } else { script.name.clone() };
    let mut p = project(&name, rec, &ev, o.auto_zoom);
    overlays.apply(&mut p, &ev);
    p.save(&dir)?;
    fresh.keep = true;
    let mut v = summary(&p, &dir, &ev);
    v["focus_taken_and_returned"] = json!(steals);
    v["warnings"] = json!(warnings);
    if let Some(out) = out {
        export(&p, &dir, &out, &o.output, cancel, progress).with_context(|| format!("The recording is saved in {}, but exporting it failed", dir.display()))?;
        v["video"] = json!(out);
    }
    Ok(v)
}

pub fn project(name: &str, rec: Recording, ev: &InputEvents, auto_zoom: bool) -> Project {
    let mut p = Project::from_recording(name, rec, ev);
    if !auto_zoom { p.zoom.auto = false; p.zooms.retain(|z| !z.auto); }
    p
}
pub fn summary(p: &Project, dir: &Path, ev: &InputEvents) -> Value {
    json!({"project": dir, "duration": (p.recording.duration * 1000.0).round() / 1000.0, "recorded_size": [p.recording.width, p.recording.height], "zooms": p.zooms.len(), "captions": p.captions.len(), "clicks": ev.clicks.len()})
}

pub fn export(p: &Project, dir: &Path, out: &Path, o: &Output, cancel: &AtomicBool, progress: Progress) -> Result<()> {
    let s = ExportSettings { format: o.format, short_side: o.size, fps: o.fps, quality: o.quality, hardware: o.hardware, layer: o.layer, out: out.into(), srt: o.srt };
    progress("Exporting", Some(0.0));
    kc_render::export(p, dir, &s, &mut |x| { progress("Exporting", Some(x.fraction)); !cancel.load(Relaxed) })?;
    if !out.is_file() { bail!("The export finished without writing {}", out.display()); }
    Ok(())
}
pub fn export_project(dir: &Path, out: Option<&Path>, o: &Output, cancel: &AtomicBool, progress: Progress) -> Result<Value> {
    let dir = std::path::absolute(dir)?;
    let (p, ev) = Project::load(&dir).with_context(|| format!("{} is not a Kustcast project", dir.display()))?;
    let out = check_out(&out.map(Path::to_path_buf).unwrap_or_else(|| dir.with_extension(extension(o.format))), o)?;
    export(&p, &dir, &out, o, cancel, progress)?;
    let mut v = summary(&p, &dir, &ev);
    v["video"] = json!(out);
    v["duration"] = json!((p.output_duration() * 1000.0).round() / 1000.0);
    Ok(v)
}

pub struct Look { pub elements: Vec<kc_studio::Element>, pub picture: Option<Vec<u8>> }
/// Opens the target, optionally runs steps to get somewhere, and lists what can be used there.
pub fn look(script: &Script, picture: bool, cancel: &Arc<AtomicBool>, progress: Progress) -> Result<Look> {
    progress("Starting a private copy", None);
    let mut s = Session::launch(StudioOptions::from_script(script)?)?;
    let _link = Link::new(cancel, &s);
    if !script.steps.is_empty() { s.run_script(script, &mut |i, what| { progress(&format!("Step {}: {what}", i + 1), None); !cancel.load(Relaxed) })?; }
    stop_requested(cancel)?;
    let elements = s.elements()?;
    let picture = if picture { let i = kc_capture::thumbnail(&s.source(), 1280)?; Some(png(&i)?) } else { None };
    Ok(Look { elements, picture })
}
/// A URL or local page becomes `url`, a program becomes `app`.
pub fn target_script(target: &str) -> Script {
    let t = target.trim();
    let low = t.to_lowercase();
    let program = low.ends_with(".exe") || (!low.contains(['.', ':', '/']) && kc_studio::resolve_exe(t).is_ok());
    if program { Script { app: Some(t.into()), ..Default::default() } } else { Script { url: Some(t.into()), ..Default::default() } }
}
fn png(i: &kc_capture::Image) -> Result<Vec<u8>> {
    let mut out = vec![];
    let mut e = png::Encoder::new(&mut out, i.width, i.height);
    e.set_color(png::ColorType::Rgba);
    e.set_depth(png::BitDepth::Eight);
    let mut w = e.write_header()?;
    w.write_image_data(&i.rgba)?;
    w.finish()?;
    Ok(out)
}
pub fn sources() -> Result<Value> {
    Ok(kc_capture::list_sources()?.into_iter().map(|s| {
        let (kind, id) = match s.id { kc_capture::SourceId::Monitor(h) => ("screen", h), kc_capture::SourceId::Window(h) => ("window", h) };
        json!({"kind": kind, "id": id, "title": s.title, "app": s.app, "width": s.width, "height": s.height, "x": s.x, "y": s.y, "primary": s.primary})
    }).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn targets() {
        assert!(target_script("example.com").url.is_some());
        assert!(target_script("localhost:3000").url.is_some());
        assert!(target_script("C:\\x\\Thing.EXE").app.is_some());
        assert!(target_script("charmap").app.is_some());
        assert!(target_script("page.html").url.is_some());
    }
    #[test]
    fn outputs_are_checked_first() {
        let dir = std::env::temp_dir().join(format!("kustcast-cli-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("a.mp4");
        std::fs::write(&f, "x").unwrap();
        let o = Output::default();
        assert!(check_out(&f, &o).unwrap_err().to_string().contains("already exists"));
        assert!(check_out(&f, &Output { overwrite: true, ..o.clone() }).is_ok());
        assert!(check_out(&dir.join("a.docx"), &Output { overwrite: true, ..o }).is_err());
        std::fs::create_dir(dir.join("a.kustcast")).unwrap();
        assert_eq!(free_project(&f).file_name().unwrap(), "a-2.kustcast");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
