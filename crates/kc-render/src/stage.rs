//! Where everything sits on the canvas, and the mapping between recording and canvas positions.
use kc_core::*;

pub(crate) type M3 = [[f64; 3]; 3];
fn mul(a: &M3, b: &M3) -> M3 { let mut o = [[0.0; 3]; 3]; for i in 0..3 { for j in 0..3 { for k in 0..3 { o[i][j] += a[i][k] * b[k][j]; } } } o }
fn inverse(m: &M3) -> M3 {
    let c = |a: usize, b: usize, d: usize, e: usize| m[a][d] * m[b][e] - m[a][e] * m[b][d];
    let det = m[0][0] * c(1, 2, 1, 2) - m[0][1] * c(1, 2, 0, 2) + m[0][2] * c(1, 2, 0, 1);
    let k = if det.abs() < 1e-12 { 0.0 } else { 1.0 / det };
    [[c(1, 2, 1, 2) * k, -c(0, 2, 1, 2) * k, c(0, 1, 1, 2) * k], [-c(1, 2, 0, 2) * k, c(0, 2, 0, 2) * k, -c(0, 1, 0, 2) * k], [c(1, 2, 0, 1) * k, -c(0, 2, 0, 1) * k, c(0, 1, 0, 1) * k]]
}
pub(crate) fn apply(m: &M3, p: (f32, f32)) -> (f32, f32) {
    let (x, y) = (p.0 as f64, p.1 as f64);
    let w = m[2][0] * x + m[2][1] * y + m[2][2];
    (((m[0][0] * x + m[0][1] * y + m[0][2]) / w) as f32, ((m[1][0] * x + m[1][1] * y + m[1][2]) / w) as f32)
}

/// Geometry of one frame. Rectangles are [x, y, w, h] in px before the camera moves.
#[derive(Clone, Debug)]
pub struct Stage {
    /// Real px per "px at 1080p". Based on the shorter side, so portrait videos keep readable sizes.
    pub unit: f32,
    /// The whole card: window frame and recording.
    pub card: [f32; 4],
    /// Just the recording.
    pub content: [f32; 4],
    /// Title bar height (0 without a window frame).
    pub chrome: f32,
    /// Camera zoom.
    pub scale: f32,
    pub(crate) crop: Rect,
    pub(crate) fwd: M3,
    pub(crate) inv: M3,
    pub(crate) inv_prev: M3,
}

pub(crate) fn sane_crop(c: Rect) -> Rect {
    let (x, y) = (c.x.clamp(0.0, 0.98), c.y.clamp(0.0, 0.98));
    Rect { x, y, w: c.w.clamp(0.02, 1.0 - x), h: c.h.clamp(0.02, 1.0 - y) }
}

impl Stage {
    pub fn new(p: &Project, f: &FrameState, size: (u32, u32)) -> Self {
        let (w, h) = (size.0 as f32, size.1 as f32);
        let side = w.min(h);
        let unit = side / 1080.0;
        let crop = sane_crop(p.frame.crop);
        let (rw, rh) = if p.recording.width > 0 && p.recording.height > 0 { (p.recording.width as f32, p.recording.height as f32) } else { (1920.0, 1080.0) };
        let aspect = (rw * crop.w) / (rh * crop.h);
        let bar = match p.frame.window_frame { WindowFrame::None => 0.0, WindowFrame::MacDark | WindowFrame::MacLight => 40.0, WindowFrame::WindowsDark => 36.0, WindowFrame::Browser => 50.0 };
        let chrome = (bar * unit).round();
        let pad = p.frame.padding.clamp(0.0, 0.45) * side;
        let (aw, ah) = (w - 2.0 * pad, (h - 2.0 * pad - chrome).max(1.0));
        let cw = aw.min(ah * aspect);
        // Whole pixels: at scale 1 an equally sized recording then maps 1:1 and stays perfectly crisp.
        let (cw, ch) = (cw.round().max(2.0), (cw / aspect).round().max(2.0));
        let (x, y) = (((w - cw) * 0.5).round(), ((h - ch - chrome) * 0.5).round());
        let content = [x, y + chrome, cw, ch];
        let m = |c: &Camera| {
            let s = c.scale.clamp(0.05, 50.0) as f64;
            let n = (((c.x - crop.x) / crop.w) as f64, ((c.y - crop.y) / crop.h) as f64);
            let focus = (content[0] as f64 + n.0 * cw as f64, content[1] as f64 + n.1 * ch as f64);
            let mid = (w as f64 * 0.5, h as f64 * 0.5);
            // At scale 1 the card rests in its layout place; zoomed in, the focus moves to the exact canvas centre.
            let rest = (2.0 - s).clamp(0.0, 1.0);
            let to = (mid.0 + (content[0] as f64 + cw as f64 * 0.5 - mid.0) * rest, mid.1 + (content[1] as f64 + ch as f64 * 0.5 - mid.1) * rest);
            let zoom = [[s, 0.0, -focus.0 * s], [0.0, s, -focus.1 * s], [0.0, 0.0, 1.0]];
            // Tilt leans with the camera, which already follows the pointer smoothly.
            let a = (p.frame.tilt.clamp(-45.0, 45.0) * f.zoom_amount.clamp(0.0, 1.0)) as f64 * std::f64::consts::PI / 180.0;
            let lean = |v: f64| ((v - 0.5) * 3.0).tanh();
            let ((sy, cy), (sx, cx)) = ((a * lean(n.0)).sin_cos(), (-a * lean(n.1)).sin_cos());
            let d = 2.4 * side as f64;
            let turn = [[cy, sx * sy, 0.0], [0.0, cx, 0.0], [-sy / d, sx * cy / d, 1.0]];
            mul(&[[1.0, 0.0, to.0], [0.0, 1.0, to.1], [0.0, 0.0, 1.0]], &mul(&turn, &zoom))
        };
        let fwd = m(&f.camera);
        Stage { unit, card: [x, y, cw, ch + chrome], content, chrome, scale: f.camera.scale.clamp(0.05, 50.0), crop, inv: inverse(&fwd), inv_prev: inverse(&m(&f.prev_camera)), fwd }
    }
    pub(crate) fn place(&self, x: f32, y: f32) -> (f32, f32) {
        (self.content[0] + (x - self.crop.x) / self.crop.w * self.content[2], self.content[1] + (y - self.crop.y) / self.crop.h * self.content[3])
    }
    /// Canvas px of a point of the recording (normalised), as drawn in this frame.
    pub fn source_to_canvas(&self, x: f32, y: f32) -> (f32, f32) { apply(&self.fwd, self.place(x, y)) }
    /// The reverse: which point of the recording is under a canvas px.
    pub fn canvas_to_source(&self, x: f32, y: f32) -> (f32, f32) {
        let l = apply(&self.inv, (x, y));
        (self.crop.x + (l.0 - self.content[0]) / self.content[2] * self.crop.w, self.crop.y + (l.1 - self.content[1]) / self.content[3] * self.crop.h)
    }
    /// Webcam bubble [x, y, w, h] in canvas px.
    pub fn webcam_rect(&self, p: &Project, f: &FrameState, size: (u32, u32)) -> [f32; 4] {
        let (w, h) = (size.0 as f32, size.1 as f32);
        let side = w.min(h);
        let c = &p.webcam;
        let d = side * c.size.clamp(0.03, 1.0) * if c.shrink_on_zoom { 1.0 - 0.38 * f.zoom_amount.clamp(0.0, 1.0) } else { 1.0 };
        let m = c.margin.clamp(0.0, 0.5) * side;
        let x = if matches!(c.corner, Corner::TopLeft | Corner::BottomLeft) { m } else { w - m - d };
        let y = if matches!(c.corner, Corner::TopLeft | Corner::TopRight) { m } else { h - m - d };
        [x, y, d, d]
    }
}
