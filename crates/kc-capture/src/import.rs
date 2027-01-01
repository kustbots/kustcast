//! Turn an existing video file into project media.
use anyhow::{anyhow, bail, Context, Result};
use kc_core::Recording;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// KUSTCAST_FFMPEG (the ffmpeg.exe or its folder), then beside our program, then PATH.
fn tool(name: &str) -> PathBuf {
    let exe = format!("{name}.exe");
    if let Some(p) = std::env::var_os("KUSTCAST_FFMPEG").map(PathBuf::from) {
        let dir = if p.is_dir() { p } else { p.parent().map(Path::to_path_buf).unwrap_or_default() };
        if dir.join(&exe).is_file() { return dir.join(exe); }
    }
    if let Some(p) = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join(&exe))) { if p.is_file() { return p; } }
    exe.into()
}
fn run(c: &mut Command) -> Result<Vec<u8>> {
    let name = c.get_program().to_string_lossy().into_owned();
    let o = c.creation_flags(0x0800_0000).stdin(Stdio::null()).output().map_err(|e| anyhow!("{name} could not be run ({e}). Importing needs ffmpeg."))?;
    if !o.status.success() { bail!("{}", String::from_utf8_lossy(&o.stderr).lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("ffmpeg failed").to_string()); }
    Ok(o.stdout)
}
fn ratio(s: &str) -> f64 { match s.split_once('/') { Some((a, b)) => a.parse::<f64>().unwrap_or(0.0) / b.parse::<f64>().unwrap_or(1.0).max(1e-9), None => s.parse().unwrap_or(0.0) } }

struct Probe { codec: String, pix: String, w: u32, h: u32, fps: f64, duration: f64, rotated: bool, audio: bool }
fn probe(f: &Path) -> Result<Probe> {
    let o = run(Command::new(tool("ffprobe")).args(["-v", "error", "-show_streams", "-show_format", "-of", "json"]).arg(f)).context("That file could not be read as a video")?;
    let j: serde_json::Value = serde_json::from_slice(&o)?;
    let streams = j["streams"].as_array().cloned().unwrap_or_default();
    let v = streams.iter().find(|s| s["codec_type"] == "video" && s["disposition"]["attached_pic"] != 1).context("That file has no video in it")?;
    let num = |x: &serde_json::Value| x.as_str().and_then(|s| s.parse::<f64>().ok()).or(x.as_f64());
    let fps = ratio(v["avg_frame_rate"].as_str().unwrap_or(""));
    let fps = if fps > 0.0 { fps } else { ratio(v["r_frame_rate"].as_str().unwrap_or("30")) };
    Ok(Probe {
        codec: v["codec_name"].as_str().unwrap_or("").into(), pix: v["pix_fmt"].as_str().unwrap_or("").into(),
        w: v["width"].as_u64().unwrap_or(0) as u32, h: v["height"].as_u64().unwrap_or(0) as u32, fps,
        duration: num(&v["duration"]).or(num(&j["format"]["duration"])).unwrap_or(0.0),
        rotated: v["side_data_list"].as_array().is_some_and(|l| l.iter().filter_map(|d| d["rotation"].as_f64()).any(|r| r != 0.0)),
        audio: streams.iter().any(|s| s["codec_type"] == "audio"),
    })
}

pub fn import(file: &Path, dir: &Path) -> Result<Recording> {
    let p = probe(file)?;
    std::fs::create_dir_all(dir)?;
    let (video, tmp) = (dir.join("screen.mp4"), dir.join("import.tmp.mp4"));
    // H.264 is copied untouched; anything the editor could not scrub smoothly is converted once.
    let copy = p.codec == "h264" && p.pix == "yuv420p" && p.w % 2 == 0 && p.h % 2 == 0 && !p.rotated;
    let mut c = Command::new(tool("ffmpeg"));
    c.args(["-v", "error", "-y", "-i"]).arg(file).args(["-map", "0:V:0", "-an", "-sn", "-dn"]);
    if copy { c.args(["-c:v", "copy"]); } else { c.args(["-c:v", "libx264", "-preset", "veryfast", "-crf", "16", "-pix_fmt", "yuv420p", "-g", "30", "-vf", "scale=trunc(iw/2)*2:trunc(ih/2)*2"]); }
    let r = run(c.args(["-movflags", "+faststart"]).arg(&tmp));
    if let Err(e) = r { let _ = std::fs::remove_file(&tmp); return Err(e.context("The video could not be imported")); }
    std::fs::rename(&tmp, &video)?;
    let q = probe(&video)?;
    let system_audio = if p.audio {
        // aresample fills any delay before the sound starts, so both tracks begin at 0.
        run(Command::new(tool("ffmpeg")).args(["-v", "error", "-y", "-i"]).arg(file).args(["-map", "0:a:0", "-vn", "-af", "aresample=48000:async=1:first_pts=0", "-ac", "2", "-c:a", "pcm_s16le"]).arg(dir.join("system.wav"))).context("The video's sound could not be imported")?;
        Some("system.wav".to_string())
    } else { None };
    Ok(Recording { video: "screen.mp4".into(), width: q.w, height: q.h, fps: if q.fps > 0.0 { q.fps as f32 } else { 30.0 }, duration: if q.duration > 0.0 { q.duration } else { p.duration }, dpi_scale: 1.0, source_name: file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(), system_audio, cursor_in_video: true, ..Default::default() })
}
