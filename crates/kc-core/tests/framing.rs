//! How well the picture is composed, on a real recording of a fake to-do page and on made-up ones.
mod common;
use common::*;
use kc_core::*;

const LEN: f64 = 10.9333;

fn real() -> (Project, InputEvents) {
    let ev: InputEvents = serde_json::from_str(include_str!("fixtures/add-a-task.events.json")).unwrap();
    (Project::from_recording("t", Recording { width: 2560, height: 1440, ..rec(LEN) }, &ev), ev)
}
fn follow(start: f64, end: f64) -> Zoom { Zoom { id: 9, start, end, scale: 2.0, focus: ZoomFocus::FollowCursor, auto: false, enabled: true, instant: false } }

/// Smallest gap between the rect and the view's edges, as a fraction of the view. Negative when cut off.
fn margin(c: &Camera, r: &Rect) -> f32 {
    let h = 0.5 / c.scale;
    (r.x - (c.x - h)).min(c.x + h - r.x - r.w).min(r.y - (c.y - h)).min(c.y + h - r.y - r.h) * c.scale
}
/// Separate camera moves (pans while zoomed in) between two times.
fn pans(s: &Scene, p: &Project, a: f64, b: f64) -> usize {
    let (mut n, mut moving, mut t) = (0, false, a);
    while t < b {
        let f = s.frame(p, t);
        let v = (f.camera.x - f.prev_camera.x).hypot(f.camera.y - f.prev_camera.y) * 60.0;
        if v > 0.03 && !moving { n += 1; moving = true; }
        if v < 0.01 { moving = false; }
        t += 1.0 / 60.0;
    }
    n
}

#[test]
fn real_typing_is_framed_throughout() {
    let (p, ev) = real();
    let s = Scene::new(&p, &ev);
    let field = ev.focus[2].rect;
    let keys: Vec<f64> = ev.keys.iter().filter(|k| k.text_entry).map(|k| k.t).collect();
    let (mut t, end) = (keys[0], keys[keys.len() - 1]);
    while t <= end {
        let c = s.frame(&p, t).camera;
        assert!(c.scale > 1.8, "zoomed in at {t}");
        assert!(margin(&c, &field) > 0.1, "{t}: {c:?}");
        t += 1.0 / 60.0;
    }
}

#[test]
fn real_dialog_gets_one_calm_shot() {
    let (p, ev) = real();
    let s = Scene::new(&p, &ev);
    // The whole dialog, measured off the recording. Nothing in the events says how big it is, so allow for the
    // default 7% padding, which makes the visible part of the recording that much larger.
    let dialog = Rect { x: 0.329, y: 0.286, w: 0.343, h: 0.428 };
    for i in 0..270 { let t = 2.65 + i as f64 / 60.0; let c = s.frame(&p, t).camera; assert!(margin(&Camera { scale: c.scale * 0.86, ..c }, &dialog) > 0.03, "{t}: {c:?}"); }
    assert_eq!(pans(&s, &p, 3.1, 7.4), 0, "typing, High and Add task share one framing");
    assert_eq!(pans(&s, &p, 1.6, 7.4), 1, "from New task to the dialog");
}

#[test]
fn real_clicks_are_well_placed() {
    let (p, ev) = real();
    let s = Scene::new(&p, &ev);
    for c in &ev.clicks {
        let f = s.frame(&p, c.t).camera;
        let rect = ev.focus.iter().find(|r| (r.t - c.t).abs() < 0.01).unwrap().rect;
        // Close to the edge of the page the view cannot centre, but it always shows the element.
        assert!(margin(&f, &rect) > 0.03, "{c:?} {f:?}");
        let after = s.frame(&p, c.t + 0.5).camera;
        assert!((after.x - f.x).hypot(after.y - f.y) < 0.08, "already there when it lands: {c:?} {f:?} {after:?}");
    }
}

#[test]
fn real_video_ends_on_the_full_view() {
    let (p, ev) = real();
    let s = Scene::new(&p, &ev);
    let last = ev.clicks.last().unwrap();
    assert!(s.frame(&p, last.up_t + 0.55).camera.scale > 1.95, "the result is seen first");
    for i in 0..26 { let t = LEN - i as f64 / 60.0; assert!(s.frame(&p, t).camera.scale < 1.03, "{t}"); }
}

#[test]
fn endings() {
    let s = ZoomSettings::default();
    let end = |click_at: f64| { let ev = InputEvents { clicks: vec![click(click_at, 0.5, 0.5)], ..Default::default() }; autozoom::suggest(&ev, &s, 20.0)[0].end };
    assert!((end(10.0) - (10.09 + s.hold)).abs() < 1e-9, "plenty of room: normal hold");
    assert!((end(17.5) - 18.7).abs() < 1e-9, "hold shortened, half a second of full view");
    assert!((end(18.3) - (18.39 + 0.6)).abs() < 1e-9, "the result keeps its 0.6 s");
    assert_eq!(end(19.0), 20.0, "no room: stay zoomed");
}

#[test]
fn comfortable_targets_do_not_move_the_camera() {
    // Three buttons close together, far enough apart to leave the dead zone.
    let ev = InputEvents { clicks: vec![click(3.0, 0.45, 0.45), click(5.0, 0.56, 0.5), click(7.0, 0.5, 0.56)], ..Default::default() };
    let mut p = Project::from_recording("t", rec(20.0), &ev);
    p.zooms = vec![follow(2.0, 12.0)];
    let s = Scene::new(&p, &ev);
    assert_eq!(pans(&s, &p, 3.0, 11.9), 0);
    // A fourth far away gets exactly one move, done by the time it is clicked.
    let mut ev = ev;
    ev.clicks.push(click(9.0, 0.2, 0.7));
    let s = Scene::new(&p, &ev);
    assert_eq!(pans(&s, &p, 3.0, 11.9), 1);
    let c = s.frame(&p, 9.0).camera;
    assert!((c.x - 0.25).abs() < 0.03 && (c.y - 0.7).abs() < 0.03, "{c:?}");
    assert_eq!(pans(&s, &p, 3.0, 7.3), 0, "the last result is not abandoned early");
}

#[test]
fn focus_change_without_a_click_is_framed() {
    let rect = Rect { x: 0.7, y: 0.7, w: 0.2, h: 0.05 };
    let ev = InputEvents { clicks: vec![click(3.0, 0.3, 0.3)], focus: vec![FocusRect { t: 6.0, rect }], ..Default::default() };
    let mut p = Project::from_recording("t", rec(20.0), &ev);
    p.zooms = vec![follow(2.0, 12.0)];
    let c = Scene::new(&p, &ev).frame(&p, 6.3).camera;
    assert!(margin(&c, &rect) > 0.1, "{c:?}");
}

#[test]
fn short_gaps_pan_instead_of_bouncing() {
    let lowest = |p: &Project, ev: &InputEvents, a: f64, b: f64| { let s = Scene::new(p, ev); (0..200).map(|i| s.frame(p, a + (b - a) * i as f64 / 199.0).camera.scale).fold(9.0f32, f32::min) };
    // Automatic: 3.6 s between far-apart clicks leaves no time to zoom out, rest and zoom in.
    let ev = InputEvents { clicks: vec![click(5.0, 0.2, 0.2), click(8.6, 0.8, 0.8)], ..Default::default() };
    let p = Project::from_recording("t", rec(20.0), &ev);
    assert!(p.zooms.len() == 2 && p.zooms[0].end == p.zooms[1].start);
    assert!(lowest(&p, &ev, 5.5, 9.0) > 1.95);
    // By hand: a 0.5 s gap is bridged, a 3 s one is not, unless the clip is sped up enough to make it short.
    let ev = InputEvents::default();
    let mut p = Project::from_recording("t", rec(20.0), &ev);
    let fixed = |a, b, x| Zoom { focus: ZoomFocus::Fixed { x, y: 0.5 }, ..follow(a, b) };
    p.zooms = vec![fixed(2.0, 5.0, 0.3), fixed(5.5, 8.0, 0.7)];
    assert!(lowest(&p, &ev, 4.0, 7.0) > 1.95);
    p.zooms = vec![fixed(2.0, 6.0, 0.3), fixed(9.0, 14.0, 0.7)];
    assert!(lowest(&p, &ev, 4.0, 12.0) < 1.05);
    p.clips[0].speed = 4.0;
    assert!(lowest(&p, &ev, 1.6, 3.0) > 1.95);
}
