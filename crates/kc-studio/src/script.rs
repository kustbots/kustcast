//! Demo scripts: JSON a person or an AI agent can write.
use serde::{Deserialize, Serialize};
/// Where to act. `text` matches visible text/accessible name; `selector` is CSS (web) or automation id (apps).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Locator { pub selector: Option<String>, pub text: Option<String>, pub x: Option<f32>, pub y: Option<f32> }
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Step {
    Goto { url: String },
    Move { to: Locator },
    Click { on: Locator, #[serde(default)] right: bool, #[serde(default)] double: bool },
    Drag { from: Locator, to: Locator },
    Type { text: String, #[serde(default)] into: Option<Locator>, #[serde(default)] cps: Option<f32> },
    Keys { keys: Vec<String> },
    Scroll { #[serde(default)] on: Option<Locator>, dy: f32 },
    Wait { seconds: f64 },
    WaitFor { target: Locator, #[serde(default)] timeout: Option<f64> },
    /// Caption shown from now for `seconds`.
    Say { text: String, seconds: f64 },
    /// Force a zoom here for `seconds`.
    Zoom { on: Locator, scale: f32, seconds: f64 },
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Script { pub name: String, pub url: Option<String>, pub app: Option<String>, pub args: Vec<String>, pub width: Option<u32>, pub height: Option<u32>, pub steps: Vec<Step> }
