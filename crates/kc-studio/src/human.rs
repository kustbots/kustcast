//! Human-looking motion and typing rhythm. Pure maths, so it can be tested without a window.

/// Small deterministic generator: the same script always produces the same motion.
#[derive(Clone, Debug)]
pub struct Rng(u64);
impl Rng {
    pub fn new(seed: u64) -> Self { Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1) }
    /// 0..1
    pub fn unit(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }
    pub fn range(&mut self, a: f32, b: f32) -> f32 { a + (b - a) * self.unit() }
}

/// Seconds to travel `dist` px to a target about `size` px wide (Fitts' law).
pub fn travel_time(dist: f32, size: f32) -> f64 {
    if dist < 1.0 { return 0.0; }
    let index = (dist / size.max(8.0) + 1.0).log2();
    (0.24 + 0.15 * index).clamp(0.22, 1.25) as f64
}

/// Points from `from` (excluded) to exactly `to`, with the time in seconds at which each is reached.
/// Accelerates quickly, settles slowly, and bows gently to one side like a wrist does.
pub fn path(from: (f32, f32), to: (f32, f32), size: f32, hz: f64, rng: &mut Rng) -> Vec<(f64, f32, f32)> {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let dist = dx.hypot(dy);
    if dist < 0.5 { return vec![(0.0, to.0, to.1)]; }
    let total = travel_time(dist, size) * rng.range(0.92, 1.08) as f64;
    let steps = ((total * hz).round() as usize).max(3);
    let side = if rng.unit() < 0.5 { -1.0 } else { 1.0 };
    let bow = side * rng.range(0.03, 0.085) * dist.min(900.0);
    let (nx, ny) = (-dy / dist, dx / dist);
    let peak = rng.range(0.38, 0.55); // where along the way the bow is widest
    let ctrl = (from.0 + dx * peak + nx * bow * 2.0, from.1 + dy * peak + ny * bow * 2.0);
    (1..=steps).map(|i| {
        let u = i as f32 / steps as f32;
        if i == steps { return (total, to.0, to.1); }
        let w = u.powf(0.82); // skew so the slow-down is longer than the launch
        let s = w * w * w * (w * (w * 6.0 - 15.0) + 10.0);
        let q = 1.0 - s;
        (total * u as f64, q * q * from.0 + 2.0 * q * s * ctrl.0 + s * s * to.0, q * q * from.1 + 2.0 * q * s * ctrl.1 + s * s * to.1)
    }).collect()
}

/// Seconds to wait before each character of `text`, averaging about 1/cps.
pub fn cadence(text: &str, cps: f32, rng: &mut Rng) -> Vec<f64> {
    let base = 1.0 / cps.clamp(1.0, 200.0);
    let mut prev = ' ';
    let raw: Vec<f32> = text.chars().enumerate().map(|(i, c)| {
        let mut k = rng.range(0.62, 1.38);
        if i > 0 && prev == ' ' { k *= 1.25; }
        if matches!(prev, '.' | ',' | '!' | '?' | ':' | '\n') { k *= 1.9; }
        if c == prev { k *= 0.75; }
        if c.is_uppercase() { k *= 1.2; }
        prev = c;
        k
    }).collect();
    let mean = raw.iter().sum::<f32>() / raw.len().max(1) as f32;
    raw.iter().map(|k| (k / mean.max(0.01) * base) as f64).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn path_ends_exactly_and_is_monotonic_in_time() {
        for seed in 0..50 {
            let p = path((10.0, 20.0), (900.0, 510.0), 80.0, 100.0, &mut Rng::new(seed));
            let last = p.last().unwrap();
            assert_eq!((last.1, last.2), (900.0, 510.0));
            assert!(p.windows(2).all(|w| w[1].0 > w[0].0));
            assert!(last.0 > 0.3 && last.0 < 1.4, "{}", last.0);
        }
    }
    #[test]
    fn path_has_eased_ends_and_a_small_bow() {
        let p = path((0.0, 0.0), (800.0, 0.0), 60.0, 100.0, &mut Rng::new(3));
        let speed = |i: usize| (p[i + 1].1 - p[i].1).abs();
        let mid = speed(p.len() * 2 / 5);
        assert!(speed(0) < mid * 0.35, "starts gently");
        assert!(speed(p.len() - 2) < mid * 0.35, "settles gently");
        let bow = p.iter().map(|q| q.2.abs()).fold(0.0, f32::max);
        assert!(bow > 5.0 && bow < 90.0, "{bow}");
    }
    #[test]
    fn far_and_small_targets_take_longer() {
        assert!(travel_time(900.0, 20.0) > travel_time(200.0, 20.0));
        assert!(travel_time(500.0, 12.0) > travel_time(500.0, 300.0));
        assert_eq!(path((5.0, 5.0), (5.0, 5.0), 10.0, 100.0, &mut Rng::new(1)).len(), 1);
    }
    #[test]
    fn cadence_averages_to_the_asked_speed_but_varies() {
        let text = "Book the venue, then tell everyone.";
        let d = cadence(text, 14.0, &mut Rng::new(9));
        assert_eq!(d.len(), text.chars().count());
        assert!((d.iter().sum::<f64>() / d.len() as f64 - 1.0 / 14.0).abs() < 1e-3);
        let (lo, hi) = d.iter().fold((9.0f64, 0.0f64), |(a, b), v| (a.min(*v), b.max(*v)));
        assert!(hi > lo * 1.5);
    }
    #[test]
    fn same_seed_same_motion() {
        let go = || path((0.0, 0.0), (300.0, 300.0), 40.0, 90.0, &mut Rng::new(42));
        assert_eq!(go(), go());
    }
}
