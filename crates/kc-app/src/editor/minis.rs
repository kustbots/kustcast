//! Small painted previews for pickers: backgrounds, looks, cursors, click effects, trails.
use crate::{looks::Look, theme::t, widgets::{checker, to32}};
use eframe::egui::{epaint::{Mesh, Vertex}, pos2, vec2, Color32, CornerRadius, Painter, Pos2, Shape, Stroke, StrokeKind, Vec2};
use kc_core::*;

const WHITE_UV: Pos2 = Pos2::ZERO;
/// Fill a rounded rect with a colour per point.
pub fn shaded(p: &Painter, r: eframe::egui::Rect, radius: f32, f: impl Fn(f32, f32) -> Color32) {
    let (nx, ny) = (14usize, 10usize);
    let mut m = Mesh::default();
    let rad = radius.min(r.width() / 2.0).min(r.height() / 2.0);
    for y in 0..=ny {
        let v = y as f32 / ny as f32;
        // Put rows where the corners curve.
        let yy = if rad > 0.0 { if y <= 3 { r.min.y + rad * (1.0 - (y as f32 / 3.0 * 1.5708).cos()) } else if y >= ny - 3 { r.max.y - rad * (1.0 - ((ny - y) as f32 / 3.0 * 1.5708).cos()) } else { let k = (y - 3) as f32 / (ny - 6) as f32; r.min.y + rad + k * (r.height() - 2.0 * rad) } } else { r.min.y + v * r.height() };
        let dy = if yy < r.min.y + rad { r.min.y + rad - yy } else if yy > r.max.y - rad { yy - r.max.y + rad } else { 0.0 };
        let inset = rad - (rad * rad - dy * dy).max(0.0).sqrt();
        for x in 0..=nx { let xx = r.min.x + inset + (r.width() - 2.0 * inset) * x as f32 / nx as f32; m.vertices.push(Vertex { pos: pos2(xx, yy), uv: WHITE_UV, color: f((xx - r.min.x) / r.width(), (yy - r.min.y) / r.height()) }); }
    }
    let w = (nx + 1) as u32;
    for y in 0..ny as u32 { for x in 0..nx as u32 { let i = y * w + x; m.add_triangle(i, i + 1, i + w); m.add_triangle(i + 1, i + w + 1, i + w); } }
    p.add(Shape::mesh(m));
}
fn lerp4(a: Color, b: Color, k: f32) -> Color { std::array::from_fn(|i| a[i] + (b[i] - a[i]) * k) }
/// sRGB to Oklab and back.
fn to_lab(c: Color) -> [f32; 3] {
    let l = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    let (r, g, b) = (l(c[0]), l(c[1]), l(c[2]));
    let (l, m, s) = ((0.4122215 * r + 0.5363325 * g + 0.0514460 * b).cbrt(), (0.2119035 * r + 0.6806995 * g + 0.1073970 * b).cbrt(), (0.0883025 * r + 0.2817188 * g + 0.6299787 * b).cbrt());
    [0.2104543 * l + 0.7936178 * m - 0.0040720 * s, 1.9779985 * l - 2.4285922 * m + 0.4505937 * s, 0.0259040 * l + 0.7827718 * m - 0.8086758 * s]
}
fn from_lab(c: [f32; 3]) -> Color32 {
    let (l, m, s) = ((c[0] + 0.3963378 * c[1] + 0.2158038 * c[2]).powi(3), (c[0] - 0.1055613 * c[1] - 0.0638542 * c[2]).powi(3), (c[0] - 0.0894842 * c[1] - 1.2914855 * c[2]).powi(3));
    let g = |v: f32| if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
    to32([g(4.0767417 * l - 3.3077116 * m + 0.2309699 * s), g(-1.2684380 * l + 2.6097574 * m - 0.3413194 * s), g(-0.0041961 * l - 0.7034186 * m + 1.7076147 * s), 1.0])
}
pub fn background(p: &Painter, r: Rect_, radius: f32, b: &Background) {
    match b {
        Background::Transparent => checker(p, r, 6.0, radius as u8),
        Background::Solid(c) => { p.rect_filled(r, CornerRadius::same(radius as u8), to32(*c)); }
        Background::Gradient { stops, angle } => {
            let a = angle.to_radians();
            // CSS-style angle: 0 is up, 90 is right.
            let d = vec2(a.sin(), -a.cos());
            let len = (d.x.abs() + d.y.abs()).max(1e-3);
            shaded(p, r, radius, |x, y| {
                let k = ((x - 0.5) * d.x + (y - 0.5) * d.y) / len + 0.5;
                let Some(first) = stops.first() else { return Color32::BLACK };
                let mut c = first.1;
                for w in stops.windows(2) { if k >= w[0].0 { c = lerp4(w[0].1, w[1].1, ((k - w[0].0) / (w[1].0 - w[0].0).max(1e-4)).clamp(0.0, 1.0)); } }
                to32(c)
            });
        }
        Background::Mesh { colors, .. } => {
            let lab = colors.map(to_lab);
            let asp = r.width() / r.height().max(1.0);
            shaded(p, r, radius, |x, y| {
                // The renderer's pattern at rest.
                let (x, y) = (x + 0.11 * (y * 3.3 + 0.7).sin(), y + 0.11 * (x * 2.9 * asp + 2.1).cos());
                let (x, y) = (x + 0.05 * (y * 6.1 + 4.0).sin(), y + 0.05 * (x * 5.3 * asp).cos());
                let pts = [(0.12, 0.22, 5.2), (0.974, 0.22, 5.6), (0.847, 1.08, 5.0), (0.041, 0.86, 6.0)];
                let (mut s, mut c) = (0.0, [0.0f32; 3]);
                for (i, (px, py, k)) in pts.iter().enumerate() { let w = (-((x - px).powi(2) + (y - py).powi(2)) * k).exp(); s += w; for j in 0..3 { c[j] += lab[i][j] * w; } }
                from_lab(c.map(|v| v / s))
            })
        }
        Background::Image { .. } => { p.rect_filled(r, CornerRadius::same(radius as u8), t().control_hover); crate::icons::at(p, r.center(), 18.0, crate::icons::Icon::Background, t().text2); }
    }
}
type Rect_ = eframe::egui::Rect;

/// A whole look: backdrop, framed window, cursor with its click effect.
pub fn look(p: &Painter, r: Rect_, l: &Look, time: f32) {
    background(p, r, 6.0, &l.frame.background);
    let s = r.height();
    let inner = r.shrink(l.frame.padding * s * 1.15 + if l.frame.padding > 0.0 { 2.0 } else { 0.0 });
    let rad = if l.frame.padding > 0.0 { (l.frame.radius / 1080.0 * s * 3.0).min(8.0) } else { 6.0 };
    for i in 0..5 { p.rect_filled(inner.translate(vec2(0.0, 2.0)).expand(i as f32), rad + i as f32, Color32::from_black_alpha((l.frame.shadow * 16.0) as u8)); }
    let light = matches!(l.frame.window_frame, WindowFrame::MacLight | WindowFrame::Browser);
    let paper = Color32::from_rgb(0xFA, 0xFA, 0xF8);
    p.rect_filled(inner, rad, paper);
    let mut top = inner.min.y;
    if l.frame.window_frame != WindowFrame::None {
        let h = 8.0;
        let cr = CornerRadius { nw: rad as u8, ne: rad as u8, sw: 0, se: 0 };
        p.rect_filled(inner.with_max_y(top + h), cr, if light { Color32::from_gray(222) } else { Color32::from_gray(44) });
        for i in 0..3 { p.circle_filled(pos2(inner.min.x + 6.0 + i as f32 * 5.0, top + h / 2.0), 1.4, [Color32::from_rgb(237, 106, 94), Color32::from_rgb(245, 191, 79), Color32::from_rgb(98, 197, 84)][i]); }
        top += h;
    }
    let ink = Color32::from_rgb(0xCE, 0xD2, 0xD6);
    let body = inner.with_min_y(top);
    p.rect_filled(Rect_::from_min_size(body.min + vec2(7.0, 7.0), vec2(body.width() * 0.2, body.height() - 14.0)), 2, Color32::from_rgb(0xEA, 0xEC, 0xEE));
    for i in 0..3 { let y = body.min.y + 9.0 + i as f32 * 8.0; if y + 3.0 < body.max.y - 4.0 { p.rect_filled(Rect_::from_min_size(pos2(body.min.x + body.width() * 0.33, y), vec2(body.width() * [0.5, 0.36, 0.44][i], 3.0)), 1, ink); } }
    let c = pos2(body.min.x + body.width() * 0.62, body.min.y + body.height() * 0.62);
    effect(p, c, 11.0 * l.cursor.effect_size, &l.cursor, if time > 0.0 { (time * 0.8).fract() * 1.5 } else { 0.42 }, true);
    cursor(p, c, 11.0 * (l.cursor.size / 1.6).clamp(0.7, 1.4), l.cursor.theme, l.cursor.effect_color);
    if l.frame.border > 0.0 { p.rect_stroke(inner, rad, Stroke::new(1.0, to32(l.frame.border_color)), StrokeKind::Inside); }
}

const ARROW: [(f32, f32); 7] = [(0.0, 0.0), (0.0, 0.86), (0.2, 0.68), (0.34, 1.0), (0.48, 0.94), (0.34, 0.63), (0.61, 0.62)];
fn arrow(p: &Painter, o: Pos2, h: f32, fill: Color32, line: Color32, w: f32) {
    let v: Vec<Pos2> = ARROW.iter().map(|a| o + vec2(a.0, a.1) * h).collect();
    // Concave outline: fill as head plus tail.
    p.add(Shape::closed_line(v.clone(), Stroke::new(w * 2.0, line)));
    p.add(Shape::convex_polygon(vec![v[0], v[1], v[2], v[5], v[6]], fill, Stroke::NONE));
    p.add(Shape::convex_polygon(vec![v[2], v[3], v[4], v[5]], fill, Stroke::NONE));
}
/// Cursor art with its hot spot at `o`; `h` is the arrow height.
pub fn cursor(p: &Painter, o: Pos2, h: f32, theme: CursorTheme, accent: Color) {
    let (k, w) = (Color32::from_rgb(18, 19, 22), Color32::WHITE);
    match theme {
        CursorTheme::MacDark => arrow(p, o, h, k, w, 1.0),
        CursorTheme::MacLight => arrow(p, o, h, w, k, 0.8),
        CursorTheme::Windows => { let v: Vec<Pos2> = [(0.0, 0.0), (0.0, 0.92), (0.25, 0.7), (0.68, 0.66)].iter().map(|a| o + vec2(a.0, a.1) * h).collect(); p.add(Shape::closed_line(v.clone(), Stroke::new(1.8, k))); p.add(Shape::convex_polygon(v, w, Stroke::NONE)); }
        CursorTheme::Dot => { p.circle(o, h * 0.34, w, Stroke::new(1.2, Color32::from_black_alpha(90))); }
        CursorTheme::Ring => { p.circle_stroke(o, h * 0.42, Stroke::new(h * 0.13 + 1.2, Color32::from_black_alpha(70))); p.circle_stroke(o, h * 0.42, Stroke::new(h * 0.13, w)); }
        CursorTheme::Neon => { let c = to32([accent[0], accent[1], accent[2], 1.0]); let c = if accent[0] > 0.95 && accent[1] > 0.95 { Color32::from_rgb(110, 235, 220) } else { c }; for i in (1..4).rev() { p.add(Shape::closed_line(ARROW.iter().map(|a| o + vec2(a.0, a.1) * h).collect(), Stroke::new(1.5 + i as f32 * 2.0, c.gamma_multiply(0.16)))); } arrow(p, o, h, k, c, 0.9); }
        CursorTheme::Hand => { let s = h * 1.15; let r = Rect_::from_min_size(o - vec2(s * 0.41, s * 0.15), Vec2::splat(s)); for d in [vec2(-1.0, 0.0), vec2(1.0, 0.0), vec2(0.0, -1.0), vec2(0.0, 1.0)] { crate::icons::paint(p, r.translate(d), crate::icons::Icon::Hand, w); } crate::icons::paint(p, r, crate::icons::Icon::Hand, k); }
        CursorTheme::Hidden => crate::icons::at(p, o, h * 1.2, crate::icons::Icon::EyeOff, t().text2),
    }
}
/// One click effect at progress `k` (0..1, nothing after 1). `on_light`: keep white effects visible on paper.
pub fn effect(p: &Painter, c: Pos2, r: f32, s: &CursorStyle, k: f32, on_light: bool) {
    if !(0.0..1.0).contains(&k) { return; }
    let mut col = s.effect_color;
    if on_light && col[0] + col[1] + col[2] > 2.6 { col = [0.35, 0.4, 0.46, 0.9]; }
    let c32 = |a: f32| to32([col[0], col[1], col[2], col[3] * a]);
    let out = 1.0 - (1.0 - k).powi(3);
    let fade = 1.0 - k;
    match s.effect {
        ClickEffect::None => {}
        ClickEffect::Ripple => { p.circle(c, r * (0.25 + out), c32(0.22 * fade), Stroke::new(1.6, c32(fade))); }
        ClickEffect::DoubleRing => { p.circle_stroke(c, r * (0.2 + out), Stroke::new(1.6, c32(fade))); let k2 = ((k - 0.2) / 0.8).max(0.0); p.circle_stroke(c, r * 0.72 * (1.0 - (1.0 - k2).powi(3)), Stroke::new(1.4, c32((1.0 - k2) * (k2 > 0.0) as u8 as f32))); }
        ClickEffect::Burst => for i in 0..8 { let a = i as f32 / 8.0 * std::f32::consts::TAU + 0.2; let d = vec2(a.cos(), a.sin()); p.line_segment([c + d * r * (0.35 + 0.6 * out), c + d * r * (0.45 + 0.85 * out.powf(0.7))], Stroke::new(1.7, c32(fade))); },
        ClickEffect::Spotlight => { for i in 0..4 { p.circle_filled(c, r * (1.25 - i as f32 * 0.22), c32(0.13 * (k * std::f32::consts::PI).sin())); } }
        ClickEffect::Pulse => { p.circle_filled(c, r * (0.35 + 0.5 * out), c32(0.55 * fade)); }
        ClickEffect::Confetti => for i in 0..12 { let a = i as f32 * 2.399; let v = vec2(a.cos(), a.sin() - 0.5) * r * (0.7 + 0.5 * ((i * 7 % 5) as f32 / 5.0)); let q = c + v * out * 1.2 + vec2(0.0, r * 0.9 * k * k); let cc = [0xF4B32C, 0xE2583E, 0x3EA39B, 0x4C86C6][i % 4]; p.rect_filled(Rect_::from_center_size(q, vec2(2.8, 2.2 + (i % 3) as f32)), 0, to32(crate::looks::hex(cc)).gamma_multiply(fade.sqrt())); },
        ClickEffect::Shockwave => { p.circle_stroke(c, r * 1.25 * out, Stroke::new(1.0 + 5.0 * fade * fade, c32(0.75 * fade))); p.circle_stroke(c, r * 1.25 * out * 0.86, Stroke::new(1.0, c32(0.35 * fade))); }
    }
}
/// Cursor on a figure-eight, leaving its trail.
pub fn trail(p: &Painter, r: Rect_, s: &CursorStyle, kind: CursorTrail, time: f32) {
    let at = |t: f32| r.center() + vec2((t * 2.4).sin() * r.width() * 0.3, (t * 4.8).sin() * r.height() * 0.2);
    let w = if t().dark { Color32::WHITE } else { Color32::from_gray(70) };
    match kind {
        CursorTrail::None => {}
        CursorTrail::Fade => for i in (1..7).rev() { arrow(p, at(time - i as f32 * 0.045), 12.0, w.gamma_multiply(0.22 * (1.0 - i as f32 / 7.0)), Color32::TRANSPARENT, 0.0); },
        CursorTrail::Comet => for i in (1..26).rev() { let k = 1.0 - i as f32 / 26.0; p.circle_filled(at(time - i as f32 * 0.014) + vec2(1.5, 2.0), 3.4 * k, w.gamma_multiply(0.30 * k)); },
        CursorTrail::Sparkle => for i in 1..9 { let k = 1.0 - i as f32 / 9.0; let q = at(time - i as f32 * 0.06) + vec2((i as f32 * 12.9).sin() * 4.5, (i as f32 * 7.3).cos() * 4.5); let z = 3.2 * k; let c = t().accent.gamma_multiply(k); p.line_segment([q - vec2(z, 0.0), q + vec2(z, 0.0)], Stroke::new(1.2, c)); p.line_segment([q - vec2(0.0, z), q + vec2(0.0, z)], Stroke::new(1.2, c)); },
    }
    cursor(p, at(time), 14.0, s.theme, s.effect_color);
}
