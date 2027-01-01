//! Turns the app icon SVGs into a Windows .ico and puts it in the program, with version details.
use resvg::{tiny_skia::{Pixmap, Transform}, usvg};

fn main() {
    println!("cargo:rerun-if-changed=assets");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") { return; }
    let load = |f: &str| usvg::Tree::from_data(&std::fs::read(f).unwrap(), &usvg::Options::default(), &Default::default()).unwrap();
    let (big, small) = (load("assets/app-icon.svg"), load("assets/app-icon-small.svg"));
    let images: Vec<(u32, Vec<u8>)> = [16u32, 20, 24, 32, 40, 48, 64, 96, 128, 256].into_iter().map(|n| {
        let t = if n <= 32 { &small } else { &big };
        let mut p = Pixmap::new(n, n).unwrap();
        resvg::render(t, Transform::from_scale(n as f32 / t.size().width(), n as f32 / t.size().height()), &mut p.as_mut());
        (n, p.encode_png().unwrap())
    }).collect();
    let mut ico = vec![0, 0, 1, 0, images.len() as u8, 0];
    let mut at = 6 + 16 * images.len() as u32;
    for (n, png) in &images {
        ico.extend([*n as u8, *n as u8, 0, 0, 1, 0, 32, 0]); // 256 is written as 0
        ico.extend((png.len() as u32).to_le_bytes());
        ico.extend(at.to_le_bytes());
        at += png.len() as u32;
    }
    for (_, png) in images { ico.extend(png); }
    let out = format!("{}/kustcast.ico", std::env::var("OUT_DIR").unwrap());
    std::fs::write(&out, ico).unwrap();
    winresource::WindowsResource::new().set_icon(&out).set("ProductName", "Kustcast").set("FileDescription", "Kustcast").set("LegalCopyright", "MIT License").compile().unwrap();
}
