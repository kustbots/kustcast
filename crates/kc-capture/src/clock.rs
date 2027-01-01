//! One clock for everything. Raw timestamps are QPC in 100 ns units, which is what Windows Graphics
//! Capture, WASAPI and Media Foundation report, so no stream ever needs guessing about latency.
use std::sync::Mutex;
use std::time::Instant;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

pub const SEC: i64 = 10_000_000;

/// Current QPC time in 100 ns units.
pub fn qpc() -> i64 {
    static FREQ: std::sync::OnceLock<i64> = std::sync::OnceLock::new();
    let f = *FREQ.get_or_init(|| { let mut f = 0; unsafe { let _ = QueryPerformanceFrequency(&mut f); } f.max(1) });
    let mut c = 0;
    unsafe { let _ = QueryPerformanceCounter(&mut c); }
    if f == SEC { c } else { (c as i128 * SEC as i128 / f as i128) as i64 }
}

/// The instant of source time 0. After a pause it is moved forward by the time spent paused, so
/// `start.elapsed()` is always the current source time; fetch it again after `resume`.
#[derive(Clone, Copy, Debug)]
pub struct RecClock { pub start: Instant }
impl RecClock {
    /// Seconds of source time right now.
    pub fn now(&self) -> f64 { self.start.elapsed().as_secs_f64() }
}

#[derive(Default)]
struct Inner {
    /// Running spans (from, to) in raw time. The last one is open (to = MAX) while recording.
    spans: Vec<(i64, i64)>,
    paused: bool,
    finished: bool,
}
/// Maps raw time to source time, with pauses removed.
#[derive(Default)]
pub struct Clock(Mutex<Inner>);

impl Clock {
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> { self.0.lock().unwrap_or_else(|e| e.into_inner()) }
    pub fn begin(&self, q: i64) { let mut i = self.lock(); if i.spans.is_empty() && !i.finished { i.spans.push((q, i64::MAX)); } }
    pub fn started(&self) -> bool { !self.lock().spans.is_empty() }
    pub fn pause(&self, q: i64) {
        let mut i = self.lock();
        if i.paused || i.finished { return; }
        if let Some(s) = i.spans.last_mut() { s.1 = q.max(s.0); i.paused = true; }
    }
    pub fn resume(&self, q: i64) {
        let mut i = self.lock();
        if !i.paused || i.finished { return; }
        i.paused = false;
        i.spans.push((q, i64::MAX));
    }
    pub fn paused(&self) -> bool { self.lock().paused }
    /// Ends time for good. The first caller wins.
    pub fn finish(&self, q: i64) {
        let mut i = self.lock();
        if i.finished { return; }
        i.finished = true;
        let open = !i.paused;
        if let Some(s) = i.spans.last_mut() { if open { s.1 = q.max(s.0); } }
    }
    pub fn finished(&self) -> bool { self.lock().finished }
    /// Source time of a raw time, or None if it was before the start, inside a pause or after the end.
    pub fn at(&self, q: i64) -> Option<f64> {
        let i = self.lock();
        let mut acc = 0;
        for &(a, b) in &i.spans {
            if q < a { return None; }
            if q < b { return Some((acc + q - a) as f64 / SEC as f64); }
            acc += b - a;
        }
        None
    }
    /// Same, but holds still in pauses and clamps at both ends.
    pub fn clamped(&self, q: i64) -> f64 {
        let i = self.lock();
        let acc: i64 = i.spans.iter().map(|&(a, b)| (q.min(b) - a).max(0)).sum();
        acc as f64 / SEC as f64
    }
    /// The running parts of [q0, q1) as (from, to, source time of from).
    pub fn running(&self, q0: i64, q1: i64) -> Vec<(i64, i64, f64)> {
        let i = self.lock();
        let (mut acc, mut out) = (0, vec![]);
        for &(a, b) in &i.spans {
            let (f, t) = (q0.max(a), q1.min(b));
            if f < t { out.push((f, t, (acc + f - a) as f64 / SEC as f64)); }
            if b == i64::MAX { break; }
            acc += b - a;
        }
        out
    }
}

/// Frames in a recording of `end` seconds: slot k is shown from k/fps.
pub fn frame_count(end: f64, fps: u32) -> u64 { ((end * fps as f64 - 1e-6).ceil().max(1.0)) as u64 }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pauses_are_removed() {
        let c = Clock::default();
        assert_eq!(c.at(5), None);
        c.begin(10 * SEC);
        c.pause(12 * SEC);
        c.pause(13 * SEC);
        c.resume(20 * SEC);
        assert_eq!(c.at(9 * SEC), None);
        assert_eq!(c.at(11 * SEC), Some(1.0));
        assert_eq!(c.at(15 * SEC), None);
        assert_eq!(c.clamped(15 * SEC), 2.0);
        assert_eq!(c.at(21 * SEC), Some(3.0));
        c.finish(22 * SEC);
        c.finish(30 * SEC);
        c.resume(31 * SEC);
        assert_eq!(c.at(23 * SEC), None);
        assert_eq!(c.clamped(99 * SEC), 4.0);
        assert_eq!(c.running(11 * SEC, 21 * SEC), vec![(11 * SEC, 12 * SEC, 1.0), (20 * SEC, 21 * SEC, 2.0)]);
    }
    #[test]
    fn finish_while_paused_keeps_pause_point() {
        let c = Clock::default();
        c.begin(0); c.pause(SEC); c.finish(5 * SEC);
        assert_eq!(c.clamped(9 * SEC), 1.0);
    }
    #[test]
    fn frames() { assert_eq!(frame_count(2.0, 60), 120); assert_eq!(frame_count(2.001, 60), 121); assert_eq!(frame_count(0.0, 60), 1); }
}
