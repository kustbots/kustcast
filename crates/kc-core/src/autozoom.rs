//! Chooses zooms from clicks, typing and markers.
use crate::{events::*, project::*};

/// Clicks this close to the end are almost always the user reaching for "stop recording".
const STOP_CLICK_GUARD: f64 = 0.3;
/// Keystrokes further apart than this belong to different bursts.
const TYPING_GAP: f64 = 1.5;
/// Zooms weaker than this look like a mistake, so they are dropped.
const MIN_USEFUL_SCALE: f32 = 1.25;
/// Full view to finish on, when there is room for it.
const CLOSING: f64 = 0.5;
/// The result of a click stays framed at least this long.
const SEE_RESULT: f64 = 0.6;

/// Something worth looking at.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Activity { pub start: f64, pub end: f64, pub x: f32, pub y: f32, pub rect: Option<Rect>, pub kind: Kind }
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Kind { Click, Typing, Marker, Focus }

#[derive(Clone, Debug)]
struct Cluster {
    start: f64, end: f64,
    x0: f32, y0: f32, x1: f32, y1: f32,
    /// Largest scale at which every known element still fits comfortably.
    fit: f32,
    marker: bool,
    only_typing: bool,
    rect: Option<Rect>,
    /// Holds activity too far apart for the full zoom, so it is shown with a gentler one.
    wide: bool,
}
impl Cluster {
    fn new(a: &Activity) -> Self {
        Cluster { start: a.start, end: a.end, x0: a.x, y0: a.y, x1: a.x, y1: a.y, fit: fit(a), marker: a.kind == Kind::Marker, only_typing: a.kind == Kind::Typing, rect: a.rect, wide: false }
    }
    fn extent_with(&self, a: &Activity) -> f32 { (self.x1.max(a.x) - self.x0.min(a.x)).max(self.y1.max(a.y) - self.y0.min(a.y)) }
    fn add(&mut self, a: &Activity) {
        self.end = self.end.max(a.end);
        self.x0 = self.x0.min(a.x); self.x1 = self.x1.max(a.x);
        self.y0 = self.y0.min(a.y); self.y1 = self.y1.max(a.y);
        self.fit = self.fit.min(fit(a));
        self.marker |= a.kind == Kind::Marker;
        self.only_typing &= a.kind == Kind::Typing;
        self.rect = self.rect.or(a.rect);
    }
}

fn fit(a: &Activity) -> f32 { a.rect.map_or(f32::INFINITY, |r| 0.6 / r.w.max(r.h).max(0.01)) }

/// Rects covering most of the screen (a canvas, a document) say nothing about where to look.
fn usable(r: &Rect) -> bool { r.w > 0.0 && r.h > 0.0 && r.w * r.h < 0.4 && r.x.is_finite() && r.y.is_finite() }

/// Returned zooms are sorted, non-overlapping, inside [0, duration], `auto: true`, `id: 0`.
pub fn suggest(ev: &InputEvents, s: &ZoomSettings, duration: f64) -> Vec<Zoom> {
    if !duration.is_finite() || duration <= 0.0 || s.scale < 1.05 { return vec![]; }
    let clusters = cluster(&activities(ev, s, duration), s);
    // Below this gap there is no time to zoom out, rest and zoom in again, so the camera pans instead.
    let chain_gap = s.transition * 2.0 + 0.3;
    let mut out: Vec<Zoom> = Vec::new();
    let mut seen = 0.0; // when the previous zoom's own activity ended
    for c in clusters {
        let spread = (c.x1 - c.x0).max(c.y1 - c.y0);
        // An element too big for the chosen scale softens the zoom, but never cancels it.
        let floor = 1.0 + (s.scale - 1.0) * 0.5;
        let mut scale = s.scale.min(c.fit.max(floor)).min(0.75 / spread.max(0.01));
        if scale < MIN_USEFUL_SCALE.min(s.scale) {
            if !c.marker { continue; }
            scale = MIN_USEFUL_SCALE.min(s.scale);
        }
        let mut start = (c.start - s.lead.max(0.0)).max(0.0);
        let end = closing(c.end, s, duration);
        if let Some(prev) = out.last_mut() {
            if start - prev.end < chain_gap {
                // A pan crosses more ground than a zoom, so it sets off earlier once the last result was seen.
                start = (start - 0.4 * s.transition).max((seen + SEE_RESULT).min(start)).max(prev.start);
                prev.end = start;
            }
        }
        seen = c.end;
        out.retain(|z| z.end - z.start > 0.05);
        if end - start < 0.2 { continue; }
        let focus = match c.rect {
            // The mouse is often parked elsewhere while typing, so look at the field instead.
            Some(r) if c.only_typing => ZoomFocus::Fixed { x: (r.x + r.w / 2.0).clamp(0.0, 1.0), y: (r.y + r.h / 2.0).clamp(0.0, 1.0) },
            _ => ZoomFocus::FollowCursor,
        };
        out.push(Zoom { id: 0, start, end, scale, focus, auto: true, enabled: true, instant: false });
    }
    out
}

/// When a zoom whose activity ends at `last` should let go. Near the end of the recording the hold is
/// cut short so that the video closes on the full view; without room for that it simply stays zoomed.
fn closing(last: f64, s: &ZoomSettings, duration: f64) -> f64 {
    let end = last + s.hold.max(0.0);
    let out = s.transition.max(0.0);
    if end + out + CLOSING <= duration { return end; }
    let end = end.min(duration - out - CLOSING).max(last + SEE_RESULT.min(s.hold.max(0.0)));
    if end + out <= duration { end } else { duration }
}

/// What the camera should frame while zoomed: clicks, typing, markers, and focus that moved by itself.
pub(crate) fn targets(ev: &InputEvents, duration: f64) -> Vec<Activity> {
    let all = ZoomSettings { zoom_on_typing: true, ..Default::default() };
    let mut v = activities(ev, &all, if duration > 0.0 { duration } else { f64::MAX });
    let n = v.len();
    for f in ev.focus.iter().filter(|f| f.t.is_finite() && f.t >= 0.0 && usable(&f.rect)) {
        if v[..n].iter().any(|a| f.t >= a.start - 0.6 && f.t <= a.end + 0.6) { continue; }
        v.push(Activity { start: f.t, end: f.t, x: f.rect.x + f.rect.w / 2.0, y: f.rect.y + f.rect.h / 2.0, rect: Some(f.rect), kind: Kind::Focus });
    }
    v.sort_by(|a, b| a.start.total_cmp(&b.start));
    v
}

fn activities(ev: &InputEvents, s: &ZoomSettings, duration: f64) -> Vec<Activity> {
    let mut focus: Vec<FocusRect> = ev.focus.iter().copied().filter(|f| f.t.is_finite() && usable(&f.rect)).collect();
    focus.sort_by(|a, b| a.t.total_cmp(&b.t));
    let on_screen = |x: f32, y: f32| (-0.01..=1.01).contains(&x) && (-0.01..=1.01).contains(&y);
    let mut acts: Vec<Activity> = ev.clicks.iter()
        .filter(|c| c.t >= 0.0 && c.t < duration - STOP_CLICK_GUARD && on_screen(c.x, c.y))
        .map(|c| {
            let from = focus.partition_point(|f| f.t < c.t - 0.3);
            let rect = focus[from..].iter().take_while(|f| f.t <= c.t + 0.6).map(|f| (f.t, f.rect))
                .filter(|(_, r)| c.x >= r.x - 0.02 && c.x <= r.x + r.w + 0.02 && c.y >= r.y - 0.02 && c.y <= r.y + r.h + 0.02)
                .min_by(|a, b| (a.0 - c.t).abs().total_cmp(&(b.0 - c.t).abs())).map(|(_, r)| r);
            Activity { start: c.t, end: if c.up_t.is_finite() { c.up_t.clamp(c.t, duration) } else { c.t }, x: c.x.clamp(0.0, 1.0), y: c.y.clamp(0.0, 1.0), rect, kind: Kind::Click }
        }).collect();

    // Where the pointer was, for things that carry no position of their own.
    let mut places: Vec<(f64, f32, f32)> = ev.moves.iter().map(|m| (m.t, m.x, m.y)).chain(ev.clicks.iter().map(|c| (c.t, c.x, c.y))).filter(|p| p.0.is_finite() && on_screen(p.1, p.2)).collect();
    places.sort_by(|a, b| a.0.total_cmp(&b.0));
    let place_at = |t: f64| { let i = places.partition_point(|p| p.0 <= t); places.get(i.saturating_sub(1)).map(|p| (p.1.clamp(0.0, 1.0), p.2.clamp(0.0, 1.0))) };

    for &t in ev.markers.iter().filter(|t| **t >= 0.0 && **t < duration) {
        let (x, y) = place_at(t).unwrap_or((0.5, 0.5));
        acts.push(Activity { start: t, end: t, x, y, rect: None, kind: Kind::Marker });
    }
    if s.zoom_on_typing {
        let mut times: Vec<f64> = ev.keys.iter().filter(|k| k.text_entry && k.t >= 0.0 && k.t < duration).map(|k| k.t).collect();
        times.sort_by(f64::total_cmp);
        let mut click_times: Vec<f64> = ev.clicks.iter().map(|c| c.t).filter(|t| t.is_finite()).collect();
        click_times.sort_by(f64::total_cmp);
        let clicks_before = |t: f64| click_times.partition_point(|c| *c <= t);
        let field = |t: f64| focus[..focus.partition_point(|f| f.t <= t + 0.05)].last().map(|f| (f.rect.x + f.rect.w / 2.0, f.rect.y + f.rect.h / 2.0));
        // Going on in another field is a new burst, however quickly it follows.
        let moved = |a: f64, b: f64| match (field(a), field(b)) { (Some(p), Some(q)) => (p.0 - q.0).abs() > 0.08 || (p.1 - q.1).abs() > 0.08, _ => false };
        for burst in times.chunk_by(|&a, &b| b - a <= TYPING_GAP && clicks_before(a) == clicks_before(b) && !moved(a, b)) {
            let (start, end) = (burst[0], burst[burst.len() - 1]);
            // A stray key or two is not typing.
            if burst.len() < 3 { continue; }
            let i = focus.partition_point(|f| f.t <= end + 0.05);
            let rect = focus[..i].last().filter(|f| f.t >= start - 4.0).map(|f| f.rect);
            let Some((x, y)) = rect.map(|r| ((r.x + r.w / 2.0).clamp(0.0, 1.0), (r.y + r.h / 2.0).clamp(0.0, 1.0))).or_else(|| place_at(start)) else { continue };
            acts.push(Activity { start, end, x, y, rect, kind: Kind::Typing });
        }
    }
    acts.sort_by(|a, b| a.start.total_cmp(&b.start));
    acts
}

fn cluster(acts: &[Activity], s: &ZoomSettings) -> Vec<Cluster> {
    // The camera needs about this long in one place, or it just whips about.
    let dwell = (s.transition * 1.25).max(0.9);
    let near = 0.7 / s.scale;
    let mut out: Vec<Cluster> = Vec::new();
    for a in acts {
        if let Some(c) = out.last_mut() {
            let gap = a.start - c.end;
            // Typing in the field that was just clicked stays in the same shot.
            let same_field = a.kind == Kind::Typing && a.rect.is_some() && a.rect == c.rect;
            let fits = same_field || (!c.wide && c.extent_with(a) <= near);
            let hurried = a.start - c.start < dwell || (c.wide && gap < dwell);
            if gap <= s.merge_gap && (fits || hurried) {
                if !fits { c.wide = true; }
                if same_field { c.end = c.end.max(a.end); } else { c.add(a); }
                continue;
            }
            if hurried && a.start - c.start < 0.1 { c.add(a); c.wide = true; continue; }
        }
        out.push(Cluster::new(a));
    }
    out
}
