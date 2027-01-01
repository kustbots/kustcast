//! Renders many styles over a made-up app, to look at. `cargo run --example shots -- <out dir> [filter]`
mod common;
use kc_core::*;
use kc_render::*;
use std::{path::PathBuf, sync::Arc};

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let out = PathBuf::from(args.next().unwrap_or_else(|| "shots".into()));
    let only = args.next().unwrap_or_default();
    std::fs::create_dir_all(&out)?;
    let (d, q) = headless()?;
    let t0 = std::time::Instant::now();
    let mut c = Compositor::new(&d, &q)?;
    println!("compositor ready in {:?}", t0.elapsed());
    let (w, h, px) = common::app(1440);
    let screen = VideoFrame { width: w, height: h, t: 0.0, data: Arc::new(px) };
    let cam = VideoFrame { width: 1280, height: 720, t: 0.0, data: Arc::new(common::face(1280, 720)) };

    let mut base = Project::default();
    base.recording = Recording { width: w, height: h, fps: 60.0, duration: 10.0, ..Default::default() };
    base.webcam.enabled = false;
    base.frame.title = "lumen.example.com".into();
    let cursor = CursorState { x: 0.905, y: 0.065, shape: CursorShape::Arrow, scale: 1.0, opacity: 1.0, ..Default::default() };
    let still = FrameState { t_out: 1.0, t_src: 1.0, cursor, ..Default::default() };
    let zoomed = |x: f32, y: f32, s: f32| { let m = 0.5 / s; let k = Camera { x: x.clamp(m, 1.0 - m), y: y.clamp(m, 1.0 - m), scale: s }; FrameState { camera: k, prev_camera: k, zoom_amount: 1.0, ..still.clone() } };
    let mut shot = |name: &str, p: &Project, f: &FrameState, size: (u32, u32)| -> anyhow::Result<()> {
        if !name.contains(&only) { return Ok(()); }
        c.render(&d, &q, p, &out, f, Some(&screen), Some(&cam), size)?;
        let (w, h, px) = c.read_rgba(&d, &q)?;
        image::save_buffer(out.join(format!("{name}.png")), &px, w, h, image::ColorType::Rgba8)?;
        Ok(())
    };
    let hd = (1920, 1080);

    shot("01_default", &base, &still, hd)?;
    let mut p = base.clone();
    p.webcam.enabled = true;
    p.frame.window_frame = WindowFrame::Browser;
    p.frame.background = Background::Gradient { stops: vec![(0.0, [1.0, 0.62, 0.42, 1.0]), (0.55, [0.93, 0.33, 0.56, 1.0]), (1.0, [0.35, 0.25, 0.85, 1.0])], angle: 135.0 };
    let mut f = still.clone();
    f.keys = Some(ActiveKeys { keys: vec!["Ctrl".into(), "Shift".into(), "P".into()], opacity: 1.0, progress: 0.5 });
    shot("02_browser_keys_webcam", &p, &f, hd)?;
    p.frame.window_frame = WindowFrame::MacDark;
    p.frame.background = Background::Mesh { colors: [[0.05, 0.25, 0.35, 1.0], [0.10, 0.75, 0.65, 1.0], [0.95, 0.80, 0.45, 1.0], [0.03, 0.06, 0.16, 1.0]], speed: 1.0 };
    p.captions = vec![Caption { id: 1, start: 0.0, end: 3.0, text: "Click New campaign and your launch is ready in under a minute".into(), words: vec![] }];
    f.keys = None;
    for (i, anim) in [CaptionAnim::Fade, CaptionAnim::Rise, CaptionAnim::Pop, CaptionAnim::Karaoke].into_iter().enumerate() {
        p.caption_style.anim = anim;
        f.caption = Some(ActiveCaption { index: 0, progress_in: if i == 3 { 1.0 } else { 0.35 + 0.65 * (i == 0) as u32 as f32 }, opacity: 1.0, word: Some(4) });
        shot(&format!("03_caption_{i}"), &p, &f, hd)?;
    }
    let mut z = zoomed(0.905, 0.065, 2.0);
    z.caption = f.caption.clone();
    z.clicks = vec![ActiveClick { x: 0.905, y: 0.065, progress: 0.3, button: MouseButton::Left, seed: 7 }];
    shot("04_zoom_ripple", &p, &z, hd)?;
    let mut z2 = zoomed(0.5, 0.45, 1.7);
    z2.prev_camera = Camera { x: 0.47, y: 0.46, scale: 1.64 };
    p.frame.motion_blur = 1.0;
    z2.cursor = CursorState { x: 0.5, y: 0.5, vx: 2.4, vy: 1.0, rotation: 0.15, ..cursor };
    shot("05_motion", &p, &z2, hd)?;
    p = base.clone();
    p.frame.tilt = 14.0;
    shot("06_tilt", &p, &zoomed(0.9, 0.2, 1.6), hd)?;

    // Click effects at three moments, side by side on light and dark content.
    for (i, e) in [ClickEffect::Ripple, ClickEffect::DoubleRing, ClickEffect::Burst, ClickEffect::Spotlight, ClickEffect::Pulse, ClickEffect::Confetti, ClickEffect::Shockwave].into_iter().enumerate() {
        let mut p = base.clone();
        p.cursor.effect = e;
        if i % 2 == 1 { p.cursor.effect_color = [0.43, 0.36, 1.0, 1.0]; }
        let mut f = still.clone();
        f.clicks = [(0.10, 0.60, 0.18), (0.30, 0.62, 0.18), (0.50, 0.62, 0.40), (0.72, 0.62, 0.70)].into_iter().enumerate().map(|(i, (x, y, t))| ActiveClick { x, y, progress: t, button: MouseButton::Left, seed: i as u32 + 3 }).collect();
        if e == ClickEffect::Spotlight { f.clicks.truncate(2); f.clicks.remove(0); }
        f.cursor.x = 0.30; f.cursor.y = 0.62;
        shot(&format!("07_click_{e:?}"), &p, &f, (1600, 900))?;
    }
    for t in [CursorTrail::Fade, CursorTrail::Comet, CursorTrail::Sparkle] {
        let mut p = base.clone();
        p.cursor.trail = t;
        p.cursor.effect_color = [0.43, 0.36, 1.0, 1.0];
        let mut f = zoomed(0.5, 0.55, 1.5);
        let at = |s: f32| (0.62 - s * 0.26, 0.50 + 0.10 * (s * 4.0).sin());
        f.trail = (0..24).map(|i| at(i as f32 / 23.0)).collect();
        (f.cursor.x, f.cursor.y) = at(0.0);
        shot(&format!("08_trail_{t:?}"), &p, &f, (1600, 900))?;
    }
    let mut p = base.clone();
    p.cursor.spotlight = 0.8;
    shot("09_spotlight", &p, &still, (1600, 900))?;

    let note = |id, rect, color, kind| Annotation { id, start: 0.0, end: 9.0, rect, color, kind };
    let r = |x, y, w, h| Rect { x, y, w, h };
    let mut p = base.clone();
    p.annotations = vec![
        note(1, r(0.165, 0.12, 0.195, 0.14), [1.0; 4], AnnotationKind::Highlight),
        note(2, r(0.55, 0.47, 0.16, -0.17), [1.0, 0.30, 0.36, 1.0], AnnotationKind::Arrow { thickness: 1.5 }),
        note(3, r(0.72, 0.29, 0.26, 0.40), [0.43, 0.36, 1.0, 1.0], AnnotationKind::Box { thickness: 0.8, filled: false }),
        note(4, r(0.33, 0.45, 0.24, 0.1), [1.0; 4], AnnotationKind::Text { text: "Traffic doubled after the launch".into(), size: 0.9 }),
        note(5, r(0.38, 0.775, 0.16, 0.19), [1.0; 4], AnnotationKind::Blur { strength: 0.5 }),
        note(6, r(0.20, 0.775, 0.14, 0.19), [1.0; 4], AnnotationKind::Pixelate { strength: 0.3 }),
    ];
    let mut f = still.clone();
    f.annotations = (1..6).map(|i| (i, 1.0)).collect();
    shot("10_annotations", &p, &f, hd)?;
    f.annotations = vec![(0, 1.0), (3, 1.0)];
    shot("11_highlight", &p, &f, hd)?;
    f = FrameState { annotations: (1..6).map(|i| (i, 1.0)).collect(), ..zoomed(0.45, 0.8, 2.0) };
    shot("12_annotations_zoom", &p, &f, hd)?;

    let mut p = base.clone();
    p.frame.window_frame = WindowFrame::WindowsDark;
    p.frame.background = Background::Solid([0.93, 0.94, 0.97, 1.0]);
    p.webcam.enabled = true;
    p.webcam.roundness = 0.35;
    shot("13_portrait", &p, &still, (1080, 1920))?;
    p.frame.window_frame = WindowFrame::MacLight;
    p.frame.background = Background::Transparent;
    shot("14_transparent", &p, &still, (1600, 900))?;
    let img = out.join("backdrop.png");
    let (bw, bh, bp) = common::app(900);
    image::save_buffer(&img, &bp, bw, bh, image::ColorType::Rgba8)?;
    p.frame.background = Background::Image { path: img.canonicalize()?.to_string_lossy().into(), blur: 0.7 };
    shot("15_image_blur", &p, &still, (1600, 900))?;
    shot("16_4k", &base, &zoomed(0.905, 0.065, 2.0), (3840, 2160))?;

    // Every pointer in every theme, on a light and a dark page.
    if "20_cursors".contains(&only) {
        let themes = [CursorTheme::MacDark, CursorTheme::MacLight, CursorTheme::Windows, CursorTheme::Dot, CursorTheme::Ring, CursorTheme::Neon, CursorTheme::Hand];
        let shapes = [CursorShape::Arrow, CursorShape::Hand, CursorShape::IBeam, CursorShape::Cross, CursorShape::ResizeH, CursorShape::ResizeV, CursorShape::ResizeNwse, CursorShape::ResizeNesw, CursorShape::Move, CursorShape::Wait, CursorShape::NotAllowed];
        let (cw, ch) = (150u32, 150u32);
        let (sw, sh) = (cw * shapes.len() as u32, ch * themes.len() as u32);
        let mut sheet = vec![0u8; (sw * sh * 4) as usize];
        for (y, t) in themes.into_iter().enumerate() { for (x, s) in shapes.into_iter().enumerate() {
            let mut p = base.clone();
            p.frame.padding = 0.0; p.frame.radius = 0.0; p.frame.border = 0.0; p.frame.shadow = 0.0;
            p.cursor.theme = t;
            p.recording.width = cw; p.recording.height = ch;
            p.cursor.size = 23.0 / 2.0;
            let shade = if x % 2 == 0 { 246u8 } else { 52 };
            let bg = VideoFrame { width: 2, height: 2, t: (x + y * 99) as f64, data: Arc::new([shade, shade, shade, 255].repeat(4)) };
            let f = FrameState { t_out: 0.2, cursor: CursorState { x: 0.42, y: 0.36, shape: s, ..cursor }, ..Default::default() };
            c.render(&d, &q, &Project { frame: FrameStyle { aspect: Aspect::Square, ..p.frame.clone() }, ..p }, &out, &f, Some(&bg), None, (cw, ch))?;
            let (_, _, px) = c.read_rgba(&d, &q)?;
            for r in 0..ch { let (s, e) = ((((y as u32 * ch + r) * sw + x as u32 * cw) * 4) as usize, (r * cw * 4) as usize); sheet[s..s + cw as usize * 4].copy_from_slice(&px[e..e + cw as usize * 4]); }
        } }
        image::save_buffer(out.join("20_cursors.png"), &sheet, sw, sh, image::ColorType::Rgba8)?;
    }
    Ok(())
}
