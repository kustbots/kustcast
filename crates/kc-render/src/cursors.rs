//! Original pointer artwork, described as shapes and drawn with a vector rasteriser at high resolution.
//! Units: 40 x 40 per sprite, so 1 unit = 12.8 px. At size 1 on a 1080p canvas one unit is about one pixel.
use kc_core::{CursorShape, CursorTheme};
use tiny_skia::*;

pub const SPRITE: u32 = 512;
pub const UNITS: f32 = 40.0;
const K: f32 = SPRITE as f32 / UNITS;
pub const SHAPES: [CursorShape; 11] = [CursorShape::Arrow, CursorShape::Hand, CursorShape::IBeam, CursorShape::Cross, CursorShape::ResizeH, CursorShape::ResizeV, CursorShape::ResizeNwse, CursorShape::ResizeNesw, CursorShape::Move, CursorShape::Wait, CursorShape::NotAllowed];

pub fn layer(s: CursorShape) -> Option<usize> { SHAPES.iter().position(|x| *x == s) }

/// Where the hotspot sits in the sprite, in units.
pub fn hotspot(theme: CursorTheme, s: CursorShape) -> (f32, f32) {
    use CursorTheme::*;
    match (theme, s) {
        (Dot | Ring, CursorShape::Arrow | CursorShape::Hand) => (20.0, 20.0),
        (Hand, CursorShape::Arrow) | (_, CursorShape::Hand) => (16.0, 8.0),
        (_, CursorShape::Arrow) => (12.0, 8.0),
        _ => (20.0, 20.0),
    }
}

#[derive(Clone)]
struct Look { fill: Shader<'static>, line: Shader<'static>, width: f32, round: bool, glow: bool }

fn rgb(r: u8, g: u8, b: u8, a: u8) -> Shader<'static> { Shader::SolidColor(Color::from_rgba8(r, g, b, a)) }
fn look(t: CursorTheme, s: CursorShape) -> Look {
    use CursorTheme::*;
    let white = || rgb(255, 255, 255, 255);
    let grad = |a: [u8; 3], b: [u8; 3]| LinearGradient::new(Point::from_xy(0.0, 5.0 * K), Point::from_xy(0.0, 33.0 * K),
        vec![GradientStop::new(0.0, Color::from_rgba8(a[0], a[1], a[2], 255)), GradientStop::new(1.0, Color::from_rgba8(b[0], b[1], b[2], 255))], SpreadMode::Pad, Transform::identity()).unwrap();
    match t {
        // Thin signs (text bar, crosshair, arrows) read better dark on a light rim in every theme.
        MacDark => Look { fill: grad([38, 38, 42], [6, 6, 8]), line: white(), width: 1.35, round: true, glow: false },
        MacLight => Look { fill: grad([255, 255, 255], [232, 233, 238]), line: rgb(20, 20, 24, 255), width: 1.25, round: true, glow: false },
        Windows => Look { fill: white(), line: rgb(0, 0, 0, 255), width: 1.0, round: false, glow: false },
        Dot | Ring | Hidden => Look { fill: white(), line: rgb(22, 22, 28, 235), width: 1.1, round: true, glow: false },
        Hand => Look { fill: if s == CursorShape::Hand || s == CursorShape::Arrow { grad([255, 255, 255], [255, 238, 222]) } else { white() }, line: rgb(28, 24, 38, 255), width: 1.5, round: true, glow: false },
        Neon => Look {
            fill: rgb(12, 8, 32, 215), width: 1.25, round: true, glow: true,
            line: LinearGradient::new(Point::from_xy(8.0 * K, 6.0 * K), Point::from_xy(30.0 * K, 34.0 * K),
                vec![GradientStop::new(0.0, Color::from_rgba8(60, 245, 255, 255)), GradientStop::new(0.5, Color::from_rgba8(150, 120, 255, 255)), GradientStop::new(1.0, Color::from_rgba8(255, 70, 205, 255))], SpreadMode::Pad, Transform::identity()).unwrap(),
        },
    }
}

/// Something with an outline: a closed path, or a thick stroked line (finger, bar).
enum Piece { Solid(Path), Line(Path, f32), Circle(f32, f32, f32) }

fn poly(p: &[(f32, f32)]) -> Path {
    let mut b = PathBuilder::new();
    b.move_to(p[0].0, p[0].1);
    for q in &p[1..] { b.line_to(q.0, q.1); }
    b.close();
    b.finish().unwrap()
}
fn line(a: (f32, f32), b: (f32, f32)) -> Path { let mut p = PathBuilder::new(); p.move_to(a.0, a.1); p.line_to(b.0, b.1); p.finish().unwrap() }
fn paint(s: &Shader<'static>) -> Paint<'static> { Paint { shader: s.clone(), anti_alias: true, ..Default::default() } }

struct Art { px: Pixmap, tf: Transform }
impl Art {
    fn at(hot: (f32, f32)) -> Self { Art { px: Pixmap::new(SPRITE, SPRITE).unwrap(), tf: Transform::from_translate(hot.0, hot.1).post_scale(K, K) } }
    /// Gradients are in sprite px, paths in units: cancel the path transform.
    fn paint(&self, s: &Shader<'static>) -> Paint<'static> { let mut p = paint(s); if let Some(i) = self.tf.invert() { p.shader.transform(i); } p }
    fn stroke(&mut self, p: &Path, w: f32, s: &Shader<'static>, round: bool) {
        let st = Stroke { width: w, line_cap: if round { LineCap::Round } else { LineCap::Butt }, line_join: if round { LineJoin::Round } else { LineJoin::Miter }, miter_limit: 6.0, ..Default::default() };
        let pt = self.paint(s);
        self.px.stroke_path(p, &pt, &st, self.tf, None);
    }
    fn fill(&mut self, p: &Path, s: &Shader<'static>) { let pt = self.paint(s); self.px.fill_path(p, &pt, FillRule::Winding, self.tf, None); }
    /// All outlines first, then all fills: pieces merge into one silhouette.
    fn pieces(&mut self, v: &[Piece], l: &Look) {
        for pass in 0..2 { for p in v {
            match p {
                Piece::Solid(p) => if pass == 0 { self.stroke(p, l.width * 2.0, &l.line, l.round); self.fill(p, &l.line) } else { self.fill(p, &l.fill) },
                Piece::Line(p, w) => if pass == 0 { self.stroke(p, w + l.width * 2.0, &l.line, true) } else { self.stroke(p, *w, &l.fill, true) },
                Piece::Circle(x, y, r) => { let c = |r| PathBuilder::from_circle(*x, *y, r).unwrap(); if pass == 0 { self.fill(&c(r + l.width), &l.line) } else { self.fill(&c(*r), &l.fill) } }
            }
        } }
    }
    fn glow(&mut self) {
        // Blur a copy and put it underneath, twice, for a tight and a wide halo.
        let src = self.px.data().to_vec();
        let n = SPRITE as usize;
        let mut acc = vec![0f32; n * n * 4];
        for (r, gain) in [(9usize, 0.9f32), (26, 0.95)] {
            let mut a: Vec<f32> = src.iter().map(|v| *v as f32).collect();
            for _ in 0..3 { a = box_blur(&a, n, r, true); a = box_blur(&a, n, r, false); }
            for (o, v) in acc.iter_mut().zip(a) { *o += v * gain; }
        }
        let d = self.px.data_mut();
        for (p, g) in d.chunks_exact_mut(4).zip(acc.chunks_exact(4)) {
            let k = 1.0 - p[3] as f32 / 255.0;
            for c in 0..4 { p[c] = (p[c] as f32 + g[c].min(255.0) * k).min(255.0) as u8; }
            for c in 0..3 { p[c] = p[c].min(p[3]); }
        }
    }
}
fn box_blur(a: &[f32], n: usize, r: usize, horizontal: bool) -> Vec<f32> {
    let mut o = vec![0f32; a.len()];
    let (step, row) = if horizontal { (4, n * 4) } else { (n * 4, 4) };
    let k = 1.0 / (2 * r + 1) as f32;
    for j in 0..n { for c in 0..4 {
        let at = |i: usize| j * row + i * step + c;
        let mut s: f32 = (0..=r).map(|i| a[at(i)]).sum();
        for i in 0..n {
            o[at(i)] = s * k;
            if i + r + 1 < n { s += a[at(i + r + 1)]; }
            if i >= r { s -= a[at(i - r)]; }
        }
    } }
    o
}

fn double_arrow(deg: f32, l: f32, h: f32, hw: f32) -> Path {
    let s = 1.15;
    let pts = [(-l, 0.0), (-l + h, -hw), (-l + h, -s), (l - h, -s), (l - h, -hw), (l, 0.0), (l - h, hw), (l - h, s), (-l + h, s), (-l + h, hw)];
    let (sn, cs) = deg.to_radians().sin_cos();
    poly(&pts.map(|(x, y)| (x * cs - y * sn, x * sn + y * cs)))
}
fn hand() -> Vec<Piece> {
    let mut palm = PathBuilder::new();
    palm.move_to(-2.1, 11.0);
    palm.line_to(11.9, 11.5);
    palm.cubic_to(12.3, 16.2, 11.4, 18.6, 9.7, 21.6);
    palm.line_to(0.9, 21.6);
    palm.cubic_to(-0.6, 19.4, -3.0, 17.4, -4.8, 14.7);
    palm.close();
    vec![
        Piece::Line(line((0.0, 1.9), (0.0, 13.0)), 3.9),
        Piece::Line(line((3.9, 9.0), (3.9, 13.0)), 3.7),
        Piece::Line(line((7.4, 9.7), (7.4, 13.0)), 3.5),
        Piece::Line(line((10.4, 11.1), (10.3, 14.0)), 3.1),
        Piece::Line(line((-4.5, 12.4), (-1.0, 16.4)), 3.6),
        Piece::Solid(palm.finish().unwrap()),
    ]
}

fn draw(t: CursorTheme, s: CursorShape) -> Pixmap {
    use CursorShape as S;
    use CursorTheme as T;
    let l = look(t, s);
    let mut a = Art::at(hotspot(t, s));
    match (t, s) {
        (T::Dot, S::Arrow | S::Hand) => {
            let r = if s == S::Hand { 8.2 } else { 6.8 };
            let c = |r| PathBuilder::from_circle(0.0, 0.0, r).unwrap();
            if s == S::Hand { a.fill(&c(12.0), &rgb(255, 255, 255, 70)); a.stroke(&c(12.0), 0.7, &rgb(20, 20, 26, 70), true); }
            a.fill(&c(r + 0.55), &rgb(20, 20, 26, 90));
            a.fill(&c(r), &rgb(255, 255, 255, 245));
        }
        (T::Ring, S::Arrow | S::Hand) => {
            let r = if s == S::Hand { 11.4 } else { 9.2 };
            let c = |r| PathBuilder::from_circle(0.0, 0.0, r).unwrap();
            a.fill(&c(r), &rgb(255, 255, 255, if s == S::Hand { 62 } else { 30 }));
            a.stroke(&c(r), 3.5, &rgb(20, 20, 26, 105), true);
            a.stroke(&c(r), 2.3, &rgb(255, 255, 255, 255), true);
            a.fill(&c(2.35), &rgb(20, 20, 26, 105));
            a.fill(&c(1.8), &rgb(255, 255, 255, 255));
        }
        (T::Hand, S::Arrow | S::Hand) | (_, S::Hand) => {
            let big = t == T::Hand;
            if big {
                a.tf = a.tf.pre_scale(1.1, 1.1);
                // A bright cuff, tucked behind the palm.
                let cuff = Look { fill: rgb(108, 92, 255, 255), ..l.clone() };
                a.pieces(&[Piece::Line(line((0.9, 23.0), (9.9, 23.0)), 3.6)], &cuff);
            }
            a.pieces(&hand(), &l);
            let ink = if t == T::MacDark { rgb(255, 255, 255, 150) } else if t == T::Neon { rgb(150, 120, 255, 190) } else { rgb(28, 26, 36, 200) };
            for (x, y) in [(2.0, 11.0), (5.65, 11.4), (8.9, 12.0)] { a.stroke(&line((x, y), (x, y + 3.6)), 0.75, &ink, true); }
        }
        (T::Windows, S::Arrow) => a.pieces(&[Piece::Solid(poly(&[(0.0, 0.0), (0.0, 18.6), (4.35, 14.6), (7.1, 21.0), (10.0, 19.8), (7.3, 13.5), (13.1, 13.1)]))], &l),
        (_, S::Arrow) => a.pieces(&[Piece::Solid(poly(&[(0.0, 0.0), (0.0, 17.4), (3.95, 13.7), (6.75, 20.3), (9.75, 19.0), (6.95, 12.6), (12.5, 12.3)]))], &l),
        (_, S::IBeam) => {
            let mut p = PathBuilder::new();
            for e in [-1.0f32, 1.0] {
                p.move_to(-3.3, 9.4 * e);
                p.quad_to(-0.5, 9.2 * e, 0.0, 7.0 * e);
                p.quad_to(0.5, 9.2 * e, 3.3, 9.4 * e);
            }
            p.move_to(0.0, -7.2);
            p.line_to(0.0, 7.2);
            let p = p.finish().unwrap();
            let (rim, ink) = if t == T::Neon { (l.line.clone(), rgb(225, 250, 255, 255)) } else { (rgb(255, 255, 255, 255), rgb(16, 16, 20, 255)) };
            a.stroke(&p, 1.55 + 1.7, &rim, true);
            a.stroke(&p, 1.55, &ink, true);
        }
        (_, S::Cross) => {
            let r = 9.5;
            for (w, ink) in [(1.5 + l.width * 1.7, &l.line), (1.5, &l.fill)] { for p in [line((-r, 0.0), (r, 0.0)), line((0.0, -r), (0.0, r))] { a.stroke(&p, w, ink, l.round); } }
        }
        (_, S::ResizeH) => a.pieces(&[Piece::Solid(double_arrow(0.0, 10.4, 5.4, 5.0))], &l),
        (_, S::ResizeV) => a.pieces(&[Piece::Solid(double_arrow(90.0, 10.4, 5.4, 5.0))], &l),
        (_, S::ResizeNwse) => a.pieces(&[Piece::Solid(double_arrow(45.0, 10.4, 5.4, 5.0))], &l),
        (_, S::ResizeNesw) => a.pieces(&[Piece::Solid(double_arrow(-45.0, 10.4, 5.4, 5.0))], &l),
        (_, S::Move) => a.pieces(&[Piece::Solid(double_arrow(0.0, 12.0, 4.3, 3.7)), Piece::Solid(double_arrow(90.0, 12.0, 4.3, 3.7))], &l),
        (_, S::Wait) => {
            // A turning arc on a small disc; the compositor rotates it with time.
            a.pieces(&[Piece::Circle(0.0, 0.0, 9.6)], &l);
            let ink: [u8; 3] = if matches!(t, T::MacDark | T::Neon) { [255, 255, 255] } else { [60, 110, 255] };
            let n = 56;
            for i in 0..n {
                let (f0, f1) = (i as f32 / n as f32, (i as f32 + 1.35) / n as f32);
                let p = |f: f32| { let g = f * 5.1; (5.7 * g.cos(), 5.7 * g.sin()) };
                a.stroke(&line(p(f0), p(f1)), 2.3, &rgb(ink[0], ink[1], ink[2], (255.0 * f1.min(1.0).powf(1.6)) as u8), i + 1 == n);
            }
        }
        (_, S::NotAllowed) => {
            let red = rgb(238, 52, 64, 255);
            let ring = PathBuilder::from_circle(0.0, 0.0, 8.0).unwrap();
            let bar = line((-5.4, -5.4), (5.4, 5.4));
            for (w, ink) in [(5.4, rgb(255, 255, 255, 255)), (2.9, red)] { a.stroke(&ring, w, &ink, true); a.stroke(&bar, w, &ink, true); }
        }
        (_, S::Hidden) => {}
    }
    if l.glow { a.glow(); }
    a.px
}

/// Every shape of a theme, premultiplied RGBA with a full mip chain: `[layer][level]`.
pub fn theme(t: CursorTheme) -> Vec<Vec<Vec<u8>>> {
    std::thread::scope(|sc| {
        let jobs: Vec<_> = SHAPES.iter().map(|s| sc.spawn(move || {
            let mut levels = vec![draw(t, *s).take()];
            let mut n = SPRITE as usize;
            while n > 1 {
                let (p, h) = (levels.last().unwrap(), n / 2);
                let mut o = vec![0u8; h * h * 4];
                for y in 0..h { for x in 0..h { for c in 0..4 {
                    let g = |i, j| p[((y * 2 + j) * n + x * 2 + i) * 4 + c] as u32;
                    o[(y * h + x) * 4 + c] = ((g(0, 0) + g(1, 0) + g(0, 1) + g(1, 1) + 2) / 4) as u8;
                } } }
                levels.push(o);
                n = h;
            }
            levels
        })).collect();
        jobs.into_iter().map(|j| j.join().unwrap()).collect()
    })
}
