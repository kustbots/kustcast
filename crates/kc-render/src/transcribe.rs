//! Local speech-to-text through ffmpeg's whisper filter (whisper.cpp).
use crate::ff::{self, Proc};
use anyhow::{bail, Context, Result};
use kc_core::CaptionWord;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

/// Multilingual, small enough to download (about 190 MB), and clearly better than "base" on accents and names.
const MODEL: &str = "ggml-small-q5_1.bin";
const MODEL_URL: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-small-q5_1.bin";
const MODEL_SIZE: u64 = 190_000_000; // for the progress bar only

/// Any ggml model the user put in the folder wins over the default download.
fn local_model(dir: &Path) -> Option<PathBuf> {
    let ok = |p: &Path| std::fs::File::open(p).ok().and_then(|mut f| { let mut m = [0u8; 4]; std::io::Read::read_exact(&mut f, &mut m).ok()?; Some(&m == b"lmgg") }).unwrap_or(false);
    let d = dir.join(MODEL);
    if ok(&d) { return Some(d); }
    std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).find(|p| p.file_name().is_some_and(|n| { let n = n.to_string_lossy(); n.starts_with("ggml-") && n.ends_with(".bin") }) && ok(p))
}

fn download(url: &str, to: &Path, progress: &mut dyn FnMut(f32, &str)) -> Result<()> {
    let part = to.with_extension("part");
    // curl ships with Windows 10 and later, follows the system proxy rules, and resumes.
    let sys = std::env::var_os("SystemRoot").map(|r| Path::new(&r).join("System32").join("curl.exe")).filter(|p| p.is_file());
    let mut c = ff::tool(&sys.unwrap_or_else(|| "curl".into()));
    c.args(["--location", "--fail", "--silent", "--show-error", "--retry", "3", "--connect-timeout", "20", "--speed-limit", "1000", "--speed-time", "45", "--continue-at", "-", "--output"]).arg(&part).arg(url);
    c.stdin(Stdio::null()).stdout(Stdio::null());
    let mut p = Proc::spawn(c).context("could not start the download")?;
    let t0 = Instant::now();
    let r = p.finish(Duration::from_secs(3600), || {
        let n = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
        if t0.elapsed().as_millis() % 200 < 20 { progress((n as f32 / MODEL_SIZE as f32).min(0.99), &format!("Downloading the speech model ({} MB)", n / 1_000_000)); }
        true
    });
    if r.is_err() { bail!("The speech model could not be downloaded. Check the internet connection and try again.\n{}", p.stderr()); }
    std::fs::rename(&part, to)?;
    Ok(())
}

/// Local speech-to-text. Downloads the model once into `model_dir`. progress 0..1.
pub fn transcribe(audio: &Path, model_dir: &Path, language: &str, progress: &mut dyn FnMut(f32, &str)) -> Result<Vec<CaptionWord>> {
    let media = ff::probe(audio)?;
    if !media.audio { bail!("There is no sound in {} to transcribe.", audio.display()); }
    let mut c = ff::ffmpeg()?;
    c.args(["-h", "filter=whisper"]);
    if !String::from_utf8_lossy(&ff::output(c, Duration::from_secs(20)).unwrap_or_default()).contains("whisper AVOptions") {
        bail!("This copy of ffmpeg cannot transcribe speech. Install ffmpeg 8 or newer, \"full\" build, which includes Whisper.");
    }
    std::fs::create_dir_all(model_dir)?;
    let model = match local_model(model_dir) {
        Some(m) => m,
        None => {
            let to = model_dir.join(MODEL);
            download(MODEL_URL, &to, progress)?;
            match local_model(model_dir) { Some(m) => m, None => { let _ = std::fs::remove_file(&to); bail!("The downloaded speech model is damaged. Please try again."); } }
        }
    };
    progress(0.0, "Listening");
    let lang: String = language.chars().filter(|c| c.is_ascii_alphabetic()).collect::<String>().to_lowercase();
    let out_name = format!("words-{}-{:?}.json", std::process::id(), std::thread::current().id()).replace(['(', ')'], "");
    let out = model_dir.join(&out_name);
    let _ = std::fs::remove_file(&out);
    let run = |gpu: bool, progress: &mut dyn FnMut(f32, &str)| -> Result<()> {
        let mut c = ff::ffmpeg()?;
        // Relative names, because a Windows drive colon would need escaping inside a filter.
        c.current_dir(model_dir).arg("-i").arg(std::path::absolute(audio)?);
        c.args(["-map", "0:a:0", "-vn", "-af", &format!("aresample=16000,whisper=model={}:language={}:queue=28:use_gpu={}:format=json:destination={out_name}", model.file_name().unwrap().to_string_lossy(), if lang.is_empty() { "auto" } else { &lang }, gpu as u8)]);
        c.args(["-progress", "pipe:1", "-f", "null", "-"]).stdin(Stdio::null()).stdout(Stdio::piped());
        let mut p = Proc::spawn(c)?;
        let so = p.child.stdout.take().unwrap();
        let at = std::sync::Arc::new(std::sync::Mutex::new((0f64, Instant::now())));
        let a2 = at.clone();
        std::thread::spawn(move || for l in std::io::BufRead::lines(std::io::BufReader::new(so)).map_while(Result::ok) {
            if let Some(us) = l.strip_prefix("out_time_us=").and_then(|v| v.parse::<f64>().ok()) { let mut g = a2.lock().unwrap(); if us / 1e6 > g.0 { *g = (us / 1e6, Instant::now()); } }
        });
        let mut shown = Instant::now();
        p.finish(Duration::from_secs_f64(media.duration * 20.0 + 600.0), || {
            let g = *at.lock().unwrap();
            if shown.elapsed().as_millis() > 150 { shown = Instant::now(); progress((g.0 / media.duration.max(0.1)).min(0.99) as f32, "Listening"); }
            g.1.elapsed() < Duration::from_secs(600)
        })
    };
    let mut r = run(true, progress);
    if r.is_err() { let _ = std::fs::remove_file(&out); r = run(false, progress); } // a GPU driver without what whisper.cpp wants
    let text = std::fs::read_to_string(&out).unwrap_or_default();
    let _ = std::fs::remove_file(&out);
    r.context("Transcription failed")?;
    progress(1.0, "Done");
    Ok(words(&text))
}

/// Whisper times phrases; words share their phrase's time by length.
fn words(json_lines: &str) -> Vec<CaptionWord> {
    let mut v: Vec<CaptionWord> = vec![];
    for j in json_lines.lines().filter_map(|l| serde_json::from_str::<serde_json::Value>(l.trim().trim_end_matches(',')).ok()) {
        let (a, b) = (j["start"].as_f64().unwrap_or(0.0) / 1000.0, j["end"].as_f64().unwrap_or(0.0) / 1000.0);
        let t = j["text"].as_str().unwrap_or("").trim();
        // "[BLANK_AUDIO]", "(music)" and the like are not speech.
        if t.is_empty() || (t.starts_with(['[', '(', '*']) && t.ends_with([']', ')', '*'])) { continue; }
        let ws: Vec<&str> = t.split_whitespace().collect();
        let weight = |w: &str| w.chars().count() as f64 + 1.5 + if w.ends_with([',', '.', '?', '!', ';', ':']) { 2.0 } else { 0.0 };
        let total: f64 = ws.iter().map(|w| weight(w)).sum();
        let mut at = a;
        for w in ws { let d = (b - a).max(0.05) * weight(w) / total; v.push(CaptionWord { start: at, end: at + d, text: w.into() }); at += d; }
    }
    v
}

#[cfg(test)]
mod tests {
    /// Against a server on this PC: success leaves only the model; a failure leaves no model and says why.
    #[test]
    fn model_download() {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        std::thread::spawn(move || for s in l.incoming() {
            let mut s = s.unwrap();
            let mut b = [0u8; 4096];
            let n = s.read(&mut b).unwrap();
            let body = [b"lmgg".as_slice(), &[7; 50_000]].concat();
            let _ = if String::from_utf8_lossy(&b[..n]).contains("/good") { s.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes()).and_then(|_| s.write_all(&body)) } else { s.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n") };
        });
        let d = std::env::temp_dir().join(format!("kc-model-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        assert!(super::local_model(&d).is_none());
        let to = d.join(super::MODEL);
        let e = super::download(&format!("{base}/bad"), &to, &mut |_, _| {}).unwrap_err().to_string();
        assert!(e.contains("could not be downloaded") && e.contains("404"), "{e}");
        assert!(super::local_model(&d).is_none());
        super::download(&format!("{base}/good"), &to, &mut |_, _| {}).unwrap();
        assert_eq!(super::local_model(&d), Some(to));
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1);
        std::fs::remove_dir_all(&d).unwrap();
    }
    #[test]
    fn words_share_phrase_time() {
        let w = super::words("{\"start\":1000,\"end\":3000,\"text\":\"Hello there, friend.\"}\n{\"start\":3000,\"end\":4000,\"text\":\"[BLANK_AUDIO]\"}\n");
        assert_eq!(w.len(), 3);
        assert_eq!(w[0].start, 1.0);
        assert!((w[2].end - 3.0).abs() < 1e-9 && w[0].end <= w[1].start + 1e-9);
    }
}
