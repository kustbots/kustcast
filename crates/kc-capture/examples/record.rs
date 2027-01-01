//! Try the recorder from a terminal.
//!   record list
//!   record thumb <source> <out.ppm>
//!   record live <source> <secs>
//!   record import <file> <dir>
//!   record recover <dir>
//!   record rec <source> <secs> <dir> [--fps N] [--mic [id]] [--system] [--webcam] [--area x,y,w,h] [--pause at,len] [--no-input] [--mark t]
//! <source> is m0, m1... for displays, or w:<part of a window title>.
use kc_capture::*;
use std::time::{Duration, Instant};

fn find(s: &str) -> anyhow::Result<Source> {
    let all = list_sources()?;
    if let Some(t) = s.strip_prefix("w:") { return all.into_iter().find(|x| matches!(x.id, SourceId::Window(_)) && x.title.contains(t)).ok_or_else(|| anyhow::anyhow!("no window titled like {t}")); }
    let n: usize = s.trim_start_matches('m').parse()?;
    all.into_iter().filter(|x| matches!(x.id, SourceId::Monitor(_))).nth(n).ok_or_else(|| anyhow::anyhow!("no such display"))
}
fn main() -> anyhow::Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let a: Vec<String> = std::env::args().skip(1).collect();
    let flag = |f: &str| a.iter().position(|x| x == f);
    let val = |f: &str| flag(f).and_then(|i| a.get(i + 1)).filter(|v| !v.starts_with("--")).cloned();
    let nums = |f: &str| -> Vec<f64> { val(f).map(|v| v.split(',').filter_map(|n| n.parse().ok()).collect()).unwrap_or_default() };
    match a.first().map(String::as_str) {
        Some("list") => {
            for s in list_sources()? { println!("{:?} {}x{} at {},{} primary={} app={:?} title={:?} exe={:?}", s.id, s.width, s.height, s.x, s.y, s.primary, s.app, s.title, s.exe); }
            for m in list_mics()? { println!("mic {m:?}"); }
            for m in list_webcams()? { println!("webcam {m:?}"); }
        }
        Some("thumb") => {
            let t = Instant::now();
            let i = thumbnail(&find(&a[1])?.id, 480)?;
            println!("{}x{} in {:?}", i.width, i.height, t.elapsed());
            let mut b = format!("P6\n{} {}\n255\n", i.width, i.height).into_bytes();
            for p in i.rgba.chunks_exact(4) { b.extend(&p[..3]); }
            std::fs::write(&a[2], b)?;
        }
        Some("live") => {
            let mut v = LiveView::open(&find(&a[1])?.id, 60)?;
            let (t, mut n) = (Instant::now(), 0);
            while t.elapsed().as_secs_f64() < a[2].parse()? { if v.latest().is_some() { n += 1; } std::thread::sleep(Duration::from_millis(2)); }
            println!("{n} frames in {:?}", t.elapsed());
        }
        Some("recover") => match recover(a[1].as_ref())? {
            Some((r, e)) => println!("{r:#?}\nmoves={} clicks={} markers={:?}", e.moves.len(), e.clicks.len(), e.markers),
            None => println!("nothing to recover"),
        },
        Some("import") => println!("{:#?}", import_video(a[1].as_ref(), a[2].as_ref())?),
        Some("rec") => {
            let src = find(&a[1])?;
            let secs: f64 = a[2].parse()?;
            let ar = nums("--area");
            let o = RecordOptions {
                source: src.id, area: (ar.len() == 4).then(|| kc_core::Rect { x: ar[0] as f32, y: ar[1] as f32, w: ar[2] as f32, h: ar[3] as f32 }),
                fps: nums("--fps").first().map_or(60, |v| *v as u32), mic: flag("--mic").map(|_| val("--mic").unwrap_or("default".into())), system_audio: flag("--system").is_some(),
                webcam: flag("--webcam").map(|_| val("--webcam").unwrap_or("default".into())), out_dir: a[3].clone().into(), record_input: flag("--no-input").is_none(),
            };
            let t = Instant::now();
            let r = Recorder::start(o)?;
            println!("started in {:?}", t.elapsed());
            let (p, mark) = (nums("--pause"), nums("--mark").first().copied());
            let (t, mut state, mut marked, mut peak) = (Instant::now(), 0, false, (0f32, 0f32));
            while t.elapsed().as_secs_f64() < secs && r.failure().is_none() {
                let e = t.elapsed().as_secs_f64();
                if p.len() == 2 { if state == 0 && e >= p[0] { r.pause(); state = 1; } if state == 1 && e >= p[0] + p[1] { r.resume(); state = 2; } }
                if !marked && mark.is_some_and(|m| e >= m) { r.mark(); marked = true; }
                let s = r.stats();
                peak = (peak.0.max(s.mic_level), peak.1.max(s.system_level));
                std::thread::sleep(Duration::from_millis(5));
            }
            println!("{:?} clock={:.3} time={:.3}", r.stats(), r.clock().now(), r.time());
            println!("peaks mic={:.3} system={:.3} failure={:?} warnings={:?}", peak.0, peak.1, r.failure(), r.warnings());
            let t = Instant::now();
            let (rec, ev) = r.stop()?;
            println!("stopped in {:?}\n{rec:#?}", t.elapsed());
            println!("moves={} clicks={:?} scrolls={:?} keys={:?} focus={:?} markers={:?}", ev.moves.len(), ev.clicks, ev.scrolls, ev.keys, ev.focus, ev.markers);
            if let (Some(a), Some(b)) = (ev.moves.first(), ev.moves.last()) { println!("first {a:?}\nlast {b:?}"); }
        }
        _ => println!("usage: see the top of examples/record.rs"),
    }
    Ok(())
}
