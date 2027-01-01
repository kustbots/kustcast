//! User settings in %APPDATA%\Kustcast.
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum ThemePref { System, Dark, Light }

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: ThemePref,
    pub save_dir: PathBuf,
    pub fps: u32,
    pub countdown: u32,
    pub mic: Option<String>,
    pub system_audio: bool,
    pub webcam: Option<String>,
    /// Window recordings: film the window's place on the display, so menus show too.
    pub window_popups: bool,
    /// Start/stop, pause, zoom marker.
    pub hotkeys: [String; 3],
    /// Look applied to new recordings (name), if any.
    pub default_look: Option<String>,
    pub export_dir: Option<PathBuf>,
    pub recent_urls: Vec<String>,
    pub recent_exes: Vec<PathBuf>,
    pub caption_language: String,
    pub timeline_h: f32,
}
impl Default for Settings {
    fn default() -> Self { Self {
        theme: ThemePref::Dark, save_dir: crate::platform::videos_dir().join("Kustcast"), fps: 60, countdown: 3, mic: None, system_audio: true, webcam: None, window_popups: false,
        hotkeys: ["Ctrl+Alt+R".into(), "Ctrl+Alt+P".into(), "Ctrl+Alt+Z".into()], default_look: None, export_dir: None, recent_urls: vec![], recent_exes: vec![],
        caption_language: "en".into(), timeline_h: 268.0,
    } }
}
pub fn dir() -> PathBuf {
    // Tests must never touch the real settings.
    if cfg!(test) { return std::env::temp_dir().join(format!("kc-app-settings-{}", std::process::id())); }
    PathBuf::from(std::env::var_os("APPDATA").unwrap_or_else(|| std::env::temp_dir().into())).join("Kustcast") }
impl Settings {
    pub fn load() -> Self {
        match std::fs::read(dir().join("settings.json")) { Ok(b) => serde_json::from_slice(&b).unwrap_or_else(|e| { log::warn!("settings reset: {e}"); Self::default() }), Err(_) => Self::default() }
    }
    pub fn save(&self) {
        let d = dir();
        let w = || -> anyhow::Result<()> { std::fs::create_dir_all(&d)?; let t = d.join("settings.json.tmp"); std::fs::write(&t, serde_json::to_vec_pretty(self)?)?; std::fs::rename(t, d.join("settings.json"))?; Ok(()) };
        if let Err(e) = w() { log::error!("could not save settings: {e:#}"); }
    }
    pub fn light(&self) -> bool { match self.theme { ThemePref::System => crate::theme::system_light(), ThemePref::Dark => false, ThemePref::Light => true } }
    pub fn parsed_hotkeys(&self) -> [Option<(u32, u32)>; 3] { std::array::from_fn(|i| crate::platform::parse_hotkey(&self.hotkeys[i])) }
}
