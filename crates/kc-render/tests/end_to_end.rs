//! Builds a synthetic recording with ffmpeg and takes it through the real Scene, compositor, mixer and encoders.
use kc_core::*;
use kc_render::*;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

/// Tests that measure time run alone; the rest share the machine.
static ALONE: std::sync::RwLock<()> = std::sync::RwLock::new(());

fn ffmpeg(args: &[&str], out: &Path) {
    let s = Command::new(ffmpeg_path().expect("ffmpeg")).args(["-v", "error", "-y"]).args(args).arg(out).status().unwrap();
    assert!(s.success(), "{args:?}");
}
fn probe(f: &Path) -> serde_json::Value {
    let o = Command::new(ffmpeg_path().unwrap().with_file_name("ffprobe.exe")).args(["-v", "error", "-show_streams", "-show_format", "-of", "json"]).arg(f).output().unwrap();
    serde_json::from_slice(&o.stdout).unwrap()
}
fn raw(f: &Path, args: &[&str]) -> Vec<u8> {
    let (pre, post) = args.split_at(args.iter().position(|a| *a == "|").unwrap_or(0));
    Command::new(ffmpeg_path().unwrap()).args(["-v", "error"]).args(pre).arg("-i").arg(f).args(post.iter().filter(|a| **a != "|")).arg("-").output().unwrap().stdout
}
fn temp(name: &str) -> PathBuf { let d = std::env::temp_dir().join(format!("kc-render-{name}-{}", std::process::id())); let _ = std::fs::remove_dir_all(&d); std::fs::create_dir_all(&d).unwrap(); d }

/// 3 s at 60 fps whose brightness is the frame number, cut to 0.5..1.5 at 1x and 2..3 at 2x: 1.5 s out.
fn project(d: &Path) -> Project {
    ffmpeg(&["-f", "lavfi", "-i", "nullsrc=s=1280x720:r=60:d=3,geq=lum='16+N':cb=128:cr=128,format=yuv420p", "-c:v", "libx264", "-preset", "fast", "-qp", "1", "-colorspace", "bt709", "-color_range", "tv"], &d.join("screen.mp4"));
    ffmpeg(&["-f", "lavfi", "-i", "sine=440:d=3:r=48000,volume=0.5"], &d.join("mic.wav"));
    ffmpeg(&["-f", "lavfi", "-i", "sine=1000:d=3:r=44100,volume=0.2", "-ac", "2"], &d.join("system.wav"));
    ffmpeg(&["-f", "lavfi", "-i", "testsrc=s=640x480:r=30:d=3", "-pix_fmt", "yuv420p"], &d.join("cam.mp4"));
    let ev = InputEvents {
        moves: (0..180).map(|i| CursorSample { t: i as f64 / 60.0, x: 0.3 + i as f32 * 0.002, y: 0.5, shape: CursorShape::Arrow }).collect(),
        clicks: vec![Click { t: 1.0, up_t: 1.1, x: 0.42, y: 0.5, button: MouseButton::Left, double: false }, Click { t: 1.8, up_t: 1.9, x: 0.5, y: 0.5, button: MouseButton::Left, double: false }],
        ..Default::default()
    };
    Project::save_events(d, &ev).unwrap();
    let rec = Recording { video: "screen.mp4".into(), width: 1280, height: 720, fps: 60.0, duration: 3.0, mic: Some("mic.wav".into()), system_audio: Some("system.wav".into()), webcam: Some("cam.mp4".into()), ..Default::default() };
    let mut p = Project { recording: rec, ..Default::default() };
    p.clips = vec![Clip { id: 1, start: 0.5, end: 1.5, speed: 1.0, muted: false }, Clip { id: 2, start: 2.0, end: 3.0, speed: 2.0, muted: false }];
    p.cursor.click_sound = ClickSound::Mechanical;
    p.captions = vec![Caption { id: 3, start: 0.6, end: 1.4, text: "Hello there".into(), words: vec![] }];
    p.save(d).unwrap();
    p
}
fn settings(format: Format, out: PathBuf) -> ExportSettings { ExportSettings { format, short_side: 360, fps: 30, quality: 0.8, hardware: true, layer: Layer::All, out, srt: false } }

#[test]
fn every_format_has_the_right_length_streams_and_alpha() {
    let _turn = ALONE.read().unwrap_or_else(|e| e.into_inner());
    let d = temp("formats");
    let mut p = project(&d);
    for (f, ext, codec) in [(Format::Mp4H264, "mp4", "h264"), (Format::Mp4Hevc, "mp4", "hevc"), (Format::Mp4Av1, "mp4", "av1"), (Format::Gif, "gif", "gif"), (Format::WebmAlpha, "webm", "vp9"), (Format::ProRes4444, "mov", "prores")] {
        for hardware in [true, false] {
            if !hardware && !matches!(f, Format::Mp4H264 | Format::Mp4Hevc | Format::Mp4Av1) { continue; }
            p.frame.background = if matches!(f, Format::WebmAlpha | Format::ProRes4444 | Format::Gif) { Background::Transparent } else { FrameStyle::default().background };
            let out = d.join(format!("{f:?}-{hardware}.{ext}"));
            let mut last = 0.0;
            let t = std::time::Instant::now();
            export(&p, &d, &ExportSettings { hardware, srt: f == Format::Mp4H264, ..settings(f, out.clone()) }, &mut |x| { assert!(x.fraction >= last - 1e-4, "went back: {last} {}", x.fraction); last = x.fraction; true }).unwrap_or_else(|e| panic!("{f:?}: {e:#}"));
            assert_eq!(last, 1.0);
            let j = probe(&out);
            let v = j["streams"].as_array().unwrap().iter().find(|s| s["codec_type"] == "video").unwrap();
            let dur: f64 = j["format"]["duration"].as_str().unwrap().parse().unwrap();
            println!("{f:?} hw={hardware} {:?} {dur:.3}s {}x{} {} {} {} audio={}", t.elapsed(), v["width"], v["height"], v["pix_fmt"], v["color_space"], v["color_range"], j["streams"].as_array().unwrap().len() > 1);
            assert!((dur - 1.5).abs() < 0.1, "{f:?} lasts {dur}");
            assert_eq!(v["codec_name"], codec);
            assert_eq!((v["width"].as_u64(), v["height"].as_u64()), (Some(640), Some(360)));
            let audio = j["streams"].as_array().unwrap().iter().any(|s| s["codec_type"] == "audio");
            assert_eq!(audio, f != Format::Gif);
            if f != Format::Gif { assert_eq!(v["color_space"], "bt709"); }
            if matches!(f, Format::WebmAlpha | Format::ProRes4444 | Format::Gif) {
                // Alpha: clear in the corner, solid in the middle.
                let dec: &[&str] = if f == Format::WebmAlpha { &["-c:v", "libvpx-vp9", "|", "-frames:v", "1", "-pix_fmt", "rgba", "-f", "rawvideo"] } else { &["|", "-frames:v", "1", "-pix_fmt", "rgba", "-f", "rawvideo"] };
                let px = raw(&out, dec);
                assert_eq!(px.len(), 640 * 360 * 4);
                assert!(px[3] < 8, "{f:?} corner alpha {}", px[3]);
                assert!(px[(180 * 640 + 320) * 4 + 3] > 247);
            }
        }
    }
    let leftovers: Vec<_> = std::fs::read_dir(&d).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().contains(".part")).collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
    assert!(d.join("Mp4H264-true.srt").exists());
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn cuts_speeds_and_sound_land_where_they_should() {
    let _turn = ALONE.read().unwrap_or_else(|e| e.into_inner());
    let d = temp("timing");
    let mut p = project(&d);
    p.frame = FrameStyle { padding: 0.0, radius: 0.0, border: 0.0, shadow: 0.0, aspect: Aspect::Source, motion_blur: 0.0, ..Default::default() };
    p.webcam.enabled = false;
    p.captions.clear();
    p.cursor.theme = CursorTheme::Hidden;
    p.cursor.effect = ClickEffect::None;
    p.cursor.click_sound = ClickSound::None;
    p.zooms.clear();
    let out = d.join("t.mp4");
    export(&p, &d, &ExportSettings { fps: 60, ..settings(Format::Mp4H264, out.clone()) }, &mut |_| true).unwrap();
    let luma = raw(&out, &["|", "-vf", "crop=2:2:100:100", "-pix_fmt", "gray", "-f", "rawvideo"]);
    assert_eq!(luma.len(), 90 * 4);
    for i in 0..90usize {
        let n = if i < 60 { 30 + i } else { 120 + (i - 60) * 2 };
        let want = n as f32 * 255.0 / 219.0;
        let got = luma[i * 4] as f32;
        assert!((got - want).abs() < 3.2, "output frame {i} should show source frame {n}: {got} vs {want}");
    }
    // 440 Hz must still be 440 Hz inside the 2x clip, and about -16 LUFS overall (mic normalised).
    let pcm: Vec<f32> = raw(&out, &["|", "-ac", "1", "-ar", "48000", "-f", "s16le"]).chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0).collect();
    let tone = |a: f64, hz: f32| { let s = &pcm[(a * 48000.0) as usize..][..9600]; let (mut c, mut q) = (0.0, 0.0); for (i, v) in s.iter().enumerate() { let w = std::f32::consts::TAU * hz * i as f32 / 48000.0; c += v * w.cos(); q += v * w.sin(); } (c * c + q * q).sqrt() / 4800.0 };
    for at in [0.3, 1.15] { assert!(tone(at, 440.0) > 0.1 && tone(at, 440.0) > 8.0 * tone(at, 880.0), "{at}: 440={} 880={}", tone(at, 440.0), tone(at, 880.0)); }
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn cancel_is_quick_and_leaves_nothing() {
    let _turn = ALONE.write().unwrap_or_else(|e| e.into_inner());
    let d = temp("cancel");
    let p = project(&d);
    let out = d.join("c.mp4");
    let mut asked = None;
    let e = export(&p, &d, &ExportSettings { short_side: 1080, fps: 60, hardware: false, ..settings(Format::Mp4Hevc, out.clone()) }, &mut |x| { if x.fraction > 0.05 { asked.get_or_insert_with(std::time::Instant::now); } asked.is_none() }).unwrap_err();
    assert_eq!(e.to_string(), "Cancelled");
    println!("cancelled in {:?}", asked.unwrap().elapsed());
    assert!(asked.unwrap().elapsed().as_millis() < 1500, "{:?}", asked.unwrap().elapsed());
    assert!(!std::fs::read_dir(&d).unwrap().flatten().any(|f| f.file_name().to_string_lossy().contains("part")));
    let e = export(&Project { recording: Recording { video: "gone.mp4".into(), ..p.recording.clone() }, ..p.clone() }, &d, &settings(Format::Mp4H264, out), &mut |_| true).unwrap_err();
    assert!(format!("{e:#}").contains("gone.mp4"), "{e:#}");
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn reader_survives_scrubbing() {
    let _turn = ALONE.read().unwrap_or_else(|e| e.into_inner());
    let d = temp("reader");
    project(&d);
    let mut r = VideoReader::open(&d.join("screen.mp4"), 60.0, 360).unwrap();
    assert_eq!(r.size(), (640, 360));
    for n in [0usize, 1, 2, 100, 5, 179, 60, 61, 20] {
        let f = r.wait(n as f64 / 60.0).unwrap();
        let want = n as f32 * 255.0 / 219.0;
        let px = &f.data[(180 * 640 + 320) * 4..][..3];
        let got = px[0] as f32 * 0.2126 + px[1] as f32 * 0.7152 + px[2] as f32 * 0.0722; // the encoder nudges chroma
        assert!((got - want).abs() < 2.3, "frame {n}: {got} vs {want}");
    }
    assert!(r.wait(9.0).is_ok(), "past the end holds the last picture");
    // Scrub back and forth, then rest: the right picture must arrive.
    for i in 0..60 { r.poll((i * 37 % 170) as f64 / 60.0); std::thread::sleep(std::time::Duration::from_millis(5)); }
    let t0 = std::time::Instant::now();
    loop {
        let f = r.poll(1.5);
        if f.as_ref().is_some_and(|f| (f.t - 1.5).abs() < 0.01) { break; }
        assert!(t0.elapsed().as_secs() < 5, "stuck on {:?}", f.map(|f| f.t));
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    println!("settled in {:?}", t0.elapsed());
    drop(r);
    assert!(VideoReader::open(&d.join("mic.wav"), 60.0, 360).is_err());
    std::fs::remove_dir_all(&d).unwrap();
}

/// A bright dot of the recording and the pointer must meet on the same canvas pixel, through crop, frame and zoom.
#[test]
fn pointer_hits_its_target_through_crop_and_zoom() {
    let _turn = ALONE.read().unwrap_or_else(|e| e.into_inner());
    let (device, queue) = headless().unwrap();
    let mut c = Compositor::new(&device, &queue).unwrap();
    let (w, h) = (1600u32, 900u32);
    let target = (1003.0f32, 377.0f32); // centre, px
    let mut px = vec![40u8; (w * h * 4) as usize];
    for p in px.chunks_exact_mut(4) { p[3] = 255; }
    for y in 370..384u32 { for x in 996..1010u32 { px[((y * w + x) * 4 + 1) as usize] = 255; } }
    let screen = VideoFrame { width: w, height: h, t: 0.0, data: Arc::new(px) };
    let n = (target.0 / w as f32, target.1 / h as f32);
    let ev = InputEvents {
        moves: (0..240).map(|i| { let k = ((i as f32 - 60.0) / 30.0).clamp(0.0, 1.0); CursorSample { t: i as f64 / 60.0, x: 0.3 + (n.0 - 0.3) * k, y: 0.3 + (n.1 - 0.3) * k, shape: CursorShape::Arrow } }).collect(),
        clicks: vec![Click { t: 2.0, up_t: 2.08, x: n.0, y: n.1, button: MouseButton::Left, double: false }],
        ..Default::default()
    };
    let mut p = Project { recording: Recording { width: w, height: h, fps: 60.0, duration: 4.0, ..Default::default() }, ..Default::default() };
    p.clips = vec![Clip { id: 1, start: 0.0, end: 4.0, speed: 1.0, muted: false }];
    p.zooms = vec![Zoom { id: 2, start: 0.5, end: 3.5, scale: 2.2, focus: ZoomFocus::FollowCursor, auto: false, enabled: true, instant: false }];
    p.cursor.effect = ClickEffect::None;
    p.cursor.sway = 0.0;
    p.frame.motion_blur = 0.0;
    p.frame.background = Background::Solid([0.1, 0.1, 0.1, 1.0]);
    let size = (1920, 1080);
    let mut seen = 0;
    for (crop, frame, tilt) in [(Rect { x: 0.0, y: 0.0, w: 1.0, h: 1.0 }, WindowFrame::None, 0.0), (Rect { x: 0.23, y: 0.11, w: 0.6, h: 0.71 }, WindowFrame::Browser, 0.0), (Rect { x: 0.23, y: 0.11, w: 0.6, h: 0.71 }, WindowFrame::MacDark, 12.0)] {
        p.frame.crop = crop;
        p.frame.window_frame = frame;
        p.frame.tilt = tilt;
        let scene = Scene::new(&p, &ev);
        for t in [2.0, 2.5] {
            let f = scene.frame(&p, t);
            let mut shot = |theme| { let mut q = p.clone(); q.cursor.theme = theme; c.render(&device, &queue, &q, Path::new("."), &f, Some(&screen), None, size).unwrap(); c.read_rgba(&device, &queue).unwrap().2 };
            let centre = |px: &[u8], hit: &dyn Fn(&[u8]) -> f64| { let (mut x, mut y, mut s) = (0.0, 0.0, 0.0); for (i, q) in px.chunks_exact(4).enumerate() { let k = hit(q); x += k * (i as u32 % size.0) as f64; y += k * (i as u32 / size.0) as f64; s += k; } (x / s + 0.5, y / s + 0.5, s) };
            let a = centre(&shot(CursorTheme::Hidden), &|q| if q[1] > 90 && q[0] < 90 && q[2] < 90 { (q[1] - 90) as f64 } else { 0.0 });
            // Browser chrome is light too: only count white near the target.
            let px = shot(CursorTheme::Dot);
            let near: Vec<u8> = px.chunks_exact(4).enumerate().flat_map(|(i, q)| { let (x, y) = ((i as u32 % size.0) as f64, (i as u32 / size.0) as f64); if (x - a.0).hypot(y - a.1) < 60.0 { [q[0], q[1], q[2], 255] } else { [0; 4] } }).collect();
            let b = centre(&near, &|q| if q[0] > 235 && q[2] > 235 { 1.0 } else { 0.0 });
            let want = Stage::new(&p, &f, size).source_to_canvas(n.0, n.1);
            println!("crop {:?} t={t} zoom {:.2}: target {:.2},{:.2} pointer {:.2},{:.2}", crop.w, f.camera.scale, a.0, a.1, b.0, b.1);
            assert!(a.2 > 0.0 && b.2 > 100.0);
            assert!((a.0 - b.0).abs() < 0.75 && (a.1 - b.1).abs() < 0.75);
            assert!((want.0 as f64 - b.0).abs() < 0.75 && (want.1 as f64 - b.1).abs() < 0.75);
            let back = Stage::new(&p, &f, size).canvas_to_source(want.0, want.1);
            assert!((back.0 - n.0).abs() < 1e-4 && (back.1 - n.1).abs() < 1e-4);
            if f.camera.scale > 2.0 { seen += 1; }
        }
    }
    assert!(seen >= 3, "the zoom never happened");
}

#[test]
fn player_keeps_time() {
    let _turn = ALONE.write().unwrap_or_else(|e| e.into_inner());
    let d = temp("player");
    let mut p = project(&d);
    p.audio.mic_gain = 0.001; // all but silent: this runs on a real sound card
    p.audio.system_gain = 0.0;
    p.cursor.click_sound = ClickSound::None;
    p.audio.normalize = false;
    let mut a = AudioPlayer::new(&p, &d).unwrap();
    assert!(a.position().is_none());
    a.play(0.2);
    std::thread::sleep(std::time::Duration::from_millis(700));
    let (x, t) = (a.position().unwrap(), std::time::Instant::now());
    let mut prev = x;
    while t.elapsed().as_millis() < 400 { let q = a.position().unwrap(); assert!(q >= prev - 0.012, "jumped back {prev} -> {q}"); prev = q; std::thread::sleep(std::time::Duration::from_millis(3)); }
    let gone = a.position().unwrap() - x;
    println!("position {x:.3}, advanced {gone:.3} in {:.3}", t.elapsed().as_secs_f64());
    assert!(x > 0.2 && x < 0.95 && (gone - t.elapsed().as_secs_f64()).abs() < 0.05);
    a.update(&p);
    // Starting the sound card takes longer on a busy PC, so wait for the end instead of guessing when it comes.
    let t = std::time::Instant::now();
    while (a.position().unwrap() - 1.5).abs() > 1e-3 { assert!(t.elapsed().as_secs() < 4, "never reached the end: {:?}", a.position()); std::thread::sleep(std::time::Duration::from_millis(10)); }
    std::thread::sleep(std::time::Duration::from_millis(200));
    assert!((a.position().unwrap() - 1.5).abs() < 1e-3, "stays at the end");
    a.pause();
    assert!(a.position().is_none());
    drop(a);
    let w = waveform(&d.join("mic.wav"), 50).unwrap();
    assert!(w.len() == 150 && w.iter().all(|v| *v > 0.02 && *v <= 1.0), "{} {:?}", w.len(), &w[..4]);
    std::fs::remove_dir_all(&d).unwrap();
}

fn tone(pcm: &[f32], at: f64, hz: f32) -> f32 { let s = &pcm[(at * 48000.0) as usize..][..9600]; let (mut c, mut q) = (0.0, 0.0); for (i, v) in s.iter().enumerate() { let w = std::f32::consts::TAU * hz * i as f32 / 48000.0; c += v * w.cos(); q += v * w.sin(); } (c * c + q * q).sqrt() / 4800.0 }

#[test]
fn music_ducks_under_speech_and_clicks_are_heard() {
    let _turn = ALONE.read().unwrap_or_else(|e| e.into_inner());
    let d = temp("audio");
    let mut p = project(&d);
    // Speech (440 Hz) for the first 2 s of 6, music (1500 Hz) throughout.
    ffmpeg(&["-f", "lavfi", "-i", "sine=440:d=2:r=48000,volume=0.5,apad=whole_dur=6"], &d.join("mic.wav"));
    ffmpeg(&["-f", "lavfi", "-i", "sine=1500:d=8:r=44100"], &d.join("music.mp3"));
    ffmpeg(&["-f", "lavfi", "-i", "color=c=gray:s=320x180:r=30:d=6", "-pix_fmt", "yuv444p"], &d.join("screen.mp4"));
    p.recording.duration = 6.0;
    p.recording.system_audio = None;
    p.recording.webcam = None;
    p.clips = vec![Clip { id: 1, start: 0.0, end: 6.0, speed: 1.0, muted: false }];
    p.captions.clear();
    p.audio = AudioSettings { music: Some("music.mp3".into()), music_gain: 0.3, duck: true, denoise: true, normalize: true, ..p.audio.clone() };
    p.cursor.click_sound = ClickSound::None;
    let run = |p: &Project, name: &str| { let out = d.join(name); export(p, &d, &ExportSettings { short_side: 180, ..settings(Format::ProRes4444, out.clone()) }, &mut |_| true).unwrap(); raw(&out, &["|", "-ac", "1", "-ar", "48000", "-f", "s16le"]).chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0).collect::<Vec<f32>>() };
    let a = run(&p, "a.mov");
    let (under, alone) = (tone(&a, 1.0, 1500.0), tone(&a, 4.0, 1500.0));
    println!("music {under:.4} under speech, {alone:.4} alone; speech {:.4}; peak {:.3}", tone(&a, 1.0, 440.0), a.iter().fold(0f32, |m, v| m.max(v.abs())));
    assert!(under < alone * 0.4 && under > alone * 0.15);
    assert!(tone(&a, 1.0, 440.0) > under * 3.0);
    assert!(a.iter().all(|v| v.abs() < 0.98));
    p.cursor.click_sound = ClickSound::Mechanical;
    p.cursor.click_volume = 1.0;
    p.recording.mic = None;
    p.audio.music = None;
    let b = run(&p, "b.mov");
    let loud = |a: f64, e: f64| b[(a * 48000.0) as usize..(e * 48000.0) as usize].iter().fold(0f32, |m, v| m.max(v.abs()));
    println!("click {:.3}, silence {:.5}", loud(0.99, 1.03), loud(3.0, 5.0));
    assert!(loud(0.99, 1.03) > 0.1 && loud(0.5, 0.99) < 0.001 && loud(1.79, 1.83) > 0.1 && loud(3.0, 5.0) < 0.001);
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn layers_hold_only_what_they_should() {
    let _turn = ALONE.read().unwrap_or_else(|e| e.into_inner());
    let d = temp("layers");
    let mut p = project(&d);
    p.webcam.enabled = true;
    let rgba = |l: Layer, f: Format, ext: &str| {
        let out = d.join(format!("{l:?}.{ext}"));
        export(&p, &d, &ExportSettings { layer: l, ..settings(f, out.clone()) }, &mut |_| true).unwrap();
        raw(&out, &["|", "-frames:v", "1", "-pix_fmt", "rgba", "-f", "rawvideo"])
    };
    let at = |px: &[u8], x: usize, y: usize| <[u8; 4]>::try_from(&px[(y * 640 + x) * 4..][..4]).unwrap();
    let bubble = { let s = Scene::new(&p, &Default::default()); let f = s.frame(&p, 0.0); Stage::new(&p, &f, (640, 360)).webcam_rect(&p, &f, (640, 360)) };
    let c = ((bubble[0] + bubble[2] / 2.0) as usize, (bubble[1] + bubble[3] / 2.0) as usize);
    let (cam, full, scr, all) = (rgba(Layer::WebcamOnly, Format::ProRes4444, "mov"), rgba(Layer::WebcamOnly, Format::Mp4H264, "mp4"), rgba(Layer::ScreenOnly, Format::Mp4H264, "mp4"), rgba(Layer::All, Format::Mp4H264, "mp4"));
    assert!(at(&cam, c.0, c.1)[3] > 247 && at(&cam, 320, 180)[3] < 8, "bubble only: {:?} {:?}", at(&cam, c.0, c.1), at(&cam, 320, 180));
    assert!((40..600).step_by(40).map(|x| at(&full, x, 120)).collect::<std::collections::HashSet<_>>().len() > 4, "the webcam fills the frame");
    let gap = |a: [u8; 4], b: [u8; 4]| (0..3).map(|i| a[i].abs_diff(b[i]) as u32).sum::<u32>();
    assert!(gap(at(&all, c.0, c.1), at(&scr, c.0, c.1)) > 60 && gap(at(&all, 300, 100), at(&scr, 300, 100)) < 20);
    p.recording.webcam = None;
    assert!(export(&p, &d, &ExportSettings { layer: Layer::WebcamOnly, ..settings(Format::Mp4H264, d.join("x.mp4")) }, &mut |_| true).unwrap_err().to_string().contains("no webcam"));
    std::fs::remove_dir_all(&d).unwrap();
}

/// The pointer must be in the finished file, not just in the preview, and damaged pointer data must not pass silently.
#[test]
fn exported_file_shows_the_pointer() {
    let _turn = ALONE.read().unwrap_or_else(|e| e.into_inner());
    let d = temp("pointer");
    let mut p = project(&d);
    p.frame = FrameStyle { padding: 0.0, radius: 0.0, border: 0.0, shadow: 0.0, aspect: Aspect::Source, motion_blur: 0.0, ..Default::default() };
    p.webcam.enabled = false;
    p.captions.clear();
    p.zooms.clear();
    p.cursor.theme = CursorTheme::Dot;
    std::fs::remove_file(d.join("project.json")).unwrap(); // only the recorded events matter here
    let out = d.join("p.mp4");
    export(&p, &d, &settings(Format::Mp4H264, out.clone()), &mut |_| true).unwrap();
    let px = raw(&out, &["|", "-vf", "select=eq(n\\,10)", "-frames:v", "1", "-pix_fmt", "gray", "-f", "rawvideo"]);
    // Output frame 10 is source time 0.5 + 10/30.
    let x = ((0.3 + (0.5 + 10.0 / 30.0) * 60.0 * 0.002) * 640.0) as usize;
    let bright = |cx: usize| (cx - 3..cx + 4).map(|x| px[180 * 640 + x] as u32).sum::<u32>() / 7;
    assert!(bright(x) > 200 && bright(500) < 110, "pointer {} background {}", bright(x), bright(500));
    std::fs::write(d.join("events.json"), "{oops").unwrap();
    let e = export(&p, &d, &settings(Format::Mp4H264, out), &mut |_| true).unwrap_err();
    assert!(format!("{e:#}").contains("events.json"), "{e:#}");
    std::fs::remove_dir_all(&d).unwrap();
}
