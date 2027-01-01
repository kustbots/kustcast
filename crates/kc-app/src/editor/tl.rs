//! Timeline maths, separate from drawing so it can be tested. "out" = output seconds, "src" = source seconds.
use kc_core::Project;

/// Visible window of the timeline.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View { pub start: f64, pub pps: f64 } // output time at the left edge, pixels per second
impl View {
    pub fn x(&self, left: f32, t: f64) -> f32 { left + ((t - self.start) * self.pps) as f32 }
    pub fn t(&self, left: f32, x: f32) -> f64 { self.start + (x - left) as f64 / self.pps }
    pub fn min_pps(width: f32, dur: f64) -> f64 { (width as f64 - 24.0).max(50.0) / dur.max(0.5) }
    pub fn clamp(&mut self, width: f32, dur: f64) {
        let lo = Self::min_pps(width, dur);
        self.pps = self.pps.clamp(lo.min(600.0), 600.0);
        let vis = width as f64 / self.pps;
        self.start = self.start.clamp(0.0, (dur + 24.0 / self.pps - vis).max(0.0));
    }
    /// Zoom by `f` keeping the time under `x` where it is.
    pub fn zoom_at(&mut self, left: f32, x: f32, f: f64, width: f32, dur: f64) {
        let t = self.t(left, x);
        self.pps *= f;
        self.pps = self.pps.clamp(Self::min_pps(width, dur).min(600.0), 600.0);
        self.start = t - (x - left) as f64 / self.pps;
        self.clamp(width, dur);
    }
    /// Scroll so `t` is on screen; true when it moved.
    pub fn follow(&mut self, t: f64, width: f32, dur: f64) -> bool {
        let vis = width as f64 / self.pps;
        let old = self.start;
        if t < self.start || t > self.start + vis * 0.96 { self.start = t - vis * 0.08; }
        self.clamp(width, dur);
        old != self.start
    }
}

/// Seconds between labelled ticks, and how many minor ticks fit between them.
pub fn ruler_step(pps: f64) -> (f64, u32) {
    for (s, m) in [(0.1, 2), (0.2, 2), (0.5, 5), (1.0, 5), (2.0, 4), (5.0, 5), (10.0, 5), (15.0, 3), (30.0, 6), (60.0, 6), (120.0, 4), (300.0, 5), (600.0, 5), (1800.0, 6)] { if s * pps >= 72.0 { return (s, m); } }
    (3600.0, 6)
}

/// (clip index, out start, out end) of every clip.
pub fn clip_spans(p: &Project) -> Vec<(usize, f64, f64)> {
    let mut t = 0.0;
    p.clips.iter().enumerate().map(|(i, c)| { let d = (c.end - c.start).max(0.0) / c.speed.max(0.01); let a = t; t += d; (i, a, t) }).collect()
}
/// Where a source-time range appears on the output timeline; pieces that touch are joined.
pub fn pieces(p: &Project, start: f64, end: f64) -> Vec<(f64, f64)> {
    let mut v: Vec<(f64, f64)> = vec![];
    for (i, a, _) in clip_spans(p) {
        let c = &p.clips[i];
        let (s, e) = (start.max(c.start), end.min(c.end));
        if e <= s { continue; }
        let k = c.speed.max(0.01);
        let (x, y) = (a + (s - c.start) / k, a + (e - c.start) / k);
        match v.last_mut() { Some(l) if (x - l.1).abs() < 1e-6 => l.1 = y, _ => v.push((x, y)) }
    }
    v
}
/// Output -> source, continuing past the clip's ends at its speed while `clip` is being dragged.
pub fn src_in_clip(p: &Project, clip: usize, out: f64) -> f64 {
    let Some(&(_, a, _)) = clip_spans(p).get(clip) else { return 0.0 };
    let c = &p.clips[clip];
    c.start + (out - a) * c.speed.max(0.01)
}
/// Nearest candidate within `tol`, or `t` unchanged.
pub fn snap(t: f64, cands: &[f64], tol: f64) -> (f64, Option<f64>) {
    let best = cands.iter().copied().min_by(|a, b| (a - t).abs().total_cmp(&(b - t).abs()));
    match best { Some(b) if (b - t).abs() <= tol => (b, Some(b)), _ => (t, None) }
}
/// Snap a moved range by whichever end is closer to a candidate. Returns the shift to apply.
pub fn snap_range(a: f64, b: f64, cands: &[f64], tol: f64) -> (f64, Option<f64>) {
    let (sa, ha) = snap(a, cands, tol);
    let (sb, hb) = snap(b, cands, tol);
    match (ha, hb) { (Some(_), Some(_)) if (sb - b).abs() < (sa - a).abs() => (sb - b, hb), (Some(_), _) => (sa - a, ha), (None, Some(_)) => (sb - b, hb), _ => (0.0, None) }
}
/// Keep `[a,b]` inside `[lo,hi]` without changing its length when it fits.
pub fn slide_into(a: f64, b: f64, lo: f64, hi: f64) -> (f64, f64) {
    let len = (b - a).min(hi - lo).max(0.0);
    let a = a.clamp(lo, (hi - len).max(lo));
    (a, a + len)
}
/// Free room around `[a,b]` between its neighbours, for tracks where items cannot overlap.
pub fn room(items: &[(f64, f64)], me: usize, dur: f64) -> (f64, f64) {
    let (a, b) = items[me];
    let mid = (a + b) / 2.0;
    let (mut lo, mut hi) = (0.0f64, dur);
    for (i, &(s, e)) in items.iter().enumerate() {
        if i == me { continue; }
        if (s + e) / 2.0 <= mid { lo = lo.max(e.min(a)); } else { hi = hi.min(s.max(b)); }
    }
    (lo, hi)
}
/// First gap at or after `t` that fits at least `min` seconds; returns up to `want` seconds.
pub fn free_gap(items: &[(f64, f64)], t: f64, want: f64, min: f64, dur: f64) -> Option<(f64, f64)> {
    let mut v = items.to_vec();
    v.sort_by(|a, b| a.0.total_cmp(&b.0));
    if v.iter().any(|&(s, e)| t >= s && t < e) { return None; }
    let end = v.iter().map(|i| i.0).filter(|&s| s >= t).fold(dur, f64::min);
    if end - t >= min { return Some((t, end.min(t + want))); }
    // Not enough room ahead: reach back.
    let start = v.iter().map(|i| i.1).filter(|&e| e <= t).fold(0.0, f64::max);
    (end - start >= min).then(|| ((end - want).max(start), end))
}
/// Lay overlapping items out on rows; returns (row per item, row count).
pub fn rows(items: &[(f64, f64)]) -> (Vec<usize>, usize) {
    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by(|&a, &b| items[a].0.total_cmp(&items[b].0));
    let mut ends: Vec<f64> = vec![];
    let mut out = vec![0; items.len()];
    for i in order {
        let r = ends.iter().position(|&e| e <= items[i].0 + 1e-9).unwrap_or_else(|| { ends.push(0.0); ends.len() - 1 });
        ends[r] = items[i].1;
        out[i] = r;
    }
    (out, ends.len().max(1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use kc_core::{Clip, Recording};
    fn proj() -> Project {
        // 0-4 at 1x, 6-10 at 2x, 10-12 at 1x; 4-6 is cut. Output length 4 + 2 + 2.
        let c = |id, start, end, speed| Clip { id, start, end, speed, muted: false };
        Project { recording: Recording { duration: 12.0, ..Default::default() }, clips: vec![c(1, 0.0, 4.0, 1.0), c(2, 6.0, 10.0, 2.0), c(3, 10.0, 12.0, 1.0)], ..Default::default() }
    }
    #[test]
    fn spans_and_pieces() {
        let p = proj();
        assert_eq!(clip_spans(&p), vec![(0, 0.0, 4.0), (1, 4.0, 6.0), (2, 6.0, 8.0)]);
        // Spans the cut: joins because the pieces touch in output time.
        assert_eq!(pieces(&p, 3.0, 8.0), vec![(3.0, 5.0)]);
        assert_eq!(pieces(&p, 4.5, 5.5), vec![]);
        assert_eq!(pieces(&p, 9.0, 11.0), vec![(5.5, 7.0)]);
    }
    #[test]
    fn source_mapping_matches_core() {
        let p = proj();
        for t in [0.0, 3.9, 4.5, 5.9, 7.0] { let (i, s) = p.to_source(t); assert!((src_in_clip(&p, i, t) - s).abs() < 1e-9); }
        assert!((src_in_clip(&p, 1, 3.5) - 5.0).abs() < 1e-9); // half a second before the clip, at 2x
    }
    #[test]
    fn zoom_keeps_time_under_cursor() {
        let mut v = View { start: 10.0, pps: 50.0 };
        let t = v.t(100.0, 400.0);
        v.zoom_at(100.0, 400.0, 1.7, 800.0, 120.0);
        assert!((v.t(100.0, 400.0) - t).abs() < 1e-9);
        v.zoom_at(100.0, 400.0, 1e-6, 800.0, 120.0);
        assert_eq!(v.start, 0.0);
        assert!((v.pps - View::min_pps(800.0, 120.0)).abs() < 1e-9);
    }
    #[test]
    fn follow_scrolls_only_when_needed() {
        let mut v = View { start: 0.0, pps: 100.0 };
        assert!(!v.follow(3.0, 800.0, 60.0));
        assert!(v.follow(7.9, 800.0, 60.0));
        assert!(v.t(0.0, 0.0) < 7.9 && v.t(0.0, 800.0) > 7.9);
    }
    #[test]
    fn snapping() {
        assert_eq!(snap(1.04, &[1.0, 2.0], 0.1), (1.0, Some(1.0)));
        assert_eq!(snap(1.5, &[1.0, 2.0], 0.1), (1.5, None));
        let (d, hit) = snap_range(3.0, 4.95, &[5.0, 2.9], 0.11);
        assert!((d - 0.05).abs() < 1e-9 && hit == Some(5.0));
    }
    #[test]
    fn neighbours_bound_moves() {
        let it = [(1.0, 2.0), (3.0, 4.0), (6.0, 7.0)];
        assert_eq!(room(&it, 1, 10.0), (2.0, 6.0));
        assert_eq!(room(&it, 0, 10.0), (0.0, 3.0));
        assert_eq!(slide_into(5.5, 6.5, 2.0, 6.0), (5.0, 6.0));
        assert_eq!(free_gap(&it, 2.0, 2.0, 0.3, 10.0), Some((2.0, 3.0)));
        assert_eq!(free_gap(&it, 3.5, 2.0, 0.3, 10.0), None);
        assert_eq!(free_gap(&it, 9.9, 2.0, 0.3, 10.0), Some((8.0, 10.0)));
    }
    #[test]
    fn row_packing() {
        let (r, n) = rows(&[(0.0, 3.0), (1.0, 2.0), (3.0, 5.0)]);
        assert_eq!((r, n), (vec![0, 1, 0], 2));
    }
    #[test]
    fn ruler_is_readable() { for pps in [0.05, 1.0, 20.0, 90.0, 600.0] { let (s, _) = ruler_step(pps); assert!(s * pps >= 72.0); } }
}
