//! Right-hand panel: style tabs, and the settings of whatever is selected.
use super::{minis, Editor, NoteKind, Sel, Tab, ASPECTS};
use crate::{app::{App, Jobs}, icons::{self, Icon}, looks::{self, Look}, platform, theme::{self, alpha, bold, font, mix, t}, widgets::*};
use eframe::egui::{self, pos2, vec2, Align2, Color32, CornerRadius, Id, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};
use kc_core::*;

const TABS: [(Tab, Icon, &str); 9] = [(Tab::Looks, Icon::Wand, "Looks"), (Tab::Background, Icon::Background, "Backdrop"), (Tab::Frame, Icon::Frame, "Frame"), (Tab::Zoom, Icon::Zoom, "Zoom"), (Tab::Cursor, Icon::Cursor, "Cursor"), (Tab::Keys, Icon::Keys, "Keys"), (Tab::Webcam, Icon::Camera, "Webcam"), (Tab::Captions, Icon::Captions, "Captions"), (Tab::Audio, Icon::Audio, "Audio")];

pub fn ui(a: &mut App, ui: &mut Ui, side: Rect) {
    let t = t();
    let rail = side.with_min_x(side.max.x - 60.0);
    ui.painter().vline(rail.min.x + 0.5, rail.y_range(), Stroke::new(1.0, t.line));
    let Some(e) = &mut a.editor else { return };
    let step = ((rail.height() - 12.0) / TABS.len() as f32).min(54.0);
    for (i, (tab, ic, name)) in TABS.into_iter().enumerate() {
        let r = Rect::from_min_size(pos2(rail.min.x + 4.0, rail.min.y + 8.0 + i as f32 * step), vec2(52.0, step - 2.0));
        let on = e.tab == tab && !(e.show_sel && e.sel.len() == 1 && !matches!(e.sel[0], Sel::Caption(_))) || (e.show_sel && matches!((tab, e.sel.first()), (Tab::Zoom, Some(Sel::Zoom(_))) | (Tab::Captions, Some(Sel::Caption(_)))));
        let resp = ui.interact(r, Id::unique(("tab", i)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        let an = anim(ui, &resp, on);
        ui.painter().rect_filled(r, 7, alpha(t.control_hover, (an.hover * 0.6).max(an.on)));
        let c = mix(mix(t.text3, t.text, an.hover), t.accent_ink, an.on);
        let small = step < 42.0;
        icons::at(ui.painter(), r.center() - vec2(0.0, if small { 0.0 } else { 7.0 }), 19.0, ic, c);
        if !small { ui.painter().text(r.center() + vec2(0.0, 13.0), Align2::CENTER_CENTER, name, font(10.0), mix(mix(t.text3, t.text, an.hover), t.text, an.on)); }
        focus_ring(ui, &resp, r, 7);
        resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, name));
        if resp.clicked() { e.tab = tab; e.show_sel = false; if !matches!(tab, Tab::Zoom | Tab::Captions) { e.sel.clear(); } }
        if small { tip(resp, name, ""); }
    }
    let body = Rect::from_min_max(side.min + vec2(1.0, 0.0), pos2(rail.min.x, side.max.y));
    let mut c = ui.new_child(egui::UiBuilder::new().id_salt("insp").max_rect(body));
    c.set_clip_rect(body);
    let sel = if e.show_sel && e.sel.len() == 1 { Some(e.sel[0]) } else { None };
    let salt = match sel { Some(Sel::Clip(_)) => 20, Some(Sel::Note(_)) => 21, Some(Sel::Zoom(_)) => 3, Some(Sel::Caption(_)) => 7, None => TABS.iter().position(|x| x.0 == e.tab).unwrap() };
    egui::ScrollArea::vertical().id_salt(("insp", salt)).auto_shrink(false).show(&mut c, |ui| {
        egui::Frame::new().inner_margin(egui::Margin { left: 18, right: 18, top: 14, bottom: 24 }).show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 4.0);
            match sel {
                Some(Sel::Clip(id)) => return clip(a, ui, id),
                Some(Sel::Note(id)) => return note(a, ui, id),
                Some(Sel::Zoom(_)) => return zoom(a, ui),
                Some(Sel::Caption(_)) => return captions(a, ui),
                None => {}
            }
            match a.editor.as_ref().unwrap().tab { Tab::Looks => looks_tab(a, ui), Tab::Background => backdrop(a, ui), Tab::Frame => frame(a, ui), Tab::Zoom => zoom(a, ui), Tab::Cursor => cursor(a, ui), Tab::Keys => keys(a, ui), Tab::Webcam => webcam(a, ui), Tab::Captions => captions(a, ui), Tab::Audio => audio(a, ui) }
        });
    });
}
fn title(ui: &mut Ui, s: &str) { ui.label(egui::RichText::new(s).font(bold(15.0)).color(t().text)); ui.add_space(4.0); }
/// Record an edit when `c`.
macro_rules! set { ($e:expr, $k:expr, $c:expr) => { if $c { $e.touch($k); } } }

fn looks_tab(a: &mut App, ui: &mut Ui) {
    let Some(e) = &mut a.editor else { return };
    title(ui, "Looks");
    hint(ui, "One click sets the backdrop, frame, cursor, zoom and captions together.");
    ui.add_space(8.0);
    if e.looks.is_none() { e.looks = Some(if a.offline { vec![] } else { looks::user() }); }
    let gap = 10.0;
    let w = cols(ui, 2, gap);
    let h = (w * 0.6).round();
    let tm = ui.input(|i| i.time) as f32;
    let mut apply = None;
    let mut remove = None;
    let same = |l: &Look, p: &Project| { let n = Look::of(p, ""); l.frame.background == n.frame.background && l.cursor == n.cursor && l.frame.radius == n.frame.radius && l.frame.padding == n.frame.padding && l.frame.window_frame == n.frame.window_frame };
    let mut grid = |ui: &mut Ui, list: &[Look], user: bool| {
        ui.spacing_mut().item_spacing = vec2(gap, 10.0);
        for (ri, row) in list.chunks(2).enumerate() { ui.horizontal(|ui| for (ci, l) in row.iter().enumerate() {
            let r = tile(ui, vec2(w, h), &l.name, same(l, &e.p), |p, r, resp| { let hov = resp.hovered(); if hov { ui_repaint(resp); } minis::look(p, r, l, if hov { tm } else { 0.0 }) });
            if r.clicked() { apply = Some(l.clone()); }
            if user { let i = ri * 2 + ci; r.context_menu(|ui| { ui.set_width(170.0); if menu_item(ui, Some(Icon::Trash), "Delete this look", "", false).clicked() { remove = Some(i); ui.close(); } }); }
        }); }
        ui.spacing_mut().item_spacing = vec2(8.0, 4.0);
    };
    grid(ui, &looks::built_in(), false);
    let mine: Vec<Look> = e.looks.as_ref().unwrap().iter().map(|l| l.1.clone()).collect();
    section(ui, "Your looks", false);
    if mine.is_empty() { hint(ui, "Save the current style to use it again in any project."); ui.add_space(2.0); } else { grid(ui, &mine, true); hint(ui, "Right-click a look to delete it."); }
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        input(ui, &mut e.look_name, "Name this style", ui.available_width() - 90.0);
        ui.add_enabled_ui(!e.look_name.trim().is_empty(), |ui| if btn("Save").w(60.0).show(ui).clicked() {
            let l = Look::of(&e.p, e.look_name.trim());
            match looks::save(&l) { Ok(_) => { a.toasts.add(Tone::Good, format!("Saved “{}”", l.name)); e.look_name.clear(); e.looks = None; } Err(x) => a.toasts.add(Tone::Bad, format!("Could not save the look: {x:#}")) }
        });
    });
    rule(ui);
    ui.horizontal(|ui| {
        let w = cols(ui, 2, 8.0);
        if btn("Copy style").icon(Icon::Copy).w(w).tip("Copy, then paste in another project", "").show(ui).clicked() { let l = Look::of(&e.p, &e.p.name); if let Ok(j) = serde_json::to_string_pretty(&l) { ui.ctx().copy_text(j); } a.style_clip = Some(l); a.toasts.add(Tone::Good, "Style copied. Open another project and paste it."); }
        ui.add_enabled_ui(a.style_clip.is_some(), |ui| if btn("Paste style").w(w).show(ui).clicked() { apply = a.style_clip.clone(); });
    });
    ui.add_space(2.0);
    if btn("Open looks folder").icon(Icon::Folder).ghost().tip("Looks are plain JSON files you can share", "").show(ui).clicked() { let _ = std::fs::create_dir_all(looks::dir()); platform::open(&looks::dir().display().to_string()); }
    if let Some(l) = apply { let (z0, had) = (e.p.zoom.clone(), e.p.zooms.iter().any(|z| z.auto)); l.apply(&mut e.p); if e.p.zoom != z0 && (had || !z0.auto) { e.set_auto_zooms(); } e.touch(""); }
    if let Some(i) = remove { let (p, l) = e.looks.as_ref().unwrap()[i].clone(); match platform::recycle(&p) { Ok(()) => { a.toasts.add(Tone::Info, format!("“{}” is in the recycle bin", l.name)); e.looks = None; } Err(x) => a.toasts.add(Tone::Bad, format!("{x:#}")) } }
}
fn ui_repaint(r: &egui::Response) { r.ctx.request_repaint(); }

#[derive(Clone, Copy, PartialEq)]
enum BgKind { Mesh, Gradient, Solid, Image, None }
fn backdrop(a: &mut App, ui: &mut Ui) {
    let Some(e) = &mut a.editor else { return };
    title(ui, "Backdrop");
    let kind = match &e.p.frame.background { Background::Mesh { .. } => BgKind::Mesh, Background::Gradient { .. } => BgKind::Gradient, Background::Solid(_) => BgKind::Solid, Background::Image { .. } => BgKind::Image, Background::Transparent => BgKind::None };
    let mut k = kind;
    if segmented(ui, "bgk", &mut k, &[(BgKind::Mesh, "Mesh"), (BgKind::Gradient, "Linear"), (BgKind::Solid, "Colour"), (BgKind::Image, "Image"), (BgKind::None, "None")]) {
        match k {
            BgKind::Mesh => e.p.frame.background = looks::backdrops()[1].1.clone(),
            BgKind::Gradient => e.p.frame.background = looks::backdrops()[9].1.clone(),
            BgKind::Solid => e.p.frame.background = Background::Solid(looks::hex(0x22262C)),
            BgKind::None => e.p.frame.background = Background::Transparent,
            BgKind::Image => pick_image(&a.jobs),
        }
        if k != BgKind::Image { e.touch(""); }
    }
    ui.add_space(8.0);
    if matches!(kind, BgKind::Mesh | BgKind::Gradient) {
        let gap = 8.0;
        let w = cols(ui, 4, gap);
        let list: Vec<_> = looks::backdrops().into_iter().filter(|b| matches!(b.1, Background::Mesh { .. }) == (kind == BgKind::Mesh)).collect();
        let still = |b: &Background| match b { Background::Mesh { colors, .. } => Background::Mesh { colors: *colors, speed: 0.0 }, b => b.clone() };
        let now = still(&e.p.frame.background);
        ui.spacing_mut().item_spacing = vec2(gap, gap);
        for row in list.chunks(4) { ui.horizontal(|ui| for (n, b) in row {
            if tip(tile(ui, vec2(w, w * 0.72), "", now == *b, |p, r, _| minis::background(p, r, 6.0, b)), n, "").clicked() {
                let mut b = b.clone();
                if let (Background::Mesh { speed, .. }, Background::Mesh { speed: old, .. }) = (&mut b, &e.p.frame.background) { *speed = *old; }
                e.p.frame.background = b; e.touch("");
            }
        }); }
        ui.spacing_mut().item_spacing = vec2(8.0, 4.0);
        ui.add_space(6.0);
    }
    let mut ch = false;
    match &mut e.p.frame.background {
        Background::Mesh { colors, speed } => {
            field(ui, "Colours", |ui| for (i, c) in colors.iter_mut().enumerate() { ch |= swatch(ui, ("mesh", i), c, false); });
            ch |= slider("Drift", 0.0..=1.0, 0.0).show(ui, speed).changed();
        }
        Background::Gradient { stops, angle } => {
            field(ui, "Colours", |ui| {
                for (i, s) in stops.iter_mut().enumerate() { ch |= swatch(ui, ("stop", i), &mut s.1, false); }
                if stops.len() < 4 && btn("").icon(Icon::Plus).ghost().h(22.0).w(24.0).tip("Add a colour", "").show(ui).clicked() { let l = stops.last().map(|s| s.1).unwrap_or([1.0; 4]); stops.push((1.0, l)); ch = true; }
                if stops.len() > 2 && btn("").icon(Icon::Minimize).ghost().h(22.0).w(24.0).tip("Remove the last colour", "").show(ui).clicked() { stops.pop(); ch = true; }
                if ch { let n = (stops.len() - 1).max(1) as f32; for (i, s) in stops.iter_mut().enumerate() { s.0 = i as f32 / n; } }
            });
            ch |= slider("Angle", 0.0..=360.0, 160.0).unit(1.0, 0, "°", 1.0).show(ui, angle).changed();
        }
        Background::Solid(c) => { field(ui, "Colour", |ui| ch |= swatch(ui, "solid", c, false)); }
        Background::Image { path, blur } => {
            let n = std::path::Path::new(path.as_str()).file_name().unwrap_or_default().to_string_lossy().into_owned();
            field(ui, "Picture", |ui| if btn(&n).w(ui.available_width()).tip("Choose another picture", "").show(ui).clicked() { pick_image(&a.jobs); });
            ch |= slider("Blur", 0.0..=1.0, 0.0).show(ui, blur).changed();
        }
        Background::Transparent => { hint(ui, "The backdrop is see-through. Export as ProRes 4444 or WebM to keep it that way."); ui.add_space(6.0); }
    }
    set!(e, "frame.bg", ch);
    rule(ui);
    let d = FrameStyle::default();
    set!(e, "frame.padding", slider("Padding", 0.0..=0.3, d.padding).unit(100.0, 1, "%", 0.005).show(ui, &mut e.p.frame.padding).changed());
}
fn pick_image(j: &Jobs) { j.run("choose picture", |_| rfd::FileDialog::new().add_filter("Picture", &["png", "jpg", "jpeg", "webp", "bmp"]).pick_file(), |a, f| if let (Some(f), Some(e)) = (f, &mut a.editor) { e.p.frame.background = Background::Image { path: f.display().to_string(), blur: 0.0 }; e.touch(""); }); }

fn frame(a: &mut App, ui: &mut Ui) {
    let Some(e) = &mut a.editor else { return };
    let t = t();
    title(ui, "Frame");
    let gap = 6.0;
    let w = cols(ui, 6, gap);
    ui.spacing_mut().item_spacing.x = gap;
    ui.horizontal(|ui| for (asp, name) in ASPECTS {
        let (x, y) = match asp { Aspect::Source => (e.p.recording.width.max(1) as f32, e.p.recording.height.max(1) as f32), Aspect::Wide16x9 => (16., 9.), Aspect::Classic4x3 => (4., 3.), Aspect::Square => (1., 1.), Aspect::Portrait4x5 => (4., 5.), _ => (9., 16.) };
        let short = name.split(' ').next().unwrap();
        let on = e.p.frame.aspect == asp;
        if tip(tile(ui, vec2(w, 38.0), if short == "Original" { "Auto" } else { short }, on, |p, r, _| { let k = 20.0 / x.max(y); p.rect_stroke(Rect::from_center_size(r.center(), vec2(x, y) * k), 2, Stroke::new(1.5, if on { t.accent_ink } else { t.text2 }), StrokeKind::Inside); }), name, "").clicked() { e.p.frame.aspect = asp; e.touch(""); }
    });
    ui.spacing_mut().item_spacing.x = 8.0;
    section(ui, "Window", false);
    let w = cols(ui, 5, gap);
    ui.spacing_mut().item_spacing.x = gap;
    ui.horizontal(|ui| for (f, n) in [(WindowFrame::None, "None"), (WindowFrame::MacDark, "Dark"), (WindowFrame::MacLight, "Light"), (WindowFrame::WindowsDark, "Windows"), (WindowFrame::Browser, "Browser")] {
        if tile(ui, vec2(w, 40.0), n, e.p.frame.window_frame == f, |p, r, _| window_mini(p, Rect::from_center_size(r.center(), vec2(36.0, 24.0)), f)).clicked() { e.p.frame.window_frame = f; e.touch(""); }
    });
    ui.spacing_mut().item_spacing.x = 8.0;
    if e.p.frame.window_frame != WindowFrame::None { ui.add_space(4.0); let n = if e.p.frame.window_frame == WindowFrame::Browser { "Address" } else { "Title" }; let ch = field(ui, n, |ui| input(ui, &mut e.p.frame.title, if n == "Title" { "Window title" } else { "example.com" }, ui.available_width()).changed()); set!(e, "frame.title", ch); }
    ui.add_space(4.0);
    let d = FrameStyle::default();
    let f = &mut e.p.frame;
    let mut k = None;
    if slider("Corners", 0.0..=60.0, d.radius).unit(1.0, 0, " px", 1.0).show(ui, &mut f.radius).changed() { k = Some("frame.radius"); }
    if slider("Shadow", 0.0..=1.0, d.shadow).show(ui, &mut f.shadow).changed() { k = Some("frame.shadow"); }
    if slider("Border", 0.0..=12.0, d.border).unit(1.0, 1, " px", 0.5).show(ui, &mut f.border).changed() { k = Some("frame.border"); }
    if f.border > 0.0 { field(ui, "Border colour", |ui| if swatch(ui, "bc", &mut f.border_color, true) { k = Some("frame.bcol"); }); }
    if section(ui, "Crop", f.crop != d.crop) { f.crop = d.crop; k = Some(""); }
    let (mut l, mut tp, mut r, mut b) = (f.crop.x, f.crop.y, 1.0 - f.crop.x - f.crop.w, 1.0 - f.crop.y - f.crop.h);
    let mut cr = false;
    for (n, v) in [("Left", &mut l), ("Right", &mut r), ("Top", &mut tp), ("Bottom", &mut b)] { cr |= slider(n, 0.0..=0.45, 0.0).unit(100.0, 1, "%", 0.005).show(ui, v).changed(); }
    if cr { f.crop = kc_core::Rect { x: l, y: tp, w: (1.0 - l - r).max(0.1), h: (1.0 - tp - b).max(0.1) }; k = Some("frame.crop"); }
    section(ui, "Motion", false);
    if slider("Motion blur", 0.0..=1.0, d.motion_blur).show(ui, &mut f.motion_blur).changed() { k = Some("frame.mb"); }
    if slider("3D tilt", 0.0..=15.0, d.tilt).unit(1.0, 0, "°", 1.0).show(ui, &mut f.tilt).changed() { k = Some("frame.tilt"); }
    if let Some(k) = k { e.touch(k); }
}
fn window_mini(p: &egui::Painter, r: Rect, f: WindowFrame) {
    let t = t();
    let (bar, body) = match f { WindowFrame::MacDark | WindowFrame::WindowsDark => (Color32::from_gray(52), Color32::from_gray(84)), _ => (Color32::from_gray(212), Color32::from_gray(238)) };
    if f == WindowFrame::None { p.rect_stroke(r, 3, Stroke::new(1.2, t.text3), StrokeKind::Inside); return; }
    p.rect_filled(r, 3, body);
    p.rect_filled(r.with_max_y(r.min.y + 7.0), CornerRadius { nw: 3, ne: 3, sw: 0, se: 0 }, bar);
    let c = r.min.y + 3.5;
    match f {
        WindowFrame::WindowsDark => for i in 0..3 { p.rect_filled(Rect::from_center_size(pos2(r.max.x - 4.0 - i as f32 * 5.0, c), vec2(2.5, 1.5)), 0, Color32::from_gray(190)); },
        _ => for (i, col) in [Color32::from_rgb(237, 106, 94), Color32::from_rgb(245, 191, 79), Color32::from_rgb(98, 197, 84)].into_iter().enumerate() { p.circle_filled(pos2(r.min.x + 4.0 + i as f32 * 4.0, c), 1.3, col); },
    }
    if f == WindowFrame::Browser { p.rect_filled(Rect::from_min_max(pos2(r.min.x + 16.0, r.min.y + 2.0), pos2(r.max.x - 4.0, r.min.y + 5.0)), 1, Color32::WHITE); }
    p.rect_stroke(r, 3, Stroke::new(1.0, Color32::from_black_alpha(50)), StrokeKind::Inside);
}

fn zoom(a: &mut App, ui: &mut Ui) {
    let Some(e) = &mut a.editor else { return };
    let sel = e.sel.iter().find_map(|s| match s { Sel::Zoom(i) => e.p.zooms.iter().position(|z| z.id == *i), _ => None }).filter(|_| e.show_sel && e.sel.len() == 1);
    if let Some(i) = sel {
        back(e, ui, "Zoom");
        let Some(mut z) = e.p.zooms.get(i).cloned() else { return };
        let mut k = None;
        if slider("Amount", 1.0..=5.0, e.p.zoom.scale).unit(1.0, 2, "×", 0.05).show(ui, &mut z.scale).changed() { k = Some("zoom.scale"); }
        let follow = z.focus == ZoomFocus::FollowCursor;
        let mut f = follow;
        field(ui, "Look at", |ui| if segmented(ui, "zf", &mut f, &[(true, "Cursor"), (false, "Fixed spot")]) {
            z.focus = if f { ZoomFocus::FollowCursor } else { ZoomFocus::Fixed { x: e.frame.camera.x, y: e.frame.camera.y } }; k = Some("");
        });
        ui.add_space(4.0);
        if focus_pad(e, ui, &mut z) { k = Some("zoom.pad"); }
        ui.add_space(4.0);
        if toggle(ui, "Cut straight in, no animation", &mut z.instant).changed() { k = Some(""); }
        if toggle(ui, "Turned on", &mut z.enabled).changed() { k = Some(""); }
        ui.add_space(6.0);
        label(ui, &format!("{} to {}, {:.1} s{}", clock(z.start, true), clock(z.end, true), z.end - z.start, if z.auto { ", placed automatically" } else { "" }));
        if let Some(k) = k { z.auto = false; e.p.zooms[i] = z; e.touch(k); }
        ui.add_space(8.0);
        if btn("Delete zoom").icon(Icon::Trash).tip("Delete", "Del").show(ui).clicked() { e.p.zooms.remove(i); e.sel.clear(); e.show_sel = false; e.touch(""); }
        return;
    }
    title(ui, "Zoom");
    let d = ZoomSettings::default();
    let z = &mut e.p.zoom;
    let (mut k, mut redo) = (None, false);
    if toggle(ui, "Zoom in on clicks automatically", &mut z.auto).changed() { k = Some(""); redo = true; }
    hint(ui, "The camera leaves early, so it arrives as the click lands.");
    ui.add_space(6.0);
    ui.add_enabled_ui(z.auto, |ui| {
        if slider("Amount", 1.0..=5.0, d.scale).unit(1.0, 2, "×", 0.05).show(ui, &mut z.scale).changed() { k = Some("zoom.s"); redo = true; }
        if slider64(ui, slider("Head start", 0.0..=1.5, d.lead as f32).unit(1.0, 2, " s", 0.05), &mut z.lead).changed() { k = Some("zoom.l"); redo = true; }
        if slider64(ui, slider("Stay for", 0.2..=6.0, d.hold as f32).unit(1.0, 1, " s", 0.1), &mut z.hold).changed() { k = Some("zoom.h"); redo = true; }
        if slider64(ui, slider("Join within", 0.0..=8.0, d.merge_gap as f32).unit(1.0, 1, " s", 0.1), &mut z.merge_gap).changed() { k = Some("zoom.g"); redo = true; }
        if toggle(ui, "Also zoom in on typing", &mut z.zoom_on_typing).changed() { k = Some(""); redo = true; }
    });
    section(ui, "Camera", false);
    if slider64(ui, slider("Move time", 0.1..=2.5, d.transition as f32).unit(1.0, 2, " s", 0.05), &mut z.transition).changed() { k = Some("zoom.t"); }
    if slider("Follow", 0.0..=1.0, d.follow).show(ui, &mut z.follow).changed() { k = Some("zoom.f"); }
    if slider("Edge reach", 0.0..=0.9, d.dead_zone).show(ui, &mut z.dead_zone).changed() { k = Some("zoom.d"); }
    hint(ui, "Edge reach is how close to the edge the cursor gets before it pulls the camera along.");
    if redo { e.set_auto_zooms(); }
    if let Some(k) = k { e.touch(k); }
    rule(ui);
    let (auto, hand) = (e.p.zooms.iter().filter(|z| z.auto).count(), e.p.zooms.iter().filter(|z| !z.auto).count());
    label(ui, &format!("{auto} automatic, {hand} your own"));
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        if btn("Add at playhead").icon(Icon::Plus).tip("Add a zoom", "Z").show(ui).clicked() { let s = e.src(); e.add_zoom(s, &mut a.toasts); }
        if btn("Regenerate auto").icon(Icon::Wand).tip("Place the automatic zooms again from your clicks", "").show(ui).clicked() { e.p.zoom.auto = true; e.set_auto_zooms(); e.touch(""); }
    });
    hint(ui, "Regenerate places the automatic zooms again from your clicks. Zooms you added or edited by hand are kept.");
}
fn back(e: &mut Editor, ui: &mut Ui, name: &str) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        if btn("").icon(Icon::ChevronLeft).ghost().h(26.0).w(24.0).tip("Back", "Esc").show(ui).clicked() { e.sel.clear(); e.show_sel = false; }
        ui.label(egui::RichText::new(name).font(bold(15.0)).color(t().text));
    });
    ui.add_space(4.0);
}
/// The whole frame with the zoom's view as a rectangle you can drag.
fn focus_pad(e: &mut Editor, ui: &mut Ui, z: &mut Zoom) -> bool {
    let t = t();
    let c = e.p.frame.crop;
    let ar = (e.p.recording.width.max(1) as f32 * c.w) / (e.p.recording.height.max(1) as f32 * c.h).max(1.0);
    let w = ui.available_width();
    let (r, resp) = ui.allocate_exact_size(vec2(w, (w / ar).min(220.0)), Sense::click_and_drag());
    let r = Rect::from_center_size(r.center(), vec2(r.height() * ar, r.height()));
    if let Some(f) = &e.media.last {
        let stale = e.media.raw.as_ref().is_none_or(|x| x.0 != f.t);
        if stale && (!e.player.playing || e.media.raw.is_none()) {
            let k = (f.width / 480).max(1);
            let (fw, fh) = (f.width / k, f.height / k);
            let mut px = Vec::with_capacity((fw * fh) as usize);
            for y in 0..fh { for x in 0..fw { let i = (((y * k) * f.width + x * k) * 4) as usize; px.push(Color32::from_rgb(f.data[i], f.data[i + 1], f.data[i + 2])); } }
            let img = egui::ColorImage::new([fw as usize, fh as usize], px);
            match &mut e.media.raw { Some(x) => { x.0 = f.t; x.1.set(img, egui::TextureOptions::LINEAR); } None => e.media.raw = Some((f.t, ui.ctx().load_texture("raw", img, egui::TextureOptions::LINEAR))) }
        }
    }
    let p = ui.painter();
    p.rect_filled(r, 4, t.stage);
    let uv = |q: Rect| Rect::from_min_max(pos2(c.x + (q.min.x - r.min.x) / r.width() * c.w, c.y + (q.min.y - r.min.y) / r.height() * c.h), pos2(c.x + (q.max.x - r.min.x) / r.width() * c.w, c.y + (q.max.y - r.min.y) / r.height() * c.h));
    if let Some((_, tex)) = &e.media.raw { p.add(egui::epaint::RectShape::filled(r, 4, Color32::WHITE).with_texture(tex.id(), uv(r))); }
    let size = r.size() / z.scale.max(1.0);
    let mut ch = false;
    if let Some(q) = resp.interact_pointer_pos() { if resp.dragged() || resp.clicked() {
        let half = size / 2.0;
        let q = pos2(q.x.clamp(r.min.x + half.x, (r.max.x - half.x).max(r.min.x + half.x)), q.y.clamp(r.min.y + half.y, (r.max.y - half.y).max(r.min.y + half.y)));
        let u = uv(Rect::from_min_max(q, q)).min;
        let f = ZoomFocus::Fixed { x: u.x, y: u.y };
        ch = z.focus != f;
        z.focus = f;
    } }
    let (fx, fy) = match z.focus { ZoomFocus::Fixed { x, y } => (x, y), _ => if e.frame.zoom_amount > 0.2 { (e.frame.camera.x, e.frame.camera.y) } else { (e.frame.cursor.x, e.frame.cursor.y) } };
    let half = size / 2.0;
    let m = pos2(r.min.x + (fx - c.x) / c.w * r.width(), r.min.y + (fy - c.y) / c.h * r.height());
    let m = pos2(m.x.clamp(r.min.x + half.x, (r.max.x - half.x).max(r.min.x + half.x)), m.y.clamp(r.min.y + half.y, (r.max.y - half.y).max(r.min.y + half.y)));
    let v = Rect::from_center_size(m, size);
    let dim = Color32::from_black_alpha(if t.dark { 130 } else { 95 });
    for q in [r.with_max_y(v.min.y), r.with_min_y(v.max.y), Rect::from_min_max(pos2(r.min.x, v.min.y), pos2(v.min.x, v.max.y)), Rect::from_min_max(pos2(v.max.x, v.min.y), pos2(r.max.x, v.max.y))] { if q.is_positive() { p.rect_filled(q, 0, dim); } }
    p.rect_stroke(v, 3, Stroke::new(2.0, t.accent), StrokeKind::Inside);
    resp.on_hover_cursor(egui::CursorIcon::Grab);
    hint(ui, if z.focus == ZoomFocus::FollowCursor { "Following the cursor. Drag in the picture to pin a spot." } else { "Drag to choose what the zoom shows." });
    ch
}

fn cursor(a: &mut App, ui: &mut Ui) {
    let Some(e) = &mut a.editor else { return };
    let t_ = t();
    let d = CursorStyle::default();
    title(ui, "Cursor");
    if e.p.recording.cursor_in_video { hint(ui, "This video already has its own cursor, so the cursor style has nothing to draw on."); ui.add_space(6.0); }
    let tm = ui.input(|i| i.time) as f32;
    let c = &mut e.p.cursor;
    let mut k = None;
    let gap = 8.0;
    let w = cols(ui, 4, gap);
    let ink = if t_.dark { Color32::from_gray(96) } else { Color32::from_gray(206) };
    let sh = vec2(w, 46.0);
    ui.spacing_mut().item_spacing = vec2(gap, 6.0);
    const TH: [(CursorTheme, &str); 8] = [(CursorTheme::MacDark, "Dark"), (CursorTheme::MacLight, "Light"), (CursorTheme::Windows, "Windows"), (CursorTheme::Hand, "Hand"), (CursorTheme::Dot, "Dot"), (CursorTheme::Ring, "Ring"), (CursorTheme::Neon, "Neon"), (CursorTheme::Hidden, "Hidden")];
    for row in TH.chunks(4) { ui.horizontal(|ui| for (v, n) in row {
        if tile(ui, sh, n, c.theme == *v, |p, r, resp| {
            p.rect_filled(r, 6, ink);
            let wob = if resp.hovered() { ui_repaint(resp); vec2((tm * 3.0).sin() * 7.0, (tm * 4.1).cos() * 4.0) } else { Vec2::ZERO };
            let off = match v { CursorTheme::Dot | CursorTheme::Ring | CursorTheme::Hidden => vec2(0.0, 0.0), _ => vec2(-6.0, -10.0) };
            minis::cursor(p, r.center() + off + wob, 21.0, *v, c.effect_color);
        }).clicked() { c.theme = *v; k = Some(""); }
    }); }
    ui.spacing_mut().item_spacing = vec2(8.0, 4.0);
    ui.add_space(4.0);
    if slider("Size", 0.5..=4.0, d.size).unit(1.0, 2, "×", 0.05).show(ui, &mut c.size).changed() { k = Some("cur.size"); }
    if slider("Smoothing", 0.0..=1.0, d.smoothing).show(ui, &mut c.smoothing).changed() { k = Some("cur.smooth"); }
    section(ui, "On click", false);
    ui.spacing_mut().item_spacing = vec2(gap, 6.0);
    const FX: [(ClickEffect, &str); 8] = [(ClickEffect::None, "None"), (ClickEffect::Ripple, "Ripple"), (ClickEffect::DoubleRing, "Rings"), (ClickEffect::Pulse, "Pulse"), (ClickEffect::Burst, "Burst"), (ClickEffect::Shockwave, "Shockwave"), (ClickEffect::Spotlight, "Glow"), (ClickEffect::Confetti, "Confetti")];
    for row in FX.chunks(4) { ui.horizontal(|ui| for (v, n) in row {
        let on = c.effect == *v;
        if tile(ui, sh, n, on, |p, r, resp| {
            p.rect_filled(r, 6, ink);
            let live = (on || resp.hovered()) && *v != ClickEffect::None;
            if live { resp.ctx.request_repaint_after(std::time::Duration::from_millis(16)); }
            let period = c.effect_duration.max(0.2) as f32 + 0.55;
            let ph = if live { (tm % period) / c.effect_duration.max(0.2) as f32 } else { 0.4 };
            let q = r.center() - vec2(1.0, 3.0);
            minis::effect(p, q, 15.0, &CursorStyle { effect: *v, ..c.clone() }, ph, !t_.dark);
            let dip = if live && ph < 0.25 { 1.0 - 0.18 * c.click_bounce * (ph / 0.25 * std::f32::consts::PI).sin() } else { 1.0 };
            minis::cursor(p, q, 15.0 * dip, if c.theme == CursorTheme::Hidden { CursorTheme::MacDark } else { c.theme }, c.effect_color);
        }).clicked() { c.effect = *v; k = Some(""); }
    }); }
    ui.spacing_mut().item_spacing = vec2(8.0, 4.0);
    ui.add_space(4.0);
    if c.effect != ClickEffect::None {
        field(ui, "Colour", |ui| if swatch(ui, "fx", &mut c.effect_color, true) { k = Some("cur.fxc"); });
        if slider("Size", 0.3..=3.0, d.effect_size).unit(1.0, 2, "×", 0.05).salt(1).show(ui, &mut c.effect_size).changed() { k = Some("cur.fxs"); }
        if slider64(ui, slider("Length", 0.15..=1.5, d.effect_duration as f32).unit(1.0, 2, " s", 0.05), &mut c.effect_duration).changed() { k = Some("cur.fxd"); }
    }
    if slider("Press", 0.0..=1.0, d.click_bounce).show(ui, &mut c.click_bounce).changed() { k = Some("cur.b"); }
    field(ui, "Sound", |ui| if segmented(ui, "snd", &mut c.click_sound, &[(ClickSound::None, "None"), (ClickSound::Soft, "Soft"), (ClickSound::Mechanical, "Click"), (ClickSound::Pop, "Pop")]) { k = Some("audio.click"); });
    if c.click_sound != ClickSound::None && slider("Volume", 0.0..=1.0, d.click_volume).show(ui, &mut c.click_volume).changed() { k = Some("audio.cv"); }
    section(ui, "Trail", false);
    ui.spacing_mut().item_spacing = vec2(gap, 6.0);
    ui.horizontal(|ui| for (v, n) in [(CursorTrail::None, "None"), (CursorTrail::Fade, "Echo"), (CursorTrail::Comet, "Comet"), (CursorTrail::Sparkle, "Sparkle")] {
        let on = c.trail == v;
        if tile(ui, sh, n, on, |p, r, resp| { p.rect_filled(r, 6, ink); let live = (on || resp.hovered()) && v != CursorTrail::None; if live { resp.ctx.request_repaint_after(std::time::Duration::from_millis(16)); } minis::trail(p, r, &CursorStyle { theme: if c.theme == CursorTheme::Hidden { CursorTheme::MacDark } else { c.theme }, ..c.clone() }, v, if live { tm } else { 1.15 }); }).clicked() { c.trail = v; k = Some(""); }
    });
    ui.spacing_mut().item_spacing = vec2(8.0, 4.0);
    section(ui, "Behaviour", false);
    if slider("Lean", 0.0..=1.0, d.sway).show(ui, &mut c.sway).changed() { k = Some("cur.sway"); }
    if slider("Motion blur", 0.0..=1.0, d.motion_blur).show(ui, &mut c.motion_blur).changed() { k = Some("cur.mb"); }
    if slider("Spotlight", 0.0..=1.0, d.spotlight).show(ui, &mut c.spotlight).changed() { k = Some("cur.sp"); }
    if toggle(ui, "Hide when it stops moving", &mut c.hide_when_idle).changed() { k = Some(""); }
    if c.hide_when_idle && slider64(ui, slider("After", 0.5..=10.0, d.idle_after as f32).unit(1.0, 1, " s", 0.1), &mut c.idle_after).changed() { k = Some("cur.idle"); }
    if toggle(ui, "Same size while zoomed", &mut c.constant_size).changed() { k = Some(""); }
    if toggle(ui, "Return to the start, for loops", &mut c.loop_back).changed() { k = Some(""); }
    if let Some(k) = k { e.touch(k); }
}

fn keys(a: &mut App, ui: &mut Ui) {
    let Some(e) = &mut a.editor else { return };
    let d = KeyOverlay::default();
    title(ui, "Keys");
    let k = &mut e.p.keys;
    let mut c = None;
    if toggle(ui, "Show pressed shortcuts", &mut k.enabled).changed() { c = Some(""); }
    hint(ui, "Plain typing is never recorded, only that it happened.");
    ui.add_space(6.0);
    ui.add_enabled_ui(k.enabled, |ui| {
        if slider("Size", 0.5..=2.5, d.size).unit(1.0, 2, "×", 0.05).show(ui, &mut k.size).changed() { c = Some("keys.size"); }
        if slider64(ui, slider("Stay for", 0.4..=5.0, d.duration as f32).unit(1.0, 1, " s", 0.1), &mut k.duration).changed() { c = Some("keys.dur"); }
        field(ui, "Position", |ui| if segmented(ui, "kp", &mut k.at_top, &[(true, "Top"), (false, "Bottom")]) { c = Some(""); });
        if toggle(ui, "Only shortcuts, no single keys", &mut k.shortcuts_only).changed() { c = Some(""); }
    });
    if let Some(c) = c { e.touch(c); }
}
fn webcam(a: &mut App, ui: &mut Ui) {
    let Some(e) = &mut a.editor else { return };
    let t = t();
    title(ui, "Webcam");
    if e.p.recording.webcam.is_none() { hint(ui, "This project has no webcam track. Turn on the webcam in the recorder bar before you record."); return; }
    let d = WebcamStyle::default();
    let w = &mut e.p.webcam;
    let mut c = None;
    if toggle(ui, "Show webcam", &mut w.enabled).changed() { c = Some(""); }
    ui.add_enabled_ui(w.enabled, |ui| {
        ui.add_space(4.0);
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 96.0), Sense::hover());
        let pad = Rect::from_center_size(r.center(), vec2(150.0, 86.0));
        ui.painter().rect_filled(pad, 6, t.control);
        for cn in [Corner::TopLeft, Corner::TopRight, Corner::BottomLeft, Corner::BottomRight] {
            let (l, tp) = (matches!(cn, Corner::TopLeft | Corner::BottomLeft), matches!(cn, Corner::TopLeft | Corner::TopRight));
            let q = Rect::from_center_size(pos2(if l { pad.min.x + 20.0 } else { pad.max.x - 20.0 }, if tp { pad.min.y + 20.0 } else { pad.max.y - 20.0 }), Vec2::splat(26.0));
            let resp = ui.interact(q, Id::unique(("corner", cn as u8)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
            let an = anim(ui, &resp, w.corner == cn);
            ui.painter().rect_filled(q, (13.0 * w.roundness) as u8, mix(mix(t.line_strong, t.text3, an.hover), t.accent, an.on));
            focus_ring(ui, &resp, q, 13);
            resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, w.corner == cn, format!("{cn:?}")));
            if resp.clicked() && w.corner != cn { w.corner = cn; c = Some(""); }
        }
        ui.add_space(4.0);
        if slider("Size", 0.08..=0.6, d.size).show(ui, &mut w.size).changed() { c = Some("cam.size"); }
        if slider("Roundness", 0.0..=1.0, d.roundness).show(ui, &mut w.roundness).changed() { c = Some("cam.round"); }
        if slider("Margin", 0.0..=0.15, d.margin).unit(100.0, 1, "%", 0.005).show(ui, &mut w.margin).changed() { c = Some("cam.margin"); }
        if slider("Shadow", 0.0..=1.0, d.shadow).show(ui, &mut w.shadow).changed() { c = Some("cam.shadow"); }
        if toggle(ui, "Mirror", &mut w.mirror).changed() { c = Some(""); }
        if toggle(ui, "Shrink while zoomed in", &mut w.shrink_on_zoom).changed() { c = Some(""); }
    });
    if let Some(c) = c { e.touch(c); }
}

const LANGS: [(&str, &str); 14] = [("auto", "Detect"), ("en", "English"), ("hi", "Hindi"), ("es", "Spanish"), ("fr", "French"), ("de", "German"), ("it", "Italian"), ("pt", "Portuguese"), ("ru", "Russian"), ("ja", "Japanese"), ("ko", "Korean"), ("zh", "Chinese"), ("ar", "Arabic"), ("tr", "Turkish")];
fn models_dir() -> std::path::PathBuf { std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir).join("Kustcast").join("models") }
/// Is there a speech model on this PC already?
fn has_model(dir: &std::path::Path) -> bool { std::fs::read_dir(dir).is_ok_and(|d| d.flatten().any(|f| { let n = f.file_name().to_string_lossy().into_owned(); n.starts_with("ggml-") && n.ends_with(".bin") })) }
fn transcribe(a: &mut App) {
    let Some(e) = &mut a.editor else { return };
    let Some(f) = e.p.recording.mic.clone().or(e.p.recording.system_audio.clone()) else { return };
    let off = if e.p.recording.mic.is_some() { e.p.recording.mic_offset } else { e.p.recording.system_offset };
    let path = e.p.media(&e.dir, &f);
    let (dir, lang) = (e.dir.clone(), a.settings.caption_language.clone());
    let models = models_dir();
    e.ask_model = false;
    e.transcribing = Some((0.0, "Starting".into()));
    let d2 = dir.clone();
    a.jobs.run("transcription", move |j| {
        let _ = std::fs::create_dir_all(&models);
        let mut last = -1.0f32;
        kc_render::transcribe(&path, &models, &lang, &mut |k, s| { if (k - last).abs() > 0.004 || k >= 1.0 { last = k; let (s, d) = (s.to_owned(), d2.clone()); j.post(move |a| if super::same_dir(&a.editor, &d) { a.editor.as_mut().unwrap().transcribing = Some((k, s)); }); } })
    }, move |a, r| {
        if !super::same_dir(&a.editor, &dir) { return; }
        let e = a.editor.as_mut().unwrap();
        e.transcribing = None;
        match r {
            Ok(mut w) => {
                for x in &mut w { x.start -= off; x.end -= off; }
                let c = kc_core::captions::group_words(&w, &mut e.p);
                if c.is_empty() { a.toasts.add(Tone::Info, "No speech was found"); return; }
                a.toasts.add(Tone::Good, format!("Added {} captions", c.len()));
                e.p.captions = c; e.p.caption_style.enabled = true; e.touch("");
            }
            Err(x) => a.toasts.add(Tone::Bad, format!("Transcription failed: {x:#}")),
        }
    });
}
fn captions(a: &mut App, ui: &mut Ui) {
    title(ui, "Captions");
    let t = t();
    let Some(e) = &a.editor else { return };
    let has_audio = e.p.recording.mic.is_some() || e.p.recording.system_audio.is_some();
    if let Some((k, s)) = e.transcribing.clone() { label(ui, &s); progress(ui, k, 5.0); ui.add_space(6.0); }
    else if e.ask_model {
        heading(ui, "Download the speech model?");
        ui.add(egui::Label::new(egui::RichText::new("Transcribing needs a one-time download of about 190 MB: the open Whisper model, from huggingface.co (ggerganov/whisper.cpp). After that it works offline. Your recording never leaves this PC.").font(font(12.5)).color(t.text2)).wrap());
        ui.horizontal(|ui| {
            if btn("Download, 190 MB").icon(Icon::Import).primary().show(ui).clicked() { transcribe(a); }
            if btn("Not now").show(ui).clicked() { a.editor.as_mut().unwrap().ask_model = false; }
        });
    }
    else {
        ui.horizontal(|ui| {
            let n = a.editor.as_ref().unwrap().p.captions.len();
            ui.add_enabled_ui(has_audio, |ui| if btn(if n > 0 { "Transcribe again" } else { "Transcribe" }).icon(Icon::Captions).kind(if n > 0 { Kind::Secondary } else { Kind::Primary }).show(ui).clicked() { if has_model(&models_dir()) { transcribe(a) } else { a.editor.as_mut().unwrap().ask_model = true } });
            let o: Vec<_> = LANGS.iter().map(|l| (l.0.to_owned(), l.1.to_owned())).collect();
            if dropdown(ui, "lang", &mut a.settings.caption_language, &o, ui.available_width()) { a.save_settings(); }
        });
        hint(ui, if has_audio { "Runs on this PC. The first use needs a one-time 190 MB download; you are asked before it starts." } else { "There is no sound to transcribe. You can still import an SRT file." });
    }
    ui.add_space(4.0);
    let Some(e) = &mut a.editor else { return };
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        if btn("Import SRT").icon(Icon::Import).show(ui).clicked() {
            a.jobs.run("open captions", |_| -> Option<anyhow::Result<String>> { let f = rfd::FileDialog::new().add_filter("Subtitles", &["srt"]).pick_file()?; Some(std::fs::read(f).map(|b| String::from_utf8_lossy(&b).into_owned()).map_err(Into::into)) }, |a, r| {
                let (Some(r), Some(e)) = (r, &mut a.editor) else { return };
                match r.and_then(|s| kc_core::captions::parse_srt(&s, &mut e.p)) {
                    Ok(c) => { a.toasts.add(Tone::Good, format!("Imported {} captions{}", c.len(), if e.p.caption_style.anim == CaptionAnim::Karaoke { ". Word highlighting needs a transcription." } else { "" })); e.p.captions = c; e.touch(""); }
                    Err(x) => a.toasts.add(Tone::Bad, format!("Could not read the captions: {x:#}")),
                }
            });
        }
        ui.add_enabled_ui(!e.p.captions.is_empty(), |ui| {
            let r = btn("Export").icon(Icon::Export).trailing(Icon::ChevronDown).show(ui);
            let (p, name) = (&e.p, looks::file_name(&e.p.name));
            let mut go = None;
            menu(&r, Id::unique("capexp"), 150.0, |ui| { if menu_item(ui, None, "SubRip (.srt)", "", false).clicked() { go = Some(("srt", kc_core::captions::to_srt(p))); } if menu_item(ui, None, "WebVTT (.vtt)", "", false).clicked() { go = Some(("vtt", kc_core::captions::to_vtt(p))); } });
            if let Some((x, s)) = go { a.jobs.run("save captions", move |_| -> Option<std::io::Result<()>> { Some(std::fs::write(rfd::FileDialog::new().set_file_name(format!("{name}.{x}")).add_filter("Captions", &[x]).save_file()?, s)) }, |a, r| match r { Some(Ok(())) => a.toasts.add(Tone::Good, "Captions saved"), Some(Err(x)) => a.toasts.add(Tone::Bad, format!("Could not save: {x}")), None => {} }); }
        });
    });
    if !e.p.captions.is_empty() {
        section(ui, &format!("{} lines", e.p.captions.len()), false);
        let src = e.src();
        let scroll_to = e.cap_scroll.take().and_then(|id| e.p.captions.iter().position(|c| c.id == id));
        let row = 50.0;
        let (mut seek, mut edit, mut del) = (None, false, None);
        let mut sa = egui::ScrollArea::vertical().id_salt("caplist").max_height(252.0).auto_shrink([false, true]);
        if let Some(i) = scroll_to { sa = sa.vertical_scroll_offset((i as f32 * (row + 4.0) - 80.0).max(0.0)); }
        let sel = e.sel.first().copied();
        sa.show_rows(ui, row, e.p.captions.len(), |ui, range| for i in range {
            let c = &mut e.p.captions[i];
            let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width() - 6.0, row), Sense::click());
            let now = src >= c.start && src < c.end;
            let on = sel == Some(Sel::Caption(c.id));
            ui.painter().rect_filled(r, 6, if on { t.accent_soft } else if now { t.control_hover } else { t.control });
            ui.painter().text(r.min + vec2(9.0, 11.0), Align2::LEFT_CENTER, clock(c.start, true), font(10.5), if now { t.accent_ink } else { t.text3 });
            let te = ui.put(Rect::from_min_max(r.min + vec2(3.0, 19.0), r.max - vec2(3.0, 3.0)), egui::TextEdit::singleline(&mut c.text).font(font(12.5)).frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(6, 4))));
            if te.changed() { edit = true; fit_words(c); }
            if te.gained_focus() || resp.clicked() { seek = Some((c.id, c.start)); }
            let x = Rect::from_min_size(r.right_top() + vec2(-24.0, 2.0), Vec2::splat(18.0));
            let xr = ui.interact(x, resp.id.with("x"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
            if resp.contains_pointer() || xr.hovered() { icons::at(ui.painter(), x.center(), 13.0, Icon::Close, if xr.hovered() { t.text } else { t.text3 }); }
            if xr.clicked() { del = Some(c.id); }
        });
        if edit { e.touch("cap.text"); }
        if let Some((id, s)) = seek { e.sel = vec![Sel::Caption(id)]; e.show_sel = true; if let Some(o) = e.p.to_output(s + 0.01) { e.player.playing = false; e.seek(o); } }
        if let Some(id) = del { e.p.captions.retain(|c| c.id != id); e.sel.clear(); e.touch(""); }
    }
    section(ui, "Style", false);
    let d = CaptionStyle::default();
    let s = &mut e.p.caption_style;
    let mut k = None;
    if toggle(ui, "Show in the video", &mut s.enabled).changed() { k = Some(""); }
    ui.add_enabled_ui(s.enabled, |ui| {
        if segmented(ui, "capanim", &mut s.anim, &[(CaptionAnim::None, "None"), (CaptionAnim::Fade, "Fade"), (CaptionAnim::Rise, "Rise"), (CaptionAnim::Pop, "Pop"), (CaptionAnim::Karaoke, "Words")]) { k = Some(""); }
        ui.add_space(4.0);
        if slider("Size", 0.5..=2.5, d.size).unit(1.0, 2, "×", 0.05).show(ui, &mut s.size).changed() { k = Some("cap.size"); }
        if slider("Height", 0.05..=0.95, d.y).show(ui, &mut s.y).changed() { k = Some("cap.y"); }
        field(ui, "Text", |ui| if swatch(ui, "ct", &mut s.color, true) { k = Some("cap.c"); });
        field(ui, "Behind", |ui| if swatch(ui, "cb", &mut s.background, true) { k = Some("cap.b"); });
        if s.anim == CaptionAnim::Karaoke { field(ui, "Current word", |ui| if swatch(ui, "ch", &mut s.highlight, true) { k = Some("cap.h"); }); }
    });
    if let Some(k) = k { e.touch(k); }
}
/// Keep word timings usable after the text was edited by hand.
pub fn fit_words(c: &mut Caption) {
    if c.words.is_empty() { return; }
    let w: Vec<&str> = c.text.split_whitespace().collect();
    if w.len() == c.words.len() { for (a, b) in c.words.iter_mut().zip(w) { a.text = b.into(); } return; }
    // Spread by length over the same span.
    let total: f64 = w.iter().map(|x| x.chars().count() as f64 + 1.0).sum::<f64>().max(1.0);
    let mut at = c.start;
    c.words = w.iter().map(|x| { let d = (x.chars().count() as f64 + 1.0) / total * (c.end - c.start); let r = CaptionWord { start: at, end: at + d, text: (*x).into() }; at += d; r }).collect();
}

fn audio(a: &mut App, ui: &mut Ui) {
    title(ui, "Audio");
    let Some(e) = &mut a.editor else { return };
    let d = AudioSettings::default();
    let (mic, sys) = (e.p.recording.mic.is_some(), e.p.recording.system_audio.is_some());
    let s = &mut e.p.audio;
    let mut k = None;
    if !mic && !sys { hint(ui, "This recording has no sound. You can still add music."); }
    if mic {
        heading(ui, "Microphone");
        if slider("Volume", 0.0..=3.0, d.mic_gain).show(ui, &mut s.mic_gain).changed() { k = Some("audio.mic"); }
        if toggle(ui, "Reduce background noise", &mut s.denoise).changed() { k = Some("audio.dn"); }
        if toggle(ui, "Even out loudness", &mut s.normalize).changed() { k = Some("audio.norm"); }
    }
    if sys { section(ui, "Computer sound", false); if slider("Volume", 0.0..=3.0, d.system_gain).salt(1).show(ui, &mut s.system_gain).changed() { k = Some("audio.sys"); } }
    section(ui, "Music", false);
    if let Some(m) = s.music.clone() {
        let n = std::path::Path::new(&m).file_name().unwrap_or_default().to_string_lossy().into_owned();
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width() - 36.0, theme::ROW), Sense::hover());
            icons::at(ui.painter(), r.left_center() + vec2(9.0, 0.0), 16.0, Icon::Music, t().text2);
            text_in(ui.painter(), r.with_min_x(r.min.x + 25.0), &n, font(12.5), t().text);
            if icon_btn(ui, Icon::Close, "Remove music", "").clicked() { s.music = None; k = Some("audio.music"); }
        });
        if slider("Volume", 0.0..=1.0, d.music_gain).salt(2).show(ui, &mut s.music_gain).changed() { k = Some("audio.mg"); }
        if toggle(ui, "Lower it while you speak", &mut s.duck).changed() { k = Some("audio.duck"); }
    } else if btn("Add music…").icon(Icon::Music).show(ui).clicked() {
        a.jobs.run("choose music", |_| rfd::FileDialog::new().add_filter("Audio", &["mp3", "wav", "m4a", "aac", "flac", "ogg", "opus"]).pick_file(), |a, f| if let (Some(f), Some(e)) = (f, &mut a.editor) { e.p.audio.music = Some(f.display().to_string()); e.touch("audio.music"); });
    }
    if mic {
        section(ui, "Clean up", false);
        ui.horizontal(|ui| {
            if btn("Remove silence").icon(Icon::Silence).show(ui).clicked() { e.remove_silence(&mut a.toasts); }
            if btn("Speed up idle").icon(Icon::Speed).show(ui).clicked() { e.speed_idle(&mut a.toasts); }
        });
        hint(ui, "Parts where you talk are never cut or sped up.");
    }
    if let Some(k) = k { e.touch(k); }
}

fn clip(a: &mut App, ui: &mut Ui, id: u64) {
    let Some(e) = &mut a.editor else { return };
    back(e, ui, "Clip");
    let Some(c) = e.p.clips.iter().find(|c| c.id == id).cloned() else { return };
    let mut sp = c.speed as f32;
    if slider("Speed", 0.25..=8.0, 1.0).unit(1.0, 2, "×", 0.05).show(ui, &mut sp).changed() { let t = e.src(); e.p.set_speed(id, sp as f64); e.touch("clip.speed"); if let Some(o) = e.p.to_output(t) { e.seek(o); } }
    ui.add_space(2.0);
    let mut q = c.speed;
    if segmented(ui, "spq", &mut q, &[(0.5, "0.5×"), (1.0, "1×"), (1.5, "1.5×"), (2.0, "2×"), (4.0, "4×")]) { e.p.set_speed(id, q); e.touch(""); }
    ui.add_space(6.0);
    let mut m = c.muted;
    if toggle(ui, "Mute", &mut m).changed() { if let Some(c) = e.p.clips.iter_mut().find(|c| c.id == id) { c.muted = m; } e.touch(""); }
    ui.add_space(6.0);
    label(ui, &format!("{} to {} of the recording", clock(c.start, true), clock(c.end, true)));
    label(ui, &format!("{:.1} s in the video", (c.end - c.start) / c.speed.max(0.01)));
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        if btn("Split").icon(Icon::Split).tip("Split at the playhead", "S").show(ui).clicked() { e.split(&mut a.toasts); }
        ui.add_enabled_ui(e.p.clips.len() > 1, |ui| if btn("Delete clip").icon(Icon::Trash).tip("Delete", "Del").show(ui).clicked() { e.delete_selection(&mut a.toasts); });
    });
}
fn note(a: &mut App, ui: &mut Ui, id: u64) {
    let Some(e) = &mut a.editor else { return };
    let Some(i) = e.p.annotations.iter().position(|n| n.id == id) else { return };
    back(e, ui, NoteKind::of(&e.p.annotations[i].kind).info().0);
    let n = &mut e.p.annotations[i];
    let mut k = None;
    let gap = 6.0;
    let w = cols(ui, 6, gap);
    ui.spacing_mut().item_spacing.x = gap;
    let cur = NoteKind::of(&n.kind);
    ui.horizontal(|ui| for (nk, name, ic) in super::NOTE_KINDS {
        if tip(tile(ui, vec2(w, 34.0), "", cur == nk, |p, r, _| icons::at(p, r.center(), 18.0, ic, if cur == nk { t().accent_ink } else { t().text2 })), name, "").clicked() && cur != nk {
            if cur == NoteKind::Arrow { if n.rect.w < 0.0 { n.rect.x += n.rect.w; n.rect.w = -n.rect.w; } if n.rect.h < 0.0 { n.rect.y += n.rect.h; n.rect.h = -n.rect.h; } }
            n.kind = nk.make(); k = Some("");
        }
    });
    ui.spacing_mut().item_spacing.x = 8.0;
    ui.add_space(6.0);
    let mut color = true;
    match &mut n.kind {
        AnnotationKind::Text { text, size } => {
            let r = ui.add(egui::TextEdit::multiline(text).font(font(13.0)).desired_rows(3).desired_width(f32::INFINITY).margin(egui::Margin::same(9)));
            if r.has_focus() { ui.painter().rect_stroke(r.rect, theme::R, Stroke::new(1.5, t().accent_ink), StrokeKind::Inside); }
            if r.changed() { k = Some("note.text"); }
            ui.add_space(4.0);
            if slider("Size", 0.4..=4.0, 1.0).unit(1.0, 2, "×", 0.05).show(ui, size).changed() { k = Some("note.size"); }
        }
        AnnotationKind::Arrow { thickness } => if slider("Weight", 0.3..=4.0, 1.0).unit(1.0, 2, "×", 0.05).show(ui, thickness).changed() { k = Some("note.w"); },
        AnnotationKind::Box { thickness, filled } => { if !*filled && slider("Weight", 0.3..=4.0, 1.0).unit(1.0, 2, "×", 0.05).show(ui, thickness).changed() { k = Some("note.w"); } if toggle(ui, "Filled", filled).changed() { k = Some(""); } }
        AnnotationKind::Highlight => { color = false; hint(ui, "Everything outside the box is dimmed."); }
        AnnotationKind::Blur { strength } | AnnotationKind::Pixelate { strength } => { color = false; if slider("Strength", 0.05..=1.0, 0.6).show(ui, strength).changed() { k = Some("note.st"); } hint(ui, "Hides what is underneath, also in the exported video."); }
    }
    if color { field(ui, "Colour", |ui| if swatch(ui, "nc", &mut n.color, true) { k = Some("note.c"); }); }
    ui.add_space(6.0);
    label(ui, &format!("{} to {}", clock(n.start, true), clock(n.end, true)));
    if let Some(k) = k { e.touch(k); }
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        if btn("Whole video").tip("Show it from start to end", "").show(ui).clicked() { let d = e.p.recording.duration; let n = &mut e.p.annotations[i]; n.start = 0.0; n.end = d; e.touch(""); }
        if btn("Duplicate").icon(Icon::Copy).show(ui).clicked() { let mut n = e.p.annotations[i].clone(); n.id = e.p.new_id(); n.rect.x += 0.03; n.rect.y += 0.03; let s = Sel::Note(n.id); e.p.annotations.push(n); e.select(s, false); e.touch(""); }
        if btn("").icon(Icon::Trash).tip("Delete", "Del").show(ui).clicked() { e.p.annotations.retain(|n| n.id != id); e.sel.clear(); e.show_sel = false; e.touch(""); }
    });
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn words_follow_text() {
        let w = |s: f64, t: &str| CaptionWord { start: s, end: s + 1.0, text: t.into() };
        let mut c = Caption { id: 1, start: 0.0, end: 2.0, text: "helo world".into(), words: vec![w(0.0, "helo"), w(1.0, "world")] };
        c.text = "hello world".into(); fit_words(&mut c);
        assert_eq!((c.words[0].text.as_str(), c.words[1].start), ("hello", 1.0));
        c.text = "hello big world".into(); fit_words(&mut c);
        assert_eq!(c.words.len(), 3);
        assert!((c.words[2].end - 2.0).abs() < 1e-9 && c.words.windows(2).all(|p| p[0].end <= p[1].start + 1e-9));
    }
}
