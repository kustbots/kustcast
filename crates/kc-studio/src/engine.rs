//! Performs actions the way a person would and writes down what happened.
use crate::driver::Driver;
use crate::human::{self, Rng};
use crate::matcher::{self, Candidate};
use crate::{keys, InputAction, Locator, Overlays, Step};
use anyhow::{bail, Context, Result};
use kc_core::*;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const HZ: f64 = 100.0;
/// How long to wait for an element before giving up.
const PATIENCE: f64 = 8.0;

/// What the recording needs besides the picture.
#[derive(Default)]
pub struct Log { pub start: Option<Instant>, pub events: InputEvents, pub overlays: Overlays }
impl Log {
    fn time(&self, at: Instant) -> Option<f64> { self.start.and_then(|s| at.checked_duration_since(s)).map(|d| d.as_secs_f64()) }
}

pub struct Found { pub x: f32, pub y: f32, pub rect: Option<Rect>, pub candidate: Option<Candidate> }

pub struct Engine {
    pub driver: Box<dyn Driver>,
    pub log: Arc<Mutex<Log>>,
    pub cancel: Arc<AtomicBool>,
    pos: (f32, f32),
    shape: CursorShape,
    rng: Rng,
    /// Press in progress from hand input.
    held: Option<(MouseButton, Instant, u32, Option<Rect>)>,
    last_click: Option<(Instant, f32, f32, MouseButton)>,
    /// Looking for something to scroll, not to click.
    scrolling: bool,
    say_until: Option<Instant>,
    zoom_until: Option<Instant>,
}

impl Engine {
    pub fn new(driver: Box<dyn Driver>, log: Arc<Mutex<Log>>, cancel: Arc<AtomicBool>) -> Self {
        Self { driver, log, cancel, pos: (0.56, 0.62), shape: CursorShape::Arrow, rng: Rng::new(0x6B63), held: None, last_click: None, scrolling: false, say_until: None, zoom_until: None }
    }
    fn note(&self, at: Instant, f: impl FnOnce(&mut InputEvents, f64)) {
        let mut l = self.log.lock().unwrap();
        if let Some(t) = l.time(at) { f(&mut l.events, t); }
    }
    /// First cursor position of a recording.
    pub fn begin(&mut self) -> Result<()> {
        self.driver.begin();
        let (x, y) = self.pos;
        self.driver.mouse_move(x, y, None)?;
        self.say_until = None;
        self.zoom_until = None;
        let shape = self.shape;
        self.log.lock().unwrap().events.moves.push(CursorSample { t: 0.0, x, y, shape });
        Ok(())
    }
    /// Sleeps in short pieces so cancelling is quick.
    pub fn rest(&self, seconds: f64) -> Result<()> { self.rest_until(Instant::now() + Duration::from_secs_f64(seconds.max(0.0))) }
    fn rest_until(&self, end: Instant) -> Result<()> {
        loop {
            if self.cancel.load(Relaxed) { bail!("Cancelled"); }
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() { return Ok(()); }
            std::thread::sleep(left.min(Duration::from_millis(50)));
        }
    }
    fn go(&mut self, x: f32, y: f32, at: Instant, held: Option<MouseButton>) -> Result<()> {
        self.pos = (x, y);
        self.driver.mouse_move(x, y, held)?;
        if let Some(h) = self.driver.hover(x, y) { if held.is_none() { self.shape = h.shape; } }
        let shape = self.shape;
        self.note(at, |e, t| e.moves.push(CursorSample { t, x, y, shape }));
        Ok(())
    }
    /// Moves along a natural path to a point; `width` is the target's size in perceived px.
    fn glide(&mut self, x: f32, y: f32, width: f32, held: Option<MouseButton>) -> Result<()> {
        let (w, h) = self.driver.size();
        let from = (self.pos.0 * w, self.pos.1 * h);
        let path = human::path(from, (x * w, y * h), width, HZ, &mut self.rng);
        let begin = Instant::now();
        for (t, px, py) in path {
            self.rest_until(begin + Duration::from_secs_f64(t))?;
            self.go(px / w, py / h, Instant::now(), held)?;
        }
        Ok(())
    }

    fn find(&mut self, l: &Locator, editable: bool) -> Result<Option<Candidate>> {
        let mut list = match &l.selector { Some(s) => self.driver.by_selector(s)?, None => self.driver.all()? };
        if let Some(t) = &l.text { return Ok(if self.scrolling { matcher::best_to_scroll(t, &list) } else { matcher::best(t, &list, editable) }.cloned()); }
        let i = list.iter().position(|c| c.covered_by.is_none() && c.in_view).or((!list.is_empty()).then_some(0));
        Ok(i.map(|i| list.swap_remove(i)))
    }
    /// Waits until the target exists, is uncovered and has stopped moving, scrolling to it if needed.
    fn locate(&mut self, l: &Locator, editable: bool, patience: f64) -> Result<Found> {
        if l.text.is_none() && l.selector.is_none() {
            let (Some(x), Some(y)) = (l.x, l.y) else { bail!("no target given") };
            return Ok(Found { x, y, rect: None, candidate: None });
        }
        let end = Instant::now() + Duration::from_secs_f64(patience);
        let mut last: Option<Rect> = None;
        let mut last_error;
        let mut covered: Option<String>;
        let mut revealed = None::<Instant>;
        loop {
            match self.find(l, editable) {
                Ok(Some(c)) => {
                    let still = last.is_some_and(|r| (r.x - c.rect.x).abs() + (r.y - c.rect.y).abs() + (r.w - c.rect.w).abs() < 0.002);
                    last = Some(c.rect);
                    covered = c.covered_by.clone();
                    if !c.in_view {
                        if revealed.is_none_or(|t| t.elapsed() > Duration::from_millis(1500)) {
                            revealed = Some(Instant::now());
                            self.driver.reveal(&c)?;
                            let (x, y) = self.pos;
                            let dy = (c.rect.y + c.rect.h / 2.0 - 0.5) * self.driver.size().1 / 100.0;
                            self.note(Instant::now(), |e, t| e.scrolls.push(Scroll { t, x, y, dx: 0.0, dy }));
                        }
                    } else if still && c.covered_by.is_none() {
                        self.driver.aim(&c);
                        // Aim inside the element, not always dead centre.
                        let fx = l.x.unwrap_or_else(|| 0.5 + self.rng.range(-0.08, 0.08));
                        let fy = l.y.unwrap_or_else(|| 0.5 + self.rng.range(-0.1, 0.1));
                        return Ok(Found { x: (c.rect.x + c.rect.w * fx).clamp(0.002, 0.998), y: (c.rect.y + c.rect.h * fy).clamp(0.002, 0.998), rect: Some(clip(c.rect)), candidate: Some(c) });
                    }
                    last_error = None;
                }
                Ok(None) => { last = None; covered = None; last_error = None; }
                // A page that is navigating fails briefly.
                Err(e) => { if format!("{e:#}").contains("not a valid") || format!("{e:#}").contains("has closed") { return Err(e); } covered = None; last_error = Some(e); }
            }
            if Instant::now() > end { break; }
            self.rest(0.09)?;
        }
        if let Some(e) = last_error { return Err(e); }
        if let (Some(by), Some(_)) = (&covered, last) { bail!("{} is there but cannot be used: it is covered by {by}", l.describe()); }
        if last.is_some() { bail!("{} is there but never came into view or kept moving", l.describe()); }
        let list = self.driver.interactive().unwrap_or_default();
        let want = l.text.as_deref().or(l.selector.as_deref()).unwrap_or("");
        let near: Vec<String> = matcher::nearest(want, &list, 5).iter().map(|c| c.label()).collect();
        if near.is_empty() { bail!("found no {} within {patience} s, and nothing else that can be clicked", l.describe()); }
        bail!("found no {} within {patience} s. Closest: {}", l.describe(), near.join(", "))
    }
    fn width(&self, f: &Found) -> f32 { let (w, h) = self.driver.size(); f.rect.map_or(24.0, |r| (r.w * w).min(r.h * h)) }

    fn approach(&mut self, l: &Locator, editable: bool) -> Result<Found> {
        let f = self.locate(l, editable, PATIENCE)?;
        let w = self.width(&f);
        self.glide(f.x, f.y, w, None)?;
        Ok(f)
    }
    fn press(&mut self, x: f32, y: f32, button: MouseButton, clicks: u32, rect: Option<Rect>) -> Result<()> {
        // `t` is when the press takes effect, so zooms and effects land on it.
        let t0 = Instant::now();
        self.driver.mouse_button(x, y, button, true, clicks)?;
        self.rest(self.rng.clone().range(0.065, 0.1) as f64)?;
        let t1 = Instant::now();
        self.driver.mouse_button(x, y, button, false, clicks)?;
        self.note(t0, |e, t| {
            e.clicks.push(Click { t, up_t: t + (t1 - t0).as_secs_f64(), x, y, button, double: clicks == 2 });
            if let Some(rect) = rect.filter(useful) { e.focus.push(FocusRect { t, rect }); }
        });
        Ok(())
    }
    fn click(&mut self, l: &Locator, button: MouseButton, double: bool, editable: bool) -> Result<()> {
        let mut f = self.approach(l, editable)?;
        // Hovering may have moved things (menus, cards); look once more without waiting long.
        let pause = self.rng.range(0.1, 0.2) as f64;
        self.rest(pause)?;
        if f.candidate.is_some() {
            if let Ok(g) = self.locate(l, editable, 0.6) {
                let moved = (g.rect.unwrap_or_default().x - f.rect.unwrap_or_default().x).abs() + (g.rect.unwrap_or_default().y - f.rect.unwrap_or_default().y).abs();
                if moved > 0.004 { let w = self.width(&g); self.glide(g.x, g.y, w, None)?; f = g; }
            }
        }
        let rect = f.rect.or_else(|| self.driver.hover(f.x, f.y).and_then(|h| h.rect)).map(clip);
        self.press(f.x, f.y, button, 1, rect)?;
        if double { self.rest(0.09)?; self.press(f.x, f.y, button, 2, rect)?; }
        let after = self.rng.range(0.2, 0.32) as f64;
        self.rest(after)
    }
    fn type_text(&mut self, text: &str, cps: f32) -> Result<()> {
        if let Some(rect) = self.driver.focused().map(clip).filter(useful) { self.note(Instant::now(), |e, t| e.focus.push(FocusRect { t, rect })); }
        let delays = human::cadence(text, cps, &mut self.rng);
        let mut due = Instant::now();
        for (c, d) in text.chars().zip(delays) {
            due = (due + Duration::from_secs_f64(d)).max(Instant::now() - Duration::from_millis(60));
            self.rest_until(due)?;
            self.driver.type_char(c)?;
            self.note(Instant::now(), |e, t| e.keys.push(KeyPress { t, keys: vec![], text_entry: true }));
        }
        self.rest(0.2)
    }
    fn press_keys(&mut self, names: &[String]) -> Result<()> {
        let c = keys::parse(names)?;
        let (keys, text_entry) = if c.is_typing() { (vec![], true) } else { (c.labels(), false) };
        self.note(Instant::now(), |e, t| e.keys.push(KeyPress { t, keys, text_entry }));
        self.driver.chord(&c)
    }
    fn scroll(&mut self, dx: f32, dy: f32) -> Result<()> {
        // A wheel turns in notches with a small gap, quicker in the middle.
        let n = dx.abs().max(dy.abs()).ceil().max(1.0);
        for i in 0..n as u32 {
            let (x, y) = self.pos;
            self.driver.wheel(x, y, dx / n, dy / n)?;
            self.note(Instant::now(), |e, t| e.scrolls.push(Scroll { t, x, y, dx: dx / n, dy: dy / n }));
            let edge = (i as f32 / n - 0.5).abs() * 2.0;
            let gap = 0.045 + 0.05 * edge + self.rng.range(0.0, 0.02);
            self.rest(gap as f64)?;
        }
        self.rest(0.35)
    }

    pub fn step(&mut self, s: &Step) -> Result<()> {
        match s {
            Step::Goto { url } => self.driver.goto(url),
            Step::Move { to } => { self.approach(to, false)?; self.rest(0.15) }
            Step::Click { on, right, double } => self.click(on, if *right { MouseButton::Right } else { MouseButton::Left }, *double, false),
            Step::Drag { from, to } => {
                let a = self.approach(from, false)?;
                self.rest(0.18)?;
                let t0 = Instant::now();
                self.driver.mouse_button(a.x, a.y, MouseButton::Left, true, 1)?;
                if let Some(rect) = a.rect.filter(useful) { self.note(t0, |e, t| e.focus.push(FocusRect { t, rect })); }
                // The button must come up again whatever happens on the way.
                let moved = (|| {
                    self.rest(0.14)?;
                    // Found while holding, because the press may have changed the layout.
                    let b = self.locate(to, false, 3.0)?;
                    let w = self.width(&b);
                    self.glide(b.x, b.y, w, Some(MouseButton::Left))?;
                    self.rest(0.2)
                })();
                let (x, y) = self.pos;
                self.driver.mouse_button(x, y, MouseButton::Left, false, 1)?;
                let held = t0.elapsed().as_secs_f64();
                self.note(t0, |e, t| e.clicks.push(Click { t, up_t: t + held, x: a.x, y: a.y, button: MouseButton::Left, double: false }));
                moved?;
                self.rest(0.3)
            }
            Step::Type { text, into, cps } => {
                if let Some(l) = into { self.click(l, MouseButton::Left, false, true)?; }
                self.type_text(text, cps.unwrap_or(14.0))
            }
            Step::Keys { keys } => { self.press_keys(keys)?; self.rest(0.3) }
            Step::Scroll { on, dy } => { 
                if let Some(l) = on {
                    self.scrolling = true;
                    let found = self.approach(l, false);
                    self.scrolling = false;
                    found?;
                    self.rest(0.1)?;
                }
                self.scroll(0.0, *dy)
            }
            Step::Wait { seconds } => self.rest(*seconds),
            Step::WaitFor { target, timeout } => self.locate(target, false, timeout.unwrap_or(15.0)).map(|_| ()),
            Step::Say { text, seconds } => {
                // One line at a time: the previous one gets its full reading time.
                if let Some(t) = self.say_until { self.rest_until(t)?; }
                self.say_until = Some(Instant::now() + Duration::from_secs_f64(*seconds));
                let mut l = self.log.lock().unwrap();
                if let Some(t) = l.time(Instant::now()) { l.overlays.captions.push(caption(text, t, *seconds)); }
                Ok(())
            }
            Step::Zoom { on, scale, seconds } => {
                let f = self.locate(on, false, PATIENCE)?;
                if let Some(t) = self.zoom_until { self.rest_until(t)?; }
                self.zoom_until = Some(Instant::now() + Duration::from_secs_f64(*seconds));
                let (x, y) = f.rect.map_or((f.x, f.y), |r| (r.x + r.w / 2.0, r.y + r.h / 2.0));
                let mut l = self.log.lock().unwrap();
                if let Some(t) = l.time(Instant::now()) {
                    l.overlays.zooms.push(Zoom { id: 0, start: t, end: t + seconds, scale: *scale, focus: ZoomFocus::Fixed { x, y }, auto: false, enabled: true, instant: false });
                }
                Ok(())
            }
        }
    }
    /// Lets the last caption and zoom finish, then a short breath so the video does not end abruptly.
    pub fn finish(&mut self) -> Result<()> {
        for t in [self.say_until.take(), self.zoom_until.take()].into_iter().flatten() { self.rest_until(t)?; }
        self.rest(0.8)
    }

    /// Input made by hand in the mirror view. `at` is when it happened.
    pub fn input(&mut self, a: InputAction, at: Instant) -> Result<()> {
        let (x, y) = self.pos;
        match a {
            InputAction::Move { x, y } => self.go(x, y, at, self.held.map(|h| h.0))?,
            InputAction::Down { button } => {
                let (w, h) = self.driver.size();
                let twice = self.last_click.is_some_and(|(t, lx, ly, b)| b == button && at.saturating_duration_since(t) < Duration::from_millis(450) && ((x - lx) * w).hypot((y - ly) * h) < 6.0);
                let clicks = if twice { 2 } else { 1 };
                let rect = self.driver.hover(x, y).and_then(|h| h.rect);
                self.driver.mouse_button(x, y, button, true, clicks)?;
                self.held = Some((button, at, clicks, rect));
                self.last_click = (!twice).then_some((at, x, y, button));
                // Logged now so the picture of a long press is right; the release time follows.
                self.note(at, |e, t| {
                    e.clicks.push(Click { t, up_t: t + 0.08, x, y, button, double: twice });
                    if let Some(rect) = rect.map(clip).filter(useful) { e.focus.push(FocusRect { t, rect }); }
                });
            }
            InputAction::Up { button } => {
                let Some((b, down, clicks, _)) = self.held.take() else { return Ok(()) };
                self.driver.mouse_button(x, y, b, false, clicks)?;
                let _ = button;
                self.note(down, |e, t| if let Some(c) = e.clicks.iter_mut().rev().find(|c| c.t == t) { c.up_t = t + at.saturating_duration_since(down).as_secs_f64(); });
            }
            InputAction::Scroll { dx, dy } => { self.driver.wheel(x, y, dx, dy)?; self.note(at, |e, t| e.scrolls.push(Scroll { t, x, y, dx, dy })); }
            InputAction::Text(s) => {
                if let Some(rect) = self.driver.focused().map(clip).filter(useful) { self.note(at, |e, t| if e.focus.last().is_none_or(|f| f.rect != rect) { e.focus.push(FocusRect { t, rect }) }); }
                for c in s.chars() { self.driver.type_char(c)?; self.note(at, |e, t| e.keys.push(KeyPress { t, keys: vec![], text_entry: true })); }
            }
            InputAction::Keys(k) => self.press_keys(&k).context("keys")?,
        }
        Ok(())
    }
}

/// Part of a rectangle inside the picture.
fn clip(r: Rect) -> Rect {
    let (x, y) = (r.x.clamp(0.0, 1.0), r.y.clamp(0.0, 1.0));
    Rect { x, y, w: (r.x + r.w).clamp(x, 1.0) - x, h: (r.y + r.h).clamp(y, 1.0) - y }
}
/// Framing on something nearly as large as the picture, or on nothing, does not help the zoom.
fn useful(r: &Rect) -> bool { r.w > 0.001 && r.h > 0.001 && r.w * r.h < 0.7 }

/// A caption whose words light up in proportion to their length.
fn caption(text: &str, start: f64, seconds: f64) -> Caption {
    let list: Vec<&str> = text.split_whitespace().collect();
    let total: f64 = list.iter().map(|w| w.chars().count() as f64 + 1.0).sum::<f64>().max(1.0);
    let mut t = start;
    let words = list.iter().map(|w| { let d = (w.chars().count() as f64 + 1.0) / total * seconds * 0.9; t += d; CaptionWord { start: t - d, end: t, text: w.to_string() } }).collect();
    Caption { id: 0, start, end: start + seconds, text: list.join(" "), words }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver::Hover;
    use crate::keys::Chord;
    /// Pretend app: one button and one field.
    #[derive(Default)]
    struct Fake { calls: Arc<Mutex<Vec<String>>> }
    impl Driver for Fake {
        fn size(&self) -> (f32, f32) { (1000.0, 500.0) }
        fn mouse_move(&mut self, _: f32, _: f32, _: Option<MouseButton>) -> Result<()> { Ok(()) }
        fn mouse_button(&mut self, x: f32, _: f32, _: MouseButton, down: bool, n: u32) -> Result<()> { self.calls.lock().unwrap().push(format!("{} {n} {x:.1}", if down { "down" } else { "up" })); Ok(()) }
        fn wheel(&mut self, _: f32, _: f32, _: f32, dy: f32) -> Result<()> { self.calls.lock().unwrap().push(format!("wheel {dy}")); Ok(()) }
        fn type_char(&mut self, c: char) -> Result<()> { self.calls.lock().unwrap().push(c.to_string()); Ok(()) }
        fn chord(&mut self, c: &Chord) -> Result<()> { self.calls.lock().unwrap().push(c.labels().join("+")); Ok(()) }
        fn all(&mut self) -> Result<Vec<Candidate>> {
            let c = |role: &str, name: &str, x: f32| Candidate { role: role.into(), name: name.into(), rect: Rect { x, y: 0.2, w: 0.1, h: 0.1 }, interactive: true, editable: role == "textbox", in_view: true, ..Default::default() };
            Ok(vec![c("button", "New task", 0.8), c("textbox", "Title", 0.3)])
        }
        fn by_selector(&mut self, _: &str) -> Result<Vec<Candidate>> { Ok(vec![]) }
        fn reveal(&mut self, _: &Candidate) -> Result<()> { Ok(()) }
        fn hover(&mut self, _: f32, _: f32) -> Option<Hover> { None }
        fn focused(&mut self) -> Option<Rect> { None }
        fn interactive(&mut self) -> Result<Vec<Candidate>> { self.all() }
    }
    fn engine() -> (Engine, Arc<Mutex<Vec<String>>>) {
        let calls: Arc<Mutex<Vec<String>>> = Default::default();
        let log = Arc::new(Mutex::new(Log { start: Some(Instant::now()), ..Default::default() }));
        (Engine::new(Box::new(Fake { calls: calls.clone() }), log, Default::default()), calls)
    }
    #[test]
    fn click_then_type_is_logged_without_content() {
        let (mut e, calls) = engine();
        e.step(&Step::Type { text: "hi".into(), into: Some(Locator::text("title")), cps: Some(50.0) }).unwrap();
        assert_eq!(calls.lock().unwrap().iter().filter(|c| c.len() == 1).cloned().collect::<String>(), "hi");
        let l = e.log.lock().unwrap();
        let ev = &l.events;
        assert_eq!(ev.keys.len(), 2);
        assert!(ev.keys.iter().all(|k| k.text_entry && k.keys.is_empty()));
        let c = ev.clicks[0];
        assert!((0.3..0.4).contains(&c.x) && c.up_t > c.t);
        let last = ev.moves.iter().rev().find(|m| m.t <= c.t).unwrap();
        assert!((last.x - c.x).abs() < 1e-4, "cursor is exactly on the click");
        assert_eq!(ev.focus[0].rect.x, 0.3);
        let gaps: Vec<f64> = ev.moves.windows(2).map(|w| w[1].t - w[0].t).collect();
        assert!(gaps.iter().sum::<f64>() / (gaps.len() as f64) < 1.0 / 55.0, "about 60 Hz or better");
    }
    #[test]
    fn missing_element_lists_the_closest() {
        let (mut e, _) = engine();
        let err = e.step(&Step::WaitFor { target: Locator::text("Nwe tsk"), timeout: Some(0.1) }).unwrap_err().to_string();
        assert!(err.contains("Closest: \"New task\" button"), "{err}");
    }
    #[test]
    fn says_do_not_overlap_and_zooms_are_manual() {
        let (mut e, _) = engine();
        e.step(&Step::Say { text: "One two".into(), seconds: 0.2 }).unwrap();
        e.step(&Step::Say { text: "Three".into(), seconds: 0.1 }).unwrap();
        e.step(&Step::Zoom { on: Locator::at(0.25, 0.5), scale: 2.0, seconds: 0.1 }).unwrap();
        let o = e.log.lock().unwrap().overlays.clone();
        assert!(o.captions[1].start >= o.captions[0].end - 1e-3);
        assert_eq!(o.captions[0].words.len(), 2);
        assert!(!o.zooms[0].auto && o.zooms[0].focus == ZoomFocus::Fixed { x: 0.25, y: 0.5 });
    }
    #[test]
    fn hand_input_pairs_double_clicks() {
        let (mut e, calls) = engine();
        let b = MouseButton::Left;
        e.input(InputAction::Move { x: 0.5, y: 0.5 }, Instant::now()).unwrap();
        for _ in 0..3 { e.input(InputAction::Down { button: b }, Instant::now()).unwrap(); e.input(InputAction::Up { button: b }, Instant::now()).unwrap(); }
        assert_eq!(e.log.lock().unwrap().events.clicks.iter().map(|c| c.double).collect::<Vec<_>>(), [false, true, false]);
        assert_eq!(calls.lock().unwrap()[2], "down 2 0.5");
    }
    #[test]
    fn cancel_is_quick() {
        let (mut e, _) = engine();
        e.cancel.store(true, Relaxed);
        let t = Instant::now();
        assert!(e.step(&Step::Wait { seconds: 5.0 }).is_err() && t.elapsed().as_secs_f32() < 0.2);
    }
}
