//! Our own icon set: strokes on a 24x24 grid, drawn with the painter so they are sharp at any scale.
//! Mini path language, absolute coordinates: M x y, L x y, C x1 y1 x2 y2 x y, Z (close),
//! O cx cy r (circle), R x y w h r (round rect). A leading `f` on O, R or Z fills the shape (convex only).
use eframe::egui::{self, epaint::CubicBezierShape, pos2, vec2, Color32, CornerRadius, Painter, Pos2, Rect, Shape, Stroke, StrokeKind};

macro_rules! icons { ($($name:ident = $d:expr),* $(,)?) => {
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    #[allow(dead_code)]
    pub enum Icon { $($name),* }
    impl Icon {
        fn path(self) -> &'static str { match self { $(Icon::$name => $d),* } }
    }
} }

icons! {
    Screen = "R 3 4 18 13 2 M 9 21 L 15 21 M 12 17 L 12 21",
    Window = "R 3 4 18 16 2 M 3 9 L 21 9 fO 6 6.5 0.8 fO 8.8 6.5 0.8",
    Area = "M 3 8 L 3 5 C 3 3.9 3.9 3 5 3 L 8 3 M 16 3 L 19 3 C 20.1 3 21 3.9 21 5 L 21 8 M 21 16 L 21 19 C 21 20.1 20.1 21 19 21 L 16 21 M 8 21 L 5 21 C 3.9 21 3 20.1 3 19 L 3 16 M 12 9 L 12 15 M 9 12 L 15 12",
    Studio = "R 6 3 15 12 2 M 3 8 L 3 18 C 3 19.7 4.3 21 6 21 L 17 21 M 11.5 6.5 L 16 9 L 11.5 11.5 Z",
    Mic = "R 9 2.5 6 11.5 3 M 5.5 11.5 C 5.5 20 18.5 20 18.5 11.5 M 12 18 L 12 21.5",
    MicOff = "R 9 2.5 6 11.5 3 M 5.5 11.5 C 5.5 20 18.5 20 18.5 11.5 M 12 18 L 12 21.5 M 3.5 3.5 L 20.5 20.5",
    Speaker = "M 4 9.5 L 7.5 9.5 L 12 5.5 L 12 18.5 L 7.5 14.5 L 4 14.5 Z M 15.5 9 C 17.2 10.7 17.2 13.3 15.5 15 M 18 6.5 C 21 9.5 21 14.5 18 17.5",
    SpeakerOff = "M 4 9.5 L 7.5 9.5 L 12 5.5 L 12 18.5 L 7.5 14.5 L 4 14.5 Z M 16 9.5 L 21 14.5 M 21 9.5 L 16 14.5",
    Camera = "R 2.5 6 13 12 2.5 M 15.5 10.5 L 21.5 7 L 21.5 17 L 15.5 13.5",
    CameraOff = "R 2.5 6 13 12 2.5 M 15.5 10.5 L 21.5 7 L 21.5 17 L 15.5 13.5 M 3.5 3 L 20.5 21",
    Sliders = "M 4 7 L 12 7 M 18 7 L 20 7 O 15 7 2.6 M 4 17 L 6 17 M 12 17 L 20 17 O 9 17 2.6",
    Timer = "O 12 13.5 7.5 M 12 9.5 L 12 13.5 L 14.5 15.5 M 9.5 2.5 L 14.5 2.5",
    Close = "M 6 6 L 18 18 M 18 6 L 6 18",
    Minimize = "M 6 12 L 18 12",
    Maximize = "R 6 6 12 12 1.5",
    Restore = "R 5 8.5 10.5 10.5 1.5 M 8.5 5.5 L 17 5.5 C 18 5.5 18.5 6 18.5 7 L 18.5 15.5",
    ChevronDown = "M 7 10 L 12 15 L 17 10",
    ChevronRight = "M 10 7 L 15 12 L 10 17",
    ChevronLeft = "M 14 7 L 9 12 L 14 17",
    Check = "M 5 12.5 L 10 17.5 L 19 7",
    Plus = "M 12 5 L 12 19 M 5 12 L 19 12",
    Play = "M 8 5.5 L 18.5 12 L 8 18.5 fZ",
    Pause = "fR 7 5.5 3.6 13 1 fR 13.4 5.5 3.6 13 1",
    Stop = "fR 6.5 6.5 11 11 2.5",
    Record = "fO 12 12 6",
    SkipStart = "M 18 6 L 9 12 L 18 18 Z M 6 6 L 6 18",
    SkipEnd = "M 6 6 L 15 12 L 6 18 Z M 18 6 L 18 18",
    Undo = "M 8 5 L 4 9 L 8 13 M 4 9 L 14 9 C 21.5 9 21.5 19 14 19 L 9 19",
    Redo = "M 16 5 L 20 9 L 16 13 M 20 9 L 10 9 C 2.5 9 2.5 19 10 19 L 15 19",
    Split = "M 12 3 L 12 21 M 8.5 7 L 5 7 C 3.9 7 3 7.9 3 9 L 3 15 C 3 16.1 3.9 17 5 17 L 8.5 17 M 15.5 7 L 19 7 C 20.1 7 21 7.9 21 9 L 21 15 C 21 16.1 20.1 17 19 17 L 15.5 17",
    Trash = "M 4.5 6.5 L 19.5 6.5 M 9 6.5 L 9 4 L 15 4 L 15 6.5 M 6.5 6.5 L 7.4 20 L 16.6 20 L 17.5 6.5 M 10.2 10.5 L 10.5 16.5 M 13.8 10.5 L 13.5 16.5",
    Zoom = "O 10.5 10.5 6.5 M 15.3 15.3 L 20.5 20.5 M 10.5 7.8 L 10.5 13.2 M 7.8 10.5 L 13.2 10.5",
    Search = "O 10.5 10.5 6.5 M 15.3 15.3 L 20.5 20.5",
    Text = "M 5 7.5 L 5 5 L 19 5 L 19 7.5 M 12 5 L 12 19 M 9.5 19 L 14.5 19",
    Arrow = "M 5 5 L 18.5 18.5 M 18.5 10 L 18.5 18.5 L 10 18.5",
    Box = "R 4 5.5 16 13 2",
    Highlight = "R 7.5 8 9 8 1.5 M 3 5 L 3 3 L 5 3 M 19 3 L 21 3 L 21 5 M 21 19 L 21 21 L 19 21 M 5 21 L 3 21 L 3 19",
    Blur = "M 12 3 C 16 7.5 18.5 10.8 18.5 14 C 18.5 17.8 15.6 20.5 12 20.5 C 8.4 20.5 5.5 17.8 5.5 14 C 5.5 10.8 8 7.5 12 3 M 12 17 C 14 17 15.2 15.8 15.2 14",
    Pixelate = "fR 4 4 5 5 0.5 fR 10 10 5 5 0.5 fR 16 4 4.5 5 0.5 fR 4 16 5 4.5 0.5 fR 16 16 4.5 4.5 0.5",
    Background = "R 3.5 4 17 16 2 O 8.5 9 1.6 M 3.5 17 L 9 12.5 L 12.5 15.5 L 16 11.5 L 20.5 15.5",
    Frame = "R 3 4 18 16 2 R 6.8 7.8 10.4 8.4 1",
    Cursor = "M 6 3.5 L 6 18 L 9.8 14.4 L 12.4 20 L 15 18.8 L 12.4 13.4 L 17.5 13 Z",
    Keys = "R 2.5 6 19 12 2 M 6.2 10 L 6.4 10 M 9.9 10 L 10.1 10 M 13.9 10 L 14.1 10 M 17.6 10 L 17.8 10 M 8 14 L 16 14",
    Captions = "R 3 5 18 14 2 M 6.5 15 L 11 15 M 13.5 15 L 17.5 15 M 6.5 11.5 L 9 11.5 M 11.5 11.5 L 17.5 11.5",
    Audio = "M 4 10 L 4 14 M 8 7 L 8 17 M 12 4 L 12 20 M 16 8 L 16 16 M 20 10.5 L 20 13.5",
    Music = "M 9 17.5 L 9 5.5 L 19 3.5 L 19 15.5 O 6.5 17.5 2.5 O 16.5 15.5 2.5",
    Export = "M 12 15 L 12 3.5 M 7.5 8 L 12 3.5 L 16.5 8 M 4 14.5 L 4 18.5 C 4 19.6 4.9 20.5 6 20.5 L 18 20.5 C 19.1 20.5 20 19.6 20 18.5 L 20 14.5",
    Import = "M 12 3.5 L 12 15 M 7.5 10.5 L 12 15 L 16.5 10.5 M 4 14.5 L 4 18.5 C 4 19.6 4.9 20.5 6 20.5 L 18 20.5 C 19.1 20.5 20 19.6 20 18.5 L 20 14.5",
    Folder = "M 3 7 C 3 5.9 3.9 5 5 5 L 9 5 L 11.5 7.5 L 19 7.5 C 20.1 7.5 21 8.4 21 9.5 L 21 17 C 21 18.1 20.1 19 19 19 L 5 19 C 3.9 19 3 18.1 3 17 Z",
    Film = "R 3 5 18 14 2 M 7.5 5 L 7.5 19 M 16.5 5 L 16.5 19 M 3 9.7 L 7.5 9.7 M 3 14.3 L 7.5 14.3 M 16.5 9.7 L 21 9.7 M 16.5 14.3 L 21 14.3",
    Settings = "O 12 12 3 O 12 12 6.6 M 12 5.4 L 12 2.8 M 12 18.6 L 12 21.2 M 5.4 12 L 2.8 12 M 18.6 12 L 21.2 12 M 7.33 7.33 L 5.5 5.5 M 16.67 16.67 L 18.5 18.5 M 7.33 16.67 L 5.5 18.5 M 16.67 7.33 L 18.5 5.5",
    More = "fO 5.5 12 1.5 fO 12 12 1.5 fO 18.5 12 1.5",
    Pencil = "M 4.5 19.5 L 5.5 15 L 16 4.5 L 19.5 8 L 9 18.5 Z M 13.5 7 L 17 10.5",
    Copy = "R 8.5 8.5 12 12 2 M 5.5 15.5 C 4.3 15.5 3.5 14.7 3.5 13.5 L 3.5 5.5 C 3.5 4.3 4.3 3.5 5.5 3.5 L 13.5 3.5 C 14.7 3.5 15.5 4.3 15.5 5.5",
    Speed = "M 4.5 18 C 0.5 11 5 4.5 12 4.5 C 19 4.5 23.5 11 19.5 18 M 12 14.5 L 16 9.5 fO 12 14.5 1.6",
    Silence = "M 3 12 L 7 12 M 17 12 L 21 12 M 10 8 L 10 16 M 14 8 L 14 16",
    Globe = "O 12 12 8.8 M 3.2 12 L 20.8 12 M 12 3.2 C 7 8 7 16 12 20.8 M 12 3.2 C 17 8 17 16 12 20.8",
    App = "R 3.5 3.5 7 7 1.5 R 13.5 3.5 7 7 1.5 R 3.5 13.5 7 7 1.5 R 13.5 13.5 7 7 1.5",
    Script = "M 8 8 L 4 12 L 8 16 M 16 8 L 20 12 L 16 16 M 13.5 5.5 L 10.5 18.5",
    Hand = "M 8.5 12 L 8.5 5.5 C 8.5 3.5 11.3 3.5 11.3 5.5 L 11.3 11 L 11.3 9.2 C 11.3 7.5 14 7.5 14 9.2 L 14 11 C 14 9.5 16.6 9.5 16.6 11 L 16.6 12 C 16.6 10.8 19 10.8 19 12.5 L 19 15.5 C 19 19 16.8 21 13.5 21 C 10 21 9 19.5 7.5 17 L 5 13.2 C 4.2 11.6 6 10.6 7.2 11.8 Z",
    Warn = "M 12 4 L 21 19.5 L 3 19.5 Z M 12 10 L 12 14 M 12 16.8 L 12 17",
    Info = "O 12 12 8.8 M 12 11 L 12 16.5 M 12 7.8 L 12 8",
    Star = "M 12 3.5 L 14.6 9 L 20.6 9.8 L 16.2 14 L 17.3 20 L 12 17 L 6.7 20 L 7.8 14 L 3.4 9.8 L 9.4 9 Z",
    Wand = "M 4 20 L 14.5 9.5 M 17 3 L 17 7 M 15 5 L 19 5 M 20 10 L 20 13 M 18.5 11.5 L 21.5 11.5 M 8.5 4 L 8.5 7 M 7 5.5 L 10 5.5",
    Save = "M 5 3.5 L 16 3.5 L 20.5 8 L 20.5 19 C 20.5 19.8 19.8 20.5 19 20.5 L 5 20.5 C 4.2 20.5 3.5 19.8 3.5 19 L 3.5 5 C 3.5 4.2 4.2 3.5 5 3.5 M 8 3.5 L 8 8.5 L 15 8.5 L 15 3.5 M 7.5 20.5 L 7.5 13.5 L 16.5 13.5 L 16.5 20.5",
    Fit = "M 4 9 L 4 4 L 9 4 M 15 4 L 20 4 L 20 9 M 20 15 L 20 20 L 15 20 M 9 20 L 4 20 L 4 15",
    Eye = "M 2.5 12 C 7 4.5 17 4.5 21.5 12 C 17 19.5 7 19.5 2.5 12 Z O 12 12 3",
    EyeOff = "M 2.5 12 C 7 4.5 17 4.5 21.5 12 C 17 19.5 7 19.5 2.5 12 Z M 4 20 L 20 4",
    Moon = "M 19.5 14.5 C 14 17 7 11.5 9.5 4.5 C 0.5 8 3.5 20.5 12 20.5 C 15.5 20.5 18.3 18 19.5 14.5 Z",
    Sun = "O 12 12 4 M 12 3 L 12 5 M 12 19 L 12 21 M 3 12 L 5 12 M 19 12 L 21 12 M 5.6 5.6 L 7 7 M 17 17 L 18.4 18.4 M 5.6 18.4 L 7 17 M 17 7 L 18.4 5.6",
    Keyframe = "M 12 5 L 19 12 L 12 19 L 5 12 Z",
    Reset = "M 5 5 L 5 9.5 L 9.5 9.5 M 5.2 9.3 C 7 5 12.5 3.2 16.5 5.8 C 21 8.8 21 15.2 16.5 18.2 C 12.5 20.8 7 19 5.2 14.7",
}

fn cubic(p: [Pos2; 4], out: &mut Vec<Pos2>) {
    let s = CubicBezierShape::from_points_stroke(p, false, Color32::TRANSPARENT, Stroke::NONE);
    out.extend(s.flatten(Some(0.06)).into_iter().skip(1));
}

/// Draw `icon` filling `rect` (square). Line weight follows the size.
pub fn paint(p: &Painter, rect: Rect, icon: Icon, color: Color32) {
    let k = rect.width() / 24.0;
    let w = (1.65 * k).max(1.15);
    let st = Stroke::new(w, color);
    let map = |x: f32, y: f32| rect.min + vec2(x, y) * k;
    let mut it = icon.path().split_ascii_whitespace();
    let mut line: Vec<Pos2> = vec![];
    let cap = |p: &Painter, pts: &[Pos2]| {
        // Round ends; egui strokes are butt-capped.
        if w > 1.3 { if let (Some(a), Some(b)) = (pts.first(), pts.last()) { p.circle_filled(*a, w * 0.5, color); p.circle_filled(*b, w * 0.5, color); } }
    };
    let flush = |l: &mut Vec<Pos2>| if l.len() > 1 { cap(p, l); p.add(Shape::line(std::mem::take(l), st)); } else { l.clear() };
    while let Some(op) = it.next() {
        let mut n = || it.next().and_then(|s| s.parse::<f32>().ok()).unwrap_or(0.0);
        match op {
            "M" => { flush(&mut line); line.push(map(n(), n())); }
            "L" => line.push(map(n(), n())),
            "C" => { let a = *line.last().unwrap_or(&rect.min); let pts = [a, map(n(), n()), map(n(), n()), map(n(), n())]; cubic(pts, &mut line); }
            "Z" => { p.add(Shape::closed_line(std::mem::take(&mut line), st)); }
            "fZ" => { p.add(Shape::convex_polygon(std::mem::take(&mut line), color, Stroke::new(w * 0.8, color))); }
            "O" | "fO" => { flush(&mut line); let c = map(n(), n()); let r = n() * k; if op == "O" { p.circle_stroke(c, r, st); } else { p.circle_filled(c, r, color); } }
            "R" | "fR" => {
                flush(&mut line);
                let r = Rect::from_min_size(map(n(), n()), vec2(n(), n()) * k);
                let cr = CornerRadius::same((n() * k).round() as u8);
                if op == "R" { p.rect_stroke(r, cr, st, StrokeKind::Middle); } else { p.rect_filled(r, cr, color); }
            }
            _ => {}
        }
    }
    flush(&mut line);
}

pub fn at(p: &Painter, center: Pos2, size: f32, icon: Icon, color: Color32) {
    let ppp = p.pixels_per_point();
    let min = center - egui::Vec2::splat(size / 2.0);
    let min = pos2((min.x * ppp).round() / ppp, (min.y * ppp).round() / ppp);
    paint(p, Rect::from_min_size(min, egui::Vec2::splat(size)), icon, color);
}

/// The Kustcast mark: a beacon. A lamp, two arcs of light to the right, and the shore line.
pub fn logo(p: &Painter, rect: Rect, lamp: Color32, arcs: Color32) {
    let k = rect.width() / 24.0;
    let c = rect.min + vec2(8.0, 11.5) * k;
    p.circle_filled(c, 3.6 * k, lamp);
    for (r, a) in [(7.4, 0.95f32), (11.6, 0.8)] {
        let pts = (0..=18).map(|i| { let th = -a + 2.0 * a * i as f32 / 18.0; c + vec2(th.cos(), th.sin()) * r * k }).collect();
        p.add(Shape::line(pts, Stroke::new(2.2 * k, arcs)));
    }
    p.line_segment([rect.min + vec2(3.5, 21.0) * k, rect.min + vec2(20.5, 21.0) * k], Stroke::new(2.2 * k, arcs));
}
