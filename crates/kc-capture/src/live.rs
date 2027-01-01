//! Live frames for the studio mirror. A worker thread does the GPU readback so the caller never waits.
use crate::gfx::{Capture, Gpu, Readback};
use crate::{win, Image, SourceId};
use anyhow::{anyhow, Result};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc::sync_channel, Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[derive(Default)]
struct State { newest: Mutex<Option<Image>>, stop: AtomicBool, ended: AtomicBool }

/// Live frames of one source, for the studio mirror view.
pub struct LiveView { state: Arc<State>, thread: Option<JoinHandle<()>> }
impl LiveView {
    pub fn open(id: &SourceId, fps: u32) -> Result<Self> {
        let state = Arc::new(State::default());
        let (tx, rx) = sync_channel::<Result<()>>(1);
        let (s, id, every) = (state.clone(), id.clone(), Duration::from_secs_f64(1.0 / fps.clamp(1, 240) as f64));
        let thread = std::thread::Builder::new().name("kc-live".into()).spawn(move || {
            let (_dpi, _com) = (win::DpiScope::new(), win::Com::new());
            let opened = Gpu::new().and_then(|g| Ok((Capture::open(&g, &id, every.as_nanos() as i64 / 200)?, g)));
            let (mut cap, gpu) = match opened { Ok(v) => { let _ = tx.send(Ok(())); v } Err(e) => { let _ = tx.send(Err(e)); return; } };
            let (timer, mut rb, mut next) = (win::Timer::new(), Readback::default(), Instant::now());
            while !s.stop.load(Ordering::SeqCst) && !cap.closed() {
                let mut f = None;
                while let Some(n) = cap.next() { f = Some(n); }
                if let Some(f) = f {
                    match rb.read(&gpu, &f) { Ok(i) => *s.newest.lock().unwrap_or_else(|e| e.into_inner()) = Some(i), Err(e) => { log::warn!("live view: {e:#}"); if gpu.lost().is_some() { break; } } }
                }
                next = (next + every).max(Instant::now());
                timer.sleep(((next - Instant::now()).as_nanos() / 100) as i64);
            }
            s.ended.store(true, Ordering::SeqCst);
        })?;
        let v = Self { state, thread: Some(thread) };
        rx.recv_timeout(Duration::from_secs(5)).map_err(|_| anyhow!("The live view did not start"))??;
        Ok(v)
    }
    /// Newest frame since the last call.
    pub fn latest(&mut self) -> Option<Image> { self.state.newest.lock().unwrap_or_else(|e| e.into_inner()).take() }
    /// The window closed or the display went away.
    pub fn ended(&self) -> bool { self.state.ended.load(Ordering::SeqCst) }
}
impl Drop for LiveView {
    fn drop(&mut self) {
        self.state.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() { crate::join_within(t, Duration::from_secs(2)); }
    }
}
