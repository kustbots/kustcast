//! A look = every style choice of a project, without its content. Built-in looks plus the user's own JSON files.
use kc_core::*;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Look { pub name: String, pub frame: FrameStyle, pub cursor: CursorStyle, pub webcam: WebcamStyle, pub keys: KeyOverlay, pub captions: CaptionStyle, pub zoom: ZoomSettings }
impl Default for Look { fn default() -> Self { Self { name: "Look".into(), frame: Default::default(), cursor: Default::default(), webcam: Default::default(), keys: Default::default(), captions: Default::default(), zoom: Default::default() } } }

impl Look {
    pub fn of(p: &Project, name: &str) -> Self { Self { name: name.into(), frame: p.frame.clone(), cursor: p.cursor.clone(), webcam: p.webcam.clone(), keys: p.keys.clone(), captions: p.caption_style.clone(), zoom: p.zoom.clone() } }
    /// Crop, title and aspect belong to the content, so they stay.
    pub fn apply(&self, p: &mut Project) {
        let (crop, title, aspect) = (p.frame.crop, p.frame.title.clone(), p.frame.aspect);
        p.frame = FrameStyle { crop, title, aspect, ..self.frame.clone() };
        p.cursor = self.cursor.clone();
        p.webcam = WebcamStyle { enabled: p.webcam.enabled, ..self.webcam.clone() };
        p.keys = self.keys.clone();
        p.caption_style = self.captions.clone();
        p.zoom = self.zoom.clone();
    }
}
pub fn hex(h: u32) -> Color { [(h >> 16 & 255) as f32 / 255.0, (h >> 8 & 255) as f32 / 255.0, (h & 255) as f32 / 255.0, 1.0] }
pub fn grad(a: u32, b: u32, angle: f32) -> Background { Background::Gradient { stops: vec![(0.0, hex(a)), (1.0, hex(b))], angle } }
pub fn mesh(c: [u32; 4]) -> Background { Background::Mesh { colors: c.map(hex), speed: 0.0 } }

pub fn backdrops() -> Vec<(&'static str, Background)> { vec![
    ("Dune", mesh([0xE9C9A1, 0xD98E5F, 0xF3E3CB, 0x8C5A43])), ("Shallows", mesh([0x9ED8D0, 0x2F8F96, 0xE6F2DF, 0x1C5166])), ("Dawn", mesh([0xF7C59B, 0xE98A7B, 0xFBE9D0, 0x6C7FA8])), ("Kelp", mesh([0x6F9A6B, 0x2C5A4A, 0xC9D8A4, 0x14302C])),
    ("Slate", mesh([0x4B5563, 0x2B323C, 0x6E7B8A, 0x171B21])), ("Ember", mesh([0xF2A03D, 0xC8402F, 0xFFD58A, 0x3A1414])), ("Ice", mesh([0xDCEBF5, 0xA9C8DE, 0xF6FAFC, 0x7FA3C0])), ("Night", mesh([0x1F3A5F, 0x0E1B2E, 0x35607F, 0x070C14])),
    ("Paper", grad(0xF4F1EA, 0xDDD7CA, 160.0)), ("Graphite", grad(0x2A2D33, 0x121316, 160.0)), ("Signal", grad(0xFFC24A, 0xF08A24, 135.0)), ("Moss", grad(0xB9C98F, 0x5F7F4E, 135.0)),
    ("Sky", grad(0x8EC5E8, 0x3E7FB8, 150.0)), ("Rose", grad(0xF3B6AE, 0xC9626A, 145.0)), ("Sand", grad(0xE7D5B5, 0xC7A877, 145.0)), ("Ink", grad(0x223046, 0x0B111B, 170.0)),
] }
fn bg(name: &str) -> Background { backdrops().into_iter().find(|b| b.0 == name).unwrap().1 }

pub fn built_in() -> Vec<Look> {
    let d = Look::default;
    vec![
        Look { name: "Shallows".into(), frame: FrameStyle { background: bg("Shallows"), ..d().frame }, ..d() },
        Look { name: "Studio dark".into(), frame: FrameStyle { background: bg("Graphite"), padding: 0.06, shadow: 0.85, window_frame: WindowFrame::MacDark, ..d().frame }, cursor: CursorStyle { effect_color: hex(0xF4B32C), ..d().cursor }, ..d() },
        Look { name: "Paper".into(), frame: FrameStyle { background: bg("Paper"), shadow: 0.35, radius: 10.0, border_color: [0.0, 0.0, 0.0, 0.10], ..d().frame }, cursor: CursorStyle { effect: ClickEffect::DoubleRing, effect_color: hex(0x3A4A5E), ..d().cursor }, captions: CaptionStyle { color: hex(0x1B1D21), background: [1.0, 1.0, 1.0, 0.9], highlight: hex(0xC8402F), ..d().captions }, ..d() },
        Look { name: "Launch".into(), frame: FrameStyle { background: bg("Ember"), padding: 0.09, radius: 18.0, shadow: 0.8, tilt: 5.0, motion_blur: 0.6, ..d().frame }, cursor: CursorStyle { size: 2.0, effect: ClickEffect::Shockwave, trail: CursorTrail::Comet, ..d().cursor }, zoom: ZoomSettings { scale: 2.3, transition: 0.65, ..d().zoom }, captions: CaptionStyle { anim: CaptionAnim::Pop, size: 1.2, ..d().captions }, ..d() },
        Look { name: "Tutorial".into(), frame: FrameStyle { background: bg("Ice"), padding: 0.045, radius: 10.0, shadow: 0.4, border_color: [0.0, 0.0, 0.0, 0.08], ..d().frame }, cursor: CursorStyle { size: 1.9, effect: ClickEffect::Pulse, effect_color: hex(0xF4B32C), click_sound: ClickSound::Soft, ..d().cursor }, keys: KeyOverlay { enabled: true, size: 1.15, ..d().keys }, zoom: ZoomSettings { scale: 1.7, hold: 2.2, transition: 1.0, ..d().zoom }, captions: CaptionStyle { anim: CaptionAnim::Karaoke, ..d().captions }, ..d() },
        Look { name: "Browser".into(), frame: FrameStyle { background: bg("Dawn"), window_frame: WindowFrame::Browser, radius: 12.0, ..d().frame }, ..d() },
        Look { name: "Night shift".into(), frame: FrameStyle { background: bg("Night"), shadow: 0.9, border: 1.5, border_color: [1.0, 1.0, 1.0, 0.18], ..d().frame }, cursor: CursorStyle { theme: CursorTheme::Neon, trail: CursorTrail::Fade, effect: ClickEffect::Spotlight, effect_color: hex(0x6FD3E8), ..d().cursor }, ..d() },
        Look { name: "Bare".into(), frame: FrameStyle { background: Background::Solid(hex(0x000000)), padding: 0.0, radius: 0.0, shadow: 0.0, border: 0.0, ..d().frame }, cursor: CursorStyle { size: 1.2, effect: ClickEffect::None, ..d().cursor }, ..d() },
    ]
}
pub fn dir() -> PathBuf { crate::settings::dir().join("looks") }
pub fn user() -> Vec<(PathBuf, Look)> {
    let Ok(rd) = std::fs::read_dir(dir()) else { return vec![] };
    let mut v: Vec<_> = rd.flatten().filter(|e| e.path().extension().is_some_and(|x| x == "json")).filter_map(|e| Some((e.path(), serde_json::from_slice(&std::fs::read(e.path()).ok()?).ok()?))).collect();
    v.sort_by_key(|(_, l): &(PathBuf, Look)| l.name.to_lowercase());
    v
}
pub fn file_name(name: &str) -> String {
    let s: String = name.trim().chars().map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '-' } else { c }).take(80).collect();
    let s = s.trim_end_matches(['.', ' ']);
    if s.is_empty() { "Untitled".into() } else { s.into() }
}
pub fn save(l: &Look) -> anyhow::Result<PathBuf> {
    std::fs::create_dir_all(dir())?;
    let p = dir().join(format!("{}.json", file_name(&l.name)));
    std::fs::write(&p, serde_json::to_vec_pretty(l)?)?;
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn built_ins_round_trip_and_are_sane() {
        for l in built_in() {
            let j = serde_json::to_string(&l).unwrap();
            let b: Look = serde_json::from_str(&j).unwrap();
            assert_eq!(b.frame, l.frame); assert_eq!(b.cursor, l.cursor); assert_eq!(b.zoom, l.zoom); assert_eq!(b.captions, l.captions);
            assert!((0.0..=0.3).contains(&l.frame.padding) && (1.0..=5.0).contains(&l.zoom.scale) && l.cursor.size > 0.0);
        }
    }
    #[test]
    fn apply_keeps_content() {
        let mut p = Project::default();
        p.frame.crop = Rect { x: 0.1, y: 0.0, w: 0.9, h: 1.0 };
        p.frame.title = "My app".into();
        p.frame.aspect = Aspect::Square;
        built_in()[3].apply(&mut p);
        assert_eq!((p.frame.crop.x, p.frame.title.as_str(), p.frame.aspect), (0.1, "My app", Aspect::Square));
        assert_eq!(p.cursor.trail, CursorTrail::Comet);
    }
    #[test]
    fn partial_json_loads() { let l: Look = serde_json::from_str(r#"{"name":"x","frame":{"padding":0.2}}"#).unwrap(); assert_eq!(l.frame.padding, 0.2); assert_eq!(l.cursor, CursorStyle::default()); }
    #[test]
    fn names() { assert_eq!(file_name("a/b:c?."), "a-b-c-"); assert_eq!(file_name(" ..."), "Untitled"); }
}
