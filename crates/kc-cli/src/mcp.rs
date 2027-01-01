//! MCP server over stdin/stdout, so AI agents can record product videos. Everything stays on this computer.
use crate::demo::{self, DemoOptions, Output};
use anyhow::{bail, Context, Result};
use kc_studio::Script;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

const VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

fn write(v: &Value) { let mut o = std::io::stdout().lock(); let _ = writeln!(o, "{v}"); let _ = o.flush(); }

pub fn script_schema() -> Value { serde_json::from_str(include_str!("script.schema.json")).expect("schema is valid JSON") }

fn tools() -> Value {
    let mut demo = script_schema();
    let defs = demo["$defs"].take();
    demo.as_object_mut().unwrap().remove("$defs");
    let output = json!({
        "out": {"type": "string", "description": "Absolute path of the video to write"},
        "format": {"type": "string", "enum": demo::FORMATS.map(|f| f.0), "description": "Default mp4. webm has a transparent background"},
        "size": {"type": "integer", "description": "Shorter side in px: 720, 1080, 1440, 2160. Default 1080"},
        "fps": {"type": "integer", "description": "Default 60"},
        "overwrite": {"type": "boolean", "description": "Replace `out` if it exists. Default false"}
    });
    let with = |extra: Value| { let mut p = output.clone(); for (k, v) in extra.as_object().unwrap() { p[k] = v.clone(); } p };
    json!([
        {"name": "list_sources", "description": "Lists the screens and open windows on this computer that can be recorded.", "inputSchema": {"type": "object", "properties": {}}, "annotations": {"readOnlyHint": true}},
        {"name": "list_elements", "description": "Opens a website, local HTML file or program in a private off-screen copy and lists its buttons, links and fields with the text and selectors to use in a demo script, plus a screenshot. Give `steps` to get to a later screen first (for example to open a dialog). Call this before writing a script.",
         "inputSchema": {"type": "object", "required": ["target"], "$defs": defs, "properties": {
            "target": {"type": "string", "description": "URL, absolute path of an HTML file, or program"},
            "steps": {"type": "array", "items": {"$ref": "#/$defs/step"}}, "width": {"type": "integer"}, "height": {"type": "integer"},
            "screenshot": {"type": "boolean", "description": "Default true"}}}},
        {"name": "record_demo", "description": "Records a polished product video: opens the script's website or program in a private off-screen copy, acts out the steps with natural cursor movement, zooms in on clicks and typing, adds captions, and writes a video plus an editable Kustcast project. Takes about as long as the demo itself plus the export. The user's mouse, keyboard and windows are not used. If a step fails, the error names it and lists the closest elements.",
         "inputSchema": {"type": "object", "required": ["script", "out"], "$defs": defs, "properties": with(json!({"script": demo, "auto_zoom": {"type": "boolean", "description": "Default true"}}))}},
        {"name": "export_project", "description": "Renders an existing Kustcast project folder to a video.",
         "inputSchema": {"type": "object", "required": ["project"], "properties": with(json!({"project": {"type": "string", "description": "Absolute path of the .kustcast folder"}, "srt": {"type": "boolean", "description": "Also write subtitles beside the video"}}))}}
    ])
}

fn path(v: &Value, key: &str) -> Result<PathBuf> {
    let p = PathBuf::from(v[key].as_str().with_context(|| format!("`{key}` is missing"))?);
    if !p.is_absolute() { bail!("`{key}` must be an absolute path, got {}", p.display()); }
    Ok(p)
}
fn output(a: &Value) -> Result<Output> {
    let d = Output::default();
    let n = |k: &str, d: u32, lo: u64, hi: u64| match a.get(k).filter(|v| !v.is_null()) { None => Ok(d), Some(v) => v.as_u64().filter(|v| (lo..=hi).contains(v)).map(|v| v as u32).with_context(|| format!("`{k}` must be a whole number from {lo} to {hi}")) };
    Ok(Output { format: demo::format(a["format"].as_str().unwrap_or("mp4"))?, size: n("size", d.size, 144, 4320)?, fps: n("fps", d.fps, 1, 120)?, srt: a["srt"] == true, overwrite: a["overwrite"] == true, ..d })
}

fn call(name: &str, a: &Value, cancel: &Arc<AtomicBool>, progress: demo::Progress) -> Result<Value> {
    let text = |v: &Value| json!({"content": [{"type": "text", "text": serde_json::to_string_pretty(v).unwrap_or_default()}], "structuredContent": v});
    match name {
        "list_sources" => Ok(text(&json!({"sources": demo::sources()?}))),
        "list_elements" => {
            let mut s = demo::target_script(a["target"].as_str().context("`target` is missing")?);
            s.width = a["width"].as_u64().map(|v| v as u32);
            s.height = a["height"].as_u64().map(|v| v as u32);
            if let Some(steps) = a.get("steps").filter(|s| !s.is_null()) { s.steps = Script::from_value(json!({"steps": steps}))?.steps; }
            let l = demo::look(&s, a["screenshot"] != false, cancel, progress)?;
            let mut r = text(&json!({"elements": l.elements}));
            if let Some(p) = l.picture { r["content"].as_array_mut().unwrap().push(json!({"type": "image", "mimeType": "image/png", "data": base64(&p)})); }
            Ok(r)
        }
        "record_demo" => {
            // Some clients send nested objects as a string.
            let script = match &a["script"] { Value::String(s) => Script::parse(s)?, Value::Null => bail!("`script` is missing"), v => Script::from_value(v.clone())? };
            let o = DemoOptions { out: path(a, "out")?, project: None, export: true, auto_zoom: a["auto_zoom"] != false, visible: false, own_profile: false, record_fps: 60, output: output(a)? };
            Ok(text(&demo::demo(&script, &o, cancel, progress)?))
        }
        "export_project" => {
            let out = if a["out"].is_null() { None } else { Some(path(a, "out")?) };
            Ok(text(&demo::export_project(&path(a, "project")?, out.as_deref(), &output(a)?, cancel, progress)?))
        }
        _ => bail!("Unknown tool {name}"),
    }
}

/// Answer to one message; None for notifications and for tool calls, which answer later.
fn answer(m: &Value) -> Option<Value> {
    let id = m.get("id").filter(|i| !i.is_null())?;
    let ok = |r: Value| Some(json!({"jsonrpc": "2.0", "id": id, "result": r}));
    match m["method"].as_str() {
        Some("initialize") => {
            let asked = m["params"]["protocolVersion"].as_str().unwrap_or("");
            let version = VERSIONS.iter().find(|v| **v == asked).unwrap_or(&VERSIONS[0]);
            ok(json!({"protocolVersion": version, "capabilities": {"tools": {}}, "serverInfo": {"name": "kustcast", "title": "Kustcast", "version": env!("CARGO_PKG_VERSION")},
                "instructions": "Records product demo videos on this computer. Use list_elements to learn what a page or program offers, then record_demo with a script. Keep demos short: one idea, 10 to 40 seconds, a caption for each part."}))
        }
        Some("ping") => ok(json!({})),
        Some("tools/list") => ok(json!({"tools": tools()})),
        Some(other) => Some(json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": format!("Method not found: {other}")}})),
        None => None, // an answer to us; we ask nothing
    }
}

pub fn serve() -> Result<()> {
    // Calls run one at a time: each may use the GPU and a whole browser.
    let turn = Arc::new(Mutex::new(()));
    let running: Arc<Mutex<HashMap<String, Arc<AtomicBool>>>> = Default::default();
    let mut threads = vec![];
    for line in std::io::stdin().lock().lines() {
        let line = line?;
        if line.trim().is_empty() { continue; }
        let Ok(m) = serde_json::from_str::<Value>(&line) else { write(&json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": "Not valid JSON"}})); continue };
        if m["method"] == "notifications/cancelled" {
            if let Some(c) = running.lock().unwrap().get(&m["params"]["requestId"].to_string()) { c.store(true, Relaxed); }
            continue;
        }
        if m["method"] != "tools/call" || m["id"].is_null() { if let Some(r) = answer(&m) { write(&r); } continue; }
        let (key, cancel) = (m["id"].to_string(), Arc::new(AtomicBool::new(false)));
        running.lock().unwrap().insert(key.clone(), cancel.clone());
        let (turn, running) = (turn.clone(), running.clone());
        threads.retain(|t: &std::thread::JoinHandle<()>| !t.is_finished());
        threads.push(std::thread::spawn(move || {
            let _turn = turn.lock().unwrap_or_else(|e| e.into_inner());
            let token = m["params"]["_meta"]["progressToken"].clone();
            let (mut sent, mut last) = (0u64, std::time::Instant::now() - std::time::Duration::from_secs(1));
            let mut progress = |what: &str, _: Option<f32>| {
                if token.is_null() || last.elapsed().as_millis() < 250 { return; }
                last = std::time::Instant::now();
                sent += 1;
                write(&json!({"jsonrpc": "2.0", "method": "notifications/progress", "params": {"progressToken": token, "progress": sent, "message": what}}));
            };
            let empty = json!({});
            let args = m["params"].get("arguments").unwrap_or(&empty);
            let r = demo::stop_requested(&cancel).and_then(|_| call(m["params"]["name"].as_str().unwrap_or(""), args, &cancel, &mut progress));
            running.lock().unwrap().remove(&key);
            // A cancelled request gets no answer, by the protocol.
            if cancel.load(Relaxed) { return; }
            let r = r.unwrap_or_else(|e| json!({"content": [{"type": "text", "text": format!("{e:#}")}], "isError": true}));
            write(&json!({"jsonrpc": "2.0", "id": m["id"], "result": r}));
        }));
    }
    // The client left: stop what is running and let it clean up.
    for c in running.lock().unwrap().values() { c.store(true, Relaxed); }
    for t in threads { let _ = t.join(); }
    Ok(())
}

fn base64(b: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(b.len() * 4 / 3 + 4);
    for c in b.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 { out.push(if i <= c.len() { T[(n >> (18 - 6 * i)) as usize & 63] as char } else { '=' }); }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn base64_padding() { assert_eq!((base64(b"M"), base64(b"Ma"), base64(b"Man")), ("TQ==".into(), "TWE=".into(), "TWFu".into())); }
    #[test]
    fn handshake_and_list() {
        let r = answer(&json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-03-26"}})).unwrap();
        assert_eq!(r["result"]["protocolVersion"], "2025-03-26");
        let r = answer(&json!({"id": "a", "method": "tools/list"})).unwrap();
        let names: Vec<_> = r["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect();
        assert_eq!(names, ["list_sources", "list_elements", "record_demo", "export_project"]);
        assert!(answer(&json!({"method": "notifications/initialized"})).is_none());
        assert_eq!(answer(&json!({"id": 2, "method": "nope"})).unwrap()["error"]["code"], -32601);
    }
    #[test]
    fn arguments_are_checked() {
        let c = Arc::new(AtomicBool::new(false));
        let e = |n: &str, a: Value| format!("{:#}", call(n, &a, &c, &mut |_, _| {}).unwrap_err());
        assert!(e("record_demo", json!({"script": {"url": "a.b", "steps": []}, "out": "x.mp4"})).contains("absolute"));
        assert!(e("record_demo", json!({"out": "C:\\x.mp4"})).contains("script"));
        assert!(e("export_project", json!({"project": "C:\\none.kustcast", "fps": 9000})).contains("fps"));
    }
    #[test]
    fn guide_example_is_a_valid_script() {
        let g = include_str!("guide.txt");
        let json = &g[g.find("  {\n").unwrap()..g.find("\nSETTINGS").unwrap()];
        assert_eq!(Script::parse(json).unwrap().steps.len(), 7);
    }
}
