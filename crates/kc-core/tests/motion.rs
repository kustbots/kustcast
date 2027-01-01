mod common;
use common::*;
use kc_core::*;

fn clip(id: u64, start: f64, end: f64, speed: f64) -> Clip { Clip { id, start, end, speed, muted: false } }
fn zoom(start: f64, end: f64, scale: f32, focus: ZoomFocus) -> Zoom { Zoom { id: 99, start, end, scale, focus, auto: false, enabled: true, instant: false } }

/// The output times where the source jumps.
fn cuts(p: &Project) -> Vec<f64> {
    let (mut t, mut v) = (0.0, vec![]);
    for w in p.clips.windows(2) { t += (w[0].end - w[0].start) / w[0].speed; if (w[0].end - w[1].start).abs() > 1e-6 { v.push(t); } }
    v
}

fn assert_in_bounds(p: &Project, c: &Camera, t: f64) {
    let k = p.frame.crop;
    let (hw, hh) = (k.w * 0.5 / c.scale, k.h * 0.5 / c.scale);
    assert!(c.scale >= 1.0 - 1e-5, "scale {} at {t}", c.scale);
    assert!(c.x - hw >= k.x - 1e-4 && c.x + hw <= k.x + k.w + 1e-4, "x {c:?} at {t}");
    assert!(c.y - hh >= k.y - 1e-4 && c.y + hh <= k.y + k.h + 1e-4, "y {c:?} at {t}");
}

fn sweep(p: &Project, s: &Scene, label: &str) {
    const H: f64 = 1.0 / 240.0;
    let cuts = cuts(p);
    let n = (p.output_duration() / H) as usize;
    let mut hist: Vec<[f64; 3]> = vec![];
    for i in 0..n {
        let t = i as f64 * H;
        let f = s.frame(p, t);
        assert_in_bounds(p, &f.camera, t);
        if cuts.iter().any(|c| *c <= t && t - H < *c) { hist.clear(); }
        hist.push([f.camera.x as f64, f.camera.y as f64, (f.camera.scale as f64).ln()]);
        if hist.len() > 3 { hist.remove(0); }
        let w = 6.6 / p.zoom.transition;
        for k in 0..3 {
            if hist.len() >= 2 { let d = (hist[hist.len() - 1][k] - hist[hist.len() - 2][k]).abs(); assert!(d < 0.022, "{label}: jump {d} in {k} at {t}"); }
            if hist.len() == 3 {
                let dv = (hist[2][k] - 2.0 * hist[1][k] + hist[0][k]).abs() / H;
                // Largest honest change: full-range spring force (w^2) for one step, plus f32 noise.
                assert!(dv < 1.5 * w * w * H + 0.01, "{label}: velocity jump {dv} in {k} at {t}");
            }
        }
    }
}

#[test]
fn camera_stays_in_bounds_and_smooth() {
    for seed in 0..12 {
        let ev = session(seed, 60.0);
        let mut p = Project::from_recording("t", rec(60.0), &ev);
        assert!(p.zooms.len() > 3);
        p.zoom.follow = seed as f32 / 11.0;
        p.zoom.dead_zone = (seed % 4) as f32 * 0.25;
        if seed % 3 == 1 { p.frame.crop = Rect { x: 0.1, y: 0.05, w: 0.6, h: 0.8 }; }
        sweep(&p, &Scene::new(&p, &ev), "plain");
        p.clips = vec![clip(1, 0.0, 10.0, 1.0), clip(2, 10.0, 20.0, 6.0), clip(3, 23.0, 30.0, 1.0), clip(4, 50.0, 58.0, 2.0), clip(5, 31.0, 40.0, 0.5)];
        sweep(&p, &Scene::new(&p, &ev), "edited");
    }
}

#[test]
fn cursor_is_on_the_click_when_it_lands() {
    for seed in 0..10 {
        let ev = session(seed, 90.0);
        for smoothing in [0.0, 0.3, 0.5, 1.0] {
            let mut p = Project::from_recording("t", rec(90.0), &ev);
            p.cursor.smoothing = smoothing;
            p.clips = vec![clip(1, 0.0, 30.0, 1.0), clip(2, 30.0, 45.0, 3.0), clip(3, 50.0, 90.0, 0.7)];
            let s = Scene::new(&p, &ev);
            for c in &ev.clicks {
                let Some(t) = p.to_output(c.t) else { continue };
                let f = s.frame(&p, t);
                assert!((f.cursor.x - c.x).abs() < 1e-3 && (f.cursor.y - c.y).abs() < 1e-3, "{:?} vs {c:?}", f.cursor);
                assert!(f.cursor.opacity > 0.999);
                assert!(f.cursor.scale < 0.95, "pressed: {}", f.cursor.scale);
            }
        }
    }
}

#[test]
fn smoothing_removes_jitter_without_lag() {
    // Constant speed with 3 px of noise: the smoothed path must sit on the true line, not behind it.
    let mut r = Rng(5);
    let mut ev = InputEvents::default();
    for i in 0..500 { let t = i as f64 / 125.0; ev.moves.push(mv(t, (0.1 + 0.2 * t + r.range(-0.0016, 0.0016)) as f32, 0.5)); }
    let p = Project::from_recording("t", rec(4.0), &ev);
    let s = Scene::new(&p, &ev);
    let (mut bias, mut n, mut worst) = (0.0, 0.0, 0.0f64);
    for i in 60..220 { let t = i as f64 / 60.0; let e = s.frame(&p, t).cursor.x as f64 - (0.1 + 0.2 * t); bias += e; n += 1.0; worst = worst.max(e.abs()); }
    assert!((bias / n).abs() < 2e-4, "lag {}", bias / n);
    assert!(worst < 8e-4, "jitter {worst}");
}

#[test]
fn resting_cursor_does_not_move() {
    let mut r = Rng(1);
    let mut ev = InputEvents::default();
    for i in 0..1250 { let t = i as f64 / 125.0; ev.moves.push(mv(t, 0.3 + r.range(-0.0003, 0.0003) as f32, 0.6)); }
    // No samples at all from 10 s to 15 s, then a jump.
    ev.moves.push(mv(15.0, 0.8, 0.2));
    let p = Project::from_recording("t", rec(20.0), &ev);
    let s = Scene::new(&p, &ev);
    let a = s.frame(&p, 1.0).cursor;
    for i in 60..850 { let c = s.frame(&p, i as f64 / 60.0).cursor; assert!((c.x - a.x).abs() < 1e-6 && (c.y - a.y).abs() < 1e-6, "{i}"); }
    assert!((s.frame(&p, 16.0).cursor.x - 0.8).abs() < 1e-4);
}

#[test]
fn zoom_arrives_with_the_click_and_shows_it() {
    let mut ev = InputEvents::default();
    for i in 0..1000 { let t = i as f64 / 100.0; let u = ((t - 4.2) / 0.7).clamp(0.0, 1.0) as f32; ev.moves.push(mv(t, 0.5 + 0.3 * u, 0.5 - 0.3 * u)); }
    ev.clicks.push(click(5.0, 0.8, 0.2));
    let p = Project::from_recording("t", rec(10.0), &ev);
    assert_eq!(p.zooms.len(), 1);
    let s = Scene::new(&p, &ev);
    assert!((s.frame(&p, 4.5).camera.scale - 1.0).abs() < 1e-3);
    let c = s.frame(&p, 5.0);
    assert!(c.camera.scale > 1.7, "{}", c.camera.scale);
    let c = s.frame(&p, 5.8);
    assert!((c.camera.scale - 2.0).abs() < 0.02 && c.zoom_amount > 0.97);
    assert!((c.camera.x - 0.75).abs() < 0.01 && (c.camera.y - 0.25).abs() < 0.01, "{:?}", c.camera);
    assert!(s.frame(&p, 9.5).camera.scale < 1.001);
}

#[test]
fn clicks_are_in_view() {
    for seed in 0..10 {
        let ev = session(seed, 60.0);
        let p = Project::from_recording("t", rec(60.0), &ev);
        let s = Scene::new(&p, &ev);
        for c in &ev.clicks {
            let cam = s.frame(&p, c.t).camera;
            let h = 0.5 / cam.scale;
            assert!((c.x - cam.x).abs() <= h + 0.02 && (c.y - cam.y).abs() <= h + 0.02, "seed {seed} {c:?} {cam:?}");
        }
    }
}

#[test]
fn zoom_never_overshoots() {
    let ev = InputEvents::default();
    let mut p = Project::from_recording("t", rec(20.0), &ev);
    p.zooms = vec![zoom(2.0, 6.0, 2.5, ZoomFocus::Fixed { x: 0.9, y: 0.9 }), zoom(6.0, 9.0, 1.5, ZoomFocus::Fixed { x: 0.1, y: 0.5 })];
    let s = Scene::new(&p, &ev);
    let (mut last, mut peak) = (1.0, 1.0f32);
    for i in 0..1200 {
        let c = s.frame(&p, i as f64 / 60.0).camera;
        peak = peak.max(c.scale);
        if i < 360 { assert!(c.scale >= last - 1e-5); } else if i > 361 { assert!(c.scale <= last + 1e-5); }
        last = c.scale;
    }
    assert!(peak <= 2.5001 && peak > 2.49);
    assert!((s.frame(&p, 5.9).camera.x - 0.8).abs() < 1e-3); // clamped so the view stays inside
}

#[test]
fn speed_does_not_whip_the_camera() {
    let ev = InputEvents::default();
    let mut p = Project::from_recording("t", rec(60.0), &ev);
    p.zooms = vec![zoom(20.0, 50.0, 2.0, ZoomFocus::Fixed { x: 0.5, y: 0.5 })];
    let rate = |p: &Project| { let s = Scene::new(p, &ev); let mut m = 0.0f32; let n = (p.output_duration() * 60.0) as usize; for i in 1..n { let f = s.frame(p, i as f64 / 60.0); m = m.max((f.camera.scale - f.prev_camera.scale).abs()); } m };
    let normal = rate(&p);
    p.clips[0].speed = 8.0;
    assert!(rate(&p) <= normal * 1.05);
}

#[test]
fn instant_zoom_cuts_both_ways() {
    let ev = InputEvents::default();
    let mut p = Project::from_recording("t", rec(10.0), &ev);
    p.zooms = vec![Zoom { instant: true, ..zoom(2.0, 4.0, 2.0, ZoomFocus::Fixed { x: 0.3, y: 0.3 }) }];
    let s = Scene::new(&p, &ev);
    assert_eq!(s.frame(&p, 1.999).camera.scale, 1.0);
    let f = s.frame(&p, 2.0001);
    assert!((f.camera.scale - 2.0).abs() < 1e-5 && (f.camera.x - 0.3).abs() < 1e-5);
    assert_eq!(f.camera, f.prev_camera);
    assert_eq!(s.frame(&p, 4.0001).camera.scale, 1.0);
}

#[test]
fn cut_resets_motion() {
    let ev = InputEvents::default();
    let mut p = Project::from_recording("t", rec(40.0), &ev);
    p.zooms = vec![zoom(2.0, 30.0, 2.0, ZoomFocus::Fixed { x: 0.3, y: 0.3 })];
    // The cut lands while the camera is still zooming in, and goes on to the same zoom.
    p.clips = vec![clip(1, 0.0, 2.3, 1.0), clip(2, 20.0, 40.0, 1.0)];
    let s = Scene::new(&p, &ev);
    let f = s.frame(&p, 2.3);
    assert_eq!(f.clip, 1);
    assert_eq!(f.camera, f.prev_camera);
    assert!((f.camera.scale - s.frame(&p, 2.2999).camera.scale).abs() < 0.01, "framing carries over");
    // A far cut into the middle of another zoom starts already framed.
    p.clips = vec![clip(1, 0.0, 1.0, 1.0), clip(2, 20.0, 40.0, 1.0)];
    assert!((Scene::new(&p, &ev).frame(&p, 1.0).camera.scale - 2.0).abs() < 1e-4);
}

#[test]
fn random_access_equals_sequential() {
    let ev = session(3, 60.0);
    let mut p = Project::from_recording("t", rec(60.0), &ev);
    p.cursor.trail = CursorTrail::Comet;
    p.clips = vec![clip(1, 0.0, 20.0, 1.0), clip(2, 25.0, 50.0, 2.5)];
    let s = Scene::new(&p, &ev);
    let n = (p.output_duration() * 60.0) as usize;
    let seq: Vec<String> = (0..n).map(|i| format!("{:?}", s.frame(&p, i as f64 / 60.0))).collect();
    let fresh = Scene::new(&p, &ev);
    let mut r = Rng(9);
    for _ in 0..500 { let i = (r.f() * n as f64) as usize; assert_eq!(format!("{:?}", fresh.frame(&p, i as f64 / 60.0)), seq[i]); }
}

#[test]
fn scene_time_matches_project() {
    let mut p = Project { clips: vec![clip(1, 0.0, 20.0, 1.0), clip(2, 25.0, 50.0, 2.5), clip(3, 21.0, 24.0, 0.5)], ..Default::default() };
    p.recording = rec(60.0);
    let s = Scene::new(&p, &InputEvents::default());
    let mut r = Rng(2);
    for _ in 0..2000 {
        let t = r.range(-1.0, 40.0);
        let (f, (i, src)) = (s.frame(&p, t), p.to_source(t));
        assert!(f.clip == i && (f.t_src - src).abs() < 1e-9, "{t}");
        if t > 0.0 && t < p.output_duration() { assert!((p.to_output(src).unwrap() - t).abs() < 1e-9); }
    }
}

#[test]
fn idle_cursor_hides_and_returns() {
    let mut ev = InputEvents::default();
    for i in 0..100 { ev.moves.push(mv(i as f64 / 100.0, 0.2 + i as f32 * 0.004, 0.5)); }
    ev.clicks.push(click(10.0, 0.596, 0.5));
    let p = Project::from_recording("t", rec(20.0), &ev);
    let s = Scene::new(&p, &ev);
    let o = |t: f64| s.frame(&p, t).cursor.opacity;
    assert_eq!(o(0.5), 1.0);
    assert_eq!(o(3.0), 1.0);
    assert_eq!(o(6.0), 0.0);
    assert!(o(9.8) > 0.999 && o(10.0) > 0.999 && o(10.5) > 0.999);
    assert_eq!(o(15.0), 0.0);
    for i in 1..4800 { assert!((o(i as f64 / 240.0) - o((i - 1) as f64 / 240.0)).abs() < 0.05); }
}

#[test]
fn loop_returns_home() {
    let ev = session(4, 20.0);
    let mut p = Project::from_recording("t", rec(20.0), &ev);
    p.cursor.loop_back = true;
    let s = Scene::new(&p, &ev);
    let (a, b) = (s.frame(&p, 0.0).cursor, s.frame(&p, 20.0 - 1e-6).cursor);
    assert!((a.x - b.x).abs() < 1e-3 && (a.y - b.y).abs() < 1e-3 && (a.opacity - b.opacity).abs() < 1e-3);
}

#[test]
fn overlays() {
    let mut ev = InputEvents { clicks: vec![click(1.0, 0.2, 0.2)], keys: vec![typed(1.0), combo(2.0, &["Ctrl", "Shift", "P"]), combo(4.0, &["Enter"]), combo(5.0, &["Ctrl"])], ..Default::default() };
    ev.moves.push(mv(0.0, 0.2, 0.2));
    let mut p = Project::from_recording("t", rec(10.0), &ev);
    let w = |a: f64, b: f64, t: &str| CaptionWord { start: a, end: b, text: t.into() };
    p.captions = vec![Caption { id: 1, start: 6.0, end: 8.0, text: "one two".into(), words: vec![w(6.1, 6.5, "one"), w(7.0, 7.5, "two")] }];
    p.annotations = vec![Annotation { id: 1, start: 3.0, end: 5.0, rect: Rect::default(), color: [1.0; 4], kind: AnnotationKind::Highlight }];
    let s = Scene::new(&p, &ev);
    let f = s.frame(&p, 1.275);
    assert!(f.clicks.len() == 1 && (f.clicks[0].progress - 0.5).abs() < 0.01 && f.keys.is_none());
    assert!(s.frame(&p, 1.6).clicks.is_empty());
    assert_eq!(s.frame(&p, 2.5).keys.unwrap().keys.len(), 3);
    assert!(s.frame(&p, 4.5).keys.is_none() && s.frame(&p, 5.2).keys.is_none());
    assert_eq!(s.frame(&p, 6.05).caption.unwrap().word, None);
    assert_eq!(s.frame(&p, 6.8).caption.unwrap().word, Some(0));
    let c = s.frame(&p, 7.1).caption.unwrap();
    assert!(c.word == Some(1) && c.opacity == 1.0 && c.index == 0);
    assert!(s.frame(&p, 8.0).caption.is_none());
    assert!(s.frame(&p, 3.02).annotations[0].1 < 0.2 && s.frame(&p, 4.0).annotations == vec![(0, 1.0)]);
}

#[test]
fn odd_input_is_harmless() {
    let nan = f64::NAN;
    let mut ev = InputEvents { moves: vec![mv(nan, 0.5, 0.5), mv(3.0, f32::NAN, 0.1), mv(2.0, 0.4, 0.4), mv(1.0, 0.1, 0.1)], clicks: vec![click(nan, 0.5, 0.5), Click { up_t: nan, ..click(1.5, 0.9, 0.9) }], ..Default::default() };
    ev.keys.push(combo(nan, &["Ctrl", "A"]));
    let mut p = Project::from_recording("t", rec(5.0), &ev);
    for clips in [vec![], vec![clip(1, 2.0, 2.0, 1.0)], vec![clip(1, 0.0, 5.0, 0.0)], vec![clip(1, 0.0, 5.0, 1.0)]] {
        p.clips = clips;
        let s = Scene::new(&p, &ev);
        for t in [-1.0, 0.0, 1.0, 1.5, 4.9, 5.0, 100.0, nan] { let f = s.frame(&p, t); assert!(f.camera.x.is_finite() && f.cursor.x.is_finite() && f.cursor.opacity.is_finite()); }
    }
    Scene::new(&Project::default(), &InputEvents::default()).frame(&Project::default(), 0.0);
}

#[test]
fn ten_minutes_builds_fast() {
    let ev = session(7, 600.0);
    let p = Project::from_recording("t", rec(600.0), &ev);
    let best = (0..5).map(|_| { let t = std::time::Instant::now(); std::hint::black_box(Scene::new(&p, &ev)); t.elapsed().as_secs_f64() * 1000.0 }).fold(f64::MAX, f64::min);
    let s = Scene::new(&p, &ev);
    let t = std::time::Instant::now();
    for i in 0..36000 { std::hint::black_box(s.frame(&p, i as f64 / 60.0)); }
    println!("build {best:.2} ms, {} moves, {} zooms, frame {:.2} us", ev.moves.len(), p.zooms.len(), t.elapsed().as_secs_f64() * 1e6 / 36000.0);
    if !cfg!(debug_assertions) { assert!(best < 50.0, "{best} ms"); }
}

#[test]
fn cursor_path_is_continuous() {
    for seed in 0..10 {
        let ev = session(seed, 60.0);
        let mut p = Project::from_recording("t", rec(60.0), &ev);
        p.cursor.loop_back = true;
        p.clips = vec![clip(1, 0.0, 25.0, 1.0), clip(2, 25.0, 60.0, 1.5)];
        let s = Scene::new(&p, &ev);
        const H: f64 = 1.0 / 480.0;
        let all: Vec<CursorState> = (0..(p.output_duration() / H) as usize).map(|i| s.frame(&p, i as f64 * H).cursor).collect();
        for w in all.windows(2) {
            let (a, b) = (&w[0], &w[1]);
            // The generated hand never beats 7.5 units/s of source time.
            let d = ((a.x - b.x) as f64).hypot((a.y - b.y) as f64) / H;
            assert!(d < 16.0, "speed {d}");
            assert!((a.vx - b.vx).abs() < 2.0 && (a.vy - b.vy).abs() < 2.0, "{a:?} {b:?}");
            assert!((a.rotation - b.rotation).abs() < 0.02 && (a.scale - b.scale).abs() < 0.03 && (a.opacity - b.opacity).abs() < 0.04, "{a:?} {b:?}");
        }
    }
}
