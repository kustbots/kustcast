//! kustcast-cli: record, run demo scripts and export from the command line, or serve AI agents over MCP.
mod demo;
mod mcp;
use anyhow::{bail, Context, Result};
use clap::{Args, Parser, Subcommand, ValueEnum};
use demo::{DemoOptions, Output};
use kc_capture::{RecordOptions, Recorder, SourceId};
use kc_render::Layer;
use kc_studio::Script;
use serde_json::{json, Value};
use std::io::{IsTerminal, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Parser)]
#[command(name = "kustcast-cli", version, about = "Record your screen and make product videos from the command line", after_help = "\
Examples:
  kustcast-cli demo signup.json -o signup.mp4      act out a script off-screen and export it
  kustcast-cli elements https://example.com        what a script can click there
  kustcast-cli schema                              how to write a script
  kustcast-cli record --seconds 10 -o clip         record the main screen
  kustcast-cli export clip.kustcast --format gif
  kustcast-cli mcp                                 let an AI tool record videos (MCP server)

Nothing is ever uploaded.")]
struct Cli {
    /// Print the result as JSON on stdout (progress stays on stderr)
    #[arg(long, global = true)]
    json: bool,
    /// Say nothing but the result
    #[arg(short, long, global = true)]
    quiet: bool,
    #[command(subcommand)]
    cmd: Cmd,
}
#[derive(Subcommand)]
enum Cmd {
    /// Record a screen or window until Ctrl+C or for --seconds
    Record(Record),
    /// Act out a demo script in a private off-screen copy, record it and export a video
    Demo(Demo),
    /// Render a project to a video file
    Export(Export),
    /// List the buttons, links and fields of a website or program, for writing scripts
    Elements(Elements),
    /// List screens and windows that can be recorded
    Sources,
    /// Explain the demo script format (with --json: its JSON Schema)
    Schema,
    /// Run as an MCP server on stdin/stdout for AI tools
    Mcp,
}
#[derive(Args)]
struct Record {
    /// Screen number from `sources` (1 = main screen)
    #[arg(long, conflicts_with = "window")]
    screen: Option<usize>,
    /// Record the window whose title or program name contains this
    #[arg(long)]
    window: Option<String>,
    /// Stop after this many seconds (otherwise Ctrl+C)
    #[arg(short, long)]
    seconds: Option<f64>,
    #[arg(long, default_value_t = 60)]
    fps: u32,
    /// Record the microphone (optionally part of its name)
    #[arg(long, num_args = 0..=1, default_missing_value = "default", value_name = "NAME")]
    mic: Option<String>,
    /// Record what the computer plays
    #[arg(long)]
    system_audio: bool,
    /// Record the webcam (optionally part of its name)
    #[arg(long, num_args = 0..=1, default_missing_value = "default", value_name = "NAME")]
    webcam: Option<String>,
    /// Project folder to create
    #[arg(short, long, default_value = "recording", value_name = "PROJECT")]
    out: PathBuf,
}
#[derive(Args)]
struct Demo {
    /// Script file (see `kustcast-cli schema`)
    script: PathBuf,
    /// Video to write [default: beside the script]
    #[arg(short, long, value_name = "VIDEO")]
    out: Option<PathBuf>,
    /// Where to keep the editable project [default: beside the video]
    #[arg(long, value_name = "FOLDER")]
    project: Option<PathBuf>,
    /// Only record the project, do not export a video
    #[arg(long)]
    no_export: bool,
    /// Do not zoom in on clicks and typing
    #[arg(long)]
    no_zoom: bool,
    /// Show the window while it runs
    #[arg(long)]
    visible: bool,
    /// Give a program your own settings instead of a clean, empty profile
    #[arg(long)]
    own_profile: bool,
    #[command(flatten)]
    render: Render,
}
#[derive(Args)]
struct Export {
    /// A .kustcast folder
    project: PathBuf,
    /// Video to write [default: beside the project]
    #[arg(short, long, value_name = "VIDEO")]
    out: Option<PathBuf>,
    /// Also write subtitles as .srt
    #[arg(long)]
    srt: bool,
    #[arg(long, value_enum, default_value = "all")]
    layer: LayerArg,
    #[command(flatten)]
    render: Render,
}
#[derive(Clone, Copy, ValueEnum)]
enum LayerArg { All, Screen, Webcam }
#[derive(Args)]
struct Render {
    /// mp4, hevc, av1, gif, webm (transparent) or prores (transparent)
    #[arg(long, default_value = "mp4", value_parser = ["mp4", "hevc", "av1", "gif", "webm", "prores"], hide_possible_values = true)]
    format: String,
    /// Shorter side of the video in pixels
    #[arg(long, default_value_t = 1080, value_parser = clap::value_parser!(u32).range(144..=4320))]
    size: u32,
    /// Frames per second [default: 60, gif 20]
    #[arg(long, value_parser = clap::value_parser!(u32).range(1..=120))]
    fps: Option<u32>,
    /// 0 to 1
    #[arg(long, default_value_t = 0.8)]
    quality: f32,
    /// Encode on the CPU
    #[arg(long)]
    software: bool,
    /// Replace the video if it exists
    #[arg(short = 'y', long)]
    overwrite: bool,
}
impl Render {
    fn output(&self, srt: bool, layer: Layer) -> Result<Output> {
        if !(0.0..=1.0).contains(&self.quality) { bail!("--quality goes from 0 to 1"); }
        let fps = self.fps.unwrap_or(if self.format == "gif" { 20 } else { 60 });
        Ok(Output { format: demo::format(&self.format)?, size: self.size, fps, quality: self.quality, hardware: !self.software, layer, srt, overwrite: self.overwrite })
    }
}
#[derive(Args)]
struct Elements {
    /// URL, HTML file or program
    target: String,
    /// Run this script's steps first, to get to a later screen
    #[arg(long, value_name = "SCRIPT")]
    after: Option<PathBuf>,
    /// Save a picture of what was found
    #[arg(long, value_name = "PNG")]
    screenshot: Option<PathBuf>,
    #[arg(long)]
    width: Option<u32>,
    #[arg(long)]
    height: Option<u32>,
}

/// One status line on stderr, rewritten in place on a terminal.
struct Status { quiet: bool, tty: bool, last: String, shown: Instant }
impl Status {
    fn new(quiet: bool) -> Self { Self { quiet, tty: std::io::stderr().is_terminal(), last: String::new(), shown: Instant::now() } }
    fn show(&mut self, what: &str, f: Option<f32>) {
        if self.quiet { return; }
        let export = what.starts_with("Export");
        let line = match f { Some(f) if export => format!("{what} {:.0}%", f * 100.0), _ => what.to_string() };
        if line == self.last { return; }
        // In a log file, percentages every couple of seconds are enough.
        if export && self.last.starts_with("Export") && self.shown.elapsed() < Duration::from_millis(if self.tty { 100 } else { 2000 }) { return; }
        if self.tty { eprint!("\r\x1b[2K{line}"); } else { eprintln!("{line}"); }
        let _ = std::io::stderr().flush();
        self.last = line;
        self.shown = Instant::now();
    }
    fn end(&mut self) { if self.tty && !self.quiet && !self.last.is_empty() { eprint!("\r\x1b[2K"); self.last.clear(); } }
}

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn,wgpu=error,wgpu_hal=error,wgpu_core=error,naga=error")).format_timestamp(None).init();
    let cli = Cli::parse();
    let cancel = Arc::new(AtomicBool::new(false));
    if !matches!(cli.cmd, Cmd::Mcp) {
        let c = cancel.clone();
        // The first Ctrl+C stops cleanly, a second one gives up.
        let _ = ctrlc::set_handler(move || if c.swap(true, Relaxed) { std::process::exit(130) });
    }
    let mut status = Status::new(cli.quiet);
    let r = run(&cli, &cancel, &mut status);
    status.end();
    if let Err(e) = r {
        if cli.json { println!("{}", json!({"error": format!("{e:#}")})); } else { eprintln!("Error: {e:#}"); }
        std::process::exit(if cancel.load(Relaxed) { 130 } else { 1 });
    }
}

fn run(cli: &Cli, cancel: &Arc<AtomicBool>, status: &mut Status) -> Result<()> {
    match &cli.cmd {
        Cmd::Mcp => mcp::serve(),
        Cmd::Schema => { if cli.json { println!("{:#}", mcp::script_schema()); } else { print!("{}", include_str!("guide.txt")); } Ok(()) }
        Cmd::Sources => {
            let v = demo::sources()?;
            if cli.json { println!("{v:#}"); return Ok(()); }
            let mut n = 0;
            for s in v.as_array().into_iter().flatten() {
                let t = |k: &str| s[k].as_str().unwrap_or("");
                let size = format!("{}x{}", s["width"], s["height"]);
                if t("kind") == "screen" { n += 1; println!("screen {n}   {size:<11} {}{}", t("title"), if s["primary"] == true { " (main)" } else { "" }); } else { println!("window     {size:<11} {}  [{}]", t("title"), t("app")); }
            }
            Ok(())
        }
        Cmd::Elements(a) => {
            let mut s = demo::target_script(&a.target);
            if let Some(f) = &a.after { s.steps = Script::load(f)?.steps; }
            (s.width, s.height) = (a.width, a.height);
            let l = demo::look(&s, a.screenshot.is_some(), cancel, &mut |w, f| status.show(w, f))?;
            status.end();
            if let (Some(f), Some(p)) = (&a.screenshot, &l.picture) { std::fs::write(f, p).with_context(|| format!("Could not write {}", f.display()))?; }
            if cli.json { println!("{:#}", json!(l.elements)); return Ok(()); }
            if l.elements.is_empty() { println!("Nothing that can be clicked was found."); }
            for e in &l.elements { println!("{:<10} {:<42} {}", e.role, e.name.chars().take(42).collect::<String>(), e.selector); }
            Ok(())
        }
        Cmd::Demo(a) => {
            let script = Script::load(&a.script)?;
            let output = a.render.output(false, Layer::All)?;
            let out = a.out.clone().unwrap_or_else(|| a.script.with_extension(demo::extension(output.format)));
            let o = DemoOptions { out, project: a.project.clone(), export: !a.no_export, auto_zoom: !a.no_zoom, visible: a.visible, own_profile: a.own_profile, record_fps: output.fps.max(30), output };
            let v = demo::demo(&script, &o, cancel, &mut |w, f| status.show(w, f))?;
            finish(cli, status, &v);
            Ok(())
        }
        Cmd::Export(a) => {
            let layer = match a.layer { LayerArg::All => Layer::All, LayerArg::Screen => Layer::ScreenOnly, LayerArg::Webcam => Layer::WebcamOnly };
            let v = demo::export_project(&a.project, a.out.as_deref(), &a.render.output(a.srt, layer)?, cancel, &mut |w, f| status.show(w, f))?;
            finish(cli, status, &v);
            Ok(())
        }
        Cmd::Record(a) => record(cli, a, cancel, status),
    }
}

fn finish(cli: &Cli, status: &mut Status, v: &Value) {
    status.end();
    if cli.json { println!("{v:#}"); return; }
    for w in v["warnings"].as_array().into_iter().flatten() { eprintln!("Note: {}", w.as_str().unwrap_or("")); }
    if let Some(f) = v["video"].as_str() { println!("{f}"); }
    if !cli.quiet || v["video"].is_null() { println!("Project: {}  ({:.1} s, {} zooms)", v["project"].as_str().unwrap_or(""), v["duration"].as_f64().unwrap_or(0.0), v["zooms"]); }
}

fn record(cli: &Cli, a: &Record, cancel: &AtomicBool, status: &mut Status) -> Result<()> {
    let all = kc_capture::list_sources()?;
    let source = if let Some(w) = &a.window {
        let w = w.to_lowercase();
        all.iter().find(|s| matches!(s.id, SourceId::Window(_)) && (s.title.to_lowercase().contains(&w) || s.app.to_lowercase().contains(&w))).with_context(|| format!("No open window matches \"{w}\". See `kustcast-cli sources`"))?
    } else {
        let screens: Vec<_> = all.iter().filter(|s| matches!(s.id, SourceId::Monitor(_))).collect();
        let n = a.screen.unwrap_or(1);
        *n.checked_sub(1).and_then(|i| screens.get(i)).with_context(|| format!("There is no screen {n}; this computer has {}", screens.len()))?
    };
    if a.seconds.is_some_and(|s| !(s > 0.0 && s.is_finite())) { bail!("--seconds must be above 0"); }
    let device = |want: &Option<String>, list: Vec<kc_capture::Device>, what: &str| -> Result<Option<String>> {
        let Some(w) = want else { return Ok(None) };
        if w == "default" { return list.iter().find(|d| d.default).or(list.first()).map(|d| Some(d.id.clone())).with_context(|| format!("No {what} was found")); }
        list.iter().find(|d| d.name.to_lowercase().contains(&w.to_lowercase())).map(|d| Some(d.id.clone())).with_context(|| format!("No {what} matches \"{w}\". There is: {}", list.iter().map(|d| d.name.as_str()).collect::<Vec<_>>().join(", ")))
    };
    let mic = if a.mic.is_some() { device(&a.mic, kc_capture::list_mics()?, "microphone")? } else { None };
    let webcam = if a.webcam.is_some() { device(&a.webcam, kc_capture::list_webcams()?, "webcam")? } else { None };
    let dir = demo::free_project(&std::path::absolute(&a.out)?);
    let r = Recorder::start(RecordOptions { source: source.id.clone(), area: None, fps: a.fps, mic, system_audio: a.system_audio, webcam, out_dir: dir.clone(), record_input: true })?;
    while !cancel.load(Relaxed) && r.failure().is_none() {
        let t = r.stats().elapsed;
        if a.seconds.is_some_and(|s| t >= s) { break; }
        status.show(&format!("Recording {}  {:02}:{:02}{}", source.title, t as u32 / 60, t as u32 % 60, if a.seconds.is_none() { "  (Ctrl+C to stop)" } else { "" }), None);
        std::thread::sleep(Duration::from_millis(20));
    }
    let failure = r.failure();
    let (rec, ev) = r.stop()?;
    let p = demo::project(&dir.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(), rec, &ev, true);
    p.save(&dir)?;
    // Ctrl+C is the normal way to end, not a failure.
    cancel.store(false, Relaxed);
    if let Some(f) = failure { eprintln!("Recording ended early: {f}"); }
    finish(cli, status, &demo::summary(&p, &dir, &ev));
    Ok(())
}
