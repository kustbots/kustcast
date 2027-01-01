//! Cursor and camera tracks. Both are computed once, from the whole recording, then sampled at any time.
use crate::{autozoom::{self, Activity, Kind}, events::*, project::*, scene::Camera};

pub(crate) fn smoothstep(u: f64) -> f64 { let u = u.clamp(0.0, 1.0); u * u * (3.0 - 2.0 * u) }
fn smootherstep(u: f64) -> f64 { let u = u.clamp(0.0, 1.0); u * u * u * (u * (u * 6.0 - 15.0) + 10.0) }

// ---------------------------------------------------------------- timeline

/// A clip placed on the output timeline.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Seg {
    pub clip: usize, pub t0: f64, pub t1: f64, pub src: f64, pub src_end: f64, pub speed: f64,
    /// Output range of the surrounding stretch of unbroken footage.
    pub run0: f64, pub run1: f64,
}
#[derive(Clone, Debug, Default)]
pub(crate) struct Timeline { pub segs: Vec<Seg>, pub end: f64, fallback: (usize, f64) }
impl Timeline {
    pub fn new(clips: &[Clip]) -> Self {
        let mut segs: Vec<Seg> = Vec::with_capacity(clips.len());
        let mut t = 0.0;
        for (clip, c) in clips.iter().enumerate() {
            let speed = c.speed.max(0.01);
            let d = (c.end - c.start) / speed;
            if !d.is_finite() || d <= 0.0 { continue; }
            let run0 = match segs.last() { Some(p) if (p.src_end - c.start).abs() < 1e-6 => p.run0, _ => t };
            segs.push(Seg { clip, t0: t, t1: t + d, src: c.start, src_end: c.end, speed, run0, run1: t + d });
            t += d;
        }
        for i in (1..segs.len()).rev() { if segs[i].run0 == segs[i - 1].run0 { segs[i - 1].run1 = segs[i].run1; } }
        let fallback = clips.last().map_or((0, 0.0), |c| (clips.len() - 1, c.end));
        Timeline { segs, end: t, fallback }
    }
    pub fn seg(&self, t: f64) -> Option<&Seg> { self.segs.get(self.segs.partition_point(|s| s.t1 <= t).min(self.segs.len().saturating_sub(1))) }
    /// Same answer as `Project::to_source`, in O(log n).
    pub fn source(&self, t: f64) -> (usize, f64) {
        if t >= self.end { return self.fallback; }
        self.seg(t).map_or(self.fallback, |s| (s.clip, (s.src + (t.max(s.t0) - s.t0) * s.speed).min(s.src_end)))
    }
}

impl Timeline {
    /// First output time showing `src`, if it was not cut.
    fn output(&self, src: f64) -> Option<f64> { self.segs.iter().find(|s| src >= s.src && src <= s.src_end).map(|s| s.t0 + (src - s.src) / s.speed) }
}

/// Time ranges that may overlap, searchable by time.
#[derive(Clone, Debug, Default)]
pub(crate) struct Ranges { items: Vec<(f64, f64, usize)>, max_end: Vec<f64> }
impl Ranges {
    pub fn new(it: impl Iterator<Item = (f64, f64, usize)>) -> Self {
        let mut items: Vec<_> = it.filter(|r| r.1 > r.0).collect();
        items.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.2.cmp(&b.2)));
        let mut m = f64::NEG_INFINITY;
        let max_end = items.iter().map(|r| { m = m.max(r.1); m }).collect();
        Ranges { items, max_end }
    }
    /// Ranges containing `t`, latest start first.
    pub fn at(&self, t: f64) -> impl Iterator<Item = (f64, f64, usize)> + '_ {
        let n = self.items.partition_point(|r| r.0 <= t);
        (0..n).rev().take_while(move |&i| self.max_end[i] > t).map(|i| self.items[i]).filter(move |r| r.1 > t)
    }
}

// ---------------------------------------------------------------- cursor

const GRID: f64 = 1.0 / 120.0;
/// Hand tremor below this (about 1.5 px at 1080p) is treated as standing still.
const STILL: f32 = 0.0008;

#[derive(Clone, Copy, Debug)]
struct Anchor { t: f64, ex: f64, ey: f64 }

/// Smoothed pointer path in source time. The filter looks both ways, so it adds no lag.
#[derive(Clone, Debug, Default)]
pub(crate) struct CursorTrack {
    x: Vec<f32>, y: Vec<f32>,
    /// -1..1 lean from sideways speed.
    lean: Vec<f32>,
    /// Corrections that put the path exactly on each click.
    anchors: Vec<Anchor>,
    reach: f64,
    shapes: Vec<(f64, CursorShape)>,
    hidden: Vec<(f64, f64)>,
    active: Vec<(f64, f64)>,
    presses: Vec<(f64, f64)>,
}

fn box_blur(v: &mut Vec<f32>, r: usize) {
    let n = v.len();
    if r == 0 || n < 2 { return; }
    let at = |i: isize| v[i.clamp(0, n as isize - 1) as usize] as f64;
    let r = r as isize;
    let mut sum: f64 = (-r..=r).map(at).sum();
    let k = 1.0 / (2 * r + 1) as f64;
    let mut out = Vec::with_capacity(n);
    for i in 0..n as isize { out.push((sum * k) as f32); sum += at(i + r + 1) - at(i - r); }
    *v = out;
}

fn grid_at(v: &[f32], t: f64) -> f64 {
    let n = v.len();
    if n == 0 { return 0.0; }
    let g = (t / GRID).clamp(0.0, (n - 1) as f64);
    let i = (g as usize).min(n.saturating_sub(2));
    let u = g - i as f64;
    let p = |k: isize| v[(i as isize + k).clamp(0, n as isize - 1) as usize] as f64;
    let (a, b, c, d) = (p(-1), p(0), p(1), p(2));
    b + 0.5 * u * (c - a + u * (2.0 * a - 5.0 * b + 4.0 * c - d + u * (3.0 * (b - c) + d - a)))
}

fn merge_spans(mut v: Vec<(f64, f64)>, gap: f64) -> Vec<(f64, f64)> {
    v.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out: Vec<(f64, f64)> = Vec::with_capacity(v.len());
    for s in v { match out.last_mut() { Some(l) if s.0 <= l.1 + gap => l.1 = l.1.max(s.1), _ => out.push(s) } }
    out
}

impl CursorTrack {
    pub fn new(ev: &InputEvents, smoothing: f32, duration: f64) -> Self {
        let ok = |t: f64, x: f32, y: f32| t.is_finite() && t >= 0.0 && x.is_finite() && y.is_finite() && (duration <= 0.0 || t <= duration + 1.0);
        let mut clicks: Vec<(f64, f64, f32, f32)> = ev.clicks.iter().filter(|c| ok(c.t, c.x, c.y)).map(|c| (c.t, if c.up_t.is_finite() { c.up_t.max(c.t) } else { c.t }, c.x, c.y)).collect();
        clicks.sort_by(|a, b| a.0.total_cmp(&b.0));
        clicks.dedup_by(|b, a| b.0 - a.0 < 1e-3);

        // (time, x, y); clicks are samples too, and win over a move at the same instant.
        let mut raw: Vec<(f64, f32, f32, bool)> = ev.moves.iter().filter(|m| ok(m.t, m.x, m.y)).map(|m| (m.t, m.x, m.y, false)).chain(clicks.iter().map(|c| (c.0, c.2, c.3, true))).collect();
        raw.sort_by(|a, b| a.0.total_cmp(&b.0).then(b.3.cmp(&a.3)));
        raw.dedup_by(|b, a| b.0 - a.0 < 1e-6);
        if raw.is_empty() { return Self::default(); }

        let end = duration.max(raw[raw.len() - 1].0);
        let n = (end / GRID).ceil() as usize + 2;
        let (mut x, mut y) = resample(&raw, n);
        hold_still(&mut x, &mut y, &clicks);
        let drops: Vec<(f64, f64, f64)> = clicks.iter().filter(|c| c.1 - c.0 > 0.05 && c.1 <= end).map(|c| (c.1, grid_at(&x, c.1), grid_at(&y, c.1))).collect();

        let sigma = 0.12 * smoothing.clamp(0.0, 1.0) as f64;
        let r = (((4.0 * (sigma / GRID).powi(2) + 1.0).sqrt() - 1.0) / 2.0).round() as usize;
        for _ in 0..3 { box_blur(&mut x, r); box_blur(&mut y, r); }

        let mut lean: Vec<f32> = (0..n).map(|i| { let v = (x[(i + 1).min(n - 1)] - x[i.saturating_sub(1)]) as f64 / (2.0 * GRID); (v / 1.2).tanh() as f32 }).collect();
        for _ in 0..2 { box_blur(&mut lean, 7); }

        // Where a drag ends matters as much as where it starts.
        let mut pins: Vec<(f64, f64, f64, bool)> = clicks.iter().map(|c| (c.0, c.2 as f64, c.3 as f64, true)).chain(drops.iter().map(|d| (d.0, d.1, d.2, false))).collect();
        pins.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut anchors: Vec<Anchor> = Vec::with_capacity(pins.len());
        let mut last_click = false;
        for p in pins {
            let a = Anchor { t: p.0, ex: p.1 - grid_at(&x, p.0), ey: p.2 - grid_at(&y, p.0) };
            if anchors.last().is_some_and(|l| a.t - l.t < 0.01) {
                if last_click && !p.3 { continue; }
                if !last_click { anchors.pop(); }
            }
            anchors.push(a);
            last_click = p.3;
        }

        let mut spans = vec![(0.0, 0.0)];
        for i in 1..n {
            if (x[i] - x[i - 1]).abs() + (y[i] - y[i - 1]).abs() > 2e-5 {
                let t = i as f64 * GRID;
                match spans.last_mut() { Some(s) if t - s.1 < 0.1 => s.1 = t, _ => spans.push((t, t)) }
            }
        }
        spans.extend(clicks.iter().map(|c| (c.0, c.1)));
        spans.extend(ev.scrolls.iter().filter(|s| s.t.is_finite()).map(|s| (s.t, s.t)));

        let (shapes, hidden) = shape_track(ev, end);
        CursorTrack { x, y, lean, anchors, reach: (3.0 * sigma).clamp(0.08, 0.36), shapes, hidden, active: merge_spans(spans, 0.1), presses: merge_spans(clicks.iter().map(|c| (c.0, c.1)).collect(), 0.0) }
    }
    pub fn is_empty(&self) -> bool { self.x.is_empty() }
    pub fn pos(&self, t: f64) -> (f64, f64) {
        if self.is_empty() { return (0.5, 0.5); }
        let (mut x, mut y) = (grid_at(&self.x, t), grid_at(&self.y, t));
        let k = self.anchors.partition_point(|a| a.t <= t);
        let prev = k.checked_sub(1).map(|i| self.anchors[i]);
        let next = self.anchors.get(k).copied();
        let reach = match (prev, next) { (Some(p), Some(n)) => self.reach.min(n.t - p.t), _ => self.reach };
        for a in [prev, next].into_iter().flatten() {
            let w = 1.0 - smootherstep((t - a.t).abs() / reach);
            x += a.ex * w; y += a.ey * w;
        }
        (x, y)
    }
    pub fn lean(&self, t: f64) -> f64 { grid_at(&self.lean, t) }
    pub fn shape(&self, t: f64) -> CursorShape {
        self.shapes.get(self.shapes.partition_point(|s| s.0 <= t).saturating_sub(1)).map_or(CursorShape::Arrow, |s| s.1)
    }
    pub fn opacity(&self, t: f64, idle_after: Option<f64>) -> f64 {
        if self.is_empty() { return 0.0; }
        // Distance in time to the spans either side of `t`; 0 when inside one.
        let around = |v: &[(f64, f64)]| {
            let k = v.partition_point(|s| s.0 <= t);
            (k.checked_sub(1).map_or(f64::INFINITY, |i| (t - v[i].1).max(0.0)), v.get(k).map_or(f64::INFINITY, |s| s.0 - t))
        };
        let mut o: f64 = 1.0;
        if let Some(after) = idle_after {
            let (since, until) = around(&self.active);
            o = (1.0 - smoothstep((since - after.max(0.0)) / 0.4)).max(1.0 - smoothstep(until / 0.2));
        }
        let k = self.hidden.partition_point(|s| s.0 <= t);
        if let Some(h) = k.checked_sub(1).map(|i| self.hidden[i]).filter(|h| t < h.1) {
            o *= 1.0 - smoothstep((t - h.0).min(h.1 - t) / 0.1);
        }
        let (since, until) = around(&self.presses);
        o.max(1.0 - smoothstep((since - 0.5) / 0.2)).max(1.0 - smoothstep((until - 0.3) / 0.2))
    }
}

fn resample(raw: &[(f64, f32, f32, bool)], n: usize) -> (Vec<f32>, Vec<f32>) {
    let (mut x, mut y) = (Vec::with_capacity(n), Vec::with_capacity(n));
    let mut k = 0;
    for i in 0..n {
        let t = i as f64 * GRID;
        while k + 1 < raw.len() && raw[k + 1].0 <= t { k += 1; }
        let a = raw[k];
        let u = match raw.get(k + 1) {
            Some(b) if t > a.0 => {
                let gap = b.0 - a.0;
                if gap <= 0.12 { (t - a.0) / gap } else {
                    // The recorder is silent while the mouse rests: wait, then move. Do not drift across the gap.
                    let dist = ((b.1 - a.1) as f64).hypot((b.2 - a.2) as f64);
                    let glide = (0.04 + 0.5 * dist).min(0.25).min(gap);
                    smoothstep((t - (b.0 - glide)) / glide)
                }
            }
            _ => 0.0,
        } as f32;
        let b = raw.get(k + 1).copied().unwrap_or(a);
        x.push(a.1 + (b.1 - a.1) * u); y.push(a.2 + (b.2 - a.2) * u);
    }
    (x, y)
}

/// Freezes stretches where the pointer only trembles.
fn hold_still(x: &mut [f32], y: &mut [f32], clicks: &[(f64, f64, f32, f32)]) {
    let n = x.len();
    let min_len = (0.25 / GRID) as usize;
    let mut i = 0;
    while i + min_len < n {
        let (x0, y0) = (x[i], y[i]);
        let mut j = i + 1;
        while j < n && (x[j] - x0).abs() <= STILL && (y[j] - y0).abs() <= STILL { j += 1; }
        if j - i < min_len { i += 1; continue; }
        let k = clicks.partition_point(|c| c.0 < i as f64 * GRID);
        let (hx, hy) = clicks.get(k).filter(|c| c.0 <= (j - 1) as f64 * GRID && (c.2 - x0).abs() <= 2.0 * STILL && (c.3 - y0).abs() <= 2.0 * STILL).map_or((x0, y0), |c| (c.2, c.3));
        x[i..j].fill(hx); y[i..j].fill(hy);
        i = j;
    }
}

#[allow(clippy::type_complexity)]
fn shape_track(ev: &InputEvents, end: f64) -> (Vec<(f64, CursorShape)>, Vec<(f64, f64)>) {
    let mut m: Vec<(f64, CursorShape)> = ev.moves.iter().filter(|m| m.t.is_finite()).map(|m| (m.t, m.shape)).collect();
    m.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (mut shapes, mut hidden): (Vec<(f64, CursorShape)>, Vec<(f64, f64)>) = (vec![], vec![]);
    let mut since = None;
    for (t, s) in m {
        if s == CursorShape::Hidden { since.get_or_insert(t); continue; }
        if let Some(h) = since.take() { hidden.push((h, t)); }
        if shapes.last().is_none_or(|l| l.1 != s) { shapes.push((t, s)); }
    }
    // Long enough past the end that it does not fade back in.
    if let Some(h) = since { hidden.push((h, end + 10.0)); }
    (shapes, hidden)
}

// ---------------------------------------------------------------- camera

const TICK: f64 = 1.0 / 60.0;

/// Critically damped spring: fastest approach with no overshoot. Solved exactly for a fixed target.
#[derive(Clone, Copy, Debug, Default)]
struct Spring { p: f64, v: f64 }
impl Spring {
    fn at(p: f64) -> Self { Spring { p, v: 0.0 } }
    fn step(&mut self, target: f64, w: f64, dt: f64) {
        let x = self.p - target;
        let b = self.v + w * x;
        let e = (-w * dt).exp();
        self.p = target + (x + b * dt) * e;
        self.v = (self.v - w * b * dt) * e;
    }
}

/// Camera state. The view is `1/exp(zoom)` of the frame, and `u,v` (0..1) say where that view sits
/// between its leftmost and rightmost (topmost and bottommost) allowed places. Springs never leave the
/// range of their targets, so the view cannot leave the video, and a zoom grows straight out of its focus.
#[derive(Clone, Copy, Debug, Default)]
struct Rig { zoom: Spring, u: Spring, v: Spring }

#[derive(Clone, Copy, Debug)]
struct Shot { t0: f64, t1: f64, first: usize, n: usize }

#[derive(Clone, Debug, Default)]
pub(crate) struct CameraTrack { shots: Vec<Shot>, ticks: Vec<Rig>, crop: Rect }

/// Slides `c` the least distance that puts `p` within `r` of it.
fn roam(c: f64, p: f64, r: f64) -> f64 { c.clamp(p - r, p + r) }

/// A framing that suits one or more successive targets, so the camera can rest between them.
#[derive(Clone, Debug)]
struct Framing {
    /// Source time of the first target; the camera should be there by then.
    due: f64,
    /// Source time before which the previous target still deserves the picture.
    free: f64,
    center: (f64, f64),
    targets: Vec<Area>,
    /// When the keyboard is in charge and the pointer does not count.
    typing: Vec<(f64, f64)>,
}
/// x0, y0, x1, y1 as fractions of the crop.
type Area = [f64; 4];

/// True when `r` sits well inside a view at `c` with scale `s`: centred in its middle half, with margin all
/// round. At the edge of the video the view cannot go further, which is as good as it gets.
fn comfortable(c: (f64, f64), s: f64, r: &Area) -> bool {
    let h = 0.5 / s;
    [(c.0, r[0], r[2]), (c.1, r[1], r[3])].into_iter().all(|(c, lo, hi)| {
        let (at_start, at_end, off) = (c <= h + 1e-6, c >= 1.0 - h - 1e-6, (lo + hi) / 2.0 - c);
        (off >= -0.5 * h - 1e-9 || at_start) && (off <= 0.5 * h + 1e-9 || at_end) && (lo >= c - 0.85 * h - 1e-9 || at_start) && (hi <= c + 0.85 * h + 1e-9 || at_end)
    })
}
fn inside(c: (f64, f64), s: f64) -> (f64, f64) { let h = 0.5 / s.max(1.0); (c.0.clamp(h, 1.0 - h), c.1.clamp(h, 1.0 - h)) }

/// The part of a target worth framing. Something too wide for the view is cut down to where the action is.
fn area(a: &Activity, s: f64, crop: Rect) -> Area {
    let axis = |p: f32, lo: f32, len: f32, c0: f32, c: f32| {
        let n = |v: f32| (((v - c0) / c) as f64).clamp(0.0, 1.0);
        let (p, lo, hi, max) = (n(p), n(lo), n(lo + len), 0.7 / s);
        if hi - lo <= max { return (lo, hi); }
        // Text starts at the left (or top); a click says for itself where to look.
        let from = if a.kind == Kind::Click { (p - max / 2.0).clamp(lo, hi - max) } else { lo };
        (from, from + max)
    };
    let r = a.rect.unwrap_or(Rect { x: a.x, y: a.y, w: 0.0, h: 0.0 });
    let (x, y) = (axis(a.x, r.x, r.w, crop.x, crop.w), axis(a.y, r.y, r.h, crop.y, crop.h));
    [x.0, y.0, x.1, y.1]
}

/// Groups what happens from `start` to `end` into as few framings as show everything comfortably.
fn framings(targets: &[Activity], start: f64, end: f64, s: f64, crop: Rect) -> Vec<Framing> {
    let mut out: Vec<Framing> = Vec::new();
    let mut done = f64::NEG_INFINITY;
    for a in targets.iter().filter(|a| a.start < end && (a.start >= start || a.end > start)) {
        let r = area(a, s, crop);
        if let Some(f) = out.last_mut() {
            let all = f.targets.iter().fold(r, |u, t| [u[0].min(t[0]), u[1].min(t[1]), u[2].max(t[2]), u[3].max(t[3])]);
            let c = inside(((all[0] + all[2]) / 2.0, (all[1] + all[3]) / 2.0), s);
            if comfortable(c, s, &r) && f.targets.iter().all(|t| comfortable(c, s, t)) {
                f.center = c;
                f.targets.push(r);
                if a.kind == Kind::Typing { f.typing.push((a.start, a.end)); }
                done = done.max(a.end);
                continue;
            }
        }
        let due = a.start.max(start);
        let free = if due > done { done + (0.5 * (due - done)).min(0.35) } else { due - 0.25 };
        out.push(Framing { due, free, center: inside(((r[0] + r[2]) / 2.0, (r[1] + r[3]) / 2.0), s), targets: vec![r], typing: if a.kind == Kind::Typing { vec![(a.start, a.end)] } else { vec![] } });
        done = done.max(a.end);
    }
    out
}

struct Director<'a> {
    tl: &'a Timeline, cur: &'a CursorTrack, set: &'a ZoomSettings, zooms: &'a [Zoom], ranges: Ranges, crop: Rect,
    /// Framings of each zoom that follows the action.
    plan: &'a [Vec<Framing>],
    /// Index into the current zoom's plan; None while nothing planned is near and the camera follows the pointer.
    framing: Option<usize>,
    /// Where the plan wants the view.
    base: (f64, f64),
    /// Where the pointer was when the framing came due. Until it leaves there it has no say.
    parked: (f64, f64),
    w: f64, lag: f64, tau: f64,
    /// Output seconds a move needs to arrive.
    travel: f64,
    rig: Rig,
    zoom: Option<usize>,
    want: (f64, f64),
    soft: (f64, f64),
    /// Where `u,v` are heading.
    goal: (f64, f64),
    /// Source time until which `want` stays put, because it already anticipates what is coming.
    hold: f64,
}
impl Director<'_> {
    fn norm(&self, x: f64, y: f64) -> (f64, f64) { ((x - self.crop.x as f64) / self.crop.w as f64, (y - self.crop.y as f64) / self.crop.h as f64) }
    fn cursor(&self, src: f64) -> (f64, f64) { let p = self.cur.pos(src); let p = self.norm(p.0, p.1); (p.0.clamp(0.0, 1.0), p.1.clamp(0.0, 1.0)) }
    fn active(&self, src: f64) -> Option<usize> { self.ranges.at(src + 1e-7).next().map(|r| r.2) }
    fn scale(&self, z: usize) -> f64 { (self.zooms[z].scale as f64).clamp(1.0, 20.0) }
    fn place(&self, c: f64, s: f64) -> f64 { let h = 0.5 / s; if s < 1.0 + 1e-6 { 0.5 } else { ((c - h) / (1.0 - 2.0 * h)).clamp(0.0, 1.0) } }
    fn dead(&self, s: f64) -> f64 { self.set.dead_zone.clamp(0.0, 0.95) as f64 * 0.5 / s }

    /// Chooses what a zoom looks at when it begins. `t` is output time, `src` the same in source time.
    fn aim(&mut self, z: usize, t: f64, src: f64, chained: bool) {
        self.framing = None;
        let Some(seg) = self.tl.seg(t).copied() else { return };
        if let ZoomFocus::Fixed { x, y } = self.zooms[z].focus { self.want = self.norm(x as f64, y as f64); self.soft = self.want; return; }
        if self.plan[z].first().is_some_and(|f| f.due <= src + 1.2) { self.frame(z, 0, !chained); } else {
            let at = (src + 0.75 * self.set.transition.clamp(0.0, 3.0) * seg.speed).min(self.zooms[z].end.max(src));
            let (p, d) = (self.cursor(at), self.dead(self.scale(z)));
            self.hold = at;
            if !(chained && (p.0 - self.want.0).abs() <= d && (p.1 - self.want.1).abs() <= d) { self.want = p; self.soft = p; }
        }
        self.advance(z, t, src);
    }
    /// Moves on to framing `k`, unless the picture already suits it.
    fn frame(&mut self, z: usize, k: usize, fresh: bool) {
        let (s, f) = (self.scale(z), &self.plan[z][k]);
        let now = inside(self.want, s);
        self.base = if !fresh && f.targets.iter().all(|r| comfortable(now, s, r)) { now } else { f.center };
        self.want = self.base;
        self.soft = self.base;
        self.hold = f.due;
        self.parked = self.cursor(f.due);
        self.framing = Some(k);
    }
    fn advance(&mut self, z: usize, t: f64, src: f64) {
        let Some(seg) = self.tl.seg(t) else { return };
        let soon = self.tl.source((t + self.travel).min(seg.run1 - 1e-9)).1;
        loop {
            let k = self.framing.map_or(0, |k| k + 1);
            match self.plan[z].get(k) { Some(f) if soon >= f.due && src >= f.free => self.frame(z, k, false), _ => return }
        }
    }
    /// Starts a shot at output time `t`.
    fn cut(&mut self, t: f64, prev: Option<f64>, source_jump: bool) {
        if self.tl.segs.is_empty() { return; }
        let src = self.tl.source(t).1;
        let now = self.active(src);
        for s in [&mut self.rig.zoom, &mut self.rig.u, &mut self.rig.v] { s.v = 0.0; }
        // Trimming a pause should not make the framing pop.
        let small = source_jump && prev.is_some_and(|p| (0.0..=5.0).contains(&(src - p)));
        let instant = now.is_some_and(|z| self.zooms[z].instant);
        if prev.is_some() && source_jump && !instant && (small || (now.is_some() && now == self.zoom)) { return; }
        self.zoom = now;
        let Some(z) = now else { self.rig.zoom = Spring::at(0.0); return };
        let s = self.scale(z);
        self.hold = src;
        self.aim(z, t, src, false);
        let settled = instant || src - self.zooms[z].start >= 0.5 * self.set.transition;
        if settled && self.framing.is_none() && self.zooms[z].focus == ZoomFocus::FollowCursor { self.want = self.cursor(src); self.soft = self.want; self.hold = src; }
        self.goal = (self.place(self.want.0, s), self.place(self.want.1, s));
        self.rig = Rig { zoom: Spring::at(if settled { s.ln() } else { 0.0 }), u: Spring::at(self.goal.0), v: Spring::at(self.goal.1) };
    }
    /// Advances from output time `t` by one tick.
    fn step(&mut self, t: f64, shot_end: f64) {
        let t = t.min(shot_end - 1e-9);
        let Some(seg) = self.tl.seg(t).copied() else { return };
        let src = self.tl.source(t).1;
        let now = self.active(src);
        if now != self.zoom {
            if let Some(z) = now {
                let chained = self.zoom.is_some();
                self.aim(z, t, src, chained);
                if self.rig.zoom.p < 1e-4 {
                    let s = self.scale(z);
                    self.rig.u = Spring::at(self.place(self.want.0, s));
                    self.rig.v = Spring::at(self.place(self.want.1, s));
                }
            }
            self.zoom = now;
        }
        let mut target = 0.0;
        if let Some(z) = now {
            let s = self.scale(z);
            target = s.ln();
            if self.zooms[z].focus == ZoomFocus::FollowCursor {
                self.advance(z, t, src);
                // The path is known in advance, so look ahead by as much as the spring lags behind.
                let ahead = self.tl.source((t + self.lag).min(seg.run1 - 1e-9)).1;
                if ahead >= self.hold && !self.cur.is_empty() {
                    let p = self.cursor(ahead);
                    self.want = if let Some(k) = self.framing {
                        // The framing stands. Only a pointer about to leave the picture pulls it along.
                        let d = (self.set.dead_zone as f64 + 0.5).clamp(0.5, 0.9) * 0.5 / s;
                        let typing = self.plan[z][k].typing.iter().any(|b| ahead >= b.0 && src <= b.1);
                        let say = if typing { 0.0 } else { smoothstep(((p.0 - self.parked.0).hypot(p.1 - self.parked.1) - 0.02) / 0.1) };
                        (self.base.0 + (roam(self.base.0, p.0, d) - self.base.0) * say, self.base.1 + (roam(self.base.1, p.1, d) - self.base.1) * say)
                    } else { let d = self.dead(s); (roam(self.want.0, p.0, d), roam(self.want.1, p.1, d)) };
                }
            }
            let k = if self.tau > 1e-3 { 1.0 - (-TICK / self.tau).exp() } else { 1.0 };
            self.soft.0 += (self.want.0 - self.soft.0) * k;
            self.soft.1 += (self.want.1 - self.soft.1) * k;
            self.goal = (self.place(self.soft.0, s), self.place(self.soft.1, s));
            self.rig.u.step(self.goal.0, self.w, TICK);
            self.rig.v.step(self.goal.1, self.w, TICK);
        } else {
            // Zoom out around the same spot, letting any pan run down.
            self.rig.u.step(self.goal.0, self.w, TICK);
            self.rig.v.step(self.goal.1, self.w, TICK);
        }
        self.rig.zoom.step(target, self.w, TICK);
    }
}

impl CameraTrack {
    pub fn new(p: &Project, ev: &InputEvents, tl: &Timeline, cur: &CursorTrack) -> Self {
        let crop = sane_crop(p.frame.crop);
        let mut track = CameraTrack { shots: vec![], ticks: Vec::with_capacity((tl.end / TICK) as usize + tl.segs.len() * 2), crop };
        if tl.segs.is_empty() { return track; }
        // A gap too short to zoom out and back in becomes a pan. Measured in output time, so speed counts.
        let mut ends: Vec<f64> = p.zooms.iter().map(|z| z.end).collect();
        let mut order: Vec<usize> = (0..p.zooms.len()).filter(|&i| p.zooms[i].enabled && p.zooms[i].end > p.zooms[i].start).collect();
        order.sort_by(|&a, &b| p.zooms[a].start.total_cmp(&p.zooms[b].start));
        for w in order.windows(2) {
            let (a, b) = (&p.zooms[w[0]], &p.zooms[w[1]]);
            if b.start <= a.end || a.instant || b.instant { continue; }
            if let (Some(x), Some(y)) = (tl.output(a.end), tl.output(b.start)) { if y >= x && y - x < p.zoom.transition { ends[w[0]] = b.start; } }
        }
        let ranges = Ranges::new(order.iter().map(|&i| (p.zooms[i].start, ends[i], i)));
        let targets = autozoom::targets(ev, p.recording.duration);
        let plan: Vec<Vec<Framing>> = p.zooms.iter().zip(&ends).map(|(z, &end)| {
            if !z.enabled || z.focus != ZoomFocus::FollowCursor { return vec![]; }
            framings(&targets, z.start, end, (z.scale as f64).clamp(1.0, 20.0), crop)
        }).collect();

        // A new shot begins wherever the picture jumps: source-time cuts and instant zooms.
        let mut breaks: Vec<(f64, bool)> = tl.segs.iter().filter(|s| s.t0 == s.run0).map(|s| (s.t0, true)).collect();
        for z in p.zooms.iter().filter(|z| z.enabled && z.instant && z.end > z.start) {
            let mut edges = vec![z.start];
            if ranges.at(z.end + 1e-7).next().is_none() { edges.push(z.end); }
            for s in &tl.segs { for &e in &edges { if e >= s.src && e < s.src_end { breaks.push((s.t0 + (e - s.src) / s.speed, false)); } } }
        }
        breaks.sort_by(|a, b| a.0.total_cmp(&b.0).then(b.1.cmp(&a.1)));
        breaks.dedup_by(|b, a| b.0 - a.0 < 1e-6);

        // 6.6 time constants: 99% there after `transition` seconds.
        let w = 6.6 / p.zoom.transition.clamp(0.05, 10.0);
        let tau = (1.0 - p.zoom.follow.clamp(0.0, 1.0) as f64) * 0.5;
        let mut d = Director { tl, cur, set: &p.zoom, zooms: &p.zooms, ranges, crop, plan: &plan, framing: None, base: (0.5, 0.5), parked: (0.5, 0.5), travel: 5.5 / w, w, lag: (2.0 / w + tau).min(0.6), tau, rig: Rig { u: Spring::at(0.5), v: Spring::at(0.5), ..Default::default() }, zoom: None, want: (0.5, 0.5), soft: (0.5, 0.5), goal: (0.5, 0.5), hold: 0.0 };
        for (i, &(t0, jump)) in breaks.iter().enumerate() {
            let t1 = breaks.get(i + 1).map_or(tl.end, |b| b.0);
            d.cut(t0, (i > 0).then(|| tl.source(t0 - 1e-9).1), jump);
            let n = ((t1 - t0) / TICK).ceil() as usize + 1;
            track.shots.push(Shot { t0, t1, first: track.ticks.len(), n });
            for k in 0..n {
                track.ticks.push(d.rig);
                if k + 1 < n { d.step(t0 + k as f64 * TICK, t1); }
            }
        }
        track
    }
    fn shot(&self, t: f64) -> Option<&Shot> { self.shots.get(self.shots.partition_point(|s| s.t1 <= t).min(self.shots.len().saturating_sub(1))) }
    fn eval(&self, s: &Shot, t: f64) -> Camera {
        let g = ((t.clamp(s.t0, s.t1) - s.t0) / TICK).min((s.n - 1) as f64);
        let i = (g as usize).min(s.n.saturating_sub(2));
        let h = g - i as f64;
        let (a, b) = (self.ticks[s.first + i], self.ticks[s.first + (i + 1).min(s.n - 1)]);
        // Cubic through both positions and velocities, so motion stays smooth between ticks at any frame rate.
        let mix = |a: Spring, b: Spring| {
            let (h2, h3) = (h * h, h * h * h);
            (2.0 * h3 - 3.0 * h2 + 1.0) * a.p + (h3 - 2.0 * h2 + h) * a.v * TICK + (3.0 * h2 - 2.0 * h3) * b.p + (h3 - h2) * b.v * TICK
        };
        let scale = mix(a.zoom, b.zoom).max(0.0).exp();
        let (u, v) = (mix(a.u, b.u).clamp(0.0, 1.0), mix(a.v, b.v).clamp(0.0, 1.0));
        let c = |u: f64| 0.5 / scale + u * (1.0 - 1.0 / scale);
        Camera { x: (self.crop.x as f64 + c(u) * self.crop.w as f64) as f32, y: (self.crop.y as f64 + c(v) * self.crop.h as f64) as f32, scale: scale as f32 }
    }
    /// The camera at `t` and 1/60 s before it, never reaching back over a cut.
    pub fn at(&self, t: f64) -> (Camera, Camera) {
        match self.shot(t) {
            Some(s) => (self.eval(s, t), self.eval(s, t - 1.0 / 60.0)),
            None => { let c = Camera { x: self.crop.x + self.crop.w / 2.0, y: self.crop.y + self.crop.h / 2.0, scale: 1.0 }; (c, c) }
        }
    }
}

fn sane_crop(c: Rect) -> Rect {
    let x = if c.x.is_finite() { c.x.clamp(0.0, 0.99) } else { 0.0 };
    let y = if c.y.is_finite() { c.y.clamp(0.0, 0.99) } else { 0.0 };
    let side = |v: f32, room: f32| if v.is_finite() && v > 0.0 { v.clamp(0.01, room) } else { room };
    Rect { x, y, w: side(c.w, 1.0 - x), h: side(c.h, 1.0 - y) }
}
