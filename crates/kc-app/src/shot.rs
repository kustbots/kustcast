//! Hidden `--screenshot <screen> <png>` mode: draws a screen without a window, from made-up data.
use crate::{app::{App, Gpu, Screen, Sheet}, demo, editor::{Sel, Tab}, recorder::{self, Mode, Panel, Phase}, settings::{Settings, ThemePref}, studio::{Drive, State}, theme};
use anyhow::{bail, Context as _, Result};
use eframe::{egui::{self, pos2, vec2, Event, Pos2, Rect, Ui, Vec2}, egui_wgpu, wgpu};
use std::sync::Arc;

/// An egui context that draws into a texture.
pub struct Off { pub ctx: egui::Context, device: wgpu::Device, queue: wgpu::Queue, pub renderer: Arc<egui::mutex::RwLock<egui_wgpu::Renderer>>, time: f64 }
impl Off {
    pub fn new(device: wgpu::Device, queue: wgpu::Queue) -> Self {
        let r = egui_wgpu::Renderer::new(&device, wgpu::TextureFormat::Rgba8Unorm, Default::default());
        let ctx = egui::Context::default();
        theme::install_fonts(&ctx);
        Self { ctx, device, queue, renderer: Arc::new(egui::mutex::RwLock::new(r)), time: 10.0 }
    }
    /// Run `n` passes 30 ms apart, feeding `events` to the second one, then read the picture back.
    pub fn draw(&mut self, size: Vec2, ppp: f32, n: usize, mut events: Vec<Vec<Event>>, mut ui: impl FnMut(&mut Ui)) -> Result<(u32, u32, Vec<u8>)> {
        events.reverse();
        let mut prims = vec![];
        for i in 0..n.max(events.len() + 4) {
            self.time += 0.03;
            let mut input = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)), time: Some(self.time), focused: true, events: if i >= 1 { events.pop().unwrap_or_default() } else { vec![] }, ..Default::default() };
            input.viewports.entry(egui::ViewportId::ROOT).or_default().native_pixels_per_point = Some(ppp);
            let mut out = self.ctx.run_ui(input, &mut ui);
            let mut r = self.renderer.write();
            for (id, v) in &out.textures_delta.set { for d in v { r.update_texture(&self.device, &self.queue, *id, d); } }
            prims = self.ctx.tessellate(out.shapes, out.pixels_per_point);
            for id in &out.textures_delta.free { r.free_texture(id); }
            out.textures_delta.clear();
        }
        let (w, h) = ((size.x * ppp).round() as u32, (size.y * ppp).round() as u32);
        let tex = self.device.create_texture(&wgpu::TextureDescriptor { label: None, size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: wgpu::TextureFormat::Rgba8Unorm, usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC, view_formats: &[] });
        let view = tex.create_view(&Default::default());
        let sd = egui_wgpu::ScreenDescriptor { size_in_pixels: [w, h], pixels_per_point: ppp };
        let mut enc = self.device.create_command_encoder(&Default::default());
        let mut r = self.renderer.write();
        let extra = r.update_buffers(&self.device, &self.queue, &mut enc, &prims, &sd);
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor { label: None, color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: &view, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store } })], ..Default::default() }).forget_lifetime();
            r.render(&mut pass, &prims, &sd);
        }
        let stride = (w * 4).div_ceil(256) * 256;
        let buf = self.device.create_buffer(&wgpu::BufferDescriptor { label: None, size: (stride * h) as u64, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
        enc.copy_texture_to_buffer(tex.as_image_copy(), wgpu::TexelCopyBufferInfo { buffer: &buf, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(stride), rows_per_image: None } }, tex.size());
        self.queue.submit(extra.into_iter().chain([enc.finish()]));
        buf.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        self.device.poll(wgpu::PollType::wait_indefinitely()).ok().context("the GPU did not answer")?;
        let data = buf.slice(..).get_mapped_range()?;
        let mut px = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h as usize { px.extend_from_slice(&data[y * stride as usize..][..w as usize * 4]); }
        for p in px.chunks_exact_mut(4) { p[3] = 255; }
        Ok((w, h, px))
    }
}
fn art(off: &mut Off) -> Result<demo::Art> {
    let mut product = vec![];
    for s in 0..4 { product.push(Arc::new(off.draw(vec2(1280.0, 720.0), 1.5, 2, vec![], |ui| demo::product(ui.painter(), s))?.2)); }
    let person = Arc::new(off.draw(vec2(360.0, 360.0), 1.0, 2, vec![], |ui| demo::person(ui.painter()))?.2);
    Ok(demo::Art { product, person })
}
fn click(x: f32, y: f32) -> Vec<Vec<Event>> {
    let b = |pressed| Event::PointerButton { pos: pos2(x, y), button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    vec![vec![Event::PointerMoved(pos2(x, y))], vec![b(true)], vec![b(false)]]
}

/// args: <screen> <png> [--scale 1.5] [--light] [--size 1440x900] [--hover x,y] [--click x,y]
pub fn run(args: &[String]) -> Result<()> {
    let (Some(name), Some(out)) = (args.first(), args.get(1)) else { bail!("usage: --screenshot <screen> <png> [--scale 1.5] [--light] [--size WxH] [--hover x,y] [--click x,y]") };
    let opt = |k: &str| args.iter().position(|a| a == k).and_then(|i| args.get(i + 1));
    let pair = |s: &String, c: char| -> Option<(f32, f32)> { let (a, b) = s.split_once(c)?; Some((a.parse().ok()?, b.parse().ok()?)) };
    let ppp: f32 = opt("--scale").and_then(|s| s.parse().ok()).unwrap_or(1.0);
    let light = args.iter().any(|a| a == "--light");
    let (device, queue) = kc_render::headless()?;
    let mut off = Off::new(device.clone(), queue.clone());
    theme::apply(&off.ctx, false);
    let art = art(&mut off)?;
    let set = Settings { theme: if light { ThemePref::Light } else { ThemePref::Dark }, save_dir: r"D:\Videos\Kustcast".into(), export_dir: Some(r"D:\Videos".into()), recent_urls: vec!["https://waybill.test/shipments".into(), "https://waybill.test/rates".into()], ..Default::default() };
    let mut a = App::new(off.ctx.clone(), Some(Gpu::new(device, queue, off.renderer.clone())), set, true);
    let mut size = vec2(1440.0, 900.0);
    let base = name.split('.').next().unwrap();
    let sub = name.split_once('.').map(|x| x.1).unwrap_or("");
    let mut events = opt("--click").and_then(|s| pair(s, ',')).map(|(x, y)| click(x, y)).unwrap_or_default();
    if let Some((x, y)) = opt("--hover").and_then(|s| pair(s, ',')) { events.push(vec![Event::PointerMoved(pos2(x, y))]); }
    let passes = 24;
    let shown = match base {
        "library" => { if sub == "empty" { a.library.loaded = true; } else { demo::library(&mut a, &art); } if sub == "recover" { a.library.broken = vec![crate::library::Broken { dir: r"D:\Videos\Kustcast\Waybill 2027-01-01 10.22.41.kustcast".into(), found: None }]; } 0 }
        "settings" | "shortcuts" | "ffmpeg" => { demo::library(&mut a, &art); a.sheet = Some(match base { "settings" => Sheet::Settings, "shortcuts" => Sheet::Shortcuts, _ => Sheet::Ffmpeg }); a.has_ffmpeg = base != "ffmpeg"; a.taken[0] = sub == "taken"; 0 }
        "editor" | "export" => {
            let t = match sub { "text" => 1.6, "wide" => 2.4, "box" => 13.9, _ => 4.1 };
            let real = opt("--project").map(std::path::PathBuf::from);
            let mut e = match &real {
                None => demo::editor(&off.ctx, &art, t),
                Some(d) => {
                    a.open_project(d.clone());
                    let (t0, at) = (std::time::Instant::now(), opt("--at").and_then(|s| s.parse().ok()).unwrap_or(t));
                    loop {
                        off.draw(size, ppp, 1, vec![], |ui| { a.pump(); a.main_ui(ui) })?;
                        if let Some(e) = &mut a.editor { if e.player.t != at { e.seek(at); } if e.media.last.is_some() && t0.elapsed().as_secs() > 4 { break; } }
                        anyhow::ensure!(t0.elapsed().as_secs() < 40, "the project did not open: {:?}", a.toasts.items.iter().map(|t| &t.text).collect::<Vec<_>>());
                        std::thread::sleep(std::time::Duration::from_millis(15));
                    }
                    a.editor.take().unwrap()
                }
            };
            a.export.reset_for(&e, &a.settings);
            e.tab = match sub { "backdrop" => Tab::Background, "frame" => Tab::Frame, "zoom" => Tab::Zoom, "cursor" => Tab::Cursor, "keys" => Tab::Keys, "webcam" => Tab::Webcam, "captions" => Tab::Captions, "audio" => Tab::Audio, _ => Tab::Looks };
            match sub {
                "zoomsel" => demo::select_zoom(&mut e),
                "askmodel" => { e.tab = Tab::Captions; e.ask_model = true; e.p.captions.clear(); e.touch(""); }
                "clip" => { let c = e.p.clips[1].id; e.select(Sel::Clip(c), false); }
                "text" => { let c = e.p.annotations[1].id; e.select(Sel::Note(c), false); }
                "box" => { let c = e.p.annotations[0].id; e.select(Sel::Note(c), false); }
                _ => {}
            }
            a.editor = Some(e);
            a.screen = Screen::Editor;
            if base == "export" {
                a.export.enc = Some(((a.export.s.format, a.export.s.short_side), Some(vec!["h264_amf".into(), "libx264".into()])));
                a.export.open = true;
                if sub == "running" { a.export.job = Some(crate::export::Job { p: kc_render::ExportProgress { fraction: 0.43, fps: 148.0, eta_seconds: 5.2, bytes: 6_100_000 }, cancel: Default::default(), started: std::time::Instant::now() }); }
                if sub == "done" { a.export.done = Some(crate::export::Done { out: "a.mp4".into(), bytes: 14_200_000, took: 9.0 }); }
            }
            0
        }
        "studio" => {
            a.screen = Screen::Studio;
            a.studio.url = "https://waybill.test/shipments".into();
            if sub == "app" { a.studio.what = crate::studio::What::App; a.studio.exe = r"C:\Program Files\Waybill\Waybill.exe".into(); }
            if sub == "on" || sub == "script" { a.studio.state = State::On; a.studio.tex = Some(off.ctx.load_texture("m", egui::ColorImage::from_rgba_unmultiplied([1920, 1080], &art.product[1]), Default::default())); }
            if sub == "script" { a.studio.drive = Drive::Script; }
            if sub == "failed" { a.studio.failed = Some(("Waybill only allows one copy: it handed over to the one you already have open and closed. Your open window is not used. Close it first, or record it as a normal window".into(), Some(r"C:\Program Files\Waybill\Waybill.exe".into()))); a.studio.what = crate::studio::What::App; a.studio.exe = r"C:\Program Files\Waybill\Waybill.exe".into(); }
            0
        }
        "bar" => {
            demo::recorder(&mut a, &art);
            match sub { "source" => a.rec.panel = Some(Panel::Source), "window" => demo::window_mode(&mut a), "mic" => a.rec.panel = Some(Panel::Mic), "options" => a.rec.panel = Some(Panel::Options), "error" => { a.rec.note = Some("Recording did not start: The webcam did not start".into()); a.rec.retry = Some(recorder::Skip { webcam: true, ..Default::default() }); } _ => {} }
            size = a.rec.want_size(); 1
        }
        "pill" => {
            demo::recorder(&mut a, &art); demo::live(&mut a);
            if let Phase::Live(l) = &mut a.rec.phase { match sub { "silent" => { l.mic_heard = false; l.stats.mic_level = 0.0; } "discard" => l.ask_discard = true, "paused" => l.paused = true, _ => {} } }
            if sub == "countdown" { a.rec.phase = Phase::Countdown { ends: 10.0 + 9.0 * 0.03 + 24.0 * 0.03 + 2.4 }; }
            size = a.rec.want_size(); 1
        }
        "area" => {
            demo::recorder(&mut a, &art);
            a.rec.mode = Mode::Area;
            let tex = off.ctx.load_texture("m", egui::ColorImage::from_rgba_unmultiplied([1920, 1080], &art.product[0]), Default::default());
            a.rec.pick = Some(recorder::AreaPick::demo(a.rec.sources[0].clone(), tex, Rect::from_min_max(pos2(0.17, 0.12), pos2(0.72, 0.7)))); 2
        }
        _ => bail!("unknown screen {name}"),
    };
    if let Some((w, h)) = opt("--size").and_then(|s| pair(s, 'x')) { size = vec2(w, h); }
    let (w, h, px) = off.draw(size, ppp, passes, events, |ui| { a.pump(); match shown { 0 => a.main_ui(ui), 1 => recorder::bar_ui(&mut a, ui), _ => recorder::area_ui(&mut a, ui) } })?;
    if let Some(d) = std::path::Path::new(out).parent() { std::fs::create_dir_all(d)?; }
    image::RgbaImage::from_raw(w, h, px).context("size")?.save(out)?;
    Ok(())
}
