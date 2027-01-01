//! Our own artwork: every icon, pointer and the logo is an SVG file in `assets/`, compiled into the program.
//! Each is drawn at the exact pixel size it is shown at and cached, so it is sharp at any display scale.
use eframe::egui::{self, pos2, vec2, Color32, ColorImage, Painter, Pos2, Rect, TextureHandle, TextureOptions};
use resvg::{tiny_skia::{Pixmap, Transform}, usvg};
use std::{collections::HashMap, sync::{Arc, Mutex}};

macro_rules! icons { ($($name:ident = $file:literal),* $(,)?) => {
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    #[allow(dead_code)]
    pub enum Icon { $($name),* }
    impl Icon {
        #[allow(dead_code)]
        pub const ALL: &'static [Icon] = &[$(Icon::$name),*];
        fn svg(self) -> &'static str { match self { $(Icon::$name => include_str!(concat!("../assets/icons/", $file, ".svg"))),* } }
    }
} }

icons! {
    Screen = "screen",
    Window = "window",
    Area = "area",
    Studio = "studio",
    Mic = "mic",
    MicOff = "mic-off",
    Speaker = "speaker",
    SpeakerOff = "speaker-off",
    Camera = "camera",
    CameraOff = "camera-off",
    Sliders = "sliders",
    Timer = "timer",
    Close = "close",
    Minimize = "minimize",
    Maximize = "maximize",
    Restore = "restore",
    ChevronDown = "chevron-down",
    ChevronRight = "chevron-right",
    ChevronLeft = "chevron-left",
    Check = "check",
    Plus = "plus",
    Play = "play",
    Pause = "pause",
    Stop = "stop",
    Record = "record",
    SkipStart = "skip-start",
    SkipEnd = "skip-end",
    Undo = "undo",
    Redo = "redo",
    Split = "split",
    Trash = "trash",
    Zoom = "zoom",
    Search = "search",
    Text = "text",
    Arrow = "arrow",
    Box = "box",
    Highlight = "highlight",
    Blur = "blur",
    Pixelate = "pixelate",
    Background = "background",
    Frame = "frame",
    Cursor = "cursor",
    Keys = "keys",
    Captions = "captions",
    Audio = "audio",
    Music = "music",
    Export = "export",
    Import = "import",
    Folder = "folder",
    Film = "film",
    Settings = "settings",
    More = "more",
    Pencil = "pencil",
    Copy = "copy",
    Speed = "speed",
    Silence = "silence",
    Globe = "globe",
    App = "app",
    Script = "script",
    Warn = "warn",
    Info = "info",
    Star = "star",
    Wand = "wand",
    Save = "save",
    Fit = "fit",
    Eye = "eye",
    EyeOff = "eye-off",
    Moon = "moon",
    Sun = "sun",
    Keyframe = "keyframe",
    Reset = "reset",
}

/// Pointer art for the pickers; the same shapes the renderer puts in the video.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Pointer { Dark, Light, Windows, Dot, Ring, Neon, Hand }
impl Pointer {
    fn svg(self) -> &'static str {
        match self {
            Pointer::Dark => include_str!("../assets/cursors/dark.svg"), Pointer::Light => include_str!("../assets/cursors/light.svg"),
            Pointer::Windows => include_str!("../assets/cursors/windows.svg"), Pointer::Dot => include_str!("../assets/cursors/dot.svg"),
            Pointer::Ring => include_str!("../assets/cursors/ring.svg"), Pointer::Neon => include_str!("../assets/cursors/neon.svg"),
            Pointer::Hand => include_str!("../assets/cursors/hand.svg"),
        }
    }
    /// The hot spot on the 40 x 40 drawing.
    fn hot(self) -> (f32, f32) { match self { Pointer::Dot | Pointer::Ring => (20.0, 20.0), Pointer::Hand => (14.5, 6.5), _ => (12.0, 8.0) } }
}

/// Premultiplied RGBA, `px` square.
pub fn raster(svg: &str, px: u32) -> Vec<u8> {
    let tree = usvg::Tree::from_str(svg, &usvg::Options::default(), &Default::default()).expect("built-in artwork is valid");
    let mut out = Pixmap::new(px.max(1), px.max(1)).expect("icon size");
    resvg::render(&tree, Transform::from_scale(px as f32 / tree.size().width(), px as f32 / tree.size().height()), &mut out.as_mut());
    out.take()
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Key { Icon(Icon, u32), Pointer(Pointer, u32), Logo(Color32, Color32, u32) }
type Cache = Arc<Mutex<HashMap<Key, TextureHandle>>>;

fn texture(ctx: &egui::Context, key: Key) -> TextureHandle {
    let cache: Cache = ctx.data_mut(|d| d.get_temp_mut_or_default::<Cache>(egui::Id::unique("kc-art")).clone());
    if let Some(t) = cache.lock().unwrap().get(&key) { return t.clone(); }
    let hex = |c: Color32| format!("#{:02X}{:02X}{:02X}", c.r(), c.g(), c.b());
    let (svg, px) = match key {
        // Small icons get a slightly heavier line, or they look faint.
        Key::Icon(i, px) => (i.svg().replace("currentColor", "#fff").replacen("stroke-width=\"1.6\"", &format!("stroke-width=\"{:.3}\"", (1.2 * 24.0 / px as f32).clamp(1.6, 2.0)), 1), px),
        Key::Pointer(p, px) => (p.svg().to_string(), px),
        Key::Logo(a, b, px) => (include_str!("../assets/logo.svg").replace("stroke=\"#F4B32C\"", &format!("stroke=\"{}\"", hex(a))).replace("\"currentColor\"", &format!("\"{}\"", hex(b))), px),
    };
    let img = ColorImage::from_rgba_premultiplied([px as usize; 2], &raster(&svg, px));
    let t = ctx.load_texture("art", img, TextureOptions::LINEAR);
    let mut c = cache.lock().unwrap();
    if c.len() > 600 { c.clear(); }
    c.insert(key, t.clone());
    t
}
fn blit(p: &Painter, t: &TextureHandle, rect: Rect, tint: Color32) { p.image(t.id(), rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), tint); }
/// Whole pixels, so nothing is resampled.
fn snap(p: &Painter, center: Pos2, size: f32) -> (Rect, u32) {
    let ppp = p.pixels_per_point();
    let px = (size * ppp).round().max(1.0);
    let min = ((center.to_vec2() - egui::Vec2::splat(size / 2.0)) * ppp).round() / ppp;
    (Rect::from_min_size(min.to_pos2(), egui::Vec2::splat(px / ppp)), px as u32)
}

/// Draw `icon` in `color`, `size` points wide.
pub fn at(p: &Painter, center: Pos2, size: f32, icon: Icon, color: Color32) {
    if color == Color32::TRANSPARENT { return; }
    let (r, px) = snap(p, center, size);
    blit(p, &texture(p.ctx(), Key::Icon(icon, px)), r, color);
}
/// Draw a pointer with its hot spot at `tip`; `h` is the height of the arrow.
pub fn pointer(p: &Painter, tip: Pos2, h: f32, which: Pointer, tint: Color32) {
    let k = h / 20.3;
    let (x, y) = which.hot();
    let px = (40.0 * k * p.pixels_per_point()).ceil() as u32;
    blit(p, &texture(p.ctx(), Key::Pointer(which, px)), Rect::from_min_size(tip - vec2(x, y) * k, egui::Vec2::splat(40.0 * k)), tint);
}
/// The Kustcast mark: a pointer and the ring its click sends out.
pub fn logo(p: &Painter, rect: Rect, ring: Color32, ink: Color32) {
    let (r, px) = snap(p, rect.center(), rect.width());
    blit(p, &texture(p.ctx(), Key::Logo(ring, ink, px)), r, Color32::WHITE);
}

/// The app icon, straight alpha. Small sizes have their own simpler drawing.
pub fn app_icon(px: u32) -> Vec<u8> {
    let mut v = raster(if px <= 32 { include_str!("../assets/app-icon-small.svg") } else { include_str!("../assets/app-icon.svg") }, px);
    for c in v.chunks_exact_mut(4) { if c[3] > 0 { let a = c[3] as u32; for i in 0..3 { c[i] = (c[i] as u32 * 255 / a).min(255) as u8; } } }
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Every file parses, draws something, stays inside its frame, and holds no text (so no emoji either).
    #[test]
    fn all_artwork_draws() {
        let all = Icon::ALL.iter().map(|i| (format!("{i:?}"), i.svg())).chain([Pointer::Dark, Pointer::Light, Pointer::Windows, Pointer::Dot, Pointer::Ring, Pointer::Neon, Pointer::Hand].map(|p| (format!("{p:?}"), p.svg())));
        for (name, svg) in all {
            assert!(!svg.contains("<text") && svg.is_ascii(), "{name}");
            let px = raster(svg, 96);
            assert!(px.chunks_exact(4).filter(|c| c[3] > 100).count() > 80, "{name} is empty");
            let edge = (0..96).any(|i| [(i, 0), (i, 95), (0, i), (95, i)].iter().any(|(x, y)| px[(y * 96 + x) * 4 + 3] > 8));
            assert!(!edge, "{name} is cut off");
        }
        assert_eq!(app_icon(32).len(), 32 * 32 * 4);
    }
    /// Nothing the user can read is an emoji or a picture character.
    #[test]
    fn no_emoji_in_the_sources() {
        fn walk(d: &std::path::Path, out: &mut Vec<std::path::PathBuf>) { for e in std::fs::read_dir(d).unwrap().flatten() { let p = e.path(); if p.is_dir() { walk(&p, out) } else if p.extension().is_some_and(|x| x == "rs") { out.push(p) } } }
        let mut files = vec![];
        walk(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(".."), &mut files);
        assert!(files.len() > 20);
        for f in files {
            let s = std::fs::read_to_string(&f).unwrap();
            if let Some(c) = s.chars().find(|c| matches!(*c as u32, 0x2600..=0x27BF | 0x2B00..=0x2BFF | 0xFE0F | 0x1F000..=0x1FAFF)) { panic!("{c:?} in {}", f.display()); }
        }
    }
    /// Contact sheet for looking at: `KC_SHEET=out.png cargo test -p kc-app sheet -- --ignored`.
    #[test]
    #[ignore]
    fn sheet() {
        let Ok(out) = std::env::var("KC_SHEET") else { return };
        let mut im = image::RgbaImage::from_pixel(1500, 1290, image::Rgba([23, 24, 27, 255]));
        let mut put = |px: Vec<u8>, n: u32, x: u32, y: u32| for j in 0..n { for i in 0..n {
            let s = &px[((j * n + i) * 4) as usize..][..4];
            let d = im.get_pixel_mut(x + i, y + j);
            for c in 0..3 { d.0[c] = (s[c] as u32 + d.0[c] as u32 * (255 - s[3] as u32) / 255).min(255) as u8; }
        } };
        for (i, ic) in Icon::ALL.iter().enumerate() {
            let (x, y) = (10 + (i as u32 % 12) * 124, 10 + (i as u32 / 12) * 130);
            put(raster(&ic.svg().replace("currentColor", "#ECEDEF"), 84), 84, x, y);
            put(raster(&ic.svg().replace("currentColor", "#ECEDEF"), 20), 20, x + 92, y);
            put(raster(&ic.svg().replace("currentColor", "#ECEDEF"), 15), 15, x + 94, y + 34);
        }
        for (i, p) in [Pointer::Dark, Pointer::Light, Pointer::Windows, Pointer::Dot, Pointer::Ring, Pointer::Neon, Pointer::Hand].iter().enumerate() { put(raster(p.svg(), 130), 130, 10 + i as u32 * 140, 800); }
        for (x, n) in [(10, 256), (290, 128), (440, 64), (520, 48), (590, 40), (650, 32), (700, 24), (740, 16)] { put(raster(if n <= 32 { include_str!("../assets/app-icon-small.svg") } else { include_str!("../assets/app-icon.svg") }, n), n, x, 980); }
        put(raster(&include_str!("../assets/logo.svg").replace("currentColor", "#ECEDEF"), 160), 160, 820, 980);
        put(raster(&include_str!("../assets/logo.svg").replace("currentColor", "#ECEDEF"), 24), 24, 1000, 980);
        im.save(out).unwrap();
    }
}
