//! Demo scripts: what to do, in order. Plain JSON, so people and AI agents can write them.
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Deserializer, Serialize};
use std::path::{Path, PathBuf};

/// Where to act. `text` matches visible text/accessible name; `selector` is CSS (web) or automation id (apps).
/// `x`,`y` alone are a point in the picture (0..1). Together with `text`/`selector` they are a point inside that element.
/// In JSON a bare string means `{"text": ...}`.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Locator {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selector: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub x: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub y: Option<f32>,
}
impl<'de> Deserialize<'de> for Locator {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize, Default)]
        #[serde(default, deny_unknown_fields)]
        struct Full { selector: Option<String>, text: Option<String>, x: Option<f32>, y: Option<f32> }
        match serde_json::Value::deserialize(d)? {
            serde_json::Value::String(s) => Ok(Locator::text(&s)),
            v => serde_json::from_value::<Full>(v).map(|f| Locator { selector: f.selector, text: f.text, x: f.x, y: f.y }).map_err(serde::de::Error::custom),
        }
    }
}
impl Locator {
    pub fn text(s: &str) -> Self { Locator { text: Some(s.into()), ..Default::default() } }
    pub fn css(s: &str) -> Self { Locator { selector: Some(s.into()), ..Default::default() } }
    pub fn at(x: f32, y: f32) -> Self { Locator { x: Some(x), y: Some(y), ..Default::default() } }
    /// Short human description for progress lines and errors.
    pub fn describe(&self) -> String {
        match (&self.text, &self.selector, self.x, self.y) {
            (Some(t), ..) => format!("\"{t}\""),
            (_, Some(s), ..) => s.clone(),
            (_, _, Some(x), Some(y)) => format!("({x:.2}, {y:.2})"),
            _ => "nothing".into(),
        }
    }
    fn check(&self) -> Result<()> {
        if self.text.is_none() && self.selector.is_none() {
            let (Some(x), Some(y)) = (self.x, self.y) else { bail!("a target needs `text`, `selector`, or both `x` and `y`") };
            if !(0.0..=1.0).contains(&x) || !(0.0..=1.0).contains(&y) { bail!("`x` and `y` go from 0 (left/top) to 1 (right/bottom), got {x}, {y}"); }
        }
        if self.text.as_deref().is_some_and(|t| t.trim().is_empty()) { bail!("`text` is empty"); }
        Ok(())
    }
}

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
impl Step {
    pub fn describe(&self) -> String {
        match self {
            Step::Goto { url } => format!("go to {url}"),
            Step::Move { to } => format!("move to {}", to.describe()),
            Step::Click { on, right, double } => format!("{}click {}", if *right { "right-" } else if *double { "double-" } else { "" }, on.describe()),
            Step::Drag { from, to } => format!("drag {} to {}", from.describe(), to.describe()),
            Step::Type { text, into, .. } => {
                let n = text.chars().count();
                match into { Some(l) => format!("type {n} characters into {}", l.describe()), None => format!("type {n} characters") }
            }
            Step::Keys { keys } => format!("press {}", keys.join("+")),
            Step::Scroll { on, dy } => format!("scroll {}{}", if *dy < 0.0 { "up" } else { "down" }, on.as_ref().map(|l| format!(" on {}", l.describe())).unwrap_or_default()),
            Step::Wait { seconds } => format!("wait {seconds} s"),
            Step::WaitFor { target, .. } => format!("wait for {}", target.describe()),
            Step::Say { text, .. } => format!("say \"{text}\""),
            Step::Zoom { on, scale, .. } => format!("zoom {scale}x on {}", on.describe()),
        }
    }
    fn check(&self) -> Result<()> {
        let secs = |s: f64, max: f64| if s.is_finite() && (0.0..=max).contains(&s) { Ok(()) } else { bail!("`seconds` must be between 0 and {max}, got {s}") };
        match self {
            Step::Goto { url } if url.trim().is_empty() => bail!("`url` is empty"),
            Step::Goto { .. } => Ok(()),
            Step::Move { to } => to.check(),
            Step::Click { on, .. } => on.check(),
            Step::Drag { from, to } => from.check().and(to.check()),
            Step::Type { into, cps, .. } => {
                if cps.is_some_and(|c| !(0.5..=200.0).contains(&c)) { bail!("`cps` is characters per second, 0.5 to 200"); }
                into.as_ref().map_or(Ok(()), |l| l.check())
            }
            Step::Keys { keys } => crate::keys::parse(keys).map(|_| ()),
            Step::Scroll { on, dy } => {
                if !dy.is_finite() || dy.abs() > 200.0 { bail!("`dy` is wheel notches (3 is a small scroll, negative is up), got {dy}"); }
                on.as_ref().map_or(Ok(()), |l| l.check())
            }
            Step::Wait { seconds } => secs(*seconds, 600.0),
            Step::WaitFor { target, timeout } => target.check().and(secs(timeout.unwrap_or(1.0), 600.0)),
            Step::Say { text, seconds } => { if text.trim().is_empty() { bail!("`text` is empty"); } secs(*seconds, 120.0) }
            Step::Zoom { on, scale, seconds } => {
                if !(1.0..=8.0).contains(scale) { bail!("`scale` must be between 1 and 8, got {scale}"); }
                on.check().and(secs(*seconds, 120.0))
            }
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Script { pub name: String, pub url: Option<String>, pub app: Option<String>, pub args: Vec<String>, pub width: Option<u32>, pub height: Option<u32>, pub steps: Vec<Step> }

const FIELDS: [&str; 7] = ["name", "url", "app", "args", "width", "height", "steps"];
const VERBS: [&str; 11] = ["goto", "move", "click", "drag", "type", "keys", "scroll", "wait", "wait_for", "say", "zoom"];

impl Script {
    /// Parses and checks a script. Errors name the step.
    pub fn parse(json: &str) -> Result<Script> {
        Self::from_value(serde_json::from_str(json.trim_start_matches('\u{feff}')).context("The script is not valid JSON")?)
    }
    pub fn from_value(v: serde_json::Value) -> Result<Script> {
        let serde_json::Value::Object(mut map) = v else { bail!("A script is a JSON object with `url` or `app`, and `steps`") };
        if let Some(k) = map.keys().find(|k| !FIELDS.contains(&k.as_str()) && !k.starts_with(['$', '_'])) {
            bail!("Unknown field `{k}`. A script has: {}", FIELDS.join(", "));
        }
        let steps = match map.remove("steps") { None => vec![], Some(serde_json::Value::Array(a)) => a, Some(_) => bail!("`steps` must be a list") };
        let mut script: Script = serde_json::from_value(map.into()).context("The script's settings are wrong")?;
        for (i, v) in steps.into_iter().enumerate() {
            let verb = v.get("do").and_then(|d| d.as_str()).unwrap_or("").to_string();
            if !VERBS.contains(&verb.as_str()) {
                bail!("Step {}: `do` must be one of {}{}", i + 1, VERBS.join(", "), if verb.is_empty() { String::new() } else { format!(" (got `{verb}`)") });
            }
            let step: Step = serde_json::from_value(v).with_context(|| format!("Step {} ({verb})", i + 1))?;
            step.check().with_context(|| format!("Step {} ({})", i + 1, step.describe()))?;
            script.steps.push(step);
        }
        if script.url.is_some() && script.app.is_some() { bail!("Give `url` or `app`, not both"); }
        if script.width.is_some_and(|w| !(200..=7680).contains(&w)) || script.height.is_some_and(|h| !(150..=4320).contains(&h)) { bail!("`width`/`height` are out of range"); }
        Ok(script)
    }
    /// Reads a script file. Relative `url` (a local page) and `app` paths are resolved against the file's folder.
    pub fn load(file: &Path) -> Result<Script> {
        let text = std::fs::read_to_string(file).with_context(|| format!("Could not read {}", file.display()))?;
        let mut s = Self::parse(&text).with_context(|| file.display().to_string())?;
        let base = std::path::absolute(file)?.parent().map(PathBuf::from).unwrap_or_default();
        let local = |v: &mut String| { let p = base.join(&*v); if !v.contains("://") && p.is_file() { *v = p.to_string_lossy().into_owned(); } };
        s.url.iter_mut().for_each(local);
        s.app.iter_mut().for_each(local);
        for step in &mut s.steps { if let Step::Goto { url } = step { local(url); } }
        if s.name.is_empty() { s.name = file.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(); }
        Ok(s)
    }
}

/// `example.com` → https, `localhost:3000` → http, a local file → file://. Other URLs pass through.
pub fn normalise_url(s: &str) -> Result<String> {
    let s = s.trim();
    if s.is_empty() { bail!("The URL is empty"); }
    let lower = s.to_lowercase();
    if ["http://", "https://", "file://", "about:", "data:", "chrome://"].iter().any(|p| lower.starts_with(p)) { return Ok(s.into()); }
    let p = Path::new(s);
    if p.is_file() { return Ok(file_url(&std::path::absolute(p)?)); }
    if p.is_absolute() { bail!("There is no file at {s}"); }
    if lower.contains("://") || lower.starts_with("javascript:") { bail!("Only http, https and file addresses can be opened, not {s}"); }
    let host = lower.split(['/', ':', '?']).next().unwrap_or("");
    let local = host == "localhost" || host.ends_with(".localhost") || host.parse::<std::net::Ipv4Addr>().is_ok();
    Ok(format!("{}://{s}", if local { "http" } else { "https" }))
}
fn file_url(p: &Path) -> String {
    let mut out = String::from("file:///");
    for b in p.to_string_lossy().replace('\\', "/").trim_start_matches("//?/").bytes() {
        if b.is_ascii_alphanumeric() || b"/:._-~()".contains(&b) { out.push(b as char) } else { out.push_str(&format!("%{b:02X}")) }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_step_parses() {
        let s = Script::parse(r##"{"name":"t","url":"a.test","width":1280,"height":720,"steps":[
            {"do":"goto","url":"b.test"},{"do":"move","to":"Pricing"},{"do":"click","on":{"selector":"#go"},"double":true},
            {"do":"drag","from":{"x":0.1,"y":0.2},"to":"Done"},{"do":"type","text":"hi","into":"Name","cps":20},{"do":"keys","keys":["Ctrl","S"]},
            {"do":"scroll","dy":3},{"do":"wait","seconds":1},{"do":"wait_for","target":"Saved","timeout":5},
            {"do":"say","text":"Hello","seconds":2},{"do":"zoom","on":"Total","scale":2.5,"seconds":3}]}"##).unwrap();
        assert_eq!(s.steps.len(), 11);
        assert!(matches!(&s.steps[1], Step::Move { to } if to.text.as_deref() == Some("Pricing")));
        let back = Script::parse(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(format!("{:?}", back), format!("{:?}", s));
    }
    fn err(j: &str) -> String { format!("{:#}", Script::parse(j).unwrap_err()) }
    #[test]
    fn errors_name_the_step() {
        assert!(err(r#"{"steps":[{"do":"wait","seconds":1},{"do":"clik","on":"x"}]}"#).starts_with("Step 2: `do` must be one of"));
        assert!(err(r#"{"steps":[{"do":"click"}]}"#).contains("Step 1 (click)"));
        assert!(err(r#"{"steps":[{"do":"click","on":{"txt":"x"}}]}"#).contains("txt"));
        assert!(err(r#"{"steps":[{"do":"click","on":{"x":4,"y":1}}]}"#).contains("0 (left/top)"));
        assert!(err(r#"{"steps":[{"do":"keys","keys":["Ctrl","Blorp"]}]}"#).contains("Blorp"));
        assert!(err(r#"{"stepz":[]}"#).contains("stepz"));
        assert!(err(r#"{"url":"a","app":"b"}"#).contains("not both"));
    }
    #[test]
    fn urls() {
        assert_eq!(normalise_url("example.com/a").unwrap(), "https://example.com/a");
        assert_eq!(normalise_url("localhost:3000").unwrap(), "http://localhost:3000");
        assert_eq!(normalise_url("127.0.0.1:80/x").unwrap(), "http://127.0.0.1:80/x");
        assert_eq!(normalise_url("HTTPS://x.y").unwrap(), "HTTPS://x.y");
        assert!(normalise_url("javascript:alert(1)").is_err());
        assert!(normalise_url("C:\\nope\\missing.html").is_err());
        assert_eq!(file_url(Path::new("C:\\a b\\ü.html")), "file:///C:/a%20b/%C3%BC.html");
    }
}
