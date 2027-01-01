//! Pure coordinate maths: which pixels are recorded, where they land in the video, and how a screen
//! position becomes a normalised video position. Video and input share these functions.
use kc_core::Rect;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Px { pub x: i32, pub y: i32, pub w: i32, pub h: i32 }

/// `src` pixels of the captured content are drawn to `dst` pixels of an `out`-sized video.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fit { pub src: Px, pub dst: Px, pub out: (u32, u32) }

/// H.264 hardware limits: 4096 per side; very small sizes are refused by some encoders.
const MAX_SIDE: f64 = 4096.0;
const MIN_SIDE: f64 = 144.0;

pub fn crop_px(content: (u32, u32), area: Option<Rect>) -> Px {
    let (w, h) = (content.0.max(1) as i32, content.1.max(1) as i32);
    let Some(a) = area else { return Px { x: 0, y: 0, w, h } };
    let axis = |p: f32, s: f32, n: i32| {
        let x = ((p * n as f32).round() as i32).clamp(0, n - 1);
        (x, ((s * n as f32).round() as i32).clamp(1, n - x))
    };
    let ((x, w), (y, h)) = (axis(a.x, a.w, w), axis(a.y, a.h, h));
    Px { x, y, w, h }
}

/// Even video size for a crop: 1:1 wherever the encoder allows it.
pub fn output_size(crop: Px) -> (u32, u32) {
    let (w, h) = (crop.w.max(1) as f64, crop.h.max(1) as f64);
    let up = (MIN_SIDE / w.min(h)).max(1.0);
    let s = up.min(MAX_SIDE / w.max(h));
    let even = |v: f64| (((v * s).clamp(MIN_SIDE, MAX_SIDE)) as u32) & !1;
    (even(w), even(h))
}

/// Centre the crop in the video, keeping its shape. A one-pixel difference is trimmed, not scaled, so text stays sharp.
pub fn fit(content: (u32, u32), area: Option<Rect>, out: (u32, u32)) -> Fit {
    let mut src = crop_px(content, area);
    let (ow, oh) = (out.0 as i32, out.1 as i32);
    if (0..=1).contains(&(src.w - ow)) && (0..=1).contains(&(src.h - oh)) {
        src.w = ow; src.h = oh;
        return Fit { src, dst: Px { x: 0, y: 0, w: ow, h: oh }, out };
    }
    let s = (ow as f64 / src.w as f64).min(oh as f64 / src.h as f64);
    let even = |v: f64, max: i32| (((v / 2.0).round() as i32) * 2).clamp(2, max);
    let (w, h) = (even(src.w as f64 * s, ow), even(src.h as f64 * s, oh));
    Fit { src, dst: Px { x: ((ow - w) / 2) & !1, y: ((oh - h) / 2) & !1, w, h }, out }
}

/// Physical screen pixel to normalised video position. `origin` is the top-left of the captured content on screen.
pub fn to_video(f: &Fit, origin: (i32, i32), x: f64, y: f64) -> (f32, f32) {
    let m = |p: f64, o: i32, s: i32, sw: i32, d: i32, dw: i32, out: u32| ((d as f64 + (p - (o + s) as f64) / sw.max(1) as f64 * dw as f64) / out.max(1) as f64) as f32;
    (m(x, origin.0, f.src.x, f.src.w, f.dst.x, f.dst.w, f.out.0), m(y, origin.1, f.src.y, f.src.h, f.dst.y, f.dst.h, f.out.1))
}
pub fn rect_to_video(f: &Fit, origin: (i32, i32), r: Px) -> Rect {
    let (x, y) = to_video(f, origin, r.x as f64, r.y as f64);
    let (x2, y2) = to_video(f, origin, (r.x + r.w) as f64, (r.y + r.h) as f64);
    Rect { x, y, w: x2 - x, h: y2 - y }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn near(a: (f32, f32), b: (f32, f32)) { assert!((a.0 - b.0).abs() < 1e-4 && (a.1 - b.1).abs() < 1e-4, "{a:?} != {b:?}"); }
    #[test]
    fn negative_monitor() {
        let f = fit((1920, 1080), None, (1920, 1080));
        near(to_video(&f, (-1920, 48), -960.0, 588.0), (0.5, 0.5));
        near(to_video(&f, (-1920, 48), 0.0, 48.0), (1.0, 0.0));
    }
    #[test]
    fn area_crop() {
        let a = Some(Rect { x: 0.25, y: 0.5, w: 0.5, h: 0.25 });
        let c = crop_px((1920, 1080), a);
        assert_eq!(c, Px { x: 480, y: 540, w: 960, h: 270 });
        let f = fit((1920, 1080), a, output_size(c));
        near(to_video(&f, (-1920, 0), -1920.0 + 480.0, 540.0), (0.0, 0.0));
        near(to_video(&f, (-1920, 0), -1920.0 + 960.0, 675.0), (0.5, 0.5));
        assert_eq!(crop_px((100, 100), Some(Rect { x: 2.0, y: -1.0, w: 5.0, h: 0.0 })), Px { x: 99, y: 0, w: 1, h: 1 });
    }
    #[test]
    fn odd_sizes_trim_one_pixel() {
        let c = crop_px((801, 603), None);
        let o = output_size(c);
        assert_eq!(o, (800, 602));
        let f = fit((801, 603), None, o);
        assert_eq!((f.src.w, f.src.h, f.dst.w, f.dst.h), (800, 602, 800, 602));
    }
    #[test]
    fn limits() {
        assert_eq!(output_size(Px { x: 0, y: 0, w: 5120, h: 1440 }), (4096, 1152));
        let (w, h) = output_size(Px { x: 0, y: 0, w: 300, h: 40 });
        assert!(h == 144 && w == 1080);
    }
    #[test]
    fn resized_window_is_letterboxed_and_mapping_follows() {
        let f = fit((400, 800), None, (800, 800));
        assert_eq!(f.dst, Px { x: 200, y: 0, w: 400, h: 800 });
        near(to_video(&f, (10, 20), 10.0, 20.0), (0.25, 0.0));
        near(to_video(&f, (10, 20), 410.0, 820.0), (0.75, 1.0));
        let r = rect_to_video(&f, (10, 20), Px { x: 10, y: 20, w: 400, h: 400 });
        assert!((r.w - 0.5).abs() < 1e-4 && (r.h - 0.5).abs() < 1e-4);
    }
}
