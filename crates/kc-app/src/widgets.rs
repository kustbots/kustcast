//! Kustcast's own controls. All are keyboard reachable, show a focus ring, and ease their hover/press states.
use crate::{icons::{self, Icon}, theme::{self, alpha, bold, font, mix, t, R, ROW}};
use eframe::egui::{self, epaint::text::TextWrapping, pos2, text::LayoutJob, vec2, Align2, Color32, CornerRadius, FontId, Id, Painter, Pos2, Rect, Response, Sense, Shape, Stroke, StrokeKind, Ui, Vec2, WidgetInfo, Role};
use std::sync::Arc;

pub struct Anim { pub hover: f32, pub press: f32, pub on: f32 }
/// Eased 0..1 states for a response.
pub fn anim(ui: &Ui, r: &Response, on: bool) -> Anim {
    let c = ui.ctx();
    let en = ui.is_enabled();
    Anim {
        hover: c.animate_bool_with_time(r.id.with("h"), en && (r.hovered() || r.dragged()), theme::ANIM),
        press: c.animate_bool_with_time(r.id.with("p"), en && r.is_pointer_button_down_on(), 0.08),
        on: c.animate_bool_with_time_and_easing(r.id.with("o"), on, 0.16, egui::emath::easing::cubic_out),
    }
}
pub fn focus_ring(ui: &Ui, r: &Response, rect: Rect, radius: u8) {
    // Only after keyboard navigation: a mouse click should not leave a ring behind.
    if r.has_focus() && !r.is_pointer_button_down_on() && ui.input(|i| !i.pointer.any_down()) {
        ui.painter().rect_stroke(rect.expand(2.0), CornerRadius::same(radius + 2), Stroke::new(1.5, t().accent_ink), StrokeKind::Outside);
    }
}
fn release_mouse_focus(r: &Response) { if r.clicked() && r.ctx.input(|i| i.pointer.any_released()) { r.surrender_focus(); } }

/// One line of text cut with an ellipsis to fit.
pub fn elide(p: &Painter, text: &str, f: FontId, color: Color32, width: f32) -> Arc<egui::Galley> {
    let mut j = LayoutJob::simple_singleline(text.to_owned(), f, color);
    j.wrap = TextWrapping { max_width: width.max(1.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    p.layout_job(j)
}
/// Left-aligned, vertically centred, elided text inside a rect.
pub fn text_in(p: &Painter, rect: Rect, text: &str, f: FontId, c: Color32) -> f32 {
    let g = elide(p, text, f, c, rect.width());
    let w = g.size().x;
    p.galley(pos2(rect.min.x, rect.center().y - g.size().y / 2.0), g, c);
    w
}
pub fn label(ui: &mut Ui, text: &str) -> Response { ui.label(egui::RichText::new(text).color(t().text2).font(font(12.5))) }
pub fn hint(ui: &mut Ui, text: &str) -> Response { ui.add(egui::Label::new(egui::RichText::new(text).color(t().text3).font(font(12.0))).wrap()) }
pub fn heading(ui: &mut Ui, text: &str) -> Response { ui.label(egui::RichText::new(text).color(t().text).font(bold(13.0))) }

/// Tooltip with an optional shortcut chip.
pub fn tip(r: Response, text: &str, shortcut: &str) -> Response {
    if text.is_empty() { return r; }
    r.on_hover_ui(|ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.label(egui::RichText::new(text).font(font(12.0)).color(t().text));
            if !shortcut.is_empty() { keycaps(ui, shortcut); }
        });
    })
}
/// "Ctrl+Z" drawn as key caps.
pub fn keycaps(ui: &mut Ui, s: &str) {
    ui.spacing_mut().item_spacing.x = 3.0;
    for k in s.split('+') {
        let g = ui.painter().layout_no_wrap(k.to_owned(), bold(11.0), t().text2);
        let (r, _) = ui.allocate_exact_size(vec2((g.size().x + 10.0).max(20.0), 19.0), Sense::hover());
        ui.painter().rect(r, 4, t().control, Stroke::new(1.0, t().line_strong), StrokeKind::Inside);
        ui.painter().galley(r.center() - g.size() / 2.0, g, t().text2);
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind { Primary, Secondary, Ghost, Danger, Record }
pub struct Btn<'a> { text: &'a str, icon: Option<Icon>, kind: Kind, h: f32, w: Option<f32>, tip: &'a str, key: &'a str, on: bool, trailing: Option<Icon> }
pub fn btn<'a>(text: &'a str) -> Btn<'a> { Btn { text, icon: None, kind: Kind::Secondary, h: ROW, w: None, tip: "", key: "", on: false, trailing: None } }
impl<'a> Btn<'a> {
    pub fn icon(mut self, i: Icon) -> Self { self.icon = Some(i); self }
    pub fn trailing(mut self, i: Icon) -> Self { self.trailing = Some(i); self }
    pub fn kind(mut self, k: Kind) -> Self { self.kind = k; self }
    pub fn primary(self) -> Self { self.kind(Kind::Primary) }
    pub fn ghost(self) -> Self { self.kind(Kind::Ghost) }
    pub fn h(mut self, h: f32) -> Self { self.h = h; self }
    pub fn w(mut self, w: f32) -> Self { self.w = Some(w); self }
    pub fn tip(mut self, s: &'a str, key: &'a str) -> Self { self.tip = s; self.key = key; self }
    pub fn on(mut self, on: bool) -> Self { self.on = on; self }
    pub fn show(self, ui: &mut Ui) -> Response {
        let t = t();
        let fs = if self.h >= 34.0 { 13.5 } else { 12.5 };
        let f = if self.kind == Kind::Ghost { font(fs) } else { bold(fs) };
        let isz = if self.h >= 34.0 { 18.0 } else { 16.0 };
        let g = ui.painter().layout_no_wrap(self.text.to_owned(), f, Color32::PLACEHOLDER);
        let has = !self.text.is_empty();
        let gap = if has { 7.0 } else { 0.0 };
        let mut w = g.size().x + if has { 22.0 } else { 0.0 };
        if self.icon.is_some() { w += isz + gap + if has { -3.0 } else { self.h - isz } }
        if self.trailing.is_some() { w += 14.0; }
        let (rect, r) = ui.allocate_exact_size(vec2(self.w.unwrap_or(w), self.h), Sense::click());
        let en = ui.is_enabled();
        r.widget_info(|| WidgetInfo::labeled(Role::Button, en, if has { self.text } else { self.tip }));
        if ui.is_rect_visible(rect) {
            let a = anim(ui, &r, self.on);
            let (bg, bgh, fg) = match self.kind {
                Kind::Primary => (t.accent, t.accent_hover, t.on_accent),
                Kind::Record => (t.rec, t.rec_hover, Color32::WHITE),
                Kind::Secondary => (t.control, t.control_hover, t.text),
                Kind::Danger => (alpha(t.rec, 0.14), alpha(t.rec, 0.24), if t.dark { mix(t.rec, Color32::WHITE, 0.25) } else { t.rec }),
                Kind::Ghost => (alpha(t.control_hover, 0.0), t.control_hover, mix(t.text2, t.text, a.hover)),
            };
            let bg = mix(bg, bgh, a.hover);
            let bg = mix(bg, if self.kind == Kind::Secondary || self.kind == Kind::Ghost { t.control_press } else { mix(bg, Color32::BLACK, 0.18) }, a.press);
            let bg = mix(bg, t.accent_soft, a.on);
            let fg = mix(fg, t.accent_ink, a.on);
            let k = if en { 1.0 } else { 0.4 };
            let p = ui.painter();
            p.rect_filled(rect, if self.h >= 34.0 { R + 1 } else { R }, alpha(bg, k));
            let inner = g.size().x + if self.icon.is_some() { isz + gap } else { 0.0 } + if self.trailing.is_some() { 14.0 } else { 0.0 };
            let mut x = rect.center().x - inner / 2.0;
            if let Some(i) = self.icon { icons::at(p, pos2(x + isz / 2.0, rect.center().y), isz, i, alpha(fg, k)); x += isz + gap; }
            let gw = g.size().x;
            p.galley_with_override_text_color(pos2(x, rect.center().y - g.size().y / 2.0), g, alpha(fg, k));
            if let Some(i) = self.trailing { icons::at(p, pos2(x + gw + 9.0, rect.center().y), 14.0, i, alpha(t.text3, k)); }
            focus_ring(ui, &r, rect, R);
        }
        release_mouse_focus(&r);
        let r = if en { r.on_hover_cursor(egui::CursorIcon::PointingHand) } else { r };
        tip(r, self.tip, self.key)
    }
}
/// Square ghost button with only an icon.
pub fn icon_btn(ui: &mut Ui, icon: Icon, text: &str, key: &str) -> Response { btn("").icon(icon).ghost().tip(text, key).show(ui) }

/// Label, track and editable value on one line. Double-click (or the value's own menu) returns to `default`.
pub struct Slider<'a> { label: &'a str, range: std::ops::RangeInclusive<f32>, default: f32, fmt: Box<dyn Fn(f32) -> String + 'a>, scale: f32, step: f32, label_w: f32, salt: u8 }
pub fn slider<'a>(label: &'a str, range: std::ops::RangeInclusive<f32>, default: f32) -> Slider<'a> {
    Slider { label, range, default, fmt: Box::new(|v| format!("{:.0}%", v * 100.0)), scale: 100.0, step: 0.01, label_w: 104.0, salt: 0 }
}
impl<'a> Slider<'a> {
    /// Show with a unit; `scale` converts to what is shown, `step` is in real units.
    pub fn unit(mut self, scale: f32, decimals: usize, unit: &'a str, step: f32) -> Self {
        self.fmt = Box::new(move |v| format!("{:.*}{}", decimals, v * scale, unit));
        self.scale = scale; self.step = step; self
    }
    /// Tell apart sliders that share a name.
    pub fn salt(mut self, n: u8) -> Self { self.salt = n; self }
    pub fn label_w(mut self, w: f32) -> Self { self.label_w = w; self }
    pub fn show(self, ui: &mut Ui, v: &mut f32) -> Response {
        let t = t();
        let w = ui.available_width();
        let (row, _) = ui.allocate_exact_size(vec2(w, ROW), Sense::hover());
        let val_w = 52.0;
        let lw = if self.label.is_empty() { 0.0 } else { self.label_w };
        let id = ui.scope_id().with(("slider", self.label, self.salt));
        let track = Rect::from_min_max(pos2(row.min.x + lw, row.min.y), pos2(row.max.x - val_w - 8.0, row.max.y));
        let val = Rect::from_min_max(pos2(row.max.x - val_w, row.min.y + 2.0), pos2(row.max.x, row.max.y - 2.0));
        let (lo, hi) = (*self.range.start(), *self.range.end());
        let mut r = ui.interact(track, id, Sense::click_and_drag());
        let before = *v;
        let snap = |x: f32| ((x / self.step).round() * self.step).clamp(lo, hi);
        if r.double_clicked() { *v = self.default; }
        else if r.dragged() || r.is_pointer_button_down_on() {
            if let Some(p) = r.interact_pointer_pos() {
                let k = ((p.x - track.min.x - 6.0) / (track.width() - 12.0)).clamp(0.0, 1.0);
                let mut x = snap(lo + k * (hi - lo));
                // Sticky default, so it is easy to land on.
                if (x - self.default).abs() < (hi - lo) * 0.012 { x = self.default; }
                *v = x;
            }
        }
        if r.has_focus() {
            ui.memory_mut(|m| m.set_focus_lock_filter(id, egui::EventFilter { horizontal_arrows: true, ..Default::default() }));
            let big = ui.input(|i| i.modifiers.shift);
            let d = (self.step * if big { 10.0 } else { 1.0 }).max((hi - lo) * 0.005);
            if ui.input(|i| i.key_pressed(egui::Key::ArrowLeft)) { *v = snap(*v - d); }
            if ui.input(|i| i.key_pressed(egui::Key::ArrowRight)) { *v = snap(*v + d); }
        }
        release_mouse_focus(&r);
        // Value: click to type.
        let eid = id.with("edit");
        let mut editing: Option<String> = ui.data(|d| d.get_temp(eid));
        let vr = ui.interact(val, id.with("val"), if editing.is_some() { Sense::hover() } else { Sense::click() });
        if vr.clicked() { editing = Some(format!("{}", ((*v * self.scale) * 100.0).round() / 100.0)); ui.memory_mut(|m| m.request_focus(eid.with("t"))); }
        let a = anim(ui, &r, false);
        let va = anim(ui, &vr, false);
        let p = ui.painter().clone();
        let k = if ui.is_enabled() { 1.0 } else { 0.4 };
        if lw > 0.0 { text_in(&p, Rect::from_min_size(row.min, vec2(lw - 8.0, ROW)), self.label, font(12.5), alpha(t.text2, k)); }
        let y = track.center().y;
        let x0 = track.min.x + 6.0;
        let x1 = track.max.x - 6.0;
        let pos = |x: f32| egui::lerp(x0..=x1, ((x - lo) / (hi - lo)).clamp(0.0, 1.0));
        let rail = |a: f32, b: f32| Rect::from_min_max(pos2(a, y - 1.5), pos2(b, y + 1.5));
        p.rect_filled(rail(x0, x1), 2, alpha(t.line_strong, k));
        // Centre-origin sliders fill from zero.
        let origin = if lo < 0.0 && hi > 0.0 { pos(0.0) } else { x0 };
        let kx = pos(*v);
        p.rect_filled(rail(origin.min(kx), origin.max(kx)), 2, alpha(mix(t.text2, t.accent, if t.dark { 0.75 + 0.25 * a.hover } else { 0.9 }), k));
        let dx = pos(self.default);
        if (dx - kx).abs() > 7.0 { p.circle_filled(pos2(dx, y), 1.6, alpha(t.text3, k)); }
        p.circle(pos2(kx, y), 5.5 + a.hover * 0.8 + a.press * 0.4, if t.dark { t.text } else { Color32::WHITE }, Stroke::new(if t.dark { 0.0 } else { 1.0 }, t.line_strong));
        if let Some(mut s) = editing {
            let te = ui.put(val, egui::TextEdit::singleline(&mut s).id(eid.with("t")).font(font(12.0)).align(egui::Align2::RIGHT_CENTER).margin(egui::Margin::symmetric(5, 3)));
            if te.lost_focus() {
                if !ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    let num: String = s.chars().filter(|c| c.is_ascii_digit() || *c == '.' || *c == '-').collect();
                    if let Ok(x) = num.parse::<f32>() { *v = (x / self.scale).clamp(lo, hi); }
                }
                ui.data_mut(|d| d.remove::<String>(eid));
            } else { ui.data_mut(|d| d.insert_temp(eid, s)); }
        } else {
            if va.hover > 0.0 { p.rect_filled(val, 4, alpha(t.control_hover, va.hover)); }
            p.text(val.right_center() - vec2(5.0, 0.0), Align2::RIGHT_CENTER, (self.fmt)(*v), font(12.0), alpha(t.text, k));
        }
        focus_ring(ui, &r, track.shrink2(vec2(0.0, 6.0)), 4);
        if *v != before { r.mark_changed(); }
        r.widget_info(|| WidgetInfo::slider(true, *v as f64, self.label));
        r.on_hover_cursor(egui::CursorIcon::ResizeHorizontal)
    }
}
/// Same slider for f64 fields.
pub fn slider64(ui: &mut Ui, s: Slider, v: &mut f64) -> Response { let mut x = *v as f32; let r = s.show(ui, &mut x); if r.changed() { *v = x as f64; } r }

pub fn switch(ui: &mut Ui, on: &mut bool, name: &str) -> Response {
    let t = t();
    let (rect, mut r) = ui.allocate_exact_size(vec2(32.0, 18.0), Sense::click());
    if r.clicked() { *on = !*on; r.mark_changed(); }
    let a = anim(ui, &r, *on);
    let k = if ui.is_enabled() { 1.0 } else { 0.4 };
    let off = mix(t.line_strong, t.text3, a.hover * 0.5);
    ui.painter().rect_filled(rect, 9, alpha(mix(off, mix(t.accent, t.accent_hover, a.hover), a.on), k));
    let x = egui::lerp(rect.min.x + 9.0..=rect.max.x - 9.0, a.on);
    ui.painter().circle_filled(pos2(x, rect.center().y), 6.3, alpha(mix(Color32::WHITE, if t.dark { t.on_accent } else { Color32::WHITE }, a.on), k));
    focus_ring(ui, &r, rect, 9);
    release_mouse_focus(&r);
    let o = *on;
    r.widget_info(|| WidgetInfo::selected(Role::CheckBox, true, o, name));
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
}
/// Label on the left, switch on the right; the whole row is clickable.
pub fn toggle(ui: &mut Ui, label: &str, on: &mut bool) -> Response {
    let (row, rr) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
    let k = if ui.is_enabled() { 1.0 } else { 0.4 };
    text_in(ui.painter(), row.with_max_x(row.max.x - 40.0), label, font(12.5), alpha(t().text2, k));
    let mut c = ui.new_child(egui::UiBuilder::new().id_salt(("tg", label)).max_rect(Rect::from_min_size(pos2(row.max.x - 32.0, row.center().y - 9.0), vec2(32.0, 18.0))));
    let mut r = switch(&mut c, on, label);
    if rr.clicked() && !r.clicked() { *on = !*on; r.mark_changed(); }
    r
}

/// Segmented control filling the width.
pub fn segmented<T: PartialEq + Copy>(ui: &mut Ui, id: &str, v: &mut T, opts: &[(T, &str)]) -> bool { segmented_h(ui, id, v, opts, ROW) }
pub fn segmented_h<T: PartialEq + Copy>(ui: &mut Ui, id: &str, v: &mut T, opts: &[(T, &str)], h: f32) -> bool {
    let t = t();
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
    let p = ui.painter().clone();
    p.rect_filled(rect, R, t.control);
    let n = opts.len() as f32;
    let w = (rect.width() - 4.0) / n;
    let sel = opts.iter().position(|o| o.0 == *v);
    let id = ui.scope_id().with(id);
    let mut changed = false;
    if let Some(i) = sel {
        let x = ui.ctx().animate_value_with_time(id.with("x"), i as f32, 0.15);
        let r = Rect::from_min_size(rect.min + vec2(2.0 + x * w, 2.0), vec2(w, h - 4.0));
        p.rect(r, 4, if t.dark { t.control_press.lerp_to_gamma(t.line_strong, 0.9) } else { Color32::WHITE }, Stroke::new(if t.dark { 0.0 } else { 1.0 }, t.line), StrokeKind::Inside);
    }
    for (i, (val, name)) in opts.iter().enumerate() {
        let r = Rect::from_min_size(rect.min + vec2(2.0 + i as f32 * w, 2.0), vec2(w, h - 4.0));
        let resp = ui.interact(r, id.with(i), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        if resp.clicked() && *val != *v { *v = *val; changed = true; }
        release_mouse_focus(&resp);
        let a = anim(ui, &resp, sel == Some(i));
        let c = mix(mix(t.text2, t.text, a.hover), t.text, a.on);
        let g = elide(&p, name, if sel == Some(i) { bold(12.0) } else { font(12.0) }, c, w - 6.0);
        p.galley(r.center() - g.size() / 2.0, g, c);
        focus_ring(ui, &resp, r, 4);
        resp.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, sel == Some(i), *name));
    }
    changed
}
/// Label above or beside a control.
pub fn field<R>(ui: &mut Ui, name: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let (r, _) = ui.allocate_exact_size(vec2(104.0, ROW), Sense::hover());
        text_in(ui.painter(), r.with_max_x(r.max.x - 8.0), name, font(12.5), t().text2);
        ui.spacing_mut().item_spacing.x = 6.0;
        add(ui)
    }).inner
}

/// Button that opens a list. Returns true on change.
pub fn dropdown<T: PartialEq + Clone>(ui: &mut Ui, id: &str, v: &mut T, opts: &[(T, String)], width: f32) -> bool {
    let t = t();
    let cur = opts.iter().find(|o| o.0 == *v).map(|o| o.1.as_str()).unwrap_or("Choose…");
    let (rect, r) = ui.allocate_exact_size(vec2(width, ROW), Sense::click());
    let pid = ui.scope_id().with(("dd", id));
    let open = egui::Popup::is_id_open(ui.ctx(), pid);
    let a = anim(ui, &r, open);
    let p = ui.painter();
    p.rect_filled(rect, R, mix(t.control, t.control_hover, a.hover.max(a.on)));
    text_in(p, rect.shrink2(vec2(10.0, 0.0)).with_max_x(rect.max.x - 24.0), cur, font(12.5), t.text);
    icons::at(p, pos2(rect.max.x - 14.0, rect.center().y), 14.0, Icon::ChevronDown, t.text3);
    focus_ring(ui, &r, rect, R);
    r.widget_info(|| WidgetInfo::labeled(Role::ComboBox, true, cur));
    let mut changed = false;
    popover(&r, pid, width.max(120.0), |ui| {
        ui.spacing_mut().item_spacing.y = 1.0;
        for (val, name) in opts { if menu_item(ui, None, name, "", *val == *v).clicked() { *v = val.clone(); changed = true; } }
    });
    release_mouse_focus(&r);
    changed
}
pub fn menu_item(ui: &mut Ui, icon: Option<Icon>, text: &str, key: &str, on: bool) -> Response {
    let t = t();
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
    let a = anim(ui, &r, on);
    let p = ui.painter();
    let hov = if r.has_focus() { 1.0 } else { a.hover };
    if hov > 0.0 { p.rect_filled(rect, 5, alpha(t.control_hover, hov)); }
    let mut x = rect.min.x + 8.0;
    if let Some(i) = icon { icons::at(p, pos2(x + 8.0, rect.center().y), 16.0, i, if on { t.accent_ink } else { t.text2 }); x += 25.0; }
    let k = if ui.is_enabled() { 1.0 } else { 0.4 };
    text_in(p, Rect::from_min_max(pos2(x, rect.min.y), pos2(rect.max.x - 24.0, rect.max.y)), text, font(12.5), alpha(t.text, k));
    if on { icons::at(p, pos2(rect.max.x - 14.0, rect.center().y), 14.0, Icon::Check, t.accent_ink); }
    else if !key.is_empty() { p.text(pos2(rect.max.x - 8.0, rect.center().y), Align2::RIGHT_CENTER, key, font(11.5), t.text3); }
    r.widget_info(|| WidgetInfo::labeled(Role::Button, true, text));
    r
}
pub fn popover<R>(anchor: &Response, id: Id, width: f32, add: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    let t = t();
    egui::Popup::from_toggle_button_response(anchor).id(id).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).gap(6.0)
        .frame(egui::Frame::new().fill(t.raised).stroke(Stroke::new(1.0, t.line_strong)).corner_radius(8).inner_margin(6).shadow(anchor.ctx.global_style().visuals.popup_shadow))
        .show(|ui| { ui.set_width(width); add(ui) }).map(|r| r.inner)
}
/// Menu-like popover: any click inside closes it.
pub fn menu<R>(anchor: &Response, id: Id, width: f32, add: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    let had = egui::Popup::is_id_open(&anchor.ctx, id);
    let r = popover(anchor, id, width, |ui| { let r = add(ui); (r, ui.min_rect()) });
    r.map(|(r, rect)| {
        if had && anchor.ctx.input(|i| i.pointer.primary_clicked()) && anchor.ctx.pointer_interact_pos().is_some_and(|p| rect.contains(p)) { egui::Popup::close_id(&anchor.ctx, id); }
        r
    })
}

pub fn to32(c: [f32; 4]) -> Color32 { let b = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8; Color32::from_rgba_unmultiplied(b(c[0]), b(c[1]), b(c[2]), b(c[3])) }
pub fn checker(p: &Painter, rect: Rect, cell: f32, radius: u8) {
    let t = t();
    let (a, b) = if t.dark { (Color32::from_gray(38), Color32::from_gray(52)) } else { (Color32::from_gray(232), Color32::from_gray(212)) };
    p.rect_filled(rect, radius, a);
    let p = p.with_clip_rect(rect.intersect(p.clip_rect()));
    let inset = rect.shrink(radius as f32 * 0.3);
    let (nx, ny) = ((rect.width() / cell).ceil() as i32, (rect.height() / cell).ceil() as i32);
    for y in 0..ny { for x in 0..nx { if (x + y) % 2 == 0 { p.rect_filled(Rect::from_min_size(rect.min + vec2(x as f32, y as f32) * cell, Vec2::splat(cell)).intersect(inset), 0, b); } } }
}
const QUICK: [[u8; 3]; 14] = [[255, 255, 255], [170, 174, 182], [92, 96, 104], [20, 21, 24], [244, 179, 44], [242, 118, 46], [226, 64, 58], [222, 82, 132], [66, 128, 232], [44, 168, 204], [38, 158, 140], [84, 176, 88], [150, 120, 86], [34, 52, 84]];
/// Colour well with a popover: quick swatches, a field and hex entry.
pub fn swatch(ui: &mut Ui, id: impl std::hash::Hash + std::fmt::Debug + Copy, c: &mut [f32; 4], with_alpha: bool) -> bool {
    let t = t();
    let (rect, r) = ui.allocate_exact_size(vec2(28.0, 22.0), Sense::click());
    let p = ui.painter();
    if c[3] < 0.99 { checker(p, rect, 5.5, 5); }
    p.rect(rect, 5, to32(*c), Stroke::new(1.0, if t.dark { Color32::from_white_alpha(50) } else { Color32::from_black_alpha(46) }), StrokeKind::Inside);
    focus_ring(ui, &r, rect, 5);
    r.widget_info(|| WidgetInfo::labeled(Role::ColorWell, true, "Colour"));
    release_mouse_focus(&r);
    let pid = ui.scope_id().with(("sw", id));
    let mut changed = false;
    popover(&r, pid, 212.0, |ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        ui.horizontal_wrapped(|ui| {
            for q in QUICK {
                let (r0, rr) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::click());
                let col = Color32::from_rgb(q[0], q[1], q[2]);
                let a = anim(ui, &rr, false);
                ui.painter().rect(r0.shrink(1.0 - a.hover), 5, col, Stroke::new(1.0, alpha(t.text3, 0.5)), StrokeKind::Inside);
                if rr.clicked() { *c = [q[0] as f32 / 255.0, q[1] as f32 / 255.0, q[2] as f32 / 255.0, c[3].max(0.05)]; changed = true; }
            }
        });
        let mut h: egui::ecolor::Hsva = egui::ecolor::Hsva::from_srgba_unmultiplied(to32(*c).to_srgba_unmultiplied());
        // Keep the hue while the colour is grey.
        let hid = pid.with("hue");
        if h.s < 0.01 || h.v < 0.01 { if let Some(x) = ui.data(|d| d.get_temp::<f32>(hid)) { h.h = x; } }
        if hsv_field(ui, pid, &mut h) { ui.data_mut(|d| d.insert_temp(hid, h.h)); let a = c[3]; let s = h.to_srgba_unmultiplied(); *c = [s[0] as f32 / 255.0, s[1] as f32 / 255.0, s[2] as f32 / 255.0, a]; changed = true; }
        if with_alpha { changed |= slider("Opacity", 0.0..=1.0, 1.0).label_w(56.0).show(ui, &mut c[3]).changed(); }
        ui.horizontal(|ui| {
            label(ui, "Hex");
            let hexid = pid.with("hex");
            let cur = { let s = to32([c[0], c[1], c[2], 1.0]); format!("#{:02X}{:02X}{:02X}", s.r(), s.g(), s.b()) };
            let mut s: String = ui.data(|d| d.get_temp(hexid)).unwrap_or(cur.clone());
            let e = ui.add(egui::TextEdit::singleline(&mut s).font(theme::mono(12.0)).desired_width(90.0).margin(egui::Margin::symmetric(8, 5)));
            if e.changed() {
                let d = s.trim_start_matches('#');
                if d.len() == 6 { if let Ok(n) = u32::from_str_radix(d, 16) { *c = [(n >> 16 & 255) as f32 / 255.0, (n >> 8 & 255) as f32 / 255.0, (n & 255) as f32 / 255.0, c[3]]; changed = true; } }
            }
            if e.has_focus() { ui.data_mut(|d| d.insert_temp(hexid, s)); } else { ui.data_mut(|d| d.remove::<String>(hexid)); }
        });
    });
    changed
}
fn hsv_field(ui: &mut Ui, id: Id, h: &mut egui::ecolor::Hsva) -> bool {
    use egui::ecolor::Hsva;
    let mut ch = false;
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 116.0), Sense::click_and_drag());
    let n = 16;
    let mut m = egui::Mesh::default();
    for y in 0..=n { for x in 0..=n {
        let (s, v) = (x as f32 / n as f32, 1.0 - y as f32 / n as f32);
        m.colored_vertex(pos2(r.min.x + s * r.width(), r.min.y + (1.0 - v) * r.height()), Hsva::new(h.h, s, v, 1.0).into());
    } }
    for y in 0..n { for x in 0..n { let i = (y * (n + 1) + x) as u32; let d = n as u32 + 1; m.add_triangle(i, i + 1, i + d); m.add_triangle(i + 1, i + d + 1, i + d); } }
    ui.painter().add(Shape::mesh(m));
    ui.painter().rect_stroke(r.expand(1.0), 5, Stroke::new(2.0, t().raised), StrokeKind::Middle);
    if let Some(p) = resp.interact_pointer_pos() { h.s = ((p.x - r.min.x) / r.width()).clamp(0.0, 1.0); h.v = 1.0 - ((p.y - r.min.y) / r.height()).clamp(0.0, 1.0); ch = true; }
    let kp = pos2(r.min.x + h.s * r.width(), r.max.y - h.v * r.height());
    ui.painter().circle(kp, 6.0, Hsva::new(h.h, h.s, h.v, 1.0), Stroke::new(2.0, Color32::WHITE));
    let (b, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 14.0), Sense::click_and_drag());
    let _ = id;
    let mut m = egui::Mesh::default();
    for i in 0..=24 { let k = i as f32 / 24.0; let c: Color32 = Hsva::new(k, 0.9, 0.95, 1.0).into(); let x = b.min.x + k * b.width(); m.colored_vertex(pos2(x, b.min.y + 3.0), c); m.colored_vertex(pos2(x, b.max.y - 3.0), c); if i > 0 { let j = i * 2; m.add_triangle(j - 2, j - 1, j); m.add_triangle(j - 1, j, j + 1); } }
    ui.painter().add(Shape::mesh(m));
    if let Some(p) = resp.interact_pointer_pos() { h.h = ((p.x - b.min.x) / b.width()).clamp(0.0, 0.999); ch = true; }
    ui.painter().circle(pos2(b.min.x + h.h * b.width(), b.center().y), 6.0, Hsva::new(h.h, 0.9, 0.95, 1.0), Stroke::new(2.0, Color32::WHITE));
    ch
}

/// Selectable tile with custom art and a caption under it.
pub fn tile(ui: &mut Ui, size: Vec2, name: &str, on: bool, art: impl FnOnce(&Painter, Rect, &Response)) -> Response {
    let t = t();
    let cap = if name.is_empty() { 0.0 } else { 18.0 };
    let (rect, r) = ui.allocate_exact_size(size + vec2(0.0, cap), Sense::click());
    let a = anim(ui, &r, on);
    let box_ = Rect::from_min_size(rect.min, size);
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        p.rect_filled(box_, R, mix(t.control, t.control_hover, a.hover));
        art(&p.with_clip_rect(box_.intersect(p.clip_rect())), box_, &r);
        if a.on > 0.0 { p.rect_stroke(box_, R, Stroke::new(2.0, alpha(t.accent, a.on)), StrokeKind::Inside); }
        if cap > 0.0 { let g = elide(p, name, font(11.0), t.text2, size.x); let c = mix(t.text2, t.text, a.on.max(a.hover)); p.galley_with_override_text_color(pos2(rect.center().x - g.size().x / 2.0, box_.max.y + 3.0), g, c); }
        focus_ring(ui, &r, box_, R);
    }
    release_mouse_focus(&r);
    r.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, on, name));
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
}
/// Size of `n` equal tiles across the available width.
pub fn cols(ui: &Ui, n: usize, gap: f32) -> f32 { ((ui.available_width() - gap * (n as f32 - 1.0)) / n as f32).floor() }

pub fn input(ui: &mut Ui, s: &mut String, hint: &str, width: f32) -> Response {
    let r = ui.add(egui::TextEdit::singleline(s).hint_text(egui::RichText::new(hint).color(t().text3)).font(font(12.5)).desired_width(width).margin(egui::Margin::symmetric(9, 6)));
    if r.has_focus() { ui.painter().rect_stroke(r.rect, R, Stroke::new(1.5, t().accent_ink), StrokeKind::Inside); }
    r
}
pub fn progress(ui: &mut Ui, f: f32, h: f32) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
    bar(ui.painter(), r, f);
}
pub fn bar(p: &Painter, r: Rect, f: f32) {
    let rad = (r.height() / 2.0) as u8;
    p.rect_filled(r, rad, t().line_strong);
    if f > 0.0 { p.rect_filled(r.with_max_x(r.min.x + (r.width() * f.clamp(0.0, 1.0)).max(r.height())), rad, t().accent); }
}
/// Segmented level meter, 0..1 input level.
pub fn meter(p: &Painter, r: Rect, level: f32) {
    let n = ((r.width() + 2.0) / 5.0).floor().max(1.0) as i32;
    let db = (20.0 * level.max(1e-4).log10() / 48.0 + 1.0).clamp(0.0, 1.0);
    for i in 0..n {
        let k = i as f32 / n as f32;
        let c = if k > 0.9 { t().rec } else if k > 0.72 { t().accent } else { t().ok };
        p.rect_filled(Rect::from_min_size(pos2(r.min.x + i as f32 * 5.0, r.min.y), vec2(3.0, r.height())), 1, if k < db { c } else { t().line_strong });
    }
}
pub fn spinner(ui: &Ui, c: Pos2, r: f32, col: Color32) {
    let tm = ui.input(|i| i.time) as f32 * 5.0;
    let pts = (0..=20).map(|i| { let a = tm + i as f32 / 20.0 * 4.2; c + vec2(a.cos(), a.sin()) * r }).collect();
    ui.painter().add(Shape::line(pts, Stroke::new(1.8, col)));
    ui.ctx().request_repaint();
}
/// Section title inside the inspector, with space above and an optional reset.
pub fn section(ui: &mut Ui, name: &str, reset: bool) -> bool {
    if ui.min_rect().height() > 8.0 { ui.add_space(10.0); }
    let mut hit = false;
    ui.horizontal(|ui| {
        ui.set_height(24.0);
        heading(ui, name);
        if reset { ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| { hit = btn("").icon(Icon::Reset).ghost().h(22.0).w(24.0).tip("Reset to default", "").show(ui).clicked(); }); }
    });
    hit
}
pub fn rule(ui: &mut Ui) {
    ui.add_space(8.0);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(r, 0, t().line);
    ui.add_space(4.0);
}

pub enum Ask { Yes, No, Waiting }
/// Small centred dialog on a dimmed backdrop.
pub fn confirm(ctx: &egui::Context, title: &str, body: &str, yes: &str, danger: bool) -> Ask {
    let mut out = Ask::Waiting;
    let m = egui::Modal::new(Id::unique("confirm")).backdrop_color(Color32::from_black_alpha(130)).frame(sheet_frame()).show(ctx, |ui| {
        ui.set_width(340.0);
        ui.label(egui::RichText::new(title).font(bold(15.0)).color(t().text));
        ui.add_space(2.0);
        ui.add(egui::Label::new(egui::RichText::new(body).font(font(13.0)).color(t().text2)).wrap());
        ui.add_space(12.0);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if btn(yes).kind(if danger { Kind::Record } else { Kind::Primary }).h(32.0).show(ui).clicked() { out = Ask::Yes; }
            if btn("Cancel").h(32.0).show(ui).clicked() { out = Ask::No; }
        });
    });
    if m.should_close() { out = Ask::No; }
    if ctx.input(|i| i.key_pressed(egui::Key::Enter)) { out = Ask::Yes; }
    out
}
pub fn sheet_frame() -> egui::Frame { egui::Frame::new().fill(t().raised).stroke(Stroke::new(1.0, t().line_strong)).corner_radius(theme::R_LG).inner_margin(20).shadow(egui::Shadow { offset: [0, 16], blur: 48, spread: 0, color: Color32::from_black_alpha(if t().dark { 150 } else { 60 }) }) }

#[derive(Clone, Copy, PartialEq)]
pub enum Tone { Info, Good, Bad }
pub struct Toast { pub text: String, pub tone: Tone, pub born: f64, pub life: f64 }
#[derive(Default)]
pub struct Toasts { pub items: Vec<Toast>, pending: Vec<(String, Tone)> }
impl Toasts {
    #[cfg(test)]
    pub fn texts(&self) -> Vec<&str> { self.items.iter().map(|t| t.text.as_str()).collect() }
    pub fn add(&mut self, tone: Tone, s: impl Into<String>) {
        let s = s.into();
        if tone == Tone::Bad { log::warn!("{s}"); }
        if self.items.iter().any(|t| t.text == s) || self.pending.iter().any(|t| t.0 == s) { return; }
        self.pending.push((s, tone));
    }
    pub fn show(&mut self, ctx: &egui::Context) {
        let now = ctx.time();
        for (text, tone) in self.pending.drain(..) { self.items.push(Toast { tone, born: now, life: (text.chars().count() as f64 / 13.0).clamp(if tone == Tone::Bad { 9.0 } else { 3.5 }, 20.0), text }); }
        self.items.retain(|x| now < x.born + x.life);
        if self.items.len() > 4 { self.items.remove(0); }
        if self.items.is_empty() { return; }
        let mut y = ctx.content_rect().max.y - 20.0;
        let mut kill = None;
        for (i, x) in self.items.iter().enumerate().rev() {
            let age = (now - x.born) as f32;
            let left = (x.born + x.life - now) as f32;
            let k = (age / 0.16).min(left / 0.2).clamp(0.0, 1.0);
            let k = 1.0 - (1.0 - k).powi(3);
            let r = egui::Area::new(Id::unique(("toast", x.born.to_bits(), i))).order(egui::Order::Tooltip).pivot(Align2::CENTER_BOTTOM)
                .fixed_pos(pos2(ctx.content_rect().center().x, y + (1.0 - k) * 10.0)).show(ctx, |ui| {
                    ui.set_opacity(k);
                    egui::Frame::new().fill(t().raised).stroke(Stroke::new(1.0, t().line_strong)).corner_radius(8).inner_margin(egui::Margin { left: 12, right: 6, top: 6, bottom: 6 }).shadow(ctx.global_style().visuals.popup_shadow).show(ui, |ui| {
                        ui.set_max_width(460.0);
                        ui.horizontal(|ui| {
                            let (ic, c) = match x.tone { Tone::Info => (Icon::Info, t().text2), Tone::Good => (Icon::Check, t().ok), Tone::Bad => (Icon::Warn, t().rec) };
                            let (ir, _) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
                            icons::at(ui.painter(), ir.center(), 17.0, ic, c);
                            ui.add(egui::Label::new(egui::RichText::new(&x.text).font(font(12.5)).color(t().text)).wrap());
                            if btn("").icon(Icon::Close).ghost().h(24.0).w(24.0).tip("Dismiss", "").show(ui).clicked() { kill = Some(i); }
                        });
                    });
                }).response;
            y -= r.rect.height() + 8.0;
        }
        if let Some(i) = kill { self.items.remove(i); }
        ctx.request_repaint_after(std::time::Duration::from_millis(if self.items.iter().any(|x| now - x.born < 0.2 || x.born + x.life - now < 0.3) { 16 } else { 200 }));
    }
}

pub fn clock(t: f64, tenths: bool) -> String {
    let t = t.max(0.0);
    let (m, s) = ((t / 60.0) as u64, t % 60.0);
    let h = m / 60;
    let m = m % 60;
    if h > 0 { format!("{h}:{m:02}:{:02}", s as u64) } else if tenths { format!("{m}:{:04.1}", (s * 10.0).floor() / 10.0) } else { format!("{m}:{:02}", s as u64) }
}
