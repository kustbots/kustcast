//! Home: recent projects, import, rename, delete.
use crate::{app::{App, Jobs}, icons::{self, Icon}, looks, platform, theme::{alpha, bold, font, mix, t}, widgets::*};
use anyhow::{Context as _, Result};
use eframe::egui::{self, pos2, vec2, Align2, Color32, Id, Rect, Sense, Stroke, StrokeKind, Ui};
use kc_core::Project;
use std::{path::{Path, PathBuf}, time::SystemTime};

pub struct Item { pub dir: PathBuf, pub name: String, pub duration: f64, pub modified: SystemTime, pub source: String, pub thumb: Option<egui::TextureHandle> }
#[derive(Default)]
pub struct Library { pub items: Vec<Item>, pub loaded: bool, pub query: String, rename: Option<(PathBuf, String, bool)>, delete: Option<PathBuf>, pub opening: Option<PathBuf>, pub importing: Option<String>, epoch: u64, /// Interrupted recordings: media but no project.
    pub broken: Vec<Broken>, pub recovering: bool }
pub struct Broken { pub dir: PathBuf, pub found: Option<(kc_core::Recording, kc_core::InputEvents)> }

const VIDEO: &[&str] = &["mp4", "mov", "mkv", "webm", "avi", "m4v"];

impl Library {
    pub fn refresh(&mut self, jobs: &Jobs, root: &Path) {
        self.epoch += 1;
        let (root, epoch) = (root.to_owned(), self.epoch);
        jobs.run("library", move |j| {
            let mut v = vec![];
            for e in std::fs::read_dir(&root).into_iter().flatten().flatten() {
                let dir = e.path();
                if dir.extension().is_none_or(|x| x != "kustcast") { continue; }
                let pj = dir.join("project.json");
                let Ok(md) = std::fs::metadata(&pj) else { continue };
                let Ok(p) = std::fs::read(&pj).map_err(anyhow::Error::from).and_then(|b| Ok(serde_json::from_slice::<Project>(&b)?)) else { continue };
                v.push((Item { name: p.name.clone(), duration: p.output_duration(), modified: md.modified().unwrap_or(SystemTime::UNIX_EPOCH), source: p.recording.source_name.clone(), thumb: None, dir }, p));
            }
            v.sort_by_key(|i| std::cmp::Reverse(i.0.modified));
            let (items, projects): (Vec<_>, Vec<_>) = v.into_iter().unzip();
            let dirs: Vec<PathBuf> = items.iter().map(|i| i.dir.clone()).collect();
            // Names first, pictures as they are ready.
            j.post(move |a| if a.library.epoch == epoch {
                let mut old = std::mem::take(&mut a.library.items);
                a.library.items = items;
                for i in &mut a.library.items { if let Some(k) = old.iter().position(|o| o.dir == i.dir) { i.thumb = old.swap_remove(k).thumb; } }
                a.library.loaded = true;
            });
            for (dir, p) in dirs.into_iter().zip(projects) {
                match thumb(&dir, &p) {
                    Ok(img) => { let tex = j.ctx.load_texture("thumb", img, egui::TextureOptions::LINEAR); j.post(move |a| if let Some(i) = a.library.items.iter_mut().find(|i| i.dir == dir) { i.thumb = Some(tex); }); }
                    Err(e) => log::debug!("no thumbnail for {}: {e:#}", dir.display()),
                }
            }
        }, |_, _| {});
    }
}

/// At launch: look for recordings that were cut off by a crash or power loss.
pub fn find_interrupted(jobs: &Jobs, root: &Path) {
    let root = root.to_owned();
    jobs.run("recovery", move |j| {
        let mut dirs: Vec<PathBuf> = std::fs::read_dir(&root).into_iter().flatten().flatten().map(|e| e.path()).filter(|d| d.extension().is_some_and(|x| x == "kustcast") && d.is_dir() && !d.join("project.json").exists()).collect();
        // Right after a crash the files can stay locked for a moment (by Windows, or a virus scanner), so try again before giving up.
        for wait in [0, 1, 2, 4, 8] {
            std::thread::sleep(std::time::Duration::from_secs(wait));
            dirs.retain(|dir| match kc_capture::recover(dir) {
                Ok(Some(f)) => { let b = Broken { dir: dir.clone(), found: Some(f) }; j.post(move |a| a.library.broken.push(b)); false }
                Ok(None) => false,
                Err(e) => { log::info!("not recovered yet: {}: {e:#}", dir.display()); true }
            });
            if dirs.is_empty() { break; }
        }
    }, |_, _| {});
}
fn recover(a: &mut App, b: Broken) {
    let Some((r, ev)) = b.found else { return };
    a.library.recovering = true;
    let look = crate::recorder::default_look(&a.settings);
    let dir = b.dir.clone();
    a.jobs.run("recovery", move |_| {
        let name = dir.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Recovered".into());
        crate::recorder::save_project(&dir, &name, r, &ev, look, &Default::default())
    }, move |a, r| {
        a.library.recovering = false;
        match r {
            Ok(()) => { a.library.refresh(&a.jobs, &a.settings.save_dir); a.open_project(b.dir); a.toasts.add(Tone::Good, "Recording recovered"); }
            Err(e) => a.toasts.add(Tone::Bad, format!("Recovery failed: {e:#}")),
        }
    });
}
fn recovery_bar(a: &mut App, ui: &mut Ui) {
    let Some(b) = a.library.broken.first() else { return };
    let (dir, secs) = (b.dir.clone(), b.found.as_ref().map(|f| f.0.duration).unwrap_or(0.0));
    let t = t();
    let n = a.library.broken.len();
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 52.0), Sense::hover());
    ui.painter().rect_filled(r, 8, t.accent_soft);
    icons::at(ui.painter(), r.left_center() + vec2(24.0, 0.0), 18.0, Icon::Warn, t.accent_ink);
    let name = dir.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    text_in(ui.painter(), Rect::from_min_size(r.min + vec2(46.0, 8.0), vec2(r.width() - 280.0, 18.0)), if n > 1 { "Some recordings were interrupted" } else { "A recording was interrupted" }, bold(13.0), t.text);
    text_in(ui.painter(), Rect::from_min_size(r.min + vec2(46.0, 26.0), vec2(r.width() - 280.0, 18.0)), &if secs > 0.0 { format!("{name}, {}", clock(secs, false)) } else { name }, font(12.0), t.text2);
    let mut c = ui.new_child(egui::UiBuilder::new().id_salt("recover").max_rect(r.shrink2(vec2(12.0, 0.0))).layout(egui::Layout::right_to_left(egui::Align::Center)));
    if a.library.recovering { let p = c.max_rect().right_center() - vec2(14.0, 0.0); spinner(&c, p, 8.0, t.text2); return; }
    if btn("Recover").primary().show(&mut c).clicked() { let b = a.library.broken.remove(0); recover(a, b); }
    else if btn("Delete").tip("Move it to the recycle bin", "").show(&mut c).clicked() { a.library.delete = Some(dir); }
}

/// Cached thumb.png, or the frame a third of the way in.
fn thumb(dir: &Path, p: &Project) -> Result<egui::ColorImage> {
    let f = dir.join("thumb.png");
    if let Ok(i) = image::open(&f) { let i = i.to_rgba8(); return Ok(egui::ColorImage::from_rgba_unmultiplied([i.width() as _, i.height() as _], i.as_raw())); }
    let mut r = kc_render::VideoReader::open(&p.media(dir, &p.recording.video), 2.0, 360)?;
    let v = r.wait(p.recording.duration / 3.0)?;
    let img = image::RgbaImage::from_raw(v.width, v.height, v.data.to_vec()).context("odd frame size")?;
    img.save(&f)?;
    Ok(egui::ColorImage::from_rgba_unmultiplied([v.width as _, v.height as _], &v.data))
}

/// A free folder name `<name>.kustcast` under `root`.
pub fn fresh_dir(root: &Path, name: &str) -> PathBuf {
    let base = looks::file_name(name);
    (1..).map(|n| root.join(if n == 1 { format!("{base}.kustcast") } else { format!("{base} {n}.kustcast") })).find(|p| !p.exists()).unwrap()
}
pub fn import(a: &mut App, file: PathBuf) {
    if !file.extension().is_some_and(|e| VIDEO.iter().any(|v| e.eq_ignore_ascii_case(v))) { a.toasts.add(Tone::Bad, "That file is not a video Kustcast can open"); return; }
    let name = file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Video".into());
    a.library.importing = Some(name.clone());
    let root = a.settings.save_dir.clone();
    let look = crate::recorder::default_look(&a.settings);
    a.jobs.run("import", move |_| -> Result<PathBuf> {
        std::fs::create_dir_all(&root)?;
        let dir = fresh_dir(&root, &name);
        std::fs::create_dir_all(&dir)?;
        let go = || -> Result<()> {
            let rec = kc_capture::import_video(&file, &dir)?;
            let mut p = Project::from_recording(&name, rec, &Default::default());
            if let Some(l) = look { l.apply(&mut p); }
            p.save(&dir)
        };
        if let Err(e) = go() { let _ = std::fs::remove_dir_all(&dir); return Err(e); }
        Ok(dir)
    }, |a, r| { a.library.importing = None; match r { Ok(d) => { a.library.refresh(&a.jobs, &a.settings.save_dir); a.open_project(d); } Err(e) => a.toasts.add(Tone::Bad, format!("Import failed: {e:#}")) } });
}

pub fn ago(t: SystemTime) -> String {
    let s = SystemTime::now().duration_since(t).map(|d| d.as_secs()).unwrap_or(0);
    match s { 0..=59 => "Just now".into(), 60..=3599 => format!("{} min ago", s / 60), 3600..=86399 => format!("{} h ago", s / 3600), 86400..=172799 => "Yesterday".into(), _ if s < 86400 * 14 => format!("{} days ago", s / 86400), _ if s < 86400 * 60 => format!("{} weeks ago", s / 604800), _ => format!("{} months ago", s / 2592000) }
}

pub fn ui(a: &mut App, ui: &mut Ui) {
    let t = t();
    let full = ui.max_rect();
    ui.painter().rect_filled(full, 0, if t.dark { t.stage } else { t.panel });
    // Dropped files
    let (hover, dropped) = ui.input(|i| (!i.raw.hovered_files.is_empty(), i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect::<Vec<_>>()));
    for f in dropped { if f.extension().is_some_and(|e| e == "kustcast") { a.open_project(f) } else { import(a, f) } }

    let w = (full.width() - 64.0).min(1240.0);
    let page = Rect::from_center_size(full.center(), vec2(w, full.height()));
    let mut c = ui.new_child(egui::UiBuilder::new().id_salt("lib").max_rect(page));
    let ui = &mut c;
    ui.add_space(28.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.label(egui::RichText::new("Library").font(bold(24.0)));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            // The empty page has its own big buttons.
            let bare = a.library.items.is_empty() && a.library.loaded;
            if !bare && btn("New recording").icon(Icon::Record).kind(Kind::Record).h(36.0).tip("Record a screen, window or area", &a.settings.hotkeys[0]).show(ui).clicked() { crate::recorder::open_bar(a); }
            if !bare && btn("App studio").icon(Icon::Studio).h(36.0).tip("Record a hidden copy of an app", "").show(ui).clicked() { a.screen = crate::app::Screen::Studio; }
            if btn("Import video").icon(Icon::Import).h(36.0).show(ui).clicked() {
                a.jobs.run("choose video", |_| rfd::FileDialog::new().add_filter("Video", VIDEO).pick_file(), |a, f| if let Some(f) = f { import(a, f) });
            }
            if a.library.items.len() > 6 { ui.add_space(4.0); input(ui, &mut a.library.query, "Search", 180.0); }
        });
    });
    ui.add_space(20.0);
    if !a.library.broken.is_empty() { recovery_bar(a, ui); ui.add_space(16.0); }
    let q = a.library.query.to_lowercase();
    let show: Vec<usize> = a.library.items.iter().enumerate().filter(|(_, i)| q.is_empty() || i.name.to_lowercase().contains(&q) || i.source.to_lowercase().contains(&q)).map(|(i, _)| i).collect();
    if a.library.items.is_empty() && a.library.importing.is_none() {
        if a.library.loaded { empty(a, ui); } else { spinner(ui, ui.available_rect_before_wrap().center(), 9.0, t.text3); }
    } else if show.is_empty() && a.library.importing.is_none() {
        ui.add_space(60.0);
        ui.vertical_centered(|ui| hint(ui, "No project matches your search"));
    } else {
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            let gap = 20.0;
            let n = ((ui.available_width() + gap) / (276.0 + gap)).floor().max(1.0) as usize;
            let cw = cols(ui, n, gap);
            ui.spacing_mut().item_spacing = vec2(gap, 22.0);
            let mut cells: Vec<Option<usize>> = show.into_iter().map(Some).collect();
            if a.library.importing.is_some() { cells.insert(0, None); }
            for row in cells.chunks(n) { ui.horizontal(|ui| for c in row { match c { Some(i) => card(a, ui, *i, cw), None => importing(a, ui, cw) } }); }
            ui.add_space(24.0);
        });
    }
    if hover {
        let p = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Foreground, Id::unique("drop")));
        p.rect_filled(full, 0, alpha(if t.dark { t.stage } else { t.panel }, 0.86));
        let r = Rect::from_center_size(full.center(), vec2(380.0, 170.0));
        p.rect(r, 12, t.raised, Stroke::new(2.0, t.accent), StrokeKind::Inside);
        icons::at(&p, r.center() - vec2(0.0, 26.0), 34.0, Icon::Import, t.accent_ink);
        p.text(r.center() + vec2(0.0, 22.0), Align2::CENTER_CENTER, "Drop a video to import it", bold(15.0), t.text);
        p.text(r.center() + vec2(0.0, 46.0), Align2::CENTER_CENTER, "MP4, MOV, MKV, WebM or AVI", font(12.5), t.text2);
    }
    dialogs(a, ui.ctx());
}

fn empty(a: &mut App, ui: &mut Ui) {
    let t = t();
    let r = ui.available_rect_before_wrap();
    let c = r.center() - vec2(0.0, 40.0);
    // A small scene: a window, a cursor, and the camera closing in on it.
    let p = ui.painter().clone();
    let win = Rect::from_center_size(c - vec2(0.0, 74.0), vec2(216.0, 130.0));
    p.rect(win, 10, t.panel, Stroke::new(1.0, t.line_strong), StrokeKind::Inside);
    p.hline(win.x_range(), win.min.y + 20.0, Stroke::new(1.0, t.line));
    for i in 0..3 { p.circle_filled(win.min + vec2(12.0 + i as f32 * 10.0, 10.5), 2.6, t.line_strong); }
    for (i, w) in [70.0, 96.0, 54.0].into_iter().enumerate() { p.rect_filled(Rect::from_min_size(win.min + vec2(16.0, 36.0 + i as f32 * 14.0), vec2(w, 5.0)), 2, t.line_strong); }
    let target = Rect::from_min_size(win.min + vec2(136.0, 82.0), vec2(56.0, 22.0));
    p.rect_filled(target, 5, t.accent);
    p.rect_stroke(Rect::from_center_size(target.center(), vec2(98.0, 62.0)), 6, Stroke::new(1.5, t.accent), StrokeKind::Middle);
    icons::at(&p, target.center() + vec2(12.0, 14.0), 26.0, Icon::Cursor, t.text);
    p.text(c + vec2(0.0, 22.0), Align2::CENTER_CENTER, "Record your first demo", bold(18.0), t.text);
    p.text(c + vec2(0.0, 47.0), Align2::CENTER_CENTER, "Kustcast follows your clicks, so zooms and a smooth cursor are there when you stop.", font(13.0), t.text2);
    let mut b = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_center_size(c + vec2(0.0, 88.0), vec2(300.0, 36.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
    if btn("New recording").icon(Icon::Record).kind(Kind::Record).h(36.0).w(146.0).show(&mut b).clicked() { crate::recorder::open_bar(a); }
    if btn("Open App studio").icon(Icon::Studio).h(36.0).w(146.0).show(&mut b).clicked() { a.screen = crate::app::Screen::Studio; }
    p.text(c + vec2(0.0, 130.0), Align2::CENTER_CENTER, "or drop a video file here", font(12.0), t.text3);
}
fn importing(a: &App, ui: &mut Ui, w: f32) {
    let (r, _) = ui.allocate_exact_size(vec2(w, w * 0.5625 + 48.0), Sense::hover());
    let pic = r.with_max_y(r.min.y + w * 0.5625);
    ui.painter().rect_filled(pic, 10, t().panel);
    spinner(ui, pic.center(), 9.0, t().text2);
    text_in(ui.painter(), Rect::from_min_size(pos2(r.min.x + 2.0, pic.max.y + 8.0), vec2(w - 4.0, 18.0)), &format!("Importing {}…", a.library.importing.as_deref().unwrap_or("")), font(13.0), t().text2);
}
fn card(a: &mut App, ui: &mut Ui, i: usize, w: f32) {
    let t = t();
    let h = (w * 0.5625).round();
    let (r, resp) = ui.allocate_exact_size(vec2(w, h + 48.0), Sense::click());
    if !ui.is_rect_visible(r) { return; }
    let it = &a.library.items[i];
    let dir = it.dir.clone();
    let pic = r.with_max_y(r.min.y + h);
    let st = anim(ui, &resp, false);
    let p = ui.painter().clone();
    p.rect_filled(pic, 10, t.panel);
    if let Some(tex) = &it.thumb {
        // Cover fit
        let s = tex.resolution_vec2();
        let k = (pic.width() / s.x).max(pic.height() / s.y);
        let uv = pic.size() / (s * k);
        let m = (egui::Vec2::splat(1.0) - uv) * 0.5;
        p.add(egui::epaint::RectShape::filled(pic, 10, Color32::WHITE).with_texture(tex.id(), Rect::from_min_size(pos2(m.x, m.y), uv)));
    } else { icons::at(&p, pic.center(), 28.0, Icon::Film, t.line_strong); }
    p.rect_stroke(pic, 10, Stroke::new(1.0 + st.hover, mix(alpha(t.text, 0.10), t.accent, st.hover)), StrokeKind::Inside);
    let d = clock(it.duration, false);
    let g = p.layout_no_wrap(d, bold(11.0), Color32::WHITE);
    let chip = Rect::from_min_size(pic.max - g.size() - vec2(20.0, 14.0), g.size() + vec2(12.0, 6.0));
    p.rect_filled(chip, 5, Color32::from_black_alpha(170));
    p.galley(chip.min + vec2(6.0, 3.0), g, Color32::WHITE);
    if a.library.opening.as_ref() == Some(&dir) { p.rect_filled(pic, 10, Color32::from_black_alpha(120)); spinner(ui, pic.center(), 10.0, Color32::WHITE); }
    let name = it.name.clone();
    text_in(&p, Rect::from_min_size(pos2(r.min.x + 2.0, pic.max.y + 8.0), vec2(w - 36.0, 18.0)), &name, bold(13.0), t.text);
    let meta = if it.source.is_empty() { ago(it.modified) } else { format!("{}  ·  {}", ago(it.modified), it.source) };
    text_in(&p, Rect::from_min_size(pos2(r.min.x + 2.0, pic.max.y + 27.0), vec2(w - 36.0, 16.0)), &meta, font(12.0), t.text3);
    focus_ring(ui, &resp, pic, 10);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
    let mut mui = ui.new_child(egui::UiBuilder::new().id_salt(("more", &dir)).max_rect(Rect::from_min_size(pos2(r.max.x - 28.0, pic.max.y + 8.0), vec2(28.0, 28.0))));
    let more = icon_btn(&mut mui, Icon::More, "More", "");
    menu(&more, Id::unique(("libmenu", &dir)), 190.0, |ui| card_menu(a, ui, &dir, &name));
    resp.context_menu(|ui| { ui.set_width(190.0); card_menu(a, ui, &dir, &name); });
    if resp.clicked() { resp.surrender_focus(); a.open_project(dir); }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand);
}
fn card_menu(a: &mut App, ui: &mut Ui, dir: &Path, name: &str) {
    ui.spacing_mut().item_spacing.y = 1.0;
    if menu_item(ui, Some(Icon::Film), "Open", "", false).clicked() { a.open_project(dir.into()); ui.close(); }
    if menu_item(ui, Some(Icon::Pencil), "Rename…", "", false).clicked() { a.library.rename = Some((dir.into(), name.into(), true)); ui.close(); }
    if menu_item(ui, Some(Icon::Folder), "Show in folder", "", false).clicked() { platform::reveal(dir); ui.close(); }
    if menu_item(ui, Some(Icon::Trash), "Move to recycle bin…", "", false).clicked() { a.library.delete = Some(dir.into()); ui.close(); }
}
fn dialogs(a: &mut App, ctx: &egui::Context) {
    if let Some(dir) = a.library.delete.clone() {
        let name = a.library.items.iter().find(|i| i.dir == dir).map(|i| i.name.clone()).unwrap_or_else(|| dir.file_stem().unwrap_or_default().to_string_lossy().into_owned());
        match confirm(ctx, &format!("Move “{name}” to the recycle bin?"), "The recording and all edits go with it. You can restore it from the recycle bin.", "Move to recycle bin", true) {
            Ask::Yes => {
                a.library.delete = None;
                a.library.broken.retain(|b| b.dir != dir);
                if a.editor.as_ref().is_some_and(|e| e.dir == dir) { a.editor = None; }
                a.jobs.try_run("Could not delete", move |_| { std::thread::sleep(std::time::Duration::from_millis(150)); platform::recycle(&dir) }, |a, _| { a.toasts.add(Tone::Good, "Moved to the recycle bin"); a.library.refresh(&a.jobs, &a.settings.save_dir); });
            }
            Ask::No => a.library.delete = None,
            Ask::Waiting => {}
        }
    }
    if let Some((dir, mut name, first)) = a.library.rename.take() {
        let mut done = None;
        let m = egui::Modal::new(Id::unique("rename")).backdrop_color(Color32::from_black_alpha(130)).frame(sheet_frame()).show(ctx, |ui| {
            ui.set_width(340.0);
            ui.label(egui::RichText::new("Rename project").font(bold(15.0)));
            ui.add_space(4.0);
            let r = input(ui, &mut name, "Name", f32::INFINITY);
            if first { r.request_focus(); }
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) { done = Some(true); }
            ui.add_space(8.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if btn("Rename").primary().h(32.0).show(ui).clicked() { done = Some(true); }
                if btn("Cancel").h(32.0).show(ui).clicked() { done = Some(false); }
            });
        });
        if m.should_close() && done.is_none() { done = Some(false); }
        match done {
            Some(true) if !name.trim().is_empty() => {
                let n = name.trim().to_owned();
                if let Some(e) = a.editor.as_mut().filter(|e| e.dir == dir) { e.p.name = n.clone(); e.touch("name"); }
                if let Some(i) = a.library.items.iter_mut().find(|i| i.dir == dir) { i.name = n.clone(); }
                // Only the name inside the project changes; the folder keeps its path.
                a.jobs.try_run("Could not rename", move |_| { let (mut p, _) = Project::load(&dir)?; p.name = n; p.save(&dir) }, |_, _| {});
            }
            Some(_) => {}
            None => a.library.rename = Some((dir, name, false)),
        }
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn fresh_names() {
        let root = std::env::temp_dir().join(format!("kc-fresh-{}", std::process::id()));
        std::fs::create_dir_all(root.join("A.kustcast")).unwrap();
        assert_eq!(super::fresh_dir(&root, "A").file_name().unwrap(), "A 2.kustcast");
        assert_eq!(super::fresh_dir(&root, "B?").file_name().unwrap(), "B-.kustcast");
        std::fs::remove_dir_all(root).unwrap();
    }
}
