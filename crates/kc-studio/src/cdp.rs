//! Small DevTools-protocol client: one socket, replies matched by id, page dialogs answered automatically.
use crate::sandbox::Job;
use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::*};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tungstenite::protocol::{Role, WebSocketConfig};
use tungstenite::{Message, WebSocket};

type Reply = std::result::Result<Value, String>;
type Writer = Arc<Mutex<WebSocket<TcpStream>>>;

pub struct Cdp {
    out: Writer,
    next: Arc<AtomicU64>,
    waiting: Arc<Mutex<HashMap<u64, Sender<Reply>>>>,
    closed: Arc<AtomicBool>,
    session: String,
    target: String,
}
/// An answer that may not have arrived yet.
pub struct Pending(Receiver<Reply>);
impl Pending {
    /// None while still waiting. A failed call gives JSON null.
    pub fn ready(&self) -> Option<Value> {
        match self.0.try_recv() { Ok(r) => Some(r.unwrap_or(Value::Null)), Err(TryRecvError::Empty) => None, Err(_) => Some(Value::Null) }
    }
}

/// A port nobody is using right now, on this computer only.
pub fn free_port() -> Result<u16> { Ok(TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?.local_addr()?.port()) }

/// Process listening on a loopback port.
fn listener_pid(port: u16) -> Option<u32> {
    use windows::Win32::NetworkManagement::IpHelper::*;
    let mut size = 0u32;
    unsafe {
        GetExtendedTcpTable(None, &mut size, false, 2, TCP_TABLE_OWNER_PID_LISTENER, 0);
        let mut buf = vec![0u32; size as usize / 4 + 256];
        size = (buf.len() * 4) as u32;
        if GetExtendedTcpTable(Some(buf.as_mut_ptr() as *mut _), &mut size, false, 2, TCP_TABLE_OWNER_PID_LISTENER, 0) != 0 { return None; }
        let rows = std::slice::from_raw_parts(buf.as_ptr().add(1) as *const MIB_TCPROW_OWNER_PID, buf[0] as usize);
        rows.iter().find(|r| u16::from_be(r.dwLocalPort as u16) == port).map(|r| r.dwOwningPid)
    }
}

fn http_get(port: u16, path: &str) -> Result<Value> {
    let mut s = TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, port)), Duration::from_millis(500))?;
    s.set_read_timeout(Some(Duration::from_secs(3)))?;
    write!(s, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n")?;
    let mut raw = vec![];
    let mut buf = [0u8; 4096];
    loop {
        // The server may keep the connection open, so stop at the announced length.
        let n = match s.read(&mut buf) { Ok(0) => break, Ok(n) => n, Err(_) if !raw.is_empty() => break, Err(e) => return Err(e.into()) };
        raw.extend_from_slice(&buf[..n]);
        let text = String::from_utf8_lossy(&raw);
        if let Some((head, body)) = text.split_once("\r\n\r\n") {
            let len = head.lines().find_map(|l| l.to_lowercase().strip_prefix("content-length:").and_then(|v| v.trim().parse::<usize>().ok()));
            if len.is_some_and(|l| body.len() >= l) { break; }
        }
    }
    let text = String::from_utf8_lossy(&raw);
    Ok(serde_json::from_str(text.split_once("\r\n\r\n").ok_or_else(|| anyhow!("bad answer"))?.1)?)
}

impl Cdp {
    /// Connects to the browser-level endpoint of a process inside `job`.
    pub fn connect(port: u16, job: &Job, wait: Duration) -> Result<Self> {
        let end = Instant::now() + wait;
        let url = loop {
            if let Ok(v) = http_get(port, "/json/version") {
                // Somebody else could have taken the port between choosing and using it.
                if !listener_pid(port).is_some_and(|p| job.contains(p)) { bail!("The debugging port belongs to another program"); }
                break v["webSocketDebuggerUrl"].as_str().context("The app gave no debugging address")?.to_string();
            }
            if job.pids().is_empty() { bail!("The app closed while starting"); }
            if Instant::now() > end { bail!("The app did not open its debugging port"); }
            std::thread::sleep(Duration::from_millis(40));
        };
        let stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port))?;
        stream.set_nodelay(true)?;
        let conf = WebSocketConfig::default().max_message_size(None).max_frame_size(None);
        let (ws, _) = tungstenite::client::client_with_config(url.as_str(), stream, Some(conf)).map_err(|e| anyhow!("DevTools connection failed: {e}"))?;
        let out: Writer = Arc::new(Mutex::new(WebSocket::from_raw_socket(ws.get_ref().try_clone()?, Role::Client, Some(conf))));
        let me = Cdp { out: out.clone(), next: Arc::new(AtomicU64::new(1)), waiting: Default::default(), closed: Default::default(), session: String::new(), target: String::new() };
        let (waiting, closed, next) = (me.waiting.clone(), me.closed.clone(), me.next.clone());
        std::thread::Builder::new().name("studio-cdp".into()).spawn(move || read_loop(ws, out, waiting, closed, next))?;
        Ok(me)
    }
    /// Same socket, speaking to one page.
    pub fn attach(&self, target: &str) -> Result<Cdp> {
        let r = self.call("Target.attachToTarget", json!({"targetId": target, "flatten": true}))?;
        let session = r["sessionId"].as_str().context("no session")?.to_string();
        Ok(Cdp { out: self.out.clone(), next: self.next.clone(), waiting: self.waiting.clone(), closed: self.closed.clone(), session, target: target.into() })
    }
    pub fn target(&self) -> &str { &self.target }
    /// Sends without waiting for the answer.
    pub fn send(&self, method: &str, params: Value) -> Result<Pending> {
        if self.closed.load(Relaxed) { bail!("The app copy has closed"); }
        let id = self.next.fetch_add(1, Relaxed);
        let (tx, rx) = channel();
        self.waiting.lock().unwrap().insert(id, tx);
        let mut m = json!({"id": id, "method": method, "params": params});
        if !self.session.is_empty() { m["sessionId"] = json!(self.session); }
        if let Err(e) = self.out.lock().unwrap().send(Message::text(m.to_string())) {
            self.waiting.lock().unwrap().remove(&id);
            bail!("The app copy has closed ({e})");
        }
        Ok(Pending(rx))
    }
    pub fn call_within(&self, method: &str, params: Value, wait: Duration) -> Result<Value> {
        match self.send(method, params)?.0.recv_timeout(wait) {
            Ok(Ok(v)) => Ok(v),
            Ok(Err(e)) => bail!("{method}: {e}"),
            Err(RecvTimeoutError::Timeout) => bail!("The page stopped responding ({method})"),
            Err(_) => bail!("The app copy has closed"),
        }
    }
    pub fn call(&self, method: &str, params: Value) -> Result<Value> { self.call_within(method, params, Duration::from_secs(15)) }
    /// Runs JavaScript in the page and returns its JSON value.
    pub fn eval(&self, js: &str) -> Result<Value> {
        let r = self.call("Runtime.evaluate", json!({"expression": js, "returnByValue": true, "awaitPromise": true}))?;
        if let Some(e) = r.get("exceptionDetails") { bail!("{}", e["exception"]["description"].as_str().or(e["text"].as_str()).unwrap_or("script error").lines().next().unwrap_or("")); }
        Ok(r["result"]["value"].clone())
    }
}

fn read_loop(mut ws: WebSocket<TcpStream>, out: Writer, waiting: Arc<Mutex<HashMap<u64, Sender<Reply>>>>, closed: Arc<AtomicBool>, next: Arc<AtomicU64>) {
    while let Ok(m) = ws.read() {
        let Message::Text(t) = m else { if m.is_close() { break } else { continue } };
        let Ok(mut v) = serde_json::from_str::<Value>(&t) else { continue };
        if let Some(id) = v["id"].as_u64() {
            let Some(tx) = waiting.lock().unwrap().remove(&id) else { continue };
            let _ = tx.send(match v.get("error") { Some(e) => Err(e["message"].as_str().unwrap_or("failed").to_string()), None => Ok(v["result"].take()) });
        } else if v["method"] == "Page.javascriptDialogOpening" {
            // alert() and confirm() would open a real window and block the page.
            let reply = json!({"id": next.fetch_add(1, Relaxed), "sessionId": v["sessionId"], "method": "Page.handleJavaScriptDialog",
                "params": {"accept": true, "promptText": v["params"]["defaultPrompt"]}});
            let _ = out.lock().unwrap().send(Message::text(reply.to_string()));
        }
    }
    closed.store(true, Relaxed);
    waiting.lock().unwrap().clear();
}
