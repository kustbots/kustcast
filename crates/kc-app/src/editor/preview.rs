//! The stage: the composited picture and everything you can grab on it.
use super::{layout::{self, Map}, NoteKind, Sel};
use crate::{app::App, icons::{self, Icon}, theme::{alpha, bold, font, t}, widgets::*};
use eframe::egui::{self, pos2, vec2, Align2, Color32, CursorIcon, Id, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};
use kc_core::{Background, ZoomFocus};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Hold { Focus { x: f32, y: f32 }, Note { id: u64, edge: (i8, i8), rect: kc_core::Rect }, Webcam, Draw(NoteKind) }
#[derive(Clone, Copy, Debug)]
pub struct Grab { pub hold: Hold, pub from: Pos2 }

pub fn ui(a: &mut App, ui: &mut Ui, stage: Rect) {
    let t = t();
    let App { editor, gpu, toasts, .. } = a;
    let Some(e) = editor else { return };
    let (cw, ch) = e.p.canvas_size(1080);
    let room = stage.shrink2(vec2(24.0, 20.0));
    let k = (room.width() / cw as f32).min(room.height() / ch as f32).max(0.01);
    let ppp = ui.ctx().pixels_per_point();
    let snap = |v: f32| (v * ppp).round() / ppp;
    let size = vec2(snap(cw as f32 * k), snap(ch as f32 * k));
    let o = room.center() - size / 2.0;
    let canvas = Rect::from_min_size(pos2(snap(o.x), snap(o.y)), size);
    // Draw at screen pixels, at most the 1080p canvas.
    let even = |v: f32, m: u32| (((v * ppp / 2.0).round() as u32) * 2).clamp(2, m);
    let px = (even(size.x, cw), even(size.y, ch));
    let key = (e.rev * 2 + e.player.playing as u64, e.player.t.to_bits(), e.media.last.as_ref().map(|f| f.t.to_bits()).unwrap_or(1) ^ e.media.last_cam.as_ref().map(|f| f.t.to_bits().rotate_left(7)).unwrap_or(0), px);
    if let Some(g) = gpu {
        if e.shown != Some(key) {
            match g.compose(&e.p, &e.dir, &e.frame, e.media.last.as_ref(), e.media.last_cam.as_ref(), px) { Ok(id) => { e.tex = Some(id); e.gpu_error = None; } Err(x) => { if e.gpu_error.is_none() { log::error!("preview: {x}"); } e.gpu_error = Some(x); } }
            e.shown = Some(key);
        }
    }
    let p = ui.painter().clone();
    if matches!(e.p.frame.background, Background::Transparent) { checker(&p, canvas, 10.0, 0); }
    if let Some(id) = e.tex { p.image(id, canvas, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE); } else { p.rect_filled(canvas, 4, t.panel); }
    if let Some(x) = e.gpu_error.as_ref().or(e.media.error.as_ref()) {
        let r = Rect::from_center_size(canvas.center(), vec2(360.0, 92.0));
        p.rect(r, 10, t.raised, Stroke::new(1.0, t.line_strong), StrokeKind::Inside);
        icons::at(&p, r.center_top() + vec2(0.0, 24.0), 20.0, Icon::Warn, t.rec);
        p.text(r.center_top() + vec2(0.0, 48.0), Align2::CENTER_CENTER, "The preview cannot be shown", bold(13.0), t.text);
        text_in(&p, Rect::from_min_size(r.min + vec2(16.0, 60.0), vec2(r.width() - 32.0, 20.0)), x, font(11.5), t.text2);
    } else if e.media.last.is_none() { spinner(ui, canvas.center(), 11.0, Color32::from_white_alpha(200)); }

    let resp = ui.interact(stage, Id::unique("stage-int"), Sense::click_and_drag());
    let map = Map::new(&e.p, &e.frame, canvas);
    let src = e.frame.t_src;
    let p = p.with_clip_rect(stage);

    // What is under the pointer
    let note = e.sel.iter().find_map(|s| match s { Sel::Note(i) => e.p.annotations.iter().find(|n| n.id == *i).filter(|n| src >= n.start - 0.05 && src <= n.end + 0.05), _ => None }).cloned();
    let zoom = e.sel.iter().find_map(|s| match s { Sel::Zoom(i) => e.p.zooms.iter().find(|z| z.id == *i), _ => None }).cloned();
    let cam_on = e.p.recording.webcam.is_some() && e.p.webcam.enabled;
    let cam = layout::webcam_rect(&e.p, &e.frame, canvas);
    let edge_at = |r: Rect, q: Pos2, arrow: bool| -> Option<(i8, i8)> {
        let g = 8.0;
        let side = |v: f32, lo: f32, hi: f32| if (v - lo).abs() <= g { -1 } else if (v - hi).abs() <= g { 1 } else { 0 };
        let (x, y) = (side(q.x, r.min.x, r.max.x), side(q.y, r.min.y, r.max.y));
        let n = Rect::from_two_pos(r.min, r.max);
        if arrow { return if x != 0 && x == y { Some((x, y)) } else if n.expand(4.0).contains(q) { Some((0, 0)) } else { None }; }
        n.expand(g).contains(q).then_some((x, y))
    };
    let is_arrow = |n: &kc_core::Annotation| matches!(n.kind, kc_core::AnnotationKind::Arrow { .. });
    let zoomed_here = zoom.as_ref().is_some_and(|z| src >= z.start - 0.05 && src <= z.end + 0.05 && e.frame.camera.scale > 1.02);
    let pick = |q: Pos2| -> Option<Hold> {
        if let Some(k) = e.tool { return Some(Hold::Draw(k)); }
        if let Some(n) = &note { if let Some(edge) = edge_at(map.rect(&n.rect), q, is_arrow(n)) { return Some(Hold::Note { id: n.id, edge, rect: n.rect }); } }
        if cam_on && cam.contains(q) { return Some(Hold::Webcam); }
        let v = map.to_video(q); if !(0.0..=1.0).contains(&v.x) || !(0.0..=1.0).contains(&v.y) { return None; }
        if let Some(n) = e.frame.annotations.iter().rev().filter_map(|(i, _)| e.p.annotations.get(*i)).find(|n| { let r = map.rect(&n.rect); Rect::from_two_pos(r.min, r.max).expand(4.0).contains(q) }) { return Some(Hold::Note { id: n.id, edge: (0, 0), rect: n.rect }); }
        if zoomed_here { return Some(Hold::Focus { x: e.frame.camera.x, y: e.frame.camera.y }); }
        None
    };
    let hover = if e.grab.is_none() { resp.hover_pos().and_then(&pick) } else { e.grab.map(|g| g.hold) };
    if let Some(h) = hover { ui.ctx().set_cursor_icon(match h {
        Hold::Focus { .. } | Hold::Webcam => if e.grab.is_some() { CursorIcon::Grabbing } else { CursorIcon::Grab },
        Hold::Draw(_) => CursorIcon::Crosshair,
        Hold::Note { edge: (0, 0), .. } => CursorIcon::Move, Hold::Note { edge: (0, _), .. } => CursorIcon::ResizeVertical, Hold::Note { edge: (_, 0), .. } => CursorIcon::ResizeHorizontal,
        Hold::Note { edge: (x, y), .. } => if x == y { CursorIcon::ResizeNwSe } else { CursorIcon::ResizeNeSw },
    }); }
    let pressed = if resp.drag_started_by(egui::PointerButton::Primary) { ui.input(|i| i.pointer.press_origin()).and_then(|q| pick(q).map(|h| (h, q))) } else { None };
    let clicked = if resp.clicked() { Some(resp.interact_pointer_pos().and_then(&pick)) } else { None };
    if let Some((h, q)) = pressed {
        e.player.playing = false;
        if let Hold::Note { id, .. } = h { e.select(Sel::Note(id), false); }
        e.grab = Some(Grab { hold: h, from: q });
    }
    if let Some(h) = clicked { match h {
        Some(Hold::Note { id, .. }) => e.select(Sel::Note(id), false),
        Some(Hold::Webcam) => { e.tab = super::Tab::Webcam; e.show_sel = false; }
        Some(Hold::Draw(k)) => { if let Some(q) = resp.interact_pointer_pos() { let c = map.to_video(q); let (w, h) = (0.24 * map.view.x, 0.12 * map.view.y); e.add_note(k, kc_core::Rect { x: c.x - w / 2.0, y: c.y - h / 2.0, w, h }); e.tool = None; } }
        Some(Hold::Focus { .. }) => {}
        None => if !e.sel.is_empty() { e.sel.clear(); e.show_sel = false; } else { e.toggle_play(); },
    } }
    if let (Some(g), Some(q)) = (e.grab, resp.interact_pointer_pos()) { if resp.dragged() {
        let d = map.to_video(q) - map.to_video(g.from);
        match g.hold {
            Hold::Focus { x, y } => if let Some(z) = zoom.as_ref().and_then(|z| e.p.zooms.iter_mut().find(|x| x.id == z.id)) {
                let c = e.p.frame.crop;
                let (hx, hy) = (map.view.x / 2.0, map.view.y / 2.0);
                let lim = |v: f32, lo: f32, hi: f32| if lo > hi { (lo + hi) / 2.0 } else { v.clamp(lo, hi) };
                let (nx, ny) = (lim(x - d.x, c.x + hx, c.x + c.w - hx), lim(y - d.y, c.y + hy, c.y + c.h - hy));
                z.focus = ZoomFocus::Fixed { x: nx, y: ny };
                z.auto = false;
                e.touch("zoom.focus");
            },
            Hold::Note { id, edge: (ex, ey), rect } => {
                let keep = ui.input(|i| i.modifiers.shift);
                if let Some(n) = e.p.annotations.iter_mut().find(|n| n.id == id) {
                    let mut r = rect;
                    if (ex, ey) == (0, 0) { r.x += d.x; r.y += d.y; }
                    else {
                        if ex < 0 { r.x += d.x; r.w -= d.x; } else if ex > 0 { r.w += d.x; }
                        if ey < 0 { r.y += d.y; r.h -= d.y; } else if ey > 0 { r.h += d.y; }
                        if keep && ex != 0 && ey != 0 && rect.w.abs() > 1e-4 { let nh = r.w * rect.h / rect.w; if ey < 0 { r.y += r.h - nh; } r.h = nh; }
                        if !matches!(n.kind, kc_core::AnnotationKind::Arrow { .. }) {
                            let m = 0.01;
                            if r.w < m { if ex < 0 { r.x = rect.x + rect.w - m; } r.w = m; }
                            if r.h < m { if ey < 0 { r.y = rect.y + rect.h - m; } r.h = m; }
                        }
                    }
                    if r != n.rect { n.rect = r; e.touch("note.rect"); }
                }
            }
            Hold::Webcam => {
                let c = layout::nearest_corner(q, canvas);
                let mut w = e.p.webcam.clone();
                w.corner = c;
                let mut pp = e.p.clone();
                pp.webcam = w;
                let to = layout::webcam_rect(&pp, &e.frame, canvas);
                let rr = |r: Rect| egui::CornerRadius::same((r.width() / 2.0 * e.p.webcam.roundness).min(255.0) as u8);
                p.rect(to, rr(to), alpha(t.accent, 0.16), Stroke::new(2.0, t.accent), StrokeKind::Inside);
                let gh = cam.translate(q - g.from);
                p.rect(gh, rr(gh), Color32::from_black_alpha(90), Stroke::new(1.5, Color32::WHITE), StrokeKind::Inside);
            }
            Hold::Draw(k) => {
                let r = Rect::from_two_pos(g.from, q);
                if k == NoteKind::Arrow { p.arrow(g.from, q - g.from, Stroke::new(3.0, t.accent)); } else { p.rect(r, 2, alpha(t.accent, 0.14), Stroke::new(1.5, t.accent), StrokeKind::Inside); }
            }
        }
    } }
    if resp.drag_stopped() { if let Some(g) = e.grab.take() {
        let q = ui.input(|i| i.pointer.latest_pos()).unwrap_or(g.from);
        match g.hold {
            Hold::Webcam => { let c = layout::nearest_corner(q, canvas); if c != e.p.webcam.corner { e.p.webcam.corner = c; e.touch(""); } }
            Hold::Draw(k) => {
                let (a, b) = (map.to_video(g.from), map.to_video(q));
                if (q - g.from).length() > 6.0 {
                    let r = if k == NoteKind::Arrow { kc_core::Rect { x: a.x, y: a.y, w: b.x - a.x, h: b.y - a.y } } else { kc_core::Rect { x: a.x.min(b.x), y: a.y.min(b.y), w: (a.x - b.x).abs().max(0.01), h: (a.y - b.y).abs().max(0.01) } };
                    e.add_note(k, r);
                }
                e.tool = None;
            }
            _ => e.hist.seal(),
        }
    } }

    // Handles
    if e.grab.is_none_or(|g| matches!(g.hold, Hold::Note { .. })) { if let Some(n) = e.sel.iter().find_map(|s| match s { Sel::Note(i) => e.p.annotations.iter().find(|n| n.id == *i), _ => None }).filter(|n| src >= n.start - 0.05 && src <= n.end + 0.05) {
        let r = map.rect(&n.rect);
        if !is_arrow(n) { p.rect_stroke(r, 0, Stroke::new(1.5, t.accent), StrokeKind::Middle); }
        let pts: &[(f32, f32)] = if is_arrow(n) { &[(0., 0.), (1., 1.)] } else { &[(0., 0.), (0.5, 0.), (1., 0.), (0., 0.5), (1., 0.5), (0., 1.), (0.5, 1.), (1., 1.)] };
        for (x, y) in pts { let c = pos2(egui::lerp(r.min.x..=r.max.x, *x), egui::lerp(r.min.y..=r.max.y, *y)); p.rect(Rect::from_center_size(c, Vec2::splat(8.0)), 2, Color32::WHITE, Stroke::new(1.5, t.accent), StrokeKind::Inside); }
    } }
    let say = if let Some(k) = e.tool { Some(format!("Drag to place the {}. Esc to cancel.", k.info().0.to_lowercase())) } else if zoomed_here && !e.player.playing && resp.hovered() && matches!(hover, Some(Hold::Focus { .. })) { Some("Drag to move the zoom".into()) } else { None };
    if let Some(s) = say {
        let g = p.layout_no_wrap(s, bold(12.0), Color32::WHITE);
        let r = Rect::from_center_size(pos2(canvas.center().x, canvas.max.y - 26.0), g.size() + vec2(22.0, 12.0));
        p.rect_filled(r, 8, Color32::from_black_alpha(190));
        p.galley(r.min + vec2(11.0, 6.0), g, Color32::WHITE);
    }
    let _ = toasts;
}
