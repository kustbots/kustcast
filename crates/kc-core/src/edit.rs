//! Timeline edits. Every operation works in place, keeps the clip order, and never leaves an empty timeline.
use crate::{events::*, project::*};

/// Shortest clip an edit may leave behind, in source seconds.
pub const MIN_CLIP: f64 = 0.02;
pub const MIN_SPEED: f64 = 0.1;
pub const MAX_SPEED: f64 = 32.0;

/// Sorts, drops empty or invalid ranges, and joins overlapping ones.
fn tidy(ranges: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let mut v: Vec<(f64, f64)> = ranges.iter().copied().filter(|r| r.1 > r.0).collect();
    v.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out: Vec<(f64, f64)> = Vec::with_capacity(v.len());
    for r in v { match out.last_mut() { Some(l) if r.0 <= l.1 => l.1 = l.1.max(r.1), _ => out.push(r) } }
    out
}

impl Project {
    /// Output range of a clip.
    pub fn clip_range_out(&self, id: u64) -> Option<(f64, f64)> {
        let mut acc = 0.0;
        for c in &self.clips {
            let d = (c.end - c.start).max(0.0) / c.speed.max(0.01);
            if c.id == id { return Some((acc, acc + d)); }
            acc += d;
        }
        None
    }

    /// Cuts the clip under `t_out` in two. Returns the id of the new right-hand clip, or None when the
    /// point is outside the timeline or already (almost) on a clip edge.
    pub fn split_at(&mut self, t_out: f64) -> Option<u64> {
        if !(t_out > 0.0 && t_out < self.output_duration()) { return None; }
        let (i, src) = self.to_source(t_out);
        let c = self.clips.get(i)?.clone();
        if src - c.start < MIN_CLIP || c.end - src < MIN_CLIP { return None; }
        let id = self.new_id();
        self.clips[i].end = src;
        self.clips.insert(i + 1, Clip { id, start: src, ..c });
        Some(id)
    }

    /// Removes a clip and closes the gap. Refuses to remove the last one.
    pub fn delete_clip(&mut self, id: u64) -> bool {
        let Some(i) = self.clips.iter().position(|c| c.id == id) else { return false };
        if self.clips.len() < 2 { return false; }
        self.clips.remove(i);
        true
    }

    /// Cuts output time `a..b` out of the video and closes the gap. Does nothing (false) if nothing would be left.
    pub fn trim_range_out(&mut self, a: f64, b: f64) -> bool {
        let (a, b) = (a.min(b), a.max(b));
        let mut acc = 0.0;
        let cuts: Vec<Vec<(f64, f64)>> = self.clips.iter().map(|c| {
            let speed = c.speed.max(0.01);
            let d = (c.end - c.start).max(0.0) / speed;
            let (x, y) = ((a - acc).clamp(0.0, d), (b - acc).clamp(0.0, d));
            acc += d;
            if y > x { vec![(c.start + x * speed, c.start + y * speed)] } else { vec![] }
        }).collect();
        self.cut(&cuts) > 0.0
    }

    /// Sets a clip's speed, limited to `MIN_SPEED..=MAX_SPEED`.
    pub fn set_speed(&mut self, id: u64, s: f64) -> bool {
        if !s.is_finite() { return false; }
        let Some(c) = self.clips.iter_mut().find(|c| c.id == id) else { return false };
        c.speed = s.clamp(MIN_SPEED, MAX_SPEED);
        true
    }

    /// Cuts the given SOURCE ranges out of every clip. Returns how many seconds shorter the video became.
    /// Ranges are removed exactly as given; leave breathing room around speech before calling.
    pub fn remove_silence(&mut self, silent: &[(f64, f64)]) -> f64 {
        let silent = tidy(silent);
        let cuts = vec![silent; self.clips.len()];
        self.cut(&cuts)
    }

    /// Removes per-clip source ranges (each list tidy). Returns output seconds saved; 0 means untouched.
    fn cut(&mut self, cuts: &[Vec<(f64, f64)>]) -> f64 {
        let before = self.output_duration();
        let mut next_id = self.next_id;
        let mut out = Vec::with_capacity(self.clips.len());
        for (c, cuts) in self.clips.iter().zip(cuts) {
            let mut first = true;
            let mut keep = |a: f64, b: f64| {
                // An untouched clip stays however short; slivers made by the cut go.
                if b - a < MIN_CLIP && !(a == c.start && b == c.end) { return; }
                let id = if first { c.id } else { next_id += 1; next_id - 1 };
                first = false;
                out.push(Clip { id, start: a, end: b, ..c.clone() });
            };
            let mut at = c.start;
            let from = cuts.partition_point(|r| r.1 <= c.start);
            for r in cuts[from..].iter().take_while(|r| r.0 < c.end) {
                keep(at, r.0.max(at));
                at = at.max(r.1);
            }
            if at < c.end || at == c.start { keep(at.min(c.end), c.end); }
        }
        if out.is_empty() || out == self.clips { return 0.0; }
        self.clips = out;
        self.next_id = next_id;
        (before - self.output_duration()).max(0.0)
    }

    /// Speeds up stretches with no mouse, scroll or key input for at least `min_gap` source seconds,
    /// leaving a little normal-speed time either side. Only clips still at 1x are touched. Returns how many
    /// stretches were sped up. Speech is not considered: this looks at input alone.
    pub fn speed_up_idle(&mut self, ev: &InputEvents, min_gap: f64, speed: f64) -> usize {
        const MARGIN: f64 = 0.3;
        if !speed.is_finite() || speed <= 0.0 { return 0; }
        let speed = speed.clamp(MIN_SPEED, MAX_SPEED);
        if (speed - 1.0).abs() < 1e-9 { return 0; }
        let min_gap = if min_gap.is_finite() { min_gap.max(2.0 * MARGIN + 0.2) } else { return 0 };
        let mut busy: Vec<(f64, f64)> = Vec::new();
        // Some recorders keep sampling a mouse at rest, so look for movement, not samples.
        let mut moves: Vec<&CursorSample> = ev.moves.iter().filter(|m| m.t.is_finite()).collect();
        moves.sort_by(|a, b| a.t.total_cmp(&b.t));
        let mut at: Option<(f32, f32)> = None;
        for m in moves {
            if at.is_none_or(|p| (p.0 - m.x).abs() > 0.002 || (p.1 - m.y).abs() > 0.002) {
                if at.is_some() { busy.push((m.t, m.t)); }
                at = Some((m.x, m.y));
            }
        }
        busy.extend(ev.clicks.iter().map(|c| (c.t, if c.up_t.is_finite() { c.up_t.max(c.t) } else { c.t })));
        busy.extend(ev.scrolls.iter().map(|s| (s.t, s.t)));
        busy.extend(ev.keys.iter().map(|k| (k.t, k.t)));
        busy.extend(ev.markers.iter().map(|&t| (t, t)));
        busy.retain(|b| b.0.is_finite());
        busy.sort_by(|a, b| a.0.total_cmp(&b.0));
        let end = self.clips.iter().map(|c| c.end).fold(self.recording.duration, f64::max);
        let (mut idle, mut last) = (Vec::new(), 0.0f64);
        for b in busy.into_iter().chain([(end, end)]) {
            if b.0 - last >= min_gap { idle.push((last + MARGIN, b.0 - MARGIN)); }
            last = last.max(b.1);
        }

        let mut count = 0;
        let mut out = Vec::with_capacity(self.clips.len());
        for c in std::mem::take(&mut self.clips) {
            if (c.speed - 1.0).abs() > 1e-9 { out.push(c); continue; }
            let mut first = true;
            let mut piece = |p: &mut Project, a: f64, b: f64, speed: f64| {
                let id = if first { c.id } else { p.new_id() };
                first = false;
                out.push(Clip { id, start: a, end: b, speed, muted: c.muted });
            };
            let mut at = c.start;
            for &(a, b) in idle.iter().filter(|r| r.1 > c.start && r.0 < c.end) {
                // Absorb slivers into the sped-up part rather than leaving unusably short clips.
                let a = if a - at < MIN_CLIP { at } else { a };
                let b = if c.end - b < MIN_CLIP { c.end } else { b };
                if b - a < 0.2 { continue; }
                if a > at { piece(self, at, a, 1.0); }
                piece(self, a, b, speed);
                count += 1;
                at = b;
            }
            if at < c.end || at == c.start { piece(self, at, c.end, c.speed); }
        }
        self.clips = out;
        count
    }
}
