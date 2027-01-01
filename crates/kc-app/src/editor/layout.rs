//! Where things land on the canvas, for hit-testing the preview. The geometry itself is kc-render's.
use eframe::egui::{pos2, vec2, Pos2, Rect, Vec2};
use kc_core::{Corner, FrameState, Project};
use kc_render::Stage;

/// Maps between the recording (0..1) and preview points.
pub struct Map { stage: Stage, canvas: Rect, k: f32, /// How much of the recording the camera keeps in view.
    pub view: Vec2 }
/// Lay out at a fixed canvas size so dragging does not depend on the window.
const SHORT: u32 = 1080;
impl Map {
    pub fn new(p: &Project, f: &FrameState, canvas: Rect) -> Self {
        let size = p.canvas_size(SHORT);
        let s = f.camera.scale.max(1e-3);
        Self { stage: Stage::new(p, f, size), canvas, k: canvas.width() / size.0 as f32, view: vec2(p.frame.crop.w / s, p.frame.crop.h / s) }
    }
    pub fn to_screen(&self, x: f32, y: f32) -> Pos2 { let c = self.stage.source_to_canvas(x, y); self.canvas.min + vec2(c.0, c.1) * self.k }
    pub fn to_video(&self, p: Pos2) -> Pos2 { let d = (p - self.canvas.min) / self.k; let c = self.stage.canvas_to_source(d.x, d.y); pos2(c.0, c.1) }
    pub fn rect(&self, r: &kc_core::Rect) -> Rect { Rect { min: self.to_screen(r.x, r.y), max: self.to_screen(r.x + r.w, r.y + r.h) } }
}
pub fn webcam_rect(p: &Project, f: &FrameState, canvas: Rect) -> Rect {
    let size = p.canvas_size(SHORT);
    let k = canvas.width() / size.0 as f32;
    let r = Stage::new(p, f, size).webcam_rect(p, f, size);
    Rect::from_min_size(canvas.min + vec2(r[0], r[1]) * k, vec2(r[2], r[3]) * k)
}
pub fn nearest_corner(p: Pos2, canvas: Rect) -> Corner {
    match (p.x < canvas.center().x, p.y < canvas.center().y) { (true, true) => Corner::TopLeft, (false, true) => Corner::TopRight, (true, false) => Corner::BottomLeft, _ => Corner::BottomRight }
}
#[cfg(test)]
mod tests {
    use super::*;
    use kc_core::Camera;
    #[test]
    fn map_round_trips_with_crop_and_zoom() {
        let mut p = Project::default();
        p.recording.width = 1920; p.recording.height = 1080;
        p.frame.crop = kc_core::Rect { x: 0.1, y: 0.2, w: 0.8, h: 0.6 };
        let mut f = FrameState::default();
        let canvas = Rect::from_min_size(pos2(40.0, 30.0), vec2(960.0, 540.0));
        f.camera = Camera { x: 0.5, y: 0.5, scale: 1.0 };
        let m = Map::new(&p, &f, canvas);
        assert!(canvas.contains(m.to_screen(0.1, 0.2)) && canvas.contains(m.to_screen(0.9, 0.8)));
        f.camera = Camera { x: 0.4, y: 0.45, scale: 2.5 };
        let m = Map::new(&p, &f, canvas);
        let q = m.to_video(m.to_screen(0.37, 0.44));
        assert!((q.x - 0.37).abs() < 1e-3 && (q.y - 0.44).abs() < 1e-3);
        // Zoomed in, the camera's focus sits in the middle of the canvas.
        assert!((m.to_screen(0.4, 0.45) - canvas.center()).length() < 1.5);
    }
}
