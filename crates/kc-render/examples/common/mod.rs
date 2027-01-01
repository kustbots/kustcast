//! A made-up app window to record, drawn procedurally. Shared by the examples and tests.
use cosmic_text::{Attrs, Buffer, Color, Family, FontSystem, Metrics, Shaping, SwashCache, Weight};
use tiny_skia::*;

pub struct Ui { px: Pixmap, fonts: FontSystem, swash: SwashCache, k: f32 }
impl Ui {
    fn paint(c: u32) -> Paint<'static> { let mut p = Paint::default(); p.set_color_rgba8((c >> 16) as u8, (c >> 8) as u8, c as u8, 255); p }
    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, c: u32) {
        let mut b = PathBuilder::new();
        let r = r.min(w / 2.0).min(h / 2.0);
        b.move_to(x + r, y); b.line_to(x + w - r, y); b.quad_to(x + w, y, x + w, y + r); b.line_to(x + w, y + h - r); b.quad_to(x + w, y + h, x + w - r, y + h);
        b.line_to(x + r, y + h); b.quad_to(x, y + h, x, y + h - r); b.line_to(x, y + r); b.quad_to(x, y, x + r, y); b.close();
        self.px.fill_path(&b.finish().unwrap(), &Self::paint(c), FillRule::Winding, Transform::from_scale(self.k, self.k), None);
    }
    fn panel(&mut self, x: f32, y: f32, w: f32, h: f32) { self.rect(x, y, w, h, 12.0, 0xE3E6EE); self.rect(x + 1.0, y + 1.0, w - 2.0, h - 2.0, 11.0, 0xFFFFFF); }
    fn text(&mut self, x: f32, y: f32, size: f32, weight: u16, c: u32, s: &str) {
        let k = self.k;
        let mut b = Buffer::new(&mut self.fonts, Metrics::new(size * k, size * k * 1.3));
        b.set_text(s, &Attrs::new().family(Family::Name("Segoe UI")).weight(Weight(weight)), Shaping::Advanced, None);
        b.shape_until_scroll(&mut self.fonts, false);
        let (w, h) = (self.px.width() as i32, self.px.height() as i32);
        let (ox, oy) = ((x * k) as i32, (y * k) as i32);
        let d = self.px.data_mut();
        b.draw(&mut self.fonts, &mut self.swash, Color::rgb((c >> 16) as u8, (c >> 8) as u8, c as u8), |gx, gy, gw, gh, col| {
            for yy in gy..gy + gh as i32 { for xx in gx..gx + gw as i32 {
                let (px, py) = (xx + ox, yy + oy);
                if px < 0 || py < 0 || px >= w || py >= h { continue; }
                let i = ((py * w + px) * 4) as usize;
                let a = col.a() as u32;
                for (j, v) in [col.r(), col.g(), col.b()].into_iter().enumerate() { d[i + j] = ((v as u32 * a + d[i + j] as u32 * (255 - a)) / 255) as u8; }
            } }
        });
    }
}

/// RGBA pixels of a 16:9 dashboard, `h` px tall.
pub fn app(h: u32) -> (u32, u32, Vec<u8>) {
    let w = h * 16 / 9;
    let mut u = Ui { px: Pixmap::new(w, h).unwrap(), fonts: FontSystem::new(), swash: SwashCache::new(), k: h as f32 / 900.0 };
    u.rect(0.0, 0.0, 1600.0, 900.0, 0.0, 0xF6F7FB);
    u.rect(0.0, 0.0, 232.0, 900.0, 0.0, 0x14162B);
    u.rect(24.0, 24.0, 30.0, 30.0, 9.0, 0x6C5CFF);
    u.text(66.0, 27.0, 18.0, 700, 0xFFFFFF, "Lumen");
    for (i, s) in ["Overview", "Campaigns", "Audience", "Automations", "Reports", "Settings"].into_iter().enumerate() {
        let y = 96.0 + 46.0 * i as f32;
        if i == 0 { u.rect(14.0, y - 9.0, 204.0, 38.0, 9.0, 0x2A2D52); }
        u.rect(28.0, y, 18.0, 18.0, 5.0, if i == 0 { 0x8F84FF } else { 0x4A4E78 });
        u.text(60.0, y - 2.0, 15.0, 600, if i == 0 { 0xFFFFFF } else { 0xA9ADCB }, s);
    }
    u.text(264.0, 30.0, 27.0, 700, 0x171A2C, "Good morning, Maya");
    u.text(264.0, 66.0, 15.0, 400, 0x6B7189, "Here is how your product launch is doing this week.");
    u.rect(1390.0, 34.0, 178.0, 44.0, 10.0, 0x6C5CFF);
    u.text(1416.0, 45.0, 15.0, 600, 0xFFFFFF, "+  New campaign");
    for (i, (a, b, c, up)) in [("Visitors", "48,291", "+12.4%", true), ("Sign-ups", "3,107", "+8.1%", true), ("Conversion", "6.43%", "-0.6%", false), ("Revenue", "$92,480", "+21.9%", true)].into_iter().enumerate() {
        let x = 264.0 + 330.0 * i as f32;
        u.panel(x, 112.0, 312.0, 122.0);
        u.text(x + 22.0, 130.0, 14.0, 500, 0x6B7189, a);
        u.text(x + 22.0, 156.0, 31.0, 700, 0x171A2C, b);
        u.rect(x + 222.0, 166.0, 70.0, 26.0, 13.0, if up { 0xDFF7EC } else { 0xFDE7E8 });
        u.text(x + 233.0, 170.0, 13.0, 600, if up { 0x0E8A5A } else { 0xC93445 }, c);
    }
    u.panel(264.0, 256.0, 860.0, 372.0);
    u.text(288.0, 276.0, 17.0, 600, 0x171A2C, "Visitors by day");
    for i in 0..5 { u.rect(288.0, 330.0 + 62.0 * i as f32, 812.0, 1.0, 0.0, 0xEEF0F6); }
    for i in 0..21 {
        let v = 90.0 + 60.0 * (i as f32 * 0.55).sin() + i as f32 * 5.2 + 18.0 * (i as f32 * 1.9).cos();
        let x = 300.0 + 38.0 * i as f32;
        u.rect(x, 578.0 - v, 22.0, v, 6.0, if i == 16 { 0x6C5CFF } else { 0xC9C4FF });
        if i % 4 == 0 { u.text(x - 4.0, 590.0, 12.0, 500, 0x8A90A6, &format!("May {}", i + 1)); }
    }
    u.panel(1146.0, 256.0, 426.0, 372.0);
    u.text(1170.0, 276.0, 17.0, 600, 0x171A2C, "Top sources");
    for (i, (s, v, c)) in [("Search", 0.82, 0x6C5CFF), ("Newsletter", 0.61, 0x2BB3A3), ("Social", 0.47, 0xFF8A5B), ("Partners", 0.30, 0x3E8BFF), ("Direct", 0.22, 0xF2B93B)].into_iter().enumerate() {
        let y = 326.0 + 58.0 * i as f32;
        u.text(1170.0, y, 14.0, 500, 0x3A4058, s);
        u.text(1508.0, y, 14.0, 600, 0x171A2C, &format!("{:.0}%", v * 100.0));
        u.rect(1170.0, y + 25.0, 378.0, 8.0, 4.0, 0xEEF0F6);
        u.rect(1170.0, y + 25.0, 378.0 * v, 8.0, 4.0, c);
    }
    u.panel(264.0, 650.0, 1308.0, 226.0);
    u.text(288.0, 668.0, 17.0, 600, 0x171A2C, "Recent sign-ups");
    for (i, (n, e, p, s)) in [("Ada Pemberton", "ada@example.com", "Team", "Active"), ("Ravi Kulkarni", "ravi@example.com", "Pro", "Active"), ("Lena Forsberg", "lena@example.com", "Starter", "Trial"), ("Tom Okafor", "tom@example.com", "Team", "Active")].into_iter().enumerate() {
        let y = 708.0 + 40.0 * i as f32;
        u.rect(288.0, y - 7.0, 1260.0, 1.0, 0.0, 0xEEF0F6);
        u.rect(288.0, y, 26.0, 26.0, 13.0, [0xFFB59E, 0xA5D8FF, 0xC9C4FF, 0xB2F2D5][i]);
        u.text(328.0, y + 2.0, 14.0, 600, 0x171A2C, n);
        u.text(620.0, y + 2.0, 14.0, 400, 0x6B7189, e);
        u.text(1010.0, y + 2.0, 14.0, 500, 0x3A4058, p);
        u.rect(1290.0, y, 74.0, 25.0, 12.0, if s == "Trial" { 0xFFF3D6 } else { 0xDFF7EC });
        u.text(1306.0, y + 3.0, 13.0, 600, if s == "Trial" { 0x9A6A00 } else { 0x0E8A5A }, s);
    }
    (w, h, u.px.take())
}

/// A stand-in webcam picture: a soft backdrop with a simple figure.
#[allow(dead_code)]
pub fn face(w: u32, h: u32) -> Vec<u8> {
    let mut p = Pixmap::new(w, h).unwrap();
    let (fw, fh) = (w as f32, h as f32);
    let g = LinearGradient::new(Point::from_xy(0.0, 0.0), Point::from_xy(fw, fh), vec![GradientStop::new(0.0, tiny_skia::Color::from_rgba8(255, 205, 160, 255)), GradientStop::new(1.0, tiny_skia::Color::from_rgba8(120, 130, 230, 255))], SpreadMode::Pad, Transform::identity()).unwrap();
    p.fill_rect(Rect::from_xywh(0.0, 0.0, fw, fh).unwrap(), &Paint { shader: g, ..Default::default() }, Transform::identity(), None);
    let mut dot = |x: f32, y: f32, rx: f32, ry: f32, c: u32| { let o = PathBuilder::from_oval(Rect::from_xywh(x - rx, y - ry, rx * 2.0, ry * 2.0).unwrap()).unwrap(); p.fill_path(&o, &Ui::paint(c), FillRule::Winding, Transform::identity(), None); };
    dot(fw * 0.5, fh * 1.02, fh * 0.42, fh * 0.34, 0x2D3A66);
    dot(fw * 0.5, fh * 0.34, fh * 0.20, fh * 0.20, 0x3A2A24);
    dot(fw * 0.5, fh * 0.62, fh * 0.07, fh * 0.14, 0xD69A7C);
    dot(fw * 0.5, fh * 0.43, fh * 0.155, fh * 0.20, 0xE9B393);
    for s in [-1.0, 1.0] { dot(fw * 0.5 + s * fh * 0.06, fh * 0.42, fh * 0.014, fh * 0.018, 0x2A2030); }
    dot(fw * 0.5, fh * 0.515, fh * 0.045, fh * 0.014, 0xB65F55);
    p.take()
}
