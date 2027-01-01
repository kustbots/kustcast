//! Made-up data for the offscreen renders: a small parcel-tracking product, its recording and a person.
use crate::{editor::{Editor, Sel}, looks, recorder::{Live, Mode, Phase}, theme::{bold, font}};
use eframe::egui::{self, pos2, vec2, Align2, Color32, Painter, Pos2, Rect, Stroke, StrokeKind};
use kc_capture::{Device, Source, SourceId};
use kc_core::*;
use kc_render::VideoFrame;
use std::{path::PathBuf, sync::Arc};

const INK: Color32 = Color32::from_rgb(0x1D, 0x25, 0x2C);
const SOFT: Color32 = Color32::from_rgb(0x6B, 0x76, 0x80);
const LINE: Color32 = Color32::from_rgb(0xE3, 0xE7, 0xEA);
const TEAL: Color32 = Color32::from_rgb(0x0B, 0x6E, 0x69);

/// The product at 1280x720 points. Stage 0: list, 1: form open, 2: form filled, 3: saved.
pub fn product(p: &Painter, stage: usize) {
    let full = Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 720.0));
    p.rect_filled(full, 0, Color32::WHITE);
    let side = full.with_max_x(216.0);
    p.rect_filled(side, 0, Color32::from_rgb(0xF4, 0xF6, 0xF6));
    p.vline(216.0, full.y_range(), Stroke::new(1.0, LINE));
    p.rect_filled(Rect::from_min_size(pos2(20.0, 22.0), vec2(26.0, 26.0)), 7, TEAL);
    p.line(vec![pos2(27.0, 31.0), pos2(33.0, 36.0), pos2(39.0, 31.0)], Stroke::new(2.0, Color32::WHITE));
    p.text(pos2(56.0, 35.0), Align2::LEFT_CENTER, "Waybill", bold(17.0), INK);
    for (i, n) in ["Shipments", "Pickups", "Customers", "Rates", "Reports"].iter().enumerate() {
        let r = Rect::from_min_size(pos2(12.0, 78.0 + i as f32 * 40.0), vec2(192.0, 34.0));
        if i == 0 { p.rect_filled(r, 7, Color32::from_rgb(0xDC, 0xEB, 0xE9)); }
        p.rect_stroke(Rect::from_center_size(r.left_center() + vec2(19.0, 0.0), vec2(13.0, 13.0)), 3, Stroke::new(1.6, if i == 0 { TEAL } else { SOFT }), StrokeKind::Inside);
        p.text(r.left_center() + vec2(36.0, 0.0), Align2::LEFT_CENTER, *n, if i == 0 { bold(14.0) } else { font(14.0) }, if i == 0 { TEAL } else { INK });
    }
    p.text(pos2(252.0, 44.0), Align2::LEFT_CENTER, "Shipments", bold(26.0), INK);
    p.text(pos2(252.0, 74.0), Align2::LEFT_CENTER, if stage == 3 { "19 on the road, 4 arriving today" } else { "18 on the road, 4 arriving today" }, font(14.0), SOFT);
    let b = Rect::from_min_size(pos2(1086.0, 32.0), vec2(158.0, 40.0));
    p.rect_filled(b, 8, TEAL);
    p.text(b.center(), Align2::CENTER_CENTER, "New shipment", bold(14.0), Color32::WHITE);
    for (i, (n, v)) in [("On the road", "18"), ("Arriving today", "4"), ("Delayed", "1"), ("Delivered this week", "63")].iter().enumerate() {
        let r = Rect::from_min_size(pos2(252.0 + i as f32 * 250.0, 102.0), vec2(238.0, 78.0));
        p.rect_stroke(r, 10, Stroke::new(1.0, LINE), StrokeKind::Inside);
        p.text(r.min + vec2(16.0, 22.0), Align2::LEFT_CENTER, *n, font(13.0), SOFT);
        p.text(r.min + vec2(16.0, 52.0), Align2::LEFT_CENTER, if i == 0 && stage == 3 { "19" } else { v }, bold(24.0), INK);
    }
    let rows = [("WB-2041", "Nordlys Keramik", "Bergen", "Arriving today", 0), ("WB-2040", "Tallis & Reed", "Leeds", "On the road", 1), ("WB-2039", "Casa Morera", "Valencia", "On the road", 1), ("WB-2038", "Halden Cycles", "Oslo", "Delayed", 2), ("WB-2037", "Ito Paper Works", "Kyoto", "On the road", 1), ("WB-2036", "Brightwater Tea", "Galway", "Arriving today", 0), ("WB-2035", "Ferro e Filo", "Torino", "On the road", 1), ("WB-2034", "Lune Bakery", "Lyon", "Delivered", 3)];
    let y0 = 214.0;
    for (x, n) in [(252.0, "Number"), (380.0, "Customer"), (620.0, "Going to"), (820.0, "Status"), (1060.0, "Expected")] { p.text(pos2(x, y0), Align2::LEFT_CENTER, n, bold(12.5), SOFT); }
    let mut list: Vec<_> = rows.to_vec();
    if stage == 3 { list.insert(0, ("WB-2042", "Orchard Supply", "Utrecht", "Label ready", 4)); }
    for (i, (id, who, to, st, k)) in list.into_iter().enumerate() {
        let y = y0 + 44.0 + i as f32 * 52.0;
        if stage == 3 && i == 0 { p.rect_filled(Rect::from_min_max(pos2(240.0, y - 25.0), pos2(1256.0, y + 25.0)), 8, Color32::from_rgb(0xE9, 0xF4, 0xF2)); }
        p.hline(252.0..=1244.0, y - 26.0, Stroke::new(1.0, LINE));
        p.text(pos2(252.0, y), Align2::LEFT_CENTER, id, bold(14.0), INK);
        p.text(pos2(380.0, y), Align2::LEFT_CENTER, who, font(14.0), INK);
        p.text(pos2(620.0, y), Align2::LEFT_CENTER, to, font(14.0), INK);
        let (fg, bg) = [(0x0B6E69, 0xDCEFEC), (0x2F5D8C, 0xE1EBF5), (0xA2420F, 0xFBE7DC), (0x5B6670, 0xECEFF1), (0x7A5B00, 0xFBF0CF)][k];
        let c = |h: u32| Color32::from_rgb((h >> 16) as u8, (h >> 8) as u8, h as u8);
        let g = p.layout_no_wrap(st.into(), bold(12.5), c(fg));
        let r = Rect::from_min_size(pos2(820.0, y - 12.0), g.size() + vec2(18.0, 7.0));
        p.rect_filled(r, 12, c(bg));
        p.galley(r.min + vec2(9.0, 3.5), g, c(fg));
        p.text(pos2(1060.0, y), Align2::LEFT_CENTER, ["Today, 14:00", "Tue 14 Jan", "Wed 15 Jan", "Thu 16 Jan", "Fri 17 Jan", "Today, 17:30", "Mon 20 Jan", "Sat 11 Jan", "Tue 21 Jan"][(i + if stage == 3 { 8 } else { 0 }) % 9], font(14.0), SOFT);
    }
    if stage == 1 || stage == 2 {
        p.rect_filled(full, 0, Color32::from_black_alpha(70));
        let d = Rect::from_center_size(pos2(700.0, 360.0), vec2(460.0, 360.0));
        for i in 0..8 { p.rect_filled(d.expand(i as f32 * 3.0).translate(vec2(0.0, 8.0)), 16, Color32::from_black_alpha(7)); }
        p.rect_filled(d, 14, Color32::WHITE);
        p.text(d.min + vec2(28.0, 38.0), Align2::LEFT_CENTER, "New shipment", bold(20.0), INK);
        for (i, (n, v)) in [("Customer", "Orchard Supply"), ("Going to", "Utrecht"), ("Weight", "4.2 kg")].iter().enumerate() {
            let y = d.min.y + 76.0 + i as f32 * 68.0;
            p.text(pos2(d.min.x + 28.0, y), Align2::LEFT_CENTER, *n, font(13.0), SOFT);
            let r = Rect::from_min_size(pos2(d.min.x + 28.0, y + 12.0), vec2(404.0, 36.0));
            p.rect_stroke(r, 7, Stroke::new(if i == 0 && stage == 1 { 2.0 } else { 1.0 }, if i == 0 && stage == 1 { TEAL } else { Color32::from_rgb(0xC9, 0xD0, 0xD5) }), StrokeKind::Inside);
            if stage == 2 { p.text(r.left_center() + vec2(12.0, 0.0), Align2::LEFT_CENTER, *v, font(14.5), INK); }
        }
        let b = Rect::from_min_size(d.max - vec2(178.0, 62.0), vec2(150.0, 38.0));
        p.rect_filled(b, 8, TEAL);
        p.text(b.center(), Align2::CENTER_CENTER, "Create label", bold(14.0), Color32::WHITE);
    }
}
/// Someone at a desk, flat shapes only.
pub fn person(p: &Painter) {
    let r = Rect::from_min_size(Pos2::ZERO, vec2(360.0, 360.0));
    p.rect_filled(r, 0, Color32::from_rgb(0xC9, 0xB8, 0xA2));
    p.rect_filled(Rect::from_min_size(pos2(214.0, 30.0), vec2(110.0, 140.0)), 4, Color32::from_rgb(0xE9, 0xE0, 0xD0));
    p.circle_filled(pos2(58.0, 210.0), 46.0, Color32::from_rgb(0x5D, 0x7D, 0x63));
    p.rect_filled(Rect::from_min_max(pos2(70.0, 262.0), pos2(290.0, 400.0)), 70, Color32::from_rgb(0x2F, 0x56, 0x63));
    p.circle_filled(pos2(180.0, 128.0), 74.0, Color32::from_rgb(0x38, 0x29, 0x22));
    p.rect_filled(Rect::from_min_max(pos2(156.0, 200.0), pos2(204.0, 280.0)), 22, Color32::from_rgb(0xB9, 0x80, 0x5C));
    p.rect_filled(Rect::from_min_max(pos2(124.0, 88.0), pos2(236.0, 236.0)), 56, Color32::from_rgb(0xCB, 0x92, 0x6C));
    p.rect_filled(Rect::from_min_max(pos2(118.0, 72.0), pos2(242.0, 112.0)), 20, Color32::from_rgb(0x38, 0x29, 0x22));
    for x in [156.0, 204.0] { p.circle_filled(pos2(x, 158.0), 5.5, Color32::from_rgb(0x2A, 0x1E, 0x18)); }
    p.line(vec![pos2(158.0, 194.0), pos2(170.0, 202.0), pos2(190.0, 202.0), pos2(202.0, 194.0)], Stroke::new(4.0, Color32::from_rgb(0x7E, 0x45, 0x33)));
}

pub fn events() -> InputEvents {
    let keys = [(0.0, 0.52, 0.62), (1.6, 0.60, 0.50), (3.4, 0.911, 0.072), (4.6, 0.911, 0.072), (6.0, 0.50, 0.417), (9.8, 0.50, 0.417), (11.4, 0.621, 0.656), (12.6, 0.621, 0.656), (14.6, 0.36, 0.358), (18.0, 0.68, 0.358), (21.0, 0.40, 0.60), (24.0, 0.52, 0.62)];
    let mut ev = InputEvents::default();
    for i in 0..(24 * 60) {
        let t = i as f64 / 60.0;
        let k = keys.windows(2).find(|w| t < w[1].0).unwrap();
        let f = ((t - k[0].0) / (k[1].0 - k[0].0)) as f32;
        let f = f * f * (3.0 - 2.0 * f);
        ev.moves.push(CursorSample { t, x: k[0].1 + (k[1].1 - k[0].1) * f, y: k[0].2 + (k[1].2 - k[0].2) * f, shape: CursorShape::Arrow });
    }
    for (t, x, y) in [(3.9, 0.911, 0.072), (6.2, 0.50, 0.417), (11.8, 0.621, 0.656), (14.9, 0.36, 0.358)] { ev.clicks.push(Click { t, up_t: t + 0.09, x, y, button: MouseButton::Left, double: false }); }
    for i in 0..26 { ev.keys.push(KeyPress { t: 6.7 + i as f64 * 0.13, keys: vec![], text_entry: true }); }
    ev.keys.push(KeyPress { t: 16.4, keys: vec!["Ctrl".into(), "K".into()], text_entry: false });
    ev.markers.push(18.2);
    ev
}
pub fn stage_at(t: f64) -> usize { if t < 4.0 { 0 } else if t < 8.6 { 1 } else if t < 12.0 { 2 } else { 3 } }
fn speech(seed: u32, dur: f64) -> Vec<f32> {
    let mut x = seed;
    let talk = [(0.4, 3.2), (3.9, 5.8), (7.4, 10.9), (12.4, 16.2), (17.4, 20.0), (21.2, 23.4)];
    (0..(dur * 50.0) as usize).map(|i| {
        x ^= x << 13; x ^= x >> 17; x ^= x << 5;
        let (t, n) = (i as f64 / 50.0, (x % 1000) as f32 / 1000.0);
        if talk.iter().any(|s| t > s.0 && t < s.1) { let syl = ((t * 9.0).sin() * (t * 3.1).cos()).abs() as f32; 0.05 + syl * (0.25 + 0.45 * n) } else { 0.003 + 0.004 * n }
    }).collect()
}
pub fn project(ev: &InputEvents) -> Project {
    let rec = Recording { video: "screen.mp4".into(), width: 1920, height: 1080, fps: 60.0, duration: 24.0, dpi_scale: 1.5, source_name: "Waybill".into(), mic: Some("mic.wav".into()), system_audio: None, webcam: Some("webcam.mp4".into()), ..Default::default() };
    let mut p = Project::from_recording("Waybill, new shipment tour", rec, ev);
    let l = looks::built_in().remove(0);
    l.apply(&mut p);
    p.regenerate_auto_zooms(ev);
    p.split_at(16.8);
    if let Some(id) = p.split_at(20.4) { p.set_speed(id, 2.0); }
    let id = p.new_id();
    p.annotations.push(Annotation { id, start: 13.0, end: 16.6, rect: Rect_ { x: 0.19, y: 0.325, w: 0.795, h: 0.072 }, color: [0.96, 0.70, 0.17, 1.0], kind: AnnotationKind::Box { thickness: 1.0, filled: false } });
    let id = p.new_id();
    p.annotations.push(Annotation { id, start: 0.6, end: 3.2, rect: Rect_ { x: 0.28, y: 0.78, w: 0.44, h: 0.1 }, color: [1.0; 4], kind: AnnotationKind::Text { text: "Send a parcel in 20 seconds".into(), size: 1.0 } });
    let line = |s: f64, t: &str| -> Vec<CaptionWord> { let mut at = s; t.split(' ').map(|w| { let d = 0.12 + w.len() as f64 * 0.045; let r = CaptionWord { start: at, end: at + d, text: w.into() }; at += d + 0.03; r }).collect() };
    let words: Vec<_> = [(0.5, "This is Waybill, where we keep every parcel."), (3.9, "To send one, press New shipment."), (7.5, "Type who it goes to, the town and the weight."), (12.4, "Create the label and it is first in the list."), (17.5, "Search works from anywhere with Control K.")].iter().flat_map(|(s, t)| line(*s, t)).collect();
    let c = kc_core::captions::group_words(&words, &mut p);
    p.captions = c;
    p
}
use kc_core::Rect as Rect_;

pub struct Art { pub product: Vec<Arc<Vec<u8>>>, pub person: Arc<Vec<u8>> }
fn image(px: &[u8], w: usize, h: usize, to_w: usize) -> egui::ColorImage {
    let i = image::RgbaImage::from_raw(w as u32, h as u32, px.to_vec()).unwrap();
    let th = (h * to_w / w) as u32;
    let s = image::imageops::resize(&i, to_w as u32, th, image::imageops::FilterType::Triangle);
    egui::ColorImage::from_rgba_unmultiplied([to_w, th as usize], s.as_raw())
}
pub fn editor(ctx: &egui::Context, art: &Art, t: f64) -> Editor {
    let ev = events();
    let p = project(&ev);
    let mut e = Editor::bare(PathBuf::from("demo"), p, ev);
    e.player.t = t;
    let src = e.src();
    e.media.last = Some(VideoFrame { width: 1920, height: 1080, t: src, data: art.product[stage_at(src)].clone() });
    e.media.last_cam = Some(VideoFrame { width: 360, height: 360, t: src, data: art.person.clone() });
    e.media.mic = Arc::new(speech(77, 24.0));
    let tex: Vec<_> = art.product.iter().map(|d| ctx.load_texture("s", image(d, 1920, 1080, 114), Default::default())).collect();
    e.media.strip = (0..24).map(|i| (i as f64 + 0.5, tex[stage_at(i as f64 + 0.5)].clone())).collect();
    e
}
pub fn recorder(a: &mut crate::app::App, art: &Art) {
    let ctx = a.ctx.clone();
    let src = |id, title: &str, app: &str, w, h, primary| Source { id, title: title.into(), app: app.into(), exe: None, width: w, height: h, x: 0, y: 0, primary };
    a.rec.open = true;
    a.rec.sources = vec![src(SourceId::Monitor(1), "Display 1", "", 2560, 1440, true), src(SourceId::Monitor(2), "Display 2", "", 1920, 1080, false),
        src(SourceId::Window(11), "Waybill: Shipments", "Edge", 1600, 900, false), src(SourceId::Window(12), "Release notes.md", "Editor", 1280, 860, false), src(SourceId::Window(13), "Customer calls", "Notes", 980, 720, false), src(SourceId::Window(14), "Waybill: Rates", "Edge", 1440, 900, false), src(SourceId::Window(15), "Terminal", "Windows Terminal", 1100, 640, false)];
    a.rec.screen = Some(SourceId::Monitor(1));
    a.rec.mics = vec![Device { id: "m1".into(), name: "Desk microphone (USB)".into(), default: true }, Device { id: "m2".into(), name: "Headset".into(), default: false }];
    a.rec.cams = vec![Device { id: "c1".into(), name: "Integrated camera".into(), default: true }];
    a.settings.mic = Some("m1".into());
    a.rec.demo_level = 0.42;
    for (k, i) in [(1, 0), (2, 3), (11, 0), (12, 2), (13, 1), (14, 3)] { let t = ctx.load_texture("t", image(&art.product[i], 1920, 1080, 480), Default::default()); a.rec.thumbs.insert(k, t); }
}
pub fn live(a: &mut crate::app::App) {
    a.rec.phase = Phase::Live(Live { rec: None, dir: PathBuf::new(), name: "Demo".into(), stats: kc_capture::Stats { elapsed: 83.0, frames: 4980, dropped: 0, mic_level: 0.46, system_level: 0.2 }, paused: false, ask_discard: false, marked: -9.0, mic_heard: true, warned: 0, warn: None, mic: true, system: true });
}
pub fn window_mode(a: &mut crate::app::App) { a.rec.mode = Mode::Window; a.rec.window = Some(SourceId::Window(11)); a.rec.panel = Some(crate::recorder::Panel::Source); }
pub fn library(a: &mut crate::app::App, art: &Art) {
    let ctx = a.ctx.clone();
    a.library.loaded = true;
    let now = std::time::SystemTime::now();
    for (i, (n, d, s, ago, src)) in [("Waybill, new shipment tour", 22.2, 0, 400u64, "Waybill"), ("Rates page walkthrough", 74.0, 3, 9000, "Waybill: Rates"), ("Pickup form, phone layout", 31.5, 1, 90_000, "Website"), ("Onboarding for new couriers", 212.0, 2, 260_000, "Display 1"), ("Bug: label prints twice", 18.9, 3, 700_000, "Waybill"), ("January release", 96.0, 0, 1_400_000, "Display 1"), ("Customer import", 58.0, 2, 2_100_000, "Waybill")].into_iter().enumerate() {
        let t = ctx.load_texture("lib", image(&art.product[s], 1920, 1080, 640), Default::default());
        a.library.items.push(crate::library::Item { dir: PathBuf::from(format!("demo{i}")), name: n.into(), duration: d, modified: now - std::time::Duration::from_secs(ago), source: src.into(), thumb: Some(t) });
    }
}
pub fn select_zoom(e: &mut Editor) { let id = e.p.zooms[0].id; e.sel = vec![Sel::Zoom(id)]; e.show_sel = true; }
