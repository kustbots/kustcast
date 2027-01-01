#![allow(dead_code)]
use kc_core::*;

/// Small deterministic generator, so failures reproduce.
pub struct Rng(pub u64);
impl Rng {
    pub fn f(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
    }
    pub fn range(&mut self, a: f64, b: f64) -> f64 { a + (b - a) * self.f() }
}

pub fn click(t: f64, x: f32, y: f32) -> Click { Click { t, up_t: t + 0.09, x, y, button: MouseButton::Left, double: false } }
pub fn mv(t: f64, x: f32, y: f32) -> CursorSample { CursorSample { t, x, y, shape: CursorShape::Arrow } }
pub fn typed(t: f64) -> KeyPress { KeyPress { t, keys: vec![], text_entry: true } }
pub fn combo(t: f64, keys: &[&str]) -> KeyPress { KeyPress { t, keys: keys.iter().map(|s| s.to_string()).collect(), text_entry: false } }
pub fn rec(duration: f64) -> Recording { Recording { width: 1920, height: 1080, fps: 60.0, duration, dpi_scale: 1.0, ..Default::default() } }

/// Someone working: eased moves to random places with hand jitter, clicks on arrival, pauses and typing.
pub fn session(seed: u64, duration: f64) -> InputEvents {
    let mut r = Rng(seed);
    let mut ev = InputEvents::default();
    let (mut t, mut x, mut y) = (0.0, 0.5f64, 0.5f64);
    while t < duration - 3.0 {
        let (nx, ny) = (r.range(0.01, 0.99), r.range(0.01, 0.99));
        let len = r.range(0.2, 0.7);
        let n = (len * 125.0) as usize;
        for i in 1..=n {
            let u = i as f64 / n as f64;
            let e = u * u * (3.0 - 2.0 * u);
            let j = if i == n { 0.0 } else { 0.001 };
            ev.moves.push(mv(t + len * u, (x + (nx - x) * e + r.range(-j, j)) as f32, (y + (ny - y) * e + r.range(-j, j)) as f32));
        }
        t += len;
        (x, y) = (nx, ny);
        if r.f() < 0.8 { t += r.range(0.02, 0.3); ev.clicks.push(click(t, x as f32, y as f32)); }
        if r.f() < 0.2 { for _ in 0..12 { t += 0.15; ev.keys.push(typed(t)); } }
        if r.f() < 0.2 { ev.keys.push(combo(t + 0.1, &["Ctrl", "S"])); }
        t += if r.f() < 0.15 { r.range(3.0, 7.0) } else { r.range(0.2, 2.0) };
    }
    ev
}
