mod common;
use common::*;
use kc_core::{autozoom::suggest, captions::*, *};

fn valid(z: &[Zoom], d: f64) {
    for z in z { assert!(z.start >= 0.0 && z.end <= d && z.end > z.start && z.auto && z.id == 0 && z.scale >= 1.0, "{z:?}"); }
    for w in z.windows(2) { assert!(w[0].end <= w[1].start, "{w:?}"); }
}
fn with(clicks: Vec<Click>) -> InputEvents { InputEvents { clicks, ..Default::default() } }
fn project(d: f64) -> Project { Project::from_recording("t", rec(d), &InputEvents::default()) }
fn word(a: f64, b: f64, t: &str) -> CaptionWord { CaptionWord { start: a, end: b, text: t.into() } }

#[test]
fn autozoom_timing_and_merging() {
    let s = ZoomSettings::default();
    let z = suggest(&with(vec![click(5.0, 0.5, 0.5), click(6.5, 0.55, 0.5)]), &s, 30.0);
    valid(&z, 30.0);
    assert_eq!(z.len(), 1);
    assert!((z[0].start - (5.0 - s.lead)).abs() < 1e-9 && (z[0].end - (6.59 + s.hold)).abs() < 1e-9);
    // Near in time but far apart: two shots, chained with no gap.
    let z = suggest(&with(vec![click(5.0, 0.1, 0.1), click(7.0, 0.9, 0.9)]), &s, 30.0);
    assert!(z.len() == 2 && z[0].end == z[1].start && z[1].start < 7.0 - s.lead && z[1].start >= 5.09 + 0.6);
    // Far apart in time: the camera comes back out.
    let z = suggest(&with(vec![click(5.0, 0.5, 0.5), click(20.0, 0.5, 0.5)]), &s, 30.0);
    assert!(z.len() == 2 && z[0].end < 8.0);
}

#[test]
fn autozoom_ignores_noise() {
    let s = ZoomSettings::default();
    assert!(suggest(&with(vec![click(29.8, 0.5, 0.5)]), &s, 30.0).is_empty(), "stop button");
    assert!(suggest(&with(vec![click(5.0, 1.8, 0.5)]), &s, 30.0).is_empty(), "other monitor");
    // Rapid clicks in opposite corners are not worth whipping between.
    let wild = (0..10).map(|i| click(5.0 + i as f64 * 0.3, if i % 2 == 0 { 0.05 } else { 0.95 }, 0.5)).collect();
    assert!(suggest(&with(wild), &s, 30.0).is_empty());
    // Moderately spread ones get a gentler zoom.
    let z = suggest(&with(vec![click(5.0, 0.3, 0.5), click(5.5, 0.75, 0.5)]), &s, 30.0);
    assert!(z.len() == 1 && z[0].scale < 1.8 && z[0].scale > 1.25);
}

#[test]
fn autozoom_typing_markers_focus() {
    let mut s = ZoomSettings::default();
    let rect = Rect { x: 0.6, y: 0.2, w: 0.3, h: 0.05 };
    let mut ev = InputEvents { keys: (0..20).map(|i| typed(5.0 + i as f64 * 0.2)).collect(), focus: vec![FocusRect { t: 5.0, rect }], moves: vec![mv(0.0, 0.1, 0.9)], ..Default::default() };
    let z = suggest(&ev, &s, 30.0);
    assert_eq!(z.len(), 1);
    match z[0].focus { ZoomFocus::Fixed { x, y } => assert!((x - 0.75).abs() < 1e-5 && (y - 0.225).abs() < 1e-5), f => panic!("{f:?}") }
    assert!((z[0].end - (8.8 + s.hold)).abs() < 1e-6);
    // Clicking the field first keeps one shot going until the typing stops.
    ev.clicks.push(click(4.5, 0.62, 0.22));
    ev.focus.push(FocusRect { t: 4.5, rect });
    let z = suggest(&ev, &s, 30.0);
    assert!(z.len() == 1 && z[0].end > 10.0 && z[0].focus == ZoomFocus::FollowCursor);
    s.zoom_on_typing = false;
    assert!((suggest(&ev, &s, 30.0)[0].end - (4.59 + s.hold)).abs() < 1e-6);
    // A wide element softens the zoom so it fits.
    let wide = InputEvents { clicks: vec![click(5.0, 0.5, 0.5)], focus: vec![FocusRect { t: 5.0, rect: Rect { x: 0.3, y: 0.45, w: 0.38, h: 0.1 } }], ..Default::default() };
    let z = suggest(&wide, &s, 30.0);
    assert!(z[0].scale < 1.7 && z[0].scale * 0.38 < 0.7);
    let m = suggest(&InputEvents { markers: vec![3.0], ..Default::default() }, &s, 30.0);
    assert!(m.len() == 1 && m[0].start < 3.0 && m[0].end > 4.0);
}

#[test]
fn autozoom_always_valid() {
    for seed in 0..200 {
        let d = 5.0 + seed as f64;
        let mut ev = session(seed, d);
        let mut r = Rng(seed);
        for _ in 0..8 { ev.markers.push(r.range(-1.0, d + 1.0)); ev.clicks.push(click(r.range(-1.0, d + 1.0), r.f() as f32, r.f() as f32)); }
        let s = ZoomSettings { scale: r.range(1.0, 4.0) as f32, lead: r.range(0.0, 2.0), hold: r.range(0.0, 4.0), merge_gap: r.range(0.0, 6.0), transition: r.range(0.1, 2.0), ..Default::default() };
        valid(&suggest(&ev, &s, d), d);
    }
}

#[test]
fn splitting_and_deleting() {
    let mut p = project(10.0);
    let id = p.split_at(4.0).unwrap();
    assert_eq!(p.clips.len(), 2);
    assert!(p.clips[1].id == id && p.clips[1].start == 4.0 && p.clips[0].end == 4.0);
    assert!(p.split_at(4.0).is_none() && p.split_at(0.0).is_none() && p.split_at(10.0).is_none() && p.split_at(f64::NAN).is_none());
    assert_eq!(p.clip_range_out(id), Some((4.0, 10.0)));
    assert!(p.set_speed(id, 2.0) && !p.set_speed(777, 2.0) && !p.set_speed(id, f64::NAN));
    assert!((p.output_duration() - 7.0).abs() < 1e-9);
    // Split inside a sped-up clip: 1 s of output past its start is 2 s of source.
    p.split_at(5.0).unwrap();
    assert!((p.clips[2].start - 6.0).abs() < 1e-9 && p.clips[2].speed == 2.0);
    assert!(p.delete_clip(id) && !p.delete_clip(id));
    assert!(p.delete_clip(p.clips[0].id) && !p.delete_clip(p.clips[0].id));
    assert_eq!(p.clips.len(), 1);
}

#[test]
fn trimming_and_silence() {
    let mut p = project(10.0);
    p.split_at(5.0);
    p.set_speed(p.clips[1].id, 2.0);
    assert!(p.trim_range_out(4.0, 6.0)); // source 4..5 and 5..7
    assert_eq!(p.clips.iter().map(|c| (c.start, c.end)).collect::<Vec<_>>(), vec![(0.0, 4.0), (7.0, 10.0)]);
    assert!(!p.trim_range_out(-5.0, 50.0) && p.clips.len() == 2, "never empties the timeline");
    assert!(!p.trim_range_out(2.0, 2.0));
    let mut p = project(10.0);
    let saved = p.remove_silence(&[(6.0, 7.0), (2.0, 3.0), (2.5, 4.0), (9.5, 12.0), (5.0, 1.0)]);
    assert!((saved - 3.5).abs() < 1e-9);
    assert_eq!(p.clips.iter().map(|c| (c.start, c.end)).collect::<Vec<_>>(), vec![(0.0, 2.0), (4.0, 6.0), (7.0, 9.5)]);
    assert_eq!(p.remove_silence(&[(2.0, 4.0)]), 0.0);
}

#[test]
fn random_edits_keep_clips_valid_and_round_trip() {
    for seed in 0..100 {
        let mut r = Rng(seed);
        let ev = session(seed, 60.0);
        let mut p = Project::from_recording("t", rec(60.0), &ev);
        for _ in 0..25 {
            let d = p.output_duration();
            let id = p.clips[(r.f() * p.clips.len() as f64) as usize].id;
            match (r.f() * 6.0) as u32 {
                0 | 1 => { p.split_at(r.range(0.0, d)); }
                2 => { p.set_speed(id, r.range(0.05, 10.0)); }
                3 => { let a = r.range(0.0, d); p.trim_range_out(a, a + r.range(0.0, 2.0)); }
                4 => { let a = r.range(0.0, 60.0); p.remove_silence(&[(a, a + r.range(0.0, 2.0))]); }
                _ => { if p.clips.len() > 8 { p.delete_clip(id); } else { p.speed_up_idle(&ev, 2.0, 4.0); } }
            }
            assert!(!p.clips.is_empty());
            for c in &p.clips { assert!(c.end > c.start && c.start >= 0.0 && c.end <= 60.0 && c.speed > 0.0); }
            for w in p.clips.windows(2) { assert!(w[0].end <= w[1].start + 1e-9); }
            let mut ids: Vec<u64> = p.clips.iter().map(|c| c.id).collect();
            ids.sort(); ids.dedup();
            assert_eq!(ids.len(), p.clips.len());
            assert!(ids.iter().all(|i| *i < p.next_id));
        }
        for _ in 0..200 {
            let t = r.range(0.0, p.output_duration());
            let (i, src) = p.to_source(t);
            assert!(src >= p.clips[i].start && src <= p.clips[i].end);
            assert!((p.to_output(src).unwrap() - t).abs() < 1e-6);
        }
    }
}

#[test]
fn idle_speedup() {
    let mut ev = with(vec![click(2.0, 0.5, 0.5), click(12.0, 0.5, 0.5)]);
    // A resting mouse that is still being sampled is idle.
    for i in 0..200 { ev.moves.push(mv(i as f64 * 0.1, 0.5, 0.5)); }
    let mut p = project(20.0);
    assert_eq!(p.speed_up_idle(&ev, 3.0, 4.0), 2);
    let fast: Vec<_> = p.clips.iter().filter(|c| c.speed == 4.0).map(|c| (c.start, c.end)).collect();
    assert!((fast[0].0 - 2.39).abs() < 1e-9 && (fast[0].1 - 11.7).abs() < 1e-9 && fast.len() == 2);
    assert_eq!(p.speed_up_idle(&ev, 3.0, 4.0), 0, "running it again changes nothing");
    assert_eq!(p.clips.iter().map(|c| c.end - c.start).sum::<f64>().round(), 20.0);
}

#[test]
fn grouping() {
    let mut p = project(60.0);
    let text = "Welcome to the demo. Today we will look at how the brand new export panel works, and then we will ship it! Ready ?";
    let ws: Vec<_> = text.split(' ').enumerate().map(|(i, w)| word(i as f64 * 0.3, i as f64 * 0.3 + 0.25, w)).collect();
    let c = group_words(&ws, &mut p);
    assert_eq!(c[0].text, "Welcome to the demo.");
    assert_eq!(c.last().unwrap().text, "Ready?");
    assert_eq!(c.iter().map(|c| c.words.len()).sum::<usize>(), ws.len());
    for k in &c { assert!(k.text.chars().count() <= 43 && k.end > k.start, "{k:?}"); }
    for w in c.windows(2) { assert!(w[0].end <= w[1].start && w[0].id != w[1].id); }
    let c = group_words(&[word(0.0, 0.5, "before"), word(3.0, 3.5, "after")], &mut p);
    assert!(c.len() == 2 && c[0].end < 1.5);
    assert!(group_words(&[], &mut p).is_empty());
}

#[test]
fn export_respects_cuts_and_speed() {
    let mut p = project(20.0);
    p.captions = vec![
        Caption { id: 1, start: 1.0, end: 3.0, text: "a <b> & c".into(), words: vec![] },
        Caption { id: 2, start: 4.0, end: 8.0, text: "keep this drop that".into(), words: vec![word(4.0, 4.5, "keep"), word(4.5, 5.0, "this"), word(6.0, 6.5, "drop"), word(6.5, 7.0, "that")] },
        Caption { id: 3, start: 6.0, end: 8.0, text: "gone".into(), words: vec![] },
        Caption { id: 4, start: 12.0, end: 14.0, text: "fast".into(), words: vec![] },
    ];
    p.remove_silence(&[(5.5, 10.0)]);
    p.set_speed(p.clips[1].id, 2.0);
    p.split_at(2.0); // a split alone must not cut a caption in two
    assert_eq!(to_srt(&p), "1\n00:00:01,000 --> 00:00:03,000\na <b> & c\n\n2\n00:00:04,000 --> 00:00:05,500\nkeep this\n\n3\n00:00:06,500 --> 00:00:07,500\nfast\n\n");
    let v = to_vtt(&p);
    assert!(v.starts_with("WEBVTT\n\n00:00:01.000 --> 00:00:03.000\na &lt;b&gt; &amp; c\n\n"), "{v}");
}

#[test]
fn srt_import() {
    let mut p = project(20.0);
    let c = parse_srt("\u{feff}1\r\n00:00:01,500 --> 00:00:02,750\r\n<i>Hello</i>\r\n{\\an8}world 3 < 4\r\n\r\n2\r\n00:01:00,000 --> 00:01:01,000\r\npast the end\r\n", &mut p).unwrap();
    assert_eq!(c.len(), 1);
    assert!(c[0].text == "Hello world 3 < 4" && (c[0].start - 1.5).abs() < 1e-5 && (c[0].end - 2.75).abs() < 1e-5);
    assert_eq!(parse_srt("WEBVTT\n\n00:01.000 --> 00:02.000 align:start\nhi\n", &mut p).unwrap()[0].text, "hi");
    assert!(parse_srt("nope", &mut p).is_err() && parse_srt("1\nxx --> yy\nhi", &mut p).is_err());
    // Out and back in again, through a cut and a speed change.
    p.remove_silence(&[(3.0, 8.0)]);
    p.set_speed(p.clips[1].id, 1.5);
    p.captions = vec![Caption { id: 50, start: 1.0, end: 2.0, text: "one".into(), words: vec![] }, Caption { id: 51, start: 9.0, end: 12.0, text: "two".into(), words: vec![] }];
    let (srt, vtt) = (to_srt(&p), to_vtt(&p));
    for s in [srt, vtt] {
        let back = parse_srt(&s, &mut p).unwrap();
        for (a, b) in back.iter().zip(&p.captions) { assert!((a.start - b.start).abs() < 2e-3 && (a.end - b.end).abs() < 2e-3 && a.text == b.text, "{a:?}"); }
        assert_eq!(back.len(), 2);
    }
}
