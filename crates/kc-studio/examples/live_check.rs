//! Runs a demo script for real and checks that the user's desktop was left alone.
//! cargo run -p kc-studio --example live_check -- examples/demos/add-task.json out-folder
use kc_studio::{Script, Session, StudioOptions, Target};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::POINT;
use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, GetForegroundWindow, GetWindowThreadProcessId, GetWindowTextW};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};

fn main() -> anyhow::Result<()> {
    let mut a = std::env::args().skip(1);
    let (file, out) = (a.next().expect("script"), a.next().expect("output folder"));
    let flags: Vec<String> = a.collect();
    let script = Script::load(file.as_ref())?;
    let stop = Arc::new(AtomicBool::new(false));
    let s2 = stop.clone();
    let watch = std::thread::spawn(move || {
        let look = || unsafe { let mut p = POINT::default(); let _ = GetCursorPos(&mut p); ((p.x, p.y), GetForegroundWindow().0 as isize) };
        let first = look();
        // Real input resets this clock; posted messages and DevTools input do not.
        let input = || unsafe { let mut l = LASTINPUTINFO { cbSize: 8, dwTime: 0 }; let _ = GetLastInputInfo(&mut l); l.dwTime };
        let (mut cursor, mut foreground, mut person, mut last_input, mut shown) = (0, 0, 0, input(), first.1);
        while !s2.load(Relaxed) {
            let now = look();
            cursor += (now.0 != first.0) as u32;
            foreground += (now.1 != first.1) as u32;
            if input() != last_input { last_input = input(); person += 1; }
            if now.1 != shown {
                shown = now.1;
                let (mut pid, mut b) = (0, [0u16; 60]);
                let n = unsafe { let h = windows::Win32::Foundation::HWND(shown as *mut _); GetWindowThreadProcessId(h, Some(&mut pid)); GetWindowTextW(h, &mut b) };
                println!("  foreground now {shown} pid {pid} \"{}\"", String::from_utf16_lossy(&b[..n as usize]));
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        (first, look(), cursor, foreground, person)
    });
    let t = Instant::now();
    let r = (|| {
        let mut o = StudioOptions::from_script(&script)?;
        if flags.iter().any(|f| f == "shared") { if let Target::App { isolated, .. } = &mut o.target { *isolated = false; } }
        let mut s = Session::launch(o)?;
        println!("launched in {:.2} s, chromium {}, scale {}", t.elapsed().as_secs_f32(), s.is_chromium(), s.scale());
        if flags.iter().any(|f| f == "elements") { for e in s.elements()? { println!("  {:<9} {:<40} {:<24} {:.2},{:.2} {:.2}x{:.2}", e.role, e.name, e.selector, e.rect.x, e.rect.y, e.rect.w, e.rect.h); } }
        s.start_recording(out.as_ref(), 60)?;
        if flags.iter().any(|f| f == "hand") { by_hand(&s)?; }
        let r = s.run_script(&script, &mut |i, w| { println!("  {:>6.2}  {} {w}", t.elapsed().as_secs_f32(), i + 1); true });
        let (rec, ev) = s.stop_recording()?;
        println!("recorded {}x{} {:.2} s \"{}\"; {} moves, {} clicks, {} keys, {} scrolls, {} focus; warnings {:?}; focus returned {} times", rec.width, rec.height, rec.duration, rec.source_name, ev.moves.len(), ev.clicks.len(), ev.keys.len(), ev.scrolls.len(), ev.focus.len(), s.warnings(), s.focus_steals());
        for c in &ev.clicks { println!("  click {:.2}-{:.2} at {:.3},{:.3}", c.t, c.up_t, c.x, c.y); }
        r
    })();
    stop.store(true, Relaxed);
    let (first, last, cursor, foreground, person) = watch.join().unwrap();
    println!("desktop: cursor {:?} -> {:?} ({cursor} samples differ), foreground {} -> {} ({foreground} samples differ); the person used mouse or keyboard {person} times", first.0, last.0, first.1, last.1);
    r
}

/// Uses the page the way the app's mirror view does: raw positions, buttons, text and keys.
fn by_hand(s: &Session) -> anyhow::Result<()> {
    use kc_core::MouseButton::Left;
    use kc_studio::InputAction::*;
    let at = |name: &str| -> anyhow::Result<(f32, f32)> {
        let e = s.elements()?.into_iter().find(|e| e.name == name).ok_or_else(|| anyhow::anyhow!("no {name}"))?;
        Ok((e.rect.x + e.rect.w / 2.0, e.rect.y + e.rect.h / 2.0))
    };
    let go = |from: (f32, f32), to: (f32, f32)| for i in 1..=60 {
        let k = i as f32 / 60.0;
        s.input(Move { x: from.0 + (to.0 - from.0) * k, y: from.1 + (to.1 - from.1) * k });
        std::thread::sleep(Duration::from_millis(8));
    };
    let click = || { s.input(Down { button: Left }); std::thread::sleep(Duration::from_millis(70)); s.input(Up { button: Left }); std::thread::sleep(Duration::from_millis(500)); };
    let new = at("New task")?;
    go((0.5, 0.5), new);
    click();
    for c in "By hand".chars() { s.input(Text(c.to_string())); std::thread::sleep(Duration::from_millis(60)); }
    s.input(Keys(vec!["Enter".into()]));
    std::thread::sleep(Duration::from_millis(800));
    go(new, (0.5, 0.6));
    for _ in 0..3 { s.input(Scroll { dx: 0.0, dy: 1.0 }); std::thread::sleep(Duration::from_millis(120)); }
    std::thread::sleep(Duration::from_millis(600));
    Ok(())
}
