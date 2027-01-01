//! Export speed on this machine. `cargo run --release --example bench -- <work dir> [seconds]`
mod common;
use kc_core::*;
use kc_render::*;
use std::{io::Write, path::PathBuf, process::*, time::Instant};

fn main() -> anyhow::Result<()> {
    let mut a = std::env::args().skip(1);
    let dir = PathBuf::from(a.next().unwrap_or_else(|| "bench".into()));
    let secs: f64 = a.next().and_then(|s| s.parse().ok()).unwrap_or(10.0);
    std::fs::create_dir_all(&dir)?;
    let ff = ffmpeg_path().expect("ffmpeg");
    for h in [1440u32, 2160] {
        let f = dir.join(format!("screen{h}.mp4"));
        if f.exists() { continue; }
        let (w, h, px) = common::app(h);
        // A still app with something moving in it, like a real recording.
        let mut c = Command::new(&ff).args(["-v", "error", "-y", "-f", "rawvideo", "-pix_fmt", "rgba", "-video_size", &format!("{w}x{h}"), "-framerate", "1", "-i", "pipe:0", "-f", "lavfi", "-i", "testsrc2=s=640x360:r=60:d=20", "-filter_complex", "[0]fps=60,tpad=stop_mode=clone:stop_duration=20,format=yuv420p[b];[b][1]overlay=500:600:shortest=1,scale=out_color_matrix=bt709,format=nv12", "-colorspace", "bt709", "-color_range", "tv", "-c:v", "h264_mf", "-b:v", "40M"]).arg(&f).stdin(Stdio::piped()).spawn()?;
        c.stdin.take().unwrap().write_all(&px)?;
        anyhow::ensure!(c.wait()?.success());
    }
    let ev = InputEvents {
        moves: (0..(secs * 60.0) as usize).map(|i| { let t = i as f64 / 60.0; CursorSample { t, x: 0.5 + 0.35 * (t * 0.9).sin() as f32, y: 0.5 + 0.3 * (t * 1.3).cos() as f32, shape: CursorShape::Arrow } }).collect(),
        clicks: (1..(secs / 2.0) as usize).map(|i| { let t = i as f64 * 2.0; Click { t, up_t: t + 0.1, x: 0.5 + 0.35 * (t * 0.9).sin() as f32, y: 0.5 + 0.3 * (t * 1.3).cos() as f32, button: MouseButton::Left, double: false } }).collect(),
        ..Default::default()
    };
    Project::save_events(&dir, &ev)?;
    let only: Option<usize> = a.next().and_then(|s| s.parse().ok());
    for (i, (src, side, f)) in [(1440u32, 1080u32, Format::Mp4H264), (2160, 2160, Format::Mp4H264), (2160, 2160, Format::Mp4Hevc), (1440, 1080, Format::Mp4Av1)].into_iter().enumerate() {
        if only.is_some_and(|o| o != i) { continue; }
        for hardware in [true, false] {
            if !hardware && side > 1080 { continue; }
            let r = Recording { video: format!("screen{src}.mp4"), width: src * 16 / 9, height: src, fps: 60.0, duration: secs, ..Default::default() };
            let p = Project::from_recording("bench", r, &ev);
            let out = dir.join(format!("out-{side}-{f:?}-{hardware}.mp4"));
            let (t, mut best) = (Instant::now(), 0f32);
            export(&p, &dir, &ExportSettings { format: f, short_side: side, fps: 60, quality: 0.7, hardware, layer: Layer::All, out: out.clone(), srt: false }, &mut |x| { best = best.max(x.fps); true })?;
            let s = t.elapsed().as_secs_f64();
            println!("{src}p source -> {side}p60 {f:?} hardware={hardware}: {:.1} s, {:.0} fps overall, peak {best:.0} fps, {:.1} MB", s, secs * 60.0 / s, std::fs::metadata(&out)?.len() as f64 / 1e6);
        }
    }
    println!("encoders: {:?}", available_encoders(Format::Mp4H264, 1080));
    Ok(())
}
