#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod app;
mod demo;
mod editor;
#[cfg(test)]
mod e2e;
mod export;
mod icons;
mod library;
mod looks;
mod mic;
mod platform;
mod recorder;
mod settings;
mod shot;
mod studio;
mod theme;
mod widgets;

use eframe::egui;
use std::{cell::RefCell, rc::Rc};

fn main() {
    platform::keep_com_alive();
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn,kc_app=info,kc_render=info,kc_capture=info,kc_studio=info")).init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a == "--screenshot") {
        if let Err(e) = shot::run(&args[1..]) { eprintln!("{e:#}"); std::process::exit(1); }
        return;
    }
    // Hidden check: open the recorder bar, report whether capture leaves it out, and quit.
    let probe = args.first().is_some_and(|a| a == "--probe");
    let _one = match platform::single_instance() { Ok(h) => h, Err(_) => return };
    let open = args.iter().find(|a| !a.starts_with("--")).map(std::path::PathBuf::from);
    let settings = settings::Settings::load();
    let (rgba, n) = platform::icon_rgba(256);
    // Only the modern interfaces: merely looking for OpenGL can hang some drivers before a window appears.
    let mut gpu = eframe::egui_wgpu::WgpuConfiguration::default();
    if let eframe::egui_wgpu::WgpuSetup::CreateNew(n) = &mut gpu.wgpu_setup {
        use eframe::wgpu::{Backends, PowerPreference};
        n.instance_descriptor.backends = Backends::from_env().unwrap_or(Backends::DX12 | Backends::VULKAN);
        n.power_preference = PowerPreference::from_env().unwrap_or(PowerPreference::HighPerformance);
    }
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_title("Kustcast").with_decorations(false).with_inner_size([1360.0, 860.0]).with_min_inner_size([1000.0, 640.0]).with_icon(egui::IconData { rgba, width: n as u32, height: n as u32 }),
        renderer: eframe::Renderer::Wgpu, wgpu_options: gpu, centered: true, ..Default::default()
    };
    let r = eframe::run_native("Kustcast", opts, Box::new(move |cc| {
        let gpu = cc.wgpu_render_state.as_ref().map(|r| app::Gpu::new(r.device.clone(), r.queue.clone(), r.renderer.clone()));
        let keys = settings.parsed_hotkeys();
        let a = app::App::new(cc.egui_ctx.clone(), gpu, settings, false);
        let jobs = a.jobs.clone();
        platform::start_shell(keys, move |e| jobs.post(move |a| a.handle(e)));
        let app = Rc::new(RefCell::new(a));
        if let Some(f) = open { let mut a = app.borrow_mut(); if f.extension().is_some_and(|x| x == "kustcast") { a.open_project(f) } else { library::import(&mut a, f) } }
        if probe { start_probe(&app.borrow().jobs); }
        Ok(Box::new(app::Shell { app }))
    }));
    if let Err(e) = r { log::error!("{e}"); platform::message(&format!("Kustcast could not start its window.\n\n{e}\n\nUpdating the graphics driver usually helps.")); }
}
fn start_probe(jobs: &app::Jobs) {
    let j = jobs.clone();
    std::thread::spawn(move || {
        let wait = |s: f32| std::thread::sleep(std::time::Duration::from_secs_f32(s));
        wait(1.5);
        println!("main window: {}", platform::own_window("Kustcast").is_some());
        // No thumbnails: this check must not look at the screen.
        j.post(|a| { a.rec.thumbs_busy = true; recorder::open_bar(a) });
        wait(1.5);
        println!("recorder bar affinity: {:?}", platform::own_window(recorder::BAR_TITLE).and_then(platform::affinity));
        j.post(|a| { recorder::close_bar(a); a.quitting = true; a.ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Close); });
    });
}
