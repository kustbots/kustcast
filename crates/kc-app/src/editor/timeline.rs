//! The timeline: ruler, clips with pictures and sound, input ticks, zooms, annotations and captions.
use super::{tl::{self, View}, Editor, NoteKind, Sel, WAVE_RATE};
use crate::{app::App, icons::{self, Icon}, theme::{alpha, bold, font, mix, t}, widgets::*};
use eframe::egui::{self, pos2, vec2, Align2, Color32, CursorIcon, Id, Painter, Pos2, Rect, Response, Sense, Shape, Stroke, StrokeKind, Ui};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Part { Body, L, R }
#[derive(Clone, Debug)]
pub struct Drag { pub part: Part, pub sel: Sel, pub grab: f64, pub orig: Vec<(Sel, f64, f64)>, pub moved: bool }

const GUTTER: f32 = 104.0;
const RULER: f32 = 26.0;
/// Smallest clip track; it grows with the panel.
const CLIP_H: f32 = 52.0;
const TICKS: f32 = 18.0;
const ROW_H: f32 = 28.0;
const GAP: f32 = 4.0;
const MIN_LEN: f64 = 0.2;

fn range_of(e: &Editor, s: Sel) -> Option<(f64, f64)> {
    match s { Sel::Clip(i) => e.p.clips.iter().find(|x| x.id == i).map(|x| (x.start, x.end)), Sel::Zoom(i) => e.p.zooms.iter().find(|x| x.id == i).map(|x| (x.start, x.end)), Sel::Note(i) => e.p.annotations.iter().find(|x| x.id == i).map(|x| (x.start, x.end)), Sel::Caption(i) => e.p.captions.iter().find(|x| x.id == i).map(|x| (x.start, x.end)) }
}
fn set_range(e: &mut Editor, s: Sel, a: f64, b: f64) {
    match s {
        Sel::Clip(i) => if let Some(x) = e.p.clips.iter_mut().find(|x| x.id == i) { x.start = a; x.end = b; },
        Sel::Zoom(i) => if let Some(x) = e.p.zooms.iter_mut().find(|x| x.id == i) { x.start = a; x.end = b; x.auto = false; },
        Sel::Note(i) => if let Some(x) = e.p.annotations.iter_mut().find(|x| x.id == i) { x.start = a; x.end = b; },
        Sel::Caption(i) => if let Some(x) = e.p.captions.iter_mut().find(|x| x.id == i) {
            // Word timings move with a shift and are clipped by a trim.
            let d = a - x.start;
            if (b - x.end - d).abs() < 1e-9 { for w in &mut x.words { w.start += d; w.end += d; } } else { for w in &mut x.words { w.start = w.start.clamp(a, b); w.end = w.end.clamp(a, b); } }
            x.start = a; x.end = b;
        },
    }
}

/// Clamp that always allows where the item already is, so very short items cannot trip it.
fn within(v: f64, lo: f64, hi: f64) -> f64 { v.max(lo).min(hi.max(lo)) }

pub fn ui(a: &mut App, ui: &mut Ui, full: Rect) {
    let t = t();
    let App { editor, toasts, .. } = a;
    let Some(e) = editor else { return };
    let p = ui.painter().clone();
    let area = Rect::from_min_max(full.min + vec2(GUTTER, 1.0), full.max);
    let dur = e.dur().max(0.05);
    let w = area.width();
    let fit = View { start: 0.0, pps: View::min_pps(w, dur) };
    let mut view = e.view.unwrap_or(fit);
    view.clamp(w, dur);

    // Wheel: scroll sideways, or zoom with Ctrl.
    let hover = ui.input(|i| i.pointer.hover_pos()).filter(|q| area.contains(*q) && ui.ctx().layer_id_at(*q).is_none_or(|l| l == ui.layer_id()));
    if let Some(q) = hover {
        let (z, d) = ui.input(|i| (i.zoom_delta() as f64, i.smooth_scroll_delta()));
        if (z - 1.0).abs() > 1e-4 { view.zoom_at(area.min.x, q.x, z, w, dur); e.view = Some(view); }
        else if d.x != 0.0 || d.y != 0.0 { view.start -= (d.x + d.y) as f64 / view.pps; view.clamp(w, dur); e.view = Some(view); }
    }
    if e.player.playing && e.drag.is_none() && e.view.is_some() && view.follow(e.player.t, w, dur) { e.view = Some(view); }
    let x = |t: f64| view.x(area.min.x, t);

    // Lanes
    let note_items: Vec<(f64, f64)> = e.p.annotations.iter().map(|n| (n.start, n.end)).collect();
    let (note_row, mut note_rows) = tl::rows(&note_items);
    note_rows = note_rows.min(4);
    let mut y = area.min.y + RULER;
    let mut lane = |h: f32| { let r = Rect::from_min_max(pos2(area.min.x, y), pos2(area.max.x, y + h)); y += h + GAP; r };
    let rest = RULER + TICKS + ROW_H * (2 + note_rows) as f32 + GAP * 5.0 + 8.0;
    let clips = lane((area.height() - rest).clamp(CLIP_H, 110.0));
    let ticks = lane(TICKS);
    let zooms = lane(ROW_H);
    let notes = lane(ROW_H * note_rows as f32);
    let caps = lane(ROW_H);
    let bottom = y;
    let _ = bottom;
    let ruler = Rect::from_min_max(area.min, pos2(area.max.x, area.min.y + RULER - 2.0));

    // Empty space: scrub on the ruler, seek and deselect elsewhere.
    let bg = ui.interact(area, Id::unique("tl-bg"), Sense::click_and_drag());
    let at = |q: Pos2| view.t(area.min.x, q.x).clamp(0.0, dur);
    if let Some(q) = bg.interact_pointer_pos() {
        if bg.drag_started() || bg.clicked() { if !ui.input(|i| i.modifiers.ctrl) && ui.input(|i| i.pointer.press_origin()).is_none_or(|o| !ruler.contains(o)) { e.sel.clear(); e.show_sel = false; } }
        if bg.dragged() || bg.clicked() || bg.is_pointer_button_down_on() { e.player.playing = false; e.seek(at(q)); }
    }
    if bg.double_clicked() { if let Some(q) = bg.interact_pointer_pos() { if zooms.contains(q) { let s = e.p.to_source(at(q)).1; e.add_zoom(s, toasts); } } }

    for (r, c) in [(zooms, 0.5), (notes, 0.5), (caps, 0.5)] { p.rect_filled(r, 0, alpha(t.stage, c)); }
    let g = p.with_clip_rect(area);
    draw_ruler(&g, ruler, &view, area.min.x, dur);
    // Past the end
    let end_x = x(dur);
    if end_x < area.max.x { g.rect_filled(Rect::from_min_max(pos2(end_x, clips.min.y), pos2(area.max.x, caps.max.y)), 0, alpha(t.panel, 0.7)); }

    let mut ev = Acts::default();
    clip_track(e, ui, &g, clips, &view, area, &mut ev);
    input_ticks(e, &g, ticks, &view, area);
    // Zooms
    let zs = e.p.zooms.clone();
    for z in &zs {
        let sel = Sel::Zoom(z.id);
        let on = e.sel.contains(&sel);
        for (n, (o0, o1)) in tl::pieces(&e.p, z.start, z.end).into_iter().enumerate() {
            let r = Rect::from_min_max(pos2(x(o0), zooms.min.y + 2.0), pos2((x(o1) - 1.5).max(x(o0) + 3.0), zooms.max.y - 2.0));
            if !r.intersects(area) { continue; }
            let resp = item(ui, e, sel, r, n, true, &view, area, &mut ev);
            let h = ui.ctx().animate_bool_with_time(resp.id.with("h"), resp.hovered() || on, 0.12);
            let base = if t.dark { mix(t.panel, t.accent, if z.auto { 0.34 } else { 0.5 }) } else { mix(Color32::WHITE, t.accent, if z.auto { 0.45 } else { 0.7 }) };
            let fill = if z.enabled { mix(base, t.accent, h * 0.25) } else { t.control_hover };
            block(&g, r, fill, if on { Some(t.accent) } else { None });
            // The stretch where the camera is still moving in.
            if z.enabled && !z.instant && r.width() > 46.0 { let k = ((e.p.zoom.transition * view.pps) as f32).min(r.width() * 0.4); g.rect_filled(r.with_max_x(r.min.x + k), egui::CornerRadius { nw: 5, sw: 5, ne: 0, se: 0 }, alpha(t.accent, 0.16)); }
            let c = if z.enabled { t.text } else { t.text3 };
            let inner = r.intersect(area).shrink2(vec2(9.0, 0.0));
            let ic = match (z.enabled, z.focus) { (false, _) => Icon::EyeOff, (_, kc_core::ZoomFocus::FollowCursor) => Icon::Cursor, _ => Icon::Zoom };
            chip_label(&g, inner, ic, &format!("{:.1}×", z.scale), c);
            resp.context_menu(|ui| { ui.set_width(190.0); ui.spacing_mut().item_spacing.y = 1.0; zoom_menu(e, ui, z.id); });
        }
    }
    if zs.is_empty() { lane_hint(&g, zooms, "Double-click or press Z to add a zoom"); }
    // Annotations
    let ns = e.p.annotations.clone();
    for (i, n) in ns.iter().enumerate() {
        let sel = Sel::Note(n.id);
        let on = e.sel.contains(&sel);
        let row = note_row[i].min(note_rows - 1) as f32;
        for (k, (o0, o1)) in tl::pieces(&e.p, n.start, n.end).into_iter().enumerate() {
            let r = Rect::from_min_max(pos2(x(o0), notes.min.y + row * ROW_H + 2.0), pos2(x(o1).max(x(o0) + 3.0), notes.min.y + (row + 1.0) * ROW_H - 2.0));
            if !r.intersects(area) { continue; }
            let resp = item(ui, e, sel, r, k, true, &view, area, &mut ev);
            let h = ui.ctx().animate_bool_with_time(resp.id.with("h"), resp.hovered() || on, 0.12);
            block(&g, r, mix(if t.dark { mix(t.panel, t.note, 0.45) } else { mix(Color32::WHITE, t.note, 0.4) }, t.note, h * 0.25), if on { Some(t.accent) } else { None });
            let (name, ic) = NoteKind::of(&n.kind).info();
            let s = match &n.kind { kc_core::AnnotationKind::Text { text, .. } => text.replace('\n', " "), _ => name.to_owned() };
            chip_label(&g, r.intersect(area).shrink2(vec2(9.0, 0.0)), ic, &s, t.text);
            resp.context_menu(|ui| { ui.set_width(160.0); if menu_item(ui, Some(Icon::Trash), "Delete", "Del", false).clicked() { e.p.annotations.retain(|x| x.id != n.id); e.sel.clear(); e.touch(""); ui.close(); } });
        }
    }
    if ns.is_empty() { lane_hint(&g, notes, "Text, arrows, boxes and blur go here"); }
    // Captions
    let first = e.p.to_source(view.start).1;
    let last = e.p.to_source(view.t(area.min.x, area.max.x)).1;
    let (lo, hi) = (first.min(last), first.max(last));
    let ordered = e.p.clips.windows(2).all(|c| c[0].end <= c[1].start + 1e-6);
    let cs: Vec<(u64, f64, f64, String)> = e.p.captions.iter().filter(|c| !ordered || (c.end >= lo && c.start <= hi)).map(|c| (c.id, c.start, c.end, c.text.clone())).collect();
    for (id, s, en, text) in &cs {
        let sel = Sel::Caption(*id);
        let on = e.sel.contains(&sel);
        for (k, (o0, o1)) in tl::pieces(&e.p, *s, *en).into_iter().enumerate() {
            let r = Rect::from_min_max(pos2(x(o0), caps.min.y + 2.0), pos2((x(o1) - 1.0).max(x(o0) + 2.0), caps.max.y - 2.0));
            if !r.intersects(area) { continue; }
            let resp = item(ui, e, sel, r, k, true, &view, area, &mut ev);
            let h = ui.ctx().animate_bool_with_time(resp.id.with("h"), resp.hovered() || on, 0.12);
            let base = if t.dark { t.control } else { mix(t.control, t.text3, 0.22) };
            block(&g, r, mix(base, t.control_hover, h), if on { Some(t.accent) } else { None });
            let inner = r.intersect(area).shrink2(vec2(7.0, 0.0));
            if inner.width() > 14.0 { text_in(&g, inner, text, font(11.5), t.text); }
        }
    }
    if e.p.captions.is_empty() { lane_hint(&g, caps, "Captions appear here once you transcribe or import them"); }

    apply(e, ui, &view, area, ev, toasts);

    // Snap line, hover line, playhead
    if let Some(s) = e.snap_line { if let Some(o) = e.p.to_output(s) { g.vline(x(o), egui::Rangef::new(clips.min.y, caps.max.y), Stroke::new(1.0, t.accent)); } }
    if let Some(q) = hover { if e.drag.is_none() && !bg.is_pointer_button_down_on() && !ui.ctx().any_popup_open() { g.vline(q.x, egui::Rangef::new(ruler.min.y + 8.0, caps.max.y), Stroke::new(1.0, alpha(t.text3, 0.45))); } }
    let px = x(e.player.t);
    if px >= area.min.x - 8.0 {
        g.vline(px, egui::Rangef::new(ruler.min.y + 12.0, caps.max.y), Stroke::new(1.5, t.text));
        let h = pos2(px, ruler.min.y + 11.0);
        g.add(Shape::convex_polygon(vec![h + vec2(-5.5, -7.0), h + vec2(5.5, -7.0), h + vec2(5.5, 0.5), h + vec2(0.0, 6.0), h + vec2(-5.5, 0.5)], t.text, Stroke::NONE));
    }

    // Gutter
    p.rect_filled(full.with_max_x(area.min.x).with_min_y(full.min.y + 1.0), 0, t.panel);
    p.vline(area.min.x - 0.5, area.y_range(), Stroke::new(1.0, t.line));
    for (r, ic, n) in [(clips, Icon::Film, "Video"), (ticks, Icon::Cursor, "Input"), (zooms, Icon::Zoom, "Zoom"), (notes, Icon::Pencil, "Notes"), (caps, Icon::Captions, "Captions")] {
        let c = pos2(full.min.x + 20.0, if n == "Notes" { r.min.y + ROW_H / 2.0 } else { r.center().y });
        icons::at(&p, c, 15.0, ic, t.text3);
        p.text(c + vec2(14.0, 0.0), Align2::LEFT_CENTER, n, font(12.0), t.text2);
    }
    // Zoom control in the gutter's ruler corner
    let mut c = ui.new_child(egui::UiBuilder::new().id_salt("tlz").max_rect(Rect::from_min_max(full.min + vec2(10.0, 2.0), pos2(area.min.x - 6.0, area.min.y + RULER - 2.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
    c.spacing_mut().item_spacing.x = 0.0;
    let mut by = None;
    for (ic, n, f) in [(Icon::Minimize, "Zoom out", 1.0 / 1.6), (Icon::Plus, "Zoom in", 1.6)] { if btn("").icon(ic).ghost().h(22.0).w(26.0).tip(n, "Ctrl+Wheel").show(&mut c).clicked() { by = Some(f); } }
    if btn("").icon(Icon::Fit).ghost().h(22.0).w(26.0).tip("Fit to width", "Shift+F").show(&mut c).clicked() { e.view = None; }
    if let Some(f) = by { let c = if (area.min.x..area.max.x).contains(&px) { px } else { area.center().x }; view.zoom_at(area.min.x, c, f, w, dur); e.view = Some(view); }
    // Scroll thumb when zoomed in
    let vis = w as f64 / view.pps;
    if vis < dur { let k = |t: f64| area.min.x + (t / dur) as f32 * w; let r = Rect::from_min_max(pos2(k(view.start), full.max.y - 5.0), pos2(k((view.start + vis).min(dur)), full.max.y - 2.0)); p.rect_filled(r, 2, t.line_strong); }
}

fn draw_ruler(p: &Painter, r: Rect, v: &View, left: f32, dur: f64) {
    let t = t();
    let (step, minor) = tl::ruler_step(v.pps);
    let sub = step / minor as f64;
    let mut i = (v.start / sub).floor().max(0.0) as i64;
    loop {
        let s = i as f64 * sub;
        let x = v.x(left, s);
        if x > r.max.x || s > dur + 1e-6 { break; }
        let major = i % minor as i64 == 0;
        p.vline(x, egui::Rangef::new(r.max.y - if major { 7.0 } else { 4.0 }, r.max.y), Stroke::new(1.0, if major { t.text3 } else { t.line_strong }));
        if major { p.text(pos2(x + 4.0, r.min.y + 10.0), Align2::LEFT_CENTER, clock(s, step < 1.0), font(10.5), t.text3); }
        i += 1;
    }
}
fn block(p: &Painter, r: Rect, fill: Color32, outline: Option<Color32>) {
    p.rect_filled(r, 5, fill);
    if let Some(c) = outline { p.rect_stroke(r, 5, Stroke::new(1.5, if t().dark { c } else { t().accent_ink }), StrokeKind::Inside); }
}
fn lane_hint(p: &Painter, r: Rect, s: &str) { p.text(r.left_center() + vec2(12.0, 0.0), Align2::LEFT_CENTER, s, font(11.5), t().text3); }
fn chip_label(p: &Painter, r: Rect, ic: Icon, s: &str, c: Color32) {
    if r.width() < 10.0 { return; }
    icons::at(p, pos2(r.min.x + 6.0, r.center().y), 13.0, ic, c);
    if r.width() > 34.0 { text_in(p, r.with_min_x(r.min.x + 17.0), s, font(11.5), c); }
}

#[derive(Default)]
struct Acts { press: Option<(Sel, Part, Pos2)>, click: Option<(Sel, Pos2)>, release: bool }
/// Body and edge handles for one timeline item. Works for multi-piece items: the outer edges trim.
#[allow(clippy::too_many_arguments)]
fn item(ui: &Ui, e: &Editor, sel: Sel, r: Rect, n: usize, movable: bool, v: &View, area: Rect, out: &mut Acts) -> Response {
    let _ = v;
    let id = Id::unique(("tl", sel_key(sel), n));
    let vis = r.intersect(area);
    let body = ui.interact(vis, id, Sense::click_and_drag());
    let g = (r.width() * 0.25).clamp(3.0, 8.0);
    let mut edge = |part: Part, er: Rect| {
        let x = ui.interact(er.intersect(area), id.with(part as u8), Sense::click_and_drag()).on_hover_cursor(CursorIcon::ResizeHorizontal);
        if x.drag_started_by(egui::PointerButton::Primary) { if let Some(q) = ui.input(|i| i.pointer.press_origin()) { out.press = Some((sel, part, q)); } }
        if x.clicked() { if let Some(q) = x.interact_pointer_pos() { out.click = Some((sel, q)); } }
        if x.drag_stopped() { out.release = true; }
        if x.hovered() || x.dragged() { let c = if part == Part::L { r.min.x + 3.0 } else { r.max.x - 3.0 }; ui.painter().with_clip_rect(area).rect_filled(Rect::from_center_size(pos2(c, r.center().y), vec2(2.0, r.height() * 0.5)), 1, t().text); }
    };
    if r.min.x >= area.min.x - 8.0 { edge(Part::L, r.with_max_x(r.min.x + g)); }
    if r.max.x <= area.max.x + 8.0 { edge(Part::R, r.with_min_x(r.max.x - g)); }
    if body.drag_started_by(egui::PointerButton::Primary) && movable { if let Some(q) = ui.input(|i| i.pointer.press_origin()) { out.press = Some((sel, Part::Body, q)); } }
    if body.clicked() || body.secondary_clicked() { if let Some(q) = body.interact_pointer_pos() { out.click = Some((sel, q)); } }
    if body.drag_stopped() { out.release = true; }
    let _ = e;
    body
}
fn sel_key(s: Sel) -> (u8, u64) { match s { Sel::Clip(i) => (0, i), Sel::Zoom(i) => (1, i), Sel::Note(i) => (2, i), Sel::Caption(i) => (3, i) } }

fn clip_track(e: &mut Editor, ui: &mut Ui, g: &Painter, lane: Rect, v: &View, area: Rect, ev: &mut Acts) {
    let t = t();
    let spans = tl::clip_spans(&e.p);
    for &(i, o0, o1) in &spans {
        let c = e.p.clips[i].clone();
        let r = Rect::from_min_max(pos2(v.x(area.min.x, o0) + if i > 0 { 1.0 } else { 0.0 }, lane.min.y), pos2(v.x(area.min.x, o1) - 1.0, lane.max.y));
        if !r.intersects(area) || r.width() < 0.5 { continue; }
        let sel = Sel::Clip(c.id);
        let on = e.sel.contains(&sel);
        let resp = item(ui, e, sel, r, 0, false, v, area, ev);
        g.rect_filled(r, 6, t.clip);
        // Pictures
        let sound = e.p.recording.mic.is_some() || e.p.recording.system_audio.is_some();
        // Without sound the pictures get the whole track.
        let strip_h = if sound { (r.height() * 0.56).round() } else { r.height() };
        let pics = Rect::from_min_size(r.min + vec2(0.0, 0.0), vec2(r.width(), strip_h));
        let cg = g.with_clip_rect(r.shrink(0.5).intersect(area));
        if !e.media.strip.is_empty() {
            let s = e.media.strip[0].1.resolution_vec2();
            let tw = (strip_h * s.x / s.y.max(1.0)).max(8.0);
            let mut k = ((area.min.x - r.min.x) / tw).floor().max(0.0);
            loop {
                let x0 = r.min.x + k * tw;
                if x0 > r.max.x.min(area.max.x) { break; }
                let src = tl::src_in_clip(&e.p, i, v.t(area.min.x, x0 + tw / 2.0).min(o1));
                let n = e.media.strip.partition_point(|f| f.0 < src);
                let best = [n.saturating_sub(1), n.min(e.media.strip.len() - 1)].into_iter().min_by(|a, b| (e.media.strip[*a].0 - src).abs().total_cmp(&(e.media.strip[*b].0 - src).abs())).unwrap();
                let q = Rect::from_min_size(pos2(x0, pics.min.y), vec2(tw, strip_h)).intersect(pics);
                let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2((q.width() / tw).min(1.0), 1.0));
                let first = k == 0.0;
                let last = x0 + tw >= r.max.x;
                let cr = egui::CornerRadius { nw: if first { 6 } else { 0 }, ne: if last { 6 } else { 0 }, sw: 0, se: 0 };
                cg.add(egui::epaint::RectShape::filled(q, cr, if c.muted { Color32::from_gray(200) } else { Color32::WHITE }).with_texture(e.media.strip[best].1.id(), uv));
                k += 1.0;
            }
        }
        // Sound
        let wr = Rect::from_min_max(pos2(r.min.x, (r.min.y + strip_h + 2.0).min(r.max.y)), r.max - vec2(0.0, 2.0));
        if sound { wave(&cg, e, i, &c, wr.intersect(area), v, area.min.x, o0, o1); }
        let h = ui.ctx().animate_bool_with_time(resp.id.with("h"), resp.hovered(), 0.12);
        g.rect_stroke(r, 6, Stroke::new(if on { 2.0 } else { 1.0 }, if on { if t.dark { t.accent } else { t.accent_ink } } else { alpha(t.text, 0.08 + 0.2 * h) }), StrokeKind::Inside);
        // Badges
        let mut x = r.min.x.max(area.min.x) + 6.0;
        let mut badge = |s: &str, ic: Option<Icon>, strong: bool| {
            let gl = g.layout_no_wrap(s.to_owned(), bold(10.5), Color32::WHITE);
            let w = gl.size().x + if ic.is_some() { 15.0 } else { 0.0 } + 10.0;
            if x + w > r.max.x - 4.0 { return; }
            let b = Rect::from_min_size(pos2(x, r.min.y + 5.0), vec2(w, 17.0));
            g.rect_filled(b, 4, if strong { t.accent } else { Color32::from_black_alpha(165) });
            let c = if strong { t.on_accent } else { Color32::WHITE };
            let mut tx = b.min.x + 5.0;
            if let Some(ic) = ic { icons::at(g, pos2(tx + 5.0, b.center().y), 12.0, ic, c); tx += 15.0; }
            g.galley_with_override_text_color(pos2(tx, b.center().y - gl.size().y / 2.0), gl, c);
            x += w + 4.0;
        };
        if (c.speed - 1.0).abs() > 1e-3 { badge(&format!("{}×", (c.speed * 100.0).round() / 100.0), Some(Icon::Speed), true); }
        if c.muted { badge("Muted", Some(Icon::SpeakerOff), false); }
        resp.context_menu(|ui| { ui.set_width(200.0); ui.spacing_mut().item_spacing.y = 1.0; clip_menu(e, ui, c.id); });
    }
    // Cuts
    for w in spans.windows(2) {
        let (a, b) = (&e.p.clips[w[0].0], &e.p.clips[w[1].0]);
        if (a.end - b.start).abs() > 0.02 { let x = v.x(area.min.x, w[0].2); g.add(Shape::convex_polygon(vec![pos2(x - 4.0, lane.min.y - 3.0), pos2(x + 4.0, lane.min.y - 3.0), pos2(x, lane.min.y + 2.0)], t.text2, Stroke::NONE)); }
    }
}
#[allow(clippy::too_many_arguments)]
fn wave(p: &Painter, e: &Editor, i: usize, c: &kc_core::Clip, r: Rect, v: &View, left: f32, o0: f64, o1: f64) {
    let t = t();
    let (mic, sys) = (&e.media.mic, &e.media.system);
    if r.width() < 2.0 { return; }
    let col = if c.muted { alpha(t.clip_hi, 0.35) } else { t.clip_hi };
    if mic.is_empty() && sys.is_empty() { p.hline(r.x_range(), r.center().y, Stroke::new(1.0, alpha(t.clip_hi, 0.35))); return; }
    let mut m = egui::Mesh::default();
    let peak = |w: &[f32], off: f64, a: f64, b: f64| -> f32 { let k = WAVE_RATE as f64; let (x, y) = (((a + off) * k).floor().max(0.0) as usize, ((b + off) * k).ceil().max(0.0) as usize); w.get(x.min(w.len())..y.max(x + 1).min(w.len())).map(|s| s.iter().copied().fold(0.0, f32::max)).unwrap_or(0.0) };
    let step = 3.0;
    // Bars sit on a fixed grid so they do not crawl while scrolling.
    let mut k = ((r.min.x - v.x(left, 0.0)) / step).floor();
    loop {
        let x = v.x(left, 0.0) + k * step;
        if x > r.max.x { break; }
        let (ta, tb) = (v.t(left, x).clamp(o0, o1), v.t(left, x + step).clamp(o0, o1));
        let (sa, sb) = (tl::src_in_clip(&e.p, i, ta), tl::src_in_clip(&e.p, i, tb));
        let l = (peak(mic, e.p.recording.mic_offset, sa, sb) * e.p.audio.mic_gain).max(peak(sys, e.p.recording.system_offset, sa, sb) * e.p.audio.system_gain * 0.8);
        let h = (l.clamp(0.0, 1.0).sqrt() * r.height()).max(1.0);
        m.add_colored_rect(Rect::from_min_max(pos2(x, r.center().y - h / 2.0), pos2(x + 2.0, r.center().y + h / 2.0)), col);
        k += 1.0;
    }
    p.add(Shape::mesh(m));
}
fn input_ticks(e: &Editor, g: &Painter, r: Rect, v: &View, area: Rect) {
    let t = t();
    let c = r.center().y;
    g.hline(r.x_range(), c, Stroke::new(1.0, t.line));
    let put = |s: f64| e.p.to_output(s).map(|o| v.x(area.min.x, o)).filter(|x| *x >= area.min.x - 4.0 && *x <= area.max.x + 4.0);
    // Typing as a run of short strokes, clicks as dots, markers as diamonds.
    let mut last = f32::MIN;
    for k in &e.ev.keys { if let Some(x) = put(k.t) { if x - last < 2.5 { continue; } last = x; g.vline(x, egui::Rangef::new(c - if k.text_entry { 2.5 } else { 5.0 }, c + if k.text_entry { 2.5 } else { 5.0 }), Stroke::new(1.2, if k.text_entry { t.text3 } else { t.text2 })); } }
    for k in &e.ev.clicks { if let Some(x) = put(k.t) { g.circle(pos2(x, c), 3.4, t.text2, Stroke::new(1.5, t.panel)); } }
    for m in &e.ev.markers { if let Some(x) = put(*m) { let q = pos2(x, c); g.add(Shape::convex_polygon(vec![q + vec2(0.0, -6.0), q + vec2(5.0, 0.0), q + vec2(0.0, 6.0), q + vec2(-5.0, 0.0)], t.accent, Stroke::new(1.0, t.panel))); } }
}

fn clip_menu(e: &mut Editor, ui: &mut Ui, id: u64) {
    let Some(c) = e.p.clips.iter().find(|c| c.id == id).cloned() else { return };
    ui.horizontal(|ui| { ui.add_space(8.0); label(ui, "Speed"); });
    for s in [0.5, 1.0, 1.5, 2.0, 4.0, 8.0] { if menu_item(ui, None, &format!("{s}×"), "", (c.speed - s).abs() < 1e-3).clicked() { e.p.set_speed(id, s); e.touch(""); ui.close(); } }
    rule(ui);
    if menu_item(ui, Some(if c.muted { Icon::Speaker } else { Icon::SpeakerOff }), if c.muted { "Unmute" } else { "Mute" }, "", false).clicked() { if let Some(c) = e.p.clips.iter_mut().find(|c| c.id == id) { c.muted = !c.muted; } e.touch(""); ui.close(); }
    ui.add_enabled_ui(e.p.clips.len() > 1, |ui| if menu_item(ui, Some(Icon::Trash), "Delete", "Del", false).clicked() { e.p.delete_clip(id); e.sel.clear(); e.touch(""); ui.close(); });
}
fn zoom_menu(e: &mut Editor, ui: &mut Ui, id: u64) {
    let Some(i) = e.p.zooms.iter().position(|z| z.id == id) else { return };
    let z = e.p.zooms[i].clone();
    for s in [1.25, 1.5, 2.0, 2.5, 3.0] { if menu_item(ui, None, &format!("{s}×"), "", (z.scale - s).abs() < 0.01).clicked() { e.p.zooms[i].scale = s; e.p.zooms[i].auto = false; e.touch(""); ui.close(); } }
    rule(ui);
    if menu_item(ui, Some(if z.enabled { Icon::EyeOff } else { Icon::Eye }), if z.enabled { "Turn off" } else { "Turn on" }, "", false).clicked() { e.p.zooms[i].enabled = !z.enabled; e.p.zooms[i].auto = false; e.touch(""); ui.close(); }
    if menu_item(ui, Some(Icon::Trash), "Delete", "Del", false).clicked() { e.p.zooms.remove(i); e.sel.clear(); e.touch(""); ui.close(); }
}

fn apply(e: &mut Editor, ui: &Ui, v: &View, area: Rect, ev: Acts, toasts: &mut Toasts) {
    let _ = toasts;
    let (ctrl, shift) = ui.input(|i| (i.modifiers.ctrl, i.modifiers.shift));
    if let Some((s, q)) = ev.click {
        e.select(s, ctrl || shift);
        // Show what was clicked: jump into it if the playhead is elsewhere.
        let out = v.t(area.min.x, q.x);
        match s {
            Sel::Clip(_) => if !ctrl { e.seek(out) },
            _ => if let Some((a, b)) = range_of(e, s) { let src = e.src(); if src < a || src > b { let lead = if matches!(s, Sel::Zoom(_)) { e.p.zoom.transition } else { 0.35 }; let to = (a + lead).min((a + b) / 2.0); if let Some(o) = e.p.to_output(to) { e.seek(o); } } },
        }
    }
    if let Some((s, part, q)) = ev.press {
        if !e.sel.contains(&s) { e.select(s, ctrl); }
        e.player.playing = false;
        let group: Vec<Sel> = if part == Part::Body { e.sel.iter().copied().filter(|x| !matches!(x, Sel::Clip(_))).collect() } else { vec![s] };
        e.drag = Some(Drag { part, sel: s, grab: v.t(area.min.x, q.x), orig: group.iter().filter_map(|s| range_of(e, *s).map(|r| (*s, r.0, r.1))).collect(), moved: false });
    }
    if let (Some(d), Some(q)) = (e.drag.clone(), ui.input(|i| i.pointer.latest_pos())) {
        let out = v.t(area.min.x, q.x);
        let tol = 7.0 / v.pps;
        let free = ui.input(|i| i.modifiers.alt);
        let Some(&(_, a0, b0)) = d.orig.iter().find(|o| o.0 == d.sel) else { e.drag = None; return };
        let max = e.p.recording.duration;
        e.snap_line = None;
        let before = range_of(e, d.sel);
        if let Sel::Clip(id) = d.sel {
            let Some(i) = e.p.clips.iter().position(|c| c.id == id) else { e.drag = None; return };
            let sp = e.p.clips[i].speed.max(0.01);
            let dx = (out - d.grab) * sp;
            let marks: Vec<f64> = e.ev.clicks.iter().map(|c| c.t).chain([e.p.to_source(e.player.t).1]).collect();
            let sn = |t: f64| if free { (t, None) } else { tl::snap(t, &marks, tol * sp) };
            if d.part == Part::L {
                // Do not reach into footage the previous clip already shows.
                let lo = if i > 0 && e.p.clips[i - 1].end <= a0 + 1e-6 { e.p.clips[i - 1].end } else { 0.0 };
                let (t, hit) = sn(a0 + dx);
                set_range(e, d.sel, within(t, lo.min(a0), (b0 - MIN_LEN * sp.max(1.0)).max(a0)), b0);
                e.snap_line = hit;
            } else if d.part == Part::R {
                let hi = match e.p.clips.get(i + 1) { Some(n) if n.start >= b0 - 1e-6 => n.start, _ => max };
                let (t, hit) = sn(b0 + dx);
                set_range(e, d.sel, a0, within(t, (a0 + MIN_LEN * sp.max(1.0)).min(b0), hi.max(b0)));
                e.snap_line = hit;
            }
        } else {
            let dx = e.p.to_source(out).1 - e.p.to_source(d.grab).1;
            let mine = |s: Sel| d.orig.iter().any(|o| o.0 == s);
            let mut marks: Vec<f64> = e.ev.clicks.iter().map(|c| c.t).collect();
            marks.push(e.p.to_source(e.player.t).1);
            marks.extend(e.p.clips.iter().flat_map(|c| [c.start, c.end]));
            marks.extend(e.p.zooms.iter().filter(|z| !mine(Sel::Zoom(z.id))).flat_map(|z| [z.start, z.end]));
            marks.extend(e.p.annotations.iter().filter(|z| !mine(Sel::Note(z.id))).flat_map(|z| [z.start, z.end]));
            if free { marks.clear(); }
            // Zooms and captions may not overlap others on their track.
            let others: Vec<(f64, f64)> = match d.sel { Sel::Zoom(_) => e.p.zooms.iter().filter(|z| !mine(Sel::Zoom(z.id))).map(|z| (z.start, z.end)).collect(), Sel::Caption(_) => e.p.captions.iter().filter(|z| !mine(Sel::Caption(z.id))).map(|z| (z.start, z.end)).collect(), _ => vec![] };
            let mut items = others.clone();
            items.push((a0, b0));
            let (lo, hi) = tl::room(&items, items.len() - 1, max);
            match d.part {
                Part::L => { let (t, hit) = tl::snap(a0 + dx, &marks, tol); set_range(e, d.sel, within(t, lo.min(a0), (b0 - MIN_LEN).max(a0)), b0); e.snap_line = hit; }
                Part::R => { let (t, hit) = tl::snap(b0 + dx, &marks, tol); set_range(e, d.sel, a0, within(t, (a0 + MIN_LEN).min(b0), hi.max(b0))); e.snap_line = hit; }
                Part::Body if d.orig.len() == 1 => {
                    let (sh, hit) = tl::snap_range(a0 + dx, b0 + dx, &marks, tol);
                    let (x, y) = tl::slide_into(a0 + dx + sh, b0 + dx + sh, lo, hi);
                    // Follow the pointer into another gap on the same track when it fits there.
                    let (fx, fy) = tl::slide_into(a0 + dx, b0 + dx, 0.0, max);
                    let (x, y) = if (x - fx).abs() > (b0 - a0) * 0.6 && !others.iter().any(|o| fx < o.1 && o.0 < fy) { (fx, fy) } else { (x, y) };
                    set_range(e, d.sel, x, y);
                    e.snap_line = hit;
                }
                Part::Body => {
                    let (lo, hi) = d.orig.iter().fold((f64::MAX, 0.0f64), |m, o| (m.0.min(o.1), m.1.max(o.2)));
                    let dx = dx.clamp(-lo, max - hi);
                    let clash = d.orig.iter().any(|(s, a, b)| {
                        let (a, b) = (a + dx, b + dx);
                        match s { Sel::Zoom(_) => e.p.zooms.iter().any(|z| !mine(Sel::Zoom(z.id)) && a < z.end && z.start < b), Sel::Caption(_) => e.p.captions.iter().any(|z| !mine(Sel::Caption(z.id)) && a < z.end && z.start < b), _ => false }
                    });
                    if !clash { for (s, a, b) in &d.orig { set_range(e, *s, a + dx, b + dx); } }
                }
            }
        }
        if range_of(e, d.sel) != before {
            let key = match d.sel { Sel::Clip(_) => "clip.trim", _ => "item.move" };
            e.touch(key);
            if let Some(x) = &mut e.drag { x.moved = true; }
            if matches!(d.sel, Sel::Clip(_)) { let m = e.dur(); if e.player.t > m { e.seek(m); } }
        }
        // Keep going when the pointer reaches the side of the timeline.
        if e.view.is_some() && matches!(d.sel, Sel::Zoom(_) | Sel::Note(_) | Sel::Caption(_)) {
            let push = if q.x > area.max.x - 20.0 { 1.0 } else if q.x < area.min.x + 20.0 { -1.0 } else { 0.0 };
            if push != 0.0 { let mut n = *v; n.start += push * 8.0 / v.pps; n.clamp(area.width(), e.dur().max(0.05)); e.view = Some(n); ui.ctx().request_repaint(); }
        }
    }
    if ev.release || (e.drag.is_some() && !ui.input(|i| i.pointer.any_down())) {
        if e.drag.take().is_some_and(|d| d.moved) {
            let sorted = e.p.zooms.is_sorted_by(|a, b| a.start <= b.start) && e.p.captions.is_sorted_by(|a, b| a.start <= b.start);
            if !sorted { e.p.zooms.sort_by(|a, b| a.start.total_cmp(&b.start)); e.p.captions.sort_by(|a, b| a.start.total_cmp(&b.start)); e.hist.amend(&e.p); e.changed(ui.input(|i| i.time)); }
            e.hist.seal();
        }
        e.snap_line = None;
    }
}
