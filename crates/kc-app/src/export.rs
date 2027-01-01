//! Export sheet, progress and the background worker.
use crate::{app::App, editor::Editor, icons::{self, Icon}, looks, platform, settings::Settings, theme::{self, alpha, bold, font, t}, widgets::*};
use eframe::egui::{self, pos2, vec2, Align2, Rect, Sense, Stroke, Ui};
use kc_core::{Background, Project};
use kc_render::{ExportProgress, ExportSettings, Format, Layer};
use std::{path::PathBuf, sync::{atomic::{AtomicBool, Ordering}, Arc}, time::Instant};

pub struct Job { pub p: ExportProgress, pub cancel: Arc<AtomicBool>, pub started: Instant }
pub struct Done { pub out: PathBuf, pub bytes: u64, pub took: f64 }
pub struct ExportUi { pub open: bool, pub s: ExportSettings, name: String, dir: PathBuf, pub job: Option<Job>, pub done: Option<Done>, pub failed: Option<String>, overwrite: bool, chip: Option<egui::Id>, /// Encoders found to work, for a format and size.
    pub enc: Option<((Format, u32), Option<Vec<String>>)> }

pub fn ext(f: Format) -> &'static str { match f { Format::Gif => "gif", Format::WebmAlpha => "webm", Format::ProRes4444 => "mov", _ => "mp4" } }
/// A rough file size. Screen content compresses well, so this leans on pixels per second and quality.
fn maker(encoder: &str) -> Option<&'static str> { if encoder.ends_with("_nvenc") { Some("NVIDIA") } else if encoder.ends_with("_amf") { Some("AMD") } else if encoder.ends_with("_qsv") { Some("Intel") } else { None } }
pub fn estimate(s: &ExportSettings, size: (u32, u32), seconds: f64) -> u64 {
    let px = size.0 as f64 * size.1 as f64 * s.fps as f64;
    let q = s.quality.clamp(0.0, 1.0) as f64;
    // Bits per pixel at low and high quality.
    let (lo, hi): (f64, f64) = match s.format { Format::Mp4H264 => (0.02, 0.11), Format::Mp4Hevc => (0.013, 0.07), Format::Mp4Av1 => (0.010, 0.055), Format::WebmAlpha => (0.018, 0.09), Format::Gif => (0.5, 1.3), Format::ProRes4444 => (3.6, 3.6) };
    let sound = if s.format == Format::Gif { 0.0 } else { 192_000.0 };
    // Extra frames cost less than the first 30.
    let f: f64 = if s.format == Format::ProRes4444 || s.format == Format::Gif { 1.0 } else { (30.0f64 / s.fps.max(1) as f64).powf(0.45).min(1.3) };
    ((px * (lo * (hi / lo).powf(q)) * f + sound) * seconds / 8.0) as u64
}
pub fn bytes(b: u64) -> String { let m = b as f64 / 1e6; if m >= 1000.0 { format!("{:.1} GB", m / 1000.0) } else if m >= 10.0 { format!("{m:.0} MB") } else if m >= 1.0 { format!("{m:.1} MB") } else { format!("{:.0} KB", (b as f64 / 1e3).max(1.0)) } }
pub fn eta(s: f32) -> String { if !s.is_finite() || s <= 0.0 { "Working out the time left".into() } else if s < 60.0 { format!("{:.0} s left", s.ceil()) } else { let s = s.ceil() as u32; format!("{}:{:02} left", s / 60, s % 60) } }

impl ExportUi {
    pub fn new(s: &Settings) -> Self {
        let dir = s.export_dir.clone().unwrap_or_else(|| platform::videos_dir());
        Self { open: false, s: ExportSettings { format: Format::Mp4H264, short_side: 1080, fps: 60, quality: 0.7, hardware: true, layer: Layer::All, out: PathBuf::new(), srt: false }, name: String::new(), dir, job: None, done: None, failed: None, overwrite: false, chip: None, enc: None }
    }
    pub fn reset_for(&mut self, e: &Editor, s: &Settings) {
        self.open = false; self.name = looks::file_name(&e.p.name); self.done = None; self.failed = None;
        self.dir = s.export_dir.clone().unwrap_or_else(platform::videos_dir);
        self.s.fps = if e.p.recording.fps > 0.0 && e.p.recording.fps < 45.0 { 30 } else { 60 };
        if e.p.recording.webcam.is_none() { self.s.layer = Layer::All; }
    }
    pub fn running(&self) -> bool { self.job.is_some() }
    #[cfg(test)]
    pub fn aim(&mut self, dir: &std::path::Path, name: &str, short_side: u32, fps: u32) { self.dir = dir.into(); self.name = name.into(); self.s.short_side = short_side; self.s.fps = fps; }
    fn target(&self) -> PathBuf { self.dir.join(format!("{}.{}", looks::file_name(&self.name), ext(self.s.format))) }
    /// Progress in the title bar, visible from every screen.
    pub fn chip(&mut self, ui: &mut Ui) {
        let t = t();
        let Some(j) = &self.job else { return };
        let (r, resp) = ui.allocate_exact_size(vec2(150.0, 28.0), Sense::click());
        let a = anim(ui, &resp, self.open);
        let p = ui.painter();
        p.rect_filled(r, theme::R, alpha(t.control_hover, a.hover.max(a.on)));
        p.text(r.left_center() + vec2(10.0, -4.0), Align2::LEFT_CENTER, "Exporting", font(11.5), t.text2);
        p.text(r.right_center() + vec2(-10.0, -4.0), Align2::RIGHT_CENTER, format!("{:.0}%", j.p.fraction * 100.0), bold(11.5), t.text);
        bar(p, Rect::from_min_size(pos2(r.min.x + 10.0, r.max.y - 7.0), vec2(r.width() - 20.0, 3.0)), j.p.fraction);
        focus_ring(ui, &resp, r, theme::R);
        self.chip = Some(resp.id);
        if tip(resp.on_hover_cursor(egui::CursorIcon::PointingHand), &eta(j.p.eta_seconds), "").clicked() { self.open = !self.open; }
    }
}

pub fn start(a: &mut App) {
    let Some(e) = &mut a.editor else { return };
    // The exporter works on this snapshot and reads the clicks and keys from the project folder.
    if !a.offline { e.save_now(); }
    let ev = e.ev.clone();
    let (p, dir): (Project, PathBuf) = (e.p.clone(), e.dir.clone());
    let mut s = a.export.s.clone();
    s.out = a.export.target();
    let cancel = Arc::new(AtomicBool::new(false));
    let out = s.out.clone();
    let o = &mut a.export;
    o.failed = None; o.done = None; o.overwrite = false;
    o.job = Some(Job { p: Default::default(), cancel: cancel.clone(), started: Instant::now() });
    let c2 = cancel.clone();
    a.jobs.run("export", move |j| {
        if let Some(d) = s.out.parent() { let _ = std::fs::create_dir_all(d); }
        if !dir.join("events.json").is_file() { Project::save_events(&dir, &ev)?; }
        let mut last: Option<Instant> = None;
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| kc_render::export(&p, &dir, &s, &mut |p| {
            if last.is_none_or(|l| l.elapsed().as_millis() > 80) { last = Some(Instant::now()); j.post(move |a| if let Some(j) = &mut a.export.job { j.p = p; }); }
            !cancel.load(Ordering::Relaxed)
        }))).unwrap_or_else(|_| Err(anyhow::anyhow!("the exporter crashed; see the log")))
    }, move |a, r| {
        let took = a.export.job.take().map(|j| j.started.elapsed().as_secs_f64()).unwrap_or(0.0);
        if c2.load(Ordering::Relaxed) && r.is_err() { a.toasts.add(Tone::Info, "Export cancelled"); return; }
        match r {
            Ok(()) => { let bytes = std::fs::metadata(&out).map(|m| m.len()).unwrap_or(0); if !a.export.open { a.toasts.add(Tone::Good, format!("Exported {}", out.file_name().unwrap_or_default().to_string_lossy())); a.export.open = a.screen == crate::app::Screen::Editor; } a.export.done = Some(Done { out, bytes, took }); }
            Err(e) => { log::error!("export: {e:#}"); a.export.failed = Some(format!("{e:#}")); a.toasts.add(Tone::Bad, "The export failed"); }
        }
    });
}

pub fn ui(a: &mut App, ui: &mut Ui, side: Rect) {
    let t = t();
    let body = side.shrink2(vec2(20.0, 0.0));
    let foot = body.with_min_y(body.max.y - 108.0);
    let mut c = ui.new_child(egui::UiBuilder::new().id_salt("export").max_rect(body.with_max_y(foot.min.y)));
    c.set_clip_rect(side.with_max_y(foot.min.y));
    let Some(e) = &a.editor else { return };
    let (dur, has_cam, clear, caps) = (e.dur(), e.p.recording.webcam.is_some(), matches!(e.p.frame.background, Background::Transparent), !e.p.captions.is_empty());
    let size = e.p.canvas_size(a.export.s.short_side);
    let (rw, rh) = (e.p.recording.width, e.p.recording.height);
    let x = &mut a.export;
    c.add_space(14.0);
    c.horizontal(|ui| {
        ui.label(egui::RichText::new("Export").font(bold(15.0)).color(t.text));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| if icon_btn(ui, Icon::Close, "Close", "Esc").clicked() { x.open = false; });
    });
    c.add_space(6.0);
    let busy = x.job.is_some();
    egui::ScrollArea::vertical().id_salt("exp").auto_shrink(false).show(&mut c, |ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
        ui.add_enabled_ui(!busy, |ui| {
            label(ui, "Format");
            let gap = 6.0;
            let w = cols(ui, 3, gap);
            ui.spacing_mut().item_spacing = vec2(gap, gap);
            const F: [(Format, &str, &str); 6] = [(Format::Mp4H264, "MP4", "Plays anywhere"), (Format::Mp4Hevc, "HEVC", "Smaller file"), (Format::Mp4Av1, "AV1", "Smallest file"), (Format::Gif, "GIF", "Short loops"), (Format::WebmAlpha, "WebM", "See-through"), (Format::ProRes4444, "ProRes", "For editing")];
            for row in F.chunks(3) { ui.horizontal(|ui| for (f, n, d) in row {
                let (r, resp) = ui.allocate_exact_size(vec2(w, 48.0), Sense::click());
                let on = x.s.format == *f;
                let an = anim(ui, &resp, on);
                let p = ui.painter();
                p.rect_filled(r, 7, theme::mix(theme::mix(t.control, t.control_hover, an.hover), t.accent_soft, an.on));
                if an.on > 0.0 { p.rect_stroke(r, 7, Stroke::new(1.5, alpha(t.accent, an.on)), egui::StrokeKind::Inside); }
                p.text(r.center() - vec2(0.0, 8.0), Align2::CENTER_CENTER, n, bold(13.0), t.text);
                p.text(r.center() + vec2(0.0, 10.0), Align2::CENTER_CENTER, d, font(11.0), t.text2);
                focus_ring(ui, &resp, r, 7);
                resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, on, *n));
                if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() { x.s.format = *f; if *f == Format::Gif { x.s.fps = x.s.fps.min(30); x.s.short_side = x.s.short_side.min(1080); } }
            }); }
            ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
            if clear && !matches!(x.s.format, Format::WebmAlpha | Format::ProRes4444 | Format::Gif) { hint(ui, "The backdrop is see-through, but this format cannot keep that. It will be black."); }
            ui.add_space(6.0);
            label(ui, "Resolution");
            segmented(ui, "res", &mut x.s.short_side, &[(720, "720p"), (1080, "1080p"), (1440, "1440p"), (2160, "4K")]);
            hint(ui, &format!("{} × {}{}", size.0, size.1, if x.s.short_side > rw.min(rh).max(1) { ", larger than the recording" } else { "" }));
            ui.add_space(4.0);
            label(ui, "Frames per second");
            if x.s.format == Format::Gif { segmented(ui, "fpsg", &mut x.s.fps, &[(10, "10"), (15, "15"), (24, "24"), (30, "30")]); } else { segmented(ui, "fps", &mut x.s.fps, &[(24, "24"), (30, "30"), (60, "60"), (120, "120")]); }
            ui.add_space(4.0);
            if x.s.format != Format::ProRes4444 { slider("Quality", 0.0..=1.0, 0.7).show(ui, &mut x.s.quality); }
            if has_cam { ui.add_space(4.0); label(ui, "Include"); segmented(ui, "layer", &mut x.s.layer, &[(Layer::All, "Everything"), (Layer::ScreenOnly, "Screen"), (Layer::WebcamOnly, "Webcam")]); }
            ui.add_space(4.0);
            if matches!(x.s.format, Format::Mp4H264 | Format::Mp4Hevc | Format::Mp4Av1) {
                let key = (x.s.format, x.s.short_side);
                // Which encoders really work here takes a moment to find out, once per size.
                if x.enc.as_ref().is_none_or(|e| e.0 != key) && !a.offline {
                    x.enc = Some((key, None));
                    a.jobs.run("encoders", move |_| kc_render::available_encoders(key.0, key.1), move |a, v| if a.export.enc.as_ref().is_some_and(|e| e.0 == key) { a.export.enc = Some((key, Some(v))); });
                }
                let found = x.enc.as_ref().and_then(|e| e.1.as_ref());
                let chip = found.and_then(|v| v.iter().find_map(|n| maker(n)));
                ui.add_enabled_ui(found.is_none() || chip.is_some(), |ui| toggle(ui, "Use the graphics card to encode", &mut x.s.hardware));
                if found.is_some() { hint(ui, &match chip { Some(m) if x.s.hardware => format!("Encoding on your {m} graphics. Faster, with slightly larger files."), Some(_) => "Encoding on the processor. Slower, with slightly smaller files.".into(), None => "This graphics card cannot encode this format at this size, so the processor does it.".into() }); }
            }
            ui.add_enabled_ui(caps, |ui| toggle(ui, "Also save captions as .srt", &mut x.s.srt));
            if !caps { x.s.srt = false; }
            section(ui, "Save as", false);
            if input(ui, &mut x.name, "File name", ui.available_width()).changed() { x.overwrite = false; }
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(ui.available_width() - 84.0, theme::ROW), Sense::hover());
                icons::at(ui.painter(), r.left_center() + vec2(9.0, 0.0), 15.0, Icon::Folder, t.text3);
                text_in(ui.painter(), r.with_min_x(r.min.x + 24.0), &x.dir.display().to_string(), font(12.0), t.text2);
                if btn("Change…").w(76.0).show(ui).clicked() { let d = x.dir.clone(); a.jobs.run("choose folder", move |_| rfd::FileDialog::new().set_directory(d).pick_folder(), |a, d| if let Some(d) = d { a.export.dir = d.clone(); a.settings.export_dir = Some(d); a.save_settings(); }); }
            });
        });
    });
    // Footer: estimate and button, progress, or the result.
    ui.painter().hline(side.x_range(), foot.min.y, Stroke::new(1.0, t.line));
    let mut f = ui.new_child(egui::UiBuilder::new().id_salt("expf").max_rect(foot.shrink2(vec2(0.0, 12.0))));
    f.spacing_mut().item_spacing = vec2(8.0, 6.0);
    let x = &mut a.export;
    let mut go = false;
    if let Some(j) = &x.job {
        let g = f.cursor().min;
        f.painter().text(g + vec2(0.0, 8.0), Align2::LEFT_CENTER, format!("{:.0}%", j.p.fraction * 100.0), bold(14.0), t.text);
        f.painter().text(pos2(foot.max.x, g.y + 8.0), Align2::RIGHT_CENTER, if j.cancel.load(Ordering::Relaxed) { "Cancelling…".into() } else { eta(j.p.eta_seconds) }, font(12.0), t.text2);
        f.add_space(20.0);
        progress(&mut f, j.p.fraction, 6.0);
        f.add_space(2.0);
        f.horizontal(|ui| {
            label(ui, &if j.p.fps > 0.0 { format!("{:.0} frames per second, {}", j.p.fps, bytes(j.p.bytes)) } else { "You can keep editing".into() });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| if btn("Cancel").show(ui).clicked() { j.cancel.store(true, Ordering::Relaxed); });
        });
    } else if let Some(d) = &x.done {
        let mut close = false;
        f.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
            icons::at(ui.painter(), r.center(), 18.0, Icon::Check, t.ok);
            ui.label(egui::RichText::new("Exported").font(bold(13.0)).color(t.text));
            label(ui, &format!("{} in {}", bytes(d.bytes), if d.took < 60.0 { format!("{:.0} s", d.took.max(1.0)) } else { clock(d.took, false) }));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| if btn("Again").ghost().tip("Export with other settings", "").show(ui).clicked() { close = true; });
        });
        f.horizontal(|ui| {
            let w = cols(ui, 3, 8.0);
            if btn("Play").icon(Icon::Play).primary().h(34.0).w(w).show(ui).clicked() { platform::open(&d.out.display().to_string()); }
            if btn("Folder").icon(Icon::Folder).h(34.0).w(w).tip("Show the file in its folder", "").show(ui).clicked() { platform::reveal(&d.out); }
            if btn("Copy").icon(Icon::Copy).h(34.0).w(w).tip("Copy the file, then paste it in a chat or folder", "").show(ui).clicked() { match platform::copy_file(&d.out) { Ok(()) => a.toasts.add(Tone::Good, "File copied. Paste it anywhere."), Err(e) => a.toasts.add(Tone::Bad, format!("Could not copy the file: {e:#}")) } }
        });
        if close { x.done = None; }
    } else {
        let out = x.target();
        f.horizontal(|ui| {
            label(ui, if x.failed.is_some() { "Export failed" } else if x.overwrite { "This file already exists" } else { "About" });
            if let Some(e) = &x.failed { let r = ui.available_rect_before_wrap(); text_in(ui.painter(), r.with_max_y(r.min.y + 18.0), e, font(12.0), t.rec); let h = ui.allocate_rect(r.with_max_y(r.min.y + 18.0), Sense::hover()); tip(h, e, ""); }
            else if !x.overwrite { ui.label(egui::RichText::new(bytes(estimate(&x.s, size, dur))).font(bold(12.5)).color(t.text)); ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| label(ui, &clock(dur, false))); }
        });
        let w = f.available_width();
        f.add_enabled_ui(!x.name.trim().is_empty() && dur > 0.05, |ui| {
            if x.overwrite { ui.horizontal(|ui| { let w = (w - 8.0) / 2.0; if btn("Replace it").kind(Kind::Danger).h(38.0).w(w).show(ui).clicked() { go = true; } if btn("Keep both").h(38.0).w(w).show(ui).clicked() { let base = x.name.clone(); x.name = (2..).map(|n| format!("{base} {n}")).find(|n| !x.dir.join(format!("{}.{}", looks::file_name(n), ext(x.s.format))).exists()).unwrap(); go = true; } }); }
            else if btn(if x.failed.is_some() { "Try again" } else { "Export video" }).icon(Icon::Export).primary().h(38.0).w(w).show(ui).clicked() { if out.exists() { x.overwrite = true; } else { go = true; } }
        });
    }
    if go { if a.has_ffmpeg || a.offline { start(a) } else { a.sheet = Some(crate::app::Sheet::Ffmpeg) } }
    if ui.input(|i| i.key_pressed(egui::Key::Escape)) && !ui.ctx().any_popup_open() && !ui.ctx().text_edit_focused() && a.sheet.is_none() { a.export.open = false; }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn estimates_are_sane() {
        let mut s = ExportSettings { format: Format::Mp4H264, short_side: 1080, fps: 60, quality: 0.7, hardware: true, layer: Layer::All, out: PathBuf::new(), srt: false };
        let a = estimate(&s, (1920, 1080), 60.0);
        assert!((20_000_000..80_000_000).contains(&a), "{a}");
        s.fps = 30;
        let b = estimate(&s, (1920, 1080), 60.0);
        assert!(b < a && b > a / 2);
        s.format = Format::Mp4Hevc;
        assert!(estimate(&s, (1920, 1080), 60.0) < b);
        assert_eq!((bytes(1_500_000), bytes(42_400_000), eta(75.0)), ("1.5 MB".into(), "42 MB".into(), "1:15 left".into()));
    }
}
