//! Design tokens. Everything visual reads from here, so light and dark stay in step.
use eframe::egui::{self, epaint::text::VariationCoords, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Stroke};
use std::sync::{atomic::{AtomicBool, Ordering}, Arc};

pub struct Tokens {
    pub dark: bool,
    /// Behind everything: the stage around the preview, the library floor.
    pub stage: Color32,
    /// Panels and bars.
    pub panel: Color32,
    /// Controls at rest, and inset wells.
    pub control: Color32,
    pub control_hover: Color32,
    pub control_press: Color32,
    /// Popovers and sheets.
    pub raised: Color32,
    pub line: Color32,
    pub line_strong: Color32,
    pub text: Color32,
    pub text2: Color32,
    pub text3: Color32,
    pub accent: Color32,
    pub accent_hover: Color32,
    /// The accent as text or thin line on a panel.
    pub accent_ink: Color32,
    /// Accent wash behind selected things.
    pub accent_soft: Color32,
    pub on_accent: Color32,
    pub rec: Color32,
    pub rec_hover: Color32,
    pub ok: Color32,
    /// Timeline track colours.
    pub clip: Color32,
    pub clip_hi: Color32,
    pub note: Color32,
}

const fn c(r: u8, g: u8, b: u8) -> Color32 { Color32::from_rgb(r, g, b) }

static DARK: Tokens = Tokens {
    dark: true,
    stage: c(0x0E, 0x0F, 0x11), panel: c(0x17, 0x18, 0x1B), control: c(0x22, 0x24, 0x28), control_hover: c(0x2C, 0x2E, 0x33), control_press: c(0x1D, 0x1F, 0x22),
    raised: c(0x1A, 0x1B, 0x1F), line: c(0x27, 0x29, 0x2E), line_strong: c(0x3A, 0x3D, 0x44),
    text: c(0xEC, 0xED, 0xEF), text2: c(0xA9, 0xAD, 0xB5), text3: c(0x7B, 0x80, 0x89),
    accent: c(0xF4, 0xB3, 0x2C), accent_hover: c(0xFF, 0xC5, 0x4D), accent_ink: c(0xF4, 0xB3, 0x2C), accent_soft: c(0x3A, 0x30, 0x1A), on_accent: c(0x1C, 0x14, 0x03),
    rec: c(0xF2, 0x4B, 0x3C), rec_hover: c(0xFF, 0x62, 0x52), ok: c(0x4F, 0xC1, 0x8B),
    clip: c(0x2F, 0x3A, 0x47), clip_hi: c(0x8F, 0xA9, 0xC4), note: c(0x3E, 0xA3, 0x9B),
};
static LIGHT: Tokens = Tokens {
    dark: false,
    stage: c(0xE6, 0xE7, 0xEA), panel: c(0xF9, 0xF9, 0xFA), control: c(0xEA, 0xEB, 0xEE), control_hover: c(0xE0, 0xE2, 0xE6), control_press: c(0xD6, 0xD8, 0xDD),
    raised: c(0xFF, 0xFF, 0xFF), line: c(0xDF, 0xE1, 0xE5), line_strong: c(0xC2, 0xC6, 0xCD),
    text: c(0x18, 0x1A, 0x1E), text2: c(0x50, 0x55, 0x5E), text3: c(0x70, 0x76, 0x80),
    accent: c(0xF0, 0xAB, 0x1F), accent_hover: c(0xE2, 0x9C, 0x0E), accent_ink: c(0x8A, 0x58, 0x00), accent_soft: c(0xFB, 0xEC, 0xC8), on_accent: c(0x1C, 0x14, 0x03),
    rec: c(0xD9, 0x37, 0x29), rec_hover: c(0xC4, 0x2C, 0x1F), ok: c(0x1F, 0x8A, 0x58),
    clip: c(0xC3, 0xD0, 0xDE), clip_hi: c(0x4C, 0x6A, 0x88), note: c(0x3A, 0x9A, 0x92),
};

static IS_LIGHT: AtomicBool = AtomicBool::new(false);
pub fn t() -> &'static Tokens { if IS_LIGHT.load(Ordering::Relaxed) { &LIGHT } else { &DARK } }

pub const R: u8 = 6; // control radius
pub const R_LG: u8 = 10; // sheets
pub const ROW: f32 = 28.0; // control height
pub const ANIM: f32 = 0.14;

pub fn semi() -> FontFamily { FontFamily::Name("semi".into()) }
pub fn font(size: f32) -> FontId { FontId::new(size, FontFamily::Proportional) }
pub fn bold(size: f32) -> FontId { FontId::new(size, semi()) }
pub fn mono(size: f32) -> FontId { FontId::new(size, FontFamily::Monospace) }

pub fn mix(a: Color32, b: Color32, k: f32) -> Color32 { a.lerp_to_gamma(b, k.clamp(0.0, 1.0)) }
pub fn alpha(c: Color32, a: f32) -> Color32 { c.gamma_multiply(a) }

pub fn install_fonts(ctx: &egui::Context) {
    let mut f = FontDefinitions::default();
    let dir = std::path::PathBuf::from(std::env::var_os("WINDIR").unwrap_or("C:\\Windows".into())).join("Fonts");
    let mut add = |name: &str, file: &str, wght: Option<f32>| -> bool {
        let Ok(b) = std::fs::read(dir.join(file)) else { return false };
        let mut d = FontData::from_owned(b);
        if let Some(w) = wght { d.tweak.coords = VariationCoords::new([(b"wght", w), (b"opsz", 10.5)]); }
        f.font_data.insert(name.into(), Arc::new(d));
        true
    };
    let reg = add("ui", "SegUIVar.ttf", Some(400.0)) || add("ui", "segoeui.ttf", None);
    let semi_ok = add("ui-semi", "SegUIVar.ttf", Some(600.0)) || add("ui-semi", "seguisb.ttf", None);
    let mono_ok = add("code", "CascadiaMono.ttf", None) || add("code", "consola.ttf", None);
    let sym = add("sym", "seguisym.ttf", None);
    let base = f.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let fam = |first: Option<&str>| {
        let mut v: Vec<String> = first.into_iter().map(Into::into).collect();
        if sym { v.push("sym".into()); }
        v.extend(base.iter().cloned());
        v
    };
    f.families.insert(FontFamily::Proportional, fam(reg.then_some("ui")));
    f.families.insert(semi(), fam(if semi_ok { Some("ui-semi") } else { reg.then_some("ui") }));
    if mono_ok { f.families.entry(FontFamily::Monospace).or_default().insert(0, "code".into()); }
    ctx.set_fonts(f);
}

pub fn apply(ctx: &egui::Context, light: bool) {
    IS_LIGHT.store(light, Ordering::Relaxed);
    ctx.set_theme(if light { egui::ThemePreference::Light } else { egui::ThemePreference::Dark });
    let t = t();
    ctx.all_styles_mut(|s| {
        use egui::TextStyle::*;
        s.text_styles = [(Small, font(11.0)), (Body, font(13.0)), (Button, font(13.0)), (Heading, bold(15.0)), (Monospace, mono(12.0))].into();
        s.animation_time = ANIM;
        s.spacing.item_spacing = egui::vec2(8.0, 6.0);
        s.spacing.button_padding = egui::vec2(10.0, 5.0);
        s.spacing.interact_size = egui::vec2(28.0, ROW);
        s.spacing.menu_margin = egui::Margin::same(6);
        s.spacing.scroll = egui::style::ScrollStyle { bar_width: 8.0, floating_width: 4.0, dormant_handle_opacity: 0.0, ..egui::style::ScrollStyle::floating() };
        s.interaction.tooltip_delay = 0.45;
        s.interaction.selectable_labels = false;
        s.explanation_tooltips = false;
        let v = &mut s.visuals;
        v.dark_mode = t.dark;
        v.override_text_color = None;
        v.panel_fill = t.panel;
        v.window_fill = t.raised;
        v.window_stroke = Stroke::new(1.0, t.line_strong);
        v.window_corner_radius = CornerRadius::same(R_LG);
        v.menu_corner_radius = CornerRadius::same(8);
        let sh = egui::Shadow { offset: [0, 8], blur: 24, spread: 0, color: Color32::from_black_alpha(if t.dark { 110 } else { 40 }) };
        v.window_shadow = sh;
        v.popup_shadow = sh;
        v.extreme_bg_color = t.control;
        v.text_edit_bg_color = Some(t.control);
        v.faint_bg_color = t.control;
        v.selection.bg_fill = if t.dark { alpha(t.accent, 0.35) } else { c(0xFA, 0xD9, 0x8E) };
        v.selection.stroke = Stroke::new(1.0, t.accent_ink);
        v.hyperlink_color = t.accent_ink;
        v.text_cursor.stroke = Stroke::new(1.5, t.accent_ink);
        for (w, bg, fg) in [
            (&mut v.widgets.noninteractive, t.panel, t.text), (&mut v.widgets.inactive, t.control, t.text),
            (&mut v.widgets.hovered, t.control_hover, t.text), (&mut v.widgets.active, t.control_press, t.text), (&mut v.widgets.open, t.control_hover, t.text),
        ] {
            w.bg_fill = bg; w.weak_bg_fill = bg;
            w.fg_stroke = Stroke::new(1.0, fg);
            w.bg_stroke = Stroke::NONE;
            w.corner_radius = CornerRadius::same(R);
            w.expansion = 0.0;
        }
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, t.line);
    });
}

/// Is Windows set to light apps?
pub fn system_light() -> bool {
    use windows::{core::w, Win32::System::Registry::*};
    let mut v = 0u32;
    let mut n = 4u32;
    unsafe { RegGetValueW(HKEY_CURRENT_USER, w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"), w!("AppsUseLightTheme"), RRF_RT_REG_DWORD, None, Some(&mut v as *mut _ as _), Some(&mut n)) }.is_ok() && v == 1
}
