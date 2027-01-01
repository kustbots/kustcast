//! Live level of the chosen microphone while the recorder bar is open, so a dead mic shows before recording.
use std::sync::{atomic::{AtomicBool, AtomicU32, Ordering::Relaxed}, Arc};
use windows::{core::PCWSTR, Win32::{Media::Audio::{eCapture, eConsole, Endpoints::IAudioMeterInformation, IAudioClient, IMMDeviceEnumerator, MMDeviceEnumerator, AUDCLNT_SHAREMODE_SHARED}, System::Com::*}};

/// Opens the device, throws the sound away and only reads Windows' own peak meter.
pub struct Monitor { pub id: String, stop: Arc<AtomicBool>, level: Arc<AtomicU32>, failed: Arc<AtomicBool> }
impl Monitor {
    pub fn start(id: &str, wake: impl Fn() + Send + 'static) -> Self {
        let m = Self { id: id.into(), stop: Default::default(), level: Default::default(), failed: Default::default() };
        let (id, stop, level, failed) = (m.id.clone(), m.stop.clone(), m.level.clone(), m.failed.clone());
        let _ = std::thread::Builder::new().name("mic level".into()).spawn(move || if let Err(e) = run(&id, &stop, &level, &wake) { log::warn!("mic level: {e}"); failed.store(true, Relaxed); wake(); });
        m
    }
    pub fn level(&self) -> f32 { f32::from_bits(self.level.load(Relaxed)) }
    pub fn failed(&self) -> bool { self.failed.load(Relaxed) }
}
impl Drop for Monitor { fn drop(&mut self) { self.stop.store(true, Relaxed); } }

fn run(id: &str, stop: &AtomicBool, level: &AtomicU32, wake: &dyn Fn()) -> windows::core::Result<()> {
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let dev = if id == "default" { en.GetDefaultAudioEndpoint(eCapture, eConsole)? } else { let w = crate::platform::wide(id); en.GetDevice(PCWSTR(w.as_ptr()))? };
        let c: IAudioClient = dev.Activate(CLSCTX_ALL, None)?;
        let f = c.GetMixFormat()?;
        let r = c.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 2_000_000, 0, f, None);
        CoTaskMemFree(Some(f as _));
        r?;
        let meter: IAudioMeterInformation = dev.Activate(CLSCTX_ALL, None)?;
        // The meter only moves while a stream is open.
        c.Start()?;
        let mut shown = 0.0f32;
        while !stop.load(Relaxed) {
            let now = meter.GetPeakValue()?;
            shown = now.max(shown * 0.82);
            level.store(shown.to_bits(), Relaxed);
            wake();
            std::thread::sleep(std::time::Duration::from_millis(40));
        }
        c.Stop()
    }
}
