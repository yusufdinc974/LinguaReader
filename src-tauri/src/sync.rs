// Phone sync over the local network (port of electron/sync_server.ts).
//
// The desktop shows a QR code with its address and a one-time pairing token;
// the phone uploads its data, then downloads the desktop's. The server:
//  - uses a 128-bit random token (sent as "pin" in the QR and the x-auth-pin
//    header, which is what the phone app reads and sends);
//  - locks out an address after a few wrong tokens, and shuts down after too
//    many wrong tokens overall;
//  - stops by itself after one complete sync, or after 10 minutes;
//  - listens only on the LAN address shown in the QR code;
//  - caps request bodies, and never sends secrets (backup::export_all).
//
// Traffic is plain HTTP on the local network; the token only lives while the
// pairing screen is open.

use crate::AppState;
use base64::Engine as _;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::Read;
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, State};

pub const SYNC_PROTOCOL_VERSION: i64 = 1;
const MAX_BODY_BYTES: u64 = 32 * 1024 * 1024;
const LIFETIME: Duration = Duration::from_secs(10 * 60);
const MAX_FAILS_PER_ADDRESS: u32 = 5;
const MAX_FAILS_TOTAL: u32 = 20;

/// The address other devices on the LAN can reach: private IPv4 first.
pub fn lan_address(candidates: &[std::net::Ipv4Addr]) -> String {
    let usable: Vec<_> = candidates.iter().filter(|a| !a.is_loopback() && !a.is_link_local()).collect();
    usable.iter().find(|a| a.is_private()).or(usable.first()).map(|a| a.to_string()).unwrap_or_else(|| "127.0.0.1".into())
}

fn system_lan_address() -> String {
    let addrs: Vec<std::net::Ipv4Addr> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|i| match i.ip() {
            IpAddr::V4(v4) => Some(v4),
            _ => None,
        })
        .collect();
    lan_address(&addrs)
}

pub fn tokens_match(given: Option<&str>, expected: &str) -> bool {
    let Some(given) = given else { return false };
    if expected.is_empty() || given.len() != expected.len() {
        return false;
    }
    given.bytes().zip(expected.bytes()).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0
}

/// What the server needs from the app; swapped for fakes in tests.
pub struct Hooks {
    pub export: Box<dyn Fn() -> Result<Value, String> + Send>,
    pub import: Box<dyn Fn(Value) -> Value + Send>,
    pub status: Box<dyn Fn(&str, &str) + Send>,
    pub stopped: Box<dyn Fn() + Send>,
}

pub struct Running {
    stop: Arc<AtomicBool>,
    /// The listening thread holds the only strong reference: the port closes when it ends.
    server: std::sync::Weak<tiny_http::Server>,
}

impl Running {
    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(s) = self.server.upgrade() {
            s.unblock();
        }
    }
}

struct HttpError(u16, &'static str);

struct Session {
    token: String,
    fails_by_address: HashMap<IpAddr, u32>,
    fails_total: u32,
    uploaded: bool,
    stop_at: Option<Instant>,
}

impl Session {
    fn authorize(&mut self, req: &tiny_http::Request, hooks: &Hooks) -> Result<(), HttpError> {
        let addr = req.remote_addr().map(|a| a.ip()).unwrap_or(IpAddr::from([0, 0, 0, 0]));
        if self.fails_by_address.get(&addr).copied().unwrap_or(0) >= MAX_FAILS_PER_ADDRESS {
            return Err(HttpError(429, "Too many attempts"));
        }
        let header = |name: &'static str| req.headers().iter().find(|h| h.field.equiv(name)).map(|h| h.value.as_str().to_string());
        let given = header("x-auth-pin").or_else(|| {
            header("authorization").map(|v| {
                let lower = v.to_ascii_lowercase();
                if lower.starts_with("bearer") && v[6..].starts_with(char::is_whitespace) {
                    v["bearer".len()..].trim_start().to_string()
                } else {
                    v
                }
            })
        });
        if tokens_match(given.as_deref(), &self.token) {
            return Ok(());
        }
        *self.fails_by_address.entry(addr).or_insert(0) += 1;
        self.fails_total += 1;
        log::warn!("[sync] Rejected a request with a wrong pairing code ({} so far)", self.fails_total);
        if self.fails_total >= MAX_FAILS_TOTAL {
            (hooks.status)("stopped", "Phone sync stopped after too many wrong pairing attempts.");
            self.stop_at = Some(Instant::now());
        }
        Err(HttpError(401, "Invalid PIN"))
    }

    fn read_json(req: &mut tiny_http::Request) -> Result<Value, HttpError> {
        let json_type = req
            .headers()
            .iter()
            .find(|h| h.field.equiv("content-type"))
            .map(|h| h.value.as_str().to_ascii_lowercase().starts_with("application/json"))
            .unwrap_or(false);
        if !json_type {
            return Err(HttpError(415, "Expected JSON"));
        }
        if req.body_length().unwrap_or(0) as u64 > MAX_BODY_BYTES {
            return Err(HttpError(413, "Too large"));
        }
        let mut body = Vec::new();
        req.as_reader().take(MAX_BODY_BYTES + 1).read_to_end(&mut body).map_err(|_| HttpError(400, "Invalid JSON"))?;
        if body.len() as u64 > MAX_BODY_BYTES {
            return Err(HttpError(413, "Too large"));
        }
        serde_json::from_slice(&body).map_err(|_| HttpError(400, "Invalid JSON"))
    }

    fn route(&mut self, req: &mut tiny_http::Request, hooks: &Hooks) -> Result<Value, HttpError> {
        self.authorize(req, hooks)?;
        let url = req.url().split('?').next().unwrap_or("").to_string();
        match (req.method(), url.as_str()) {
            (tiny_http::Method::Get, "/sync/handshake") => Ok(json!({ "message": "LinguaReader Desktop", "version": SYNC_PROTOCOL_VERSION })),
            (tiny_http::Method::Post, "/sync/upload") => {
                (hooks.status)("uploading", "Receiving data from phone…");
                let data = Self::read_json(req)?;
                let result = (hooks.import)(data);
                self.uploaded = true;
                Ok(result)
            }
            (tiny_http::Method::Get, "/sync/download") => {
                (hooks.status)("downloading", "Sending data to phone…");
                let data = (hooks.export)().map_err(|e| {
                    log::error!("[sync] Export failed: {e}");
                    (hooks.status)("error", "Sync failed");
                    HttpError(500, "Sync failed")
                })?;
                if self.uploaded {
                    // The phone uploads first, then downloads: this was the last step.
                    (hooks.status)("completed", "Sync complete");
                    self.stop_at = Some(Instant::now() + Duration::from_secs(1));
                }
                Ok(data)
            }
            _ => Err(HttpError(404, "Not found")),
        }
    }
}

fn respond(req: tiny_http::Request, code: u16, body: &Value, close: bool) {
    let mut res = tiny_http::Response::from_string(body.to_string())
        .with_status_code(code)
        .with_header(tiny_http::Header::from_bytes("Content-Type", "application/json; charset=utf-8").unwrap());
    if code == 200 {
        res.add_header(tiny_http::Header::from_bytes("Cache-Control", "no-store").unwrap());
    }
    if close {
        res.add_header(tiny_http::Header::from_bytes("Connection", "close").unwrap());
    }
    let _ = req.respond(res);
}

/// Starts listening on `host`; returns the handle and what the QR code shows.
pub fn start(host: &str, hooks: Hooks) -> Result<(Running, Value), String> {
    let server = Arc::new(tiny_http::Server::http((host, 0)).map_err(|e| e.to_string())?);
    let port = server.server_addr().to_ip().map(|a| a.port()).ok_or("Failed to get server port")?;
    let mut token_bytes = [0u8; 16];
    rand::Rng::fill(&mut rand::rng(), &mut token_bytes);
    let token = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(token_bytes);
    let stop = Arc::new(AtomicBool::new(false));
    let weak = Arc::downgrade(&server);
    let (s2, stop2) = (server, stop.clone());
    let mut session = Session { token: token.clone(), fails_by_address: HashMap::new(), fails_total: 0, uploaded: false, stop_at: None };
    std::thread::spawn(move || {
        let started = Instant::now();
        let mut self_stopped = false;
        loop {
            if stop2.load(Ordering::SeqCst) {
                break;
            }
            if session.stop_at.is_some_and(|t| Instant::now() >= t) {
                self_stopped = true;
                break;
            }
            if started.elapsed() >= LIFETIME {
                (hooks.status)("stopped", "The pairing code expired. Show a new one to sync.");
                self_stopped = true;
                break;
            }
            let mut req = match s2.recv_timeout(Duration::from_millis(250)) {
                Ok(Some(r)) => r,
                Ok(None) => continue,
                Err(_) => break,
            };
            match session.route(&mut req, &hooks) {
                Ok(body) => respond(req, 200, &body, false),
                // Generic messages only: no SQL errors or stack traces to the network.
                Err(HttpError(code, msg)) => respond(req, code, &json!({ "error": msg }), true),
            }
        }
        session.token.clear();
        drop(s2);
        if self_stopped && !stop2.load(Ordering::SeqCst) {
            (hooks.stopped)();
        }
    });
    let conn = format!(r#"{{"ip":"{host}","port":{port},"pin":"{token}"}}"#);
    let qr = qrcode::QrCode::with_error_correction_level(conn.as_bytes(), qrcode::EcLevel::M).map_err(|e| e.to_string())?;
    let svg = qr.render::<qrcode::render::svg::Color>().min_dimensions(132, 132).quiet_zone(true).build();
    let qr_data_url = format!("data:image/svg+xml;base64,{}", base64::engine::general_purpose::STANDARD.encode(svg));
    log::info!("[sync] Listening on {host}:{port}");
    Ok((Running { stop, server: weak }, json!({ "ip": host, "port": port, "pin": token, "qrDataURL": qr_data_url })))
}

// ---------------------------------------------------------------- commands

#[tauri::command]
pub fn start_sync_server(app: AppHandle, state: State<'_, AppState>) -> Value {
    if let Some(old) = state.sync.lock().unwrap().take() {
        old.stop();
    }
    let (a1, a2, a3, a4) = (app.clone(), app.clone(), app.clone(), app.clone());
    let hooks = Hooks {
        export: Box::new(move || crate::backup::export_all(&a1.state::<AppState>().db.lock().unwrap()).map_err(|e| e.to_string())),
        import: Box::new(move |data| {
            let result = crate::backup::import(&a2.state::<AppState>().db.lock().unwrap(), &data);
            if result["success"].as_bool() == Some(true) {
                let _ = a2.emit("data-updated", ());
            }
            result
        }),
        status: Box::new(move |status, message| {
            let _ = a3.emit("sync-status", json!({ "status": status, "message": message }));
        }),
        stopped: Box::new(move || {
            a4.state::<AppState>().sync.lock().unwrap().take();
        }),
    };
    match start(&system_lan_address(), hooks) {
        Ok((running, info)) => {
            *state.sync.lock().unwrap() = Some(running);
            json!({ "success": true, "info": info })
        }
        Err(e) => {
            log::error!("Failed to start sync server: {e}");
            json!({ "success": false, "error": e })
        }
    }
}

#[tauri::command]
pub fn stop_sync_server(state: State<'_, AppState>) -> Value {
    if let Some(s) = state.sync.lock().unwrap().take() {
        s.stop();
    }
    json!({ "success": true })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::net::TcpStream;
    use std::sync::Mutex;

    fn http(port: u16, req: &str) -> (u16, String) {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.write_all(req.as_bytes()).unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        let code = out[9..12].parse().unwrap();
        let body = out.split("\r\n\r\n").nth(1).unwrap_or("").to_string();
        (code, body)
    }

    #[test]
    fn picks_lan_address() {
        let a = |s: &str| s.parse().unwrap();
        assert_eq!(lan_address(&[a("127.0.0.1"), a("169.254.1.2"), a("8.8.8.8"), a("192.168.1.5")]), "192.168.1.5");
        assert_eq!(lan_address(&[a("8.8.8.8")]), "8.8.8.8");
        assert_eq!(lan_address(&[]), "127.0.0.1");
        assert!(tokens_match(Some("abc"), "abc"));
        assert!(!tokens_match(Some("abd"), "abc"));
        assert!(!tokens_match(None, "abc"));
        assert!(!tokens_match(Some(""), ""));
    }

    #[test]
    fn full_sync() {
        let log = Arc::new(Mutex::new(Vec::<String>::new()));
        let (l1, l2, l3) = (log.clone(), log.clone(), log.clone());
        let hooks = Hooks {
            export: Box::new(|| Ok(json!({ "version": 1, "words": [] }))),
            import: Box::new(move |v| {
                l1.lock().unwrap().push(format!("import {}", v["n"]));
                json!({ "success": true })
            }),
            status: Box::new(move |s, _| l2.lock().unwrap().push(s.to_string())),
            stopped: Box::new(move || l3.lock().unwrap().push("stopped".into())),
        };
        let (running, info) = start("127.0.0.1", hooks).unwrap();
        let port = info["port"].as_u64().unwrap() as u16;
        let pin = info["pin"].as_str().unwrap().to_string();
        assert_eq!(pin.len(), 22);
        assert!(info["qrDataURL"].as_str().unwrap().starts_with("data:image/svg+xml;base64,"));

        let (code, _) = http(port, "GET /sync/handshake HTTP/1.1\r\nHost: x\r\nx-auth-pin: wrong\r\nConnection: close\r\n\r\n");
        assert_eq!(code, 401);
        let (code, body) = http(port, &format!("GET /sync/handshake HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer {pin}\r\nConnection: close\r\n\r\n"));
        assert_eq!((code, body.as_str()), (200, r#"{"message":"LinguaReader Desktop","version":1}"#));
        let (code, _) = http(port, &format!("POST /sync/upload HTTP/1.1\r\nHost: x\r\nx-auth-pin: {pin}\r\nContent-Type: text/plain\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"));
        assert_eq!(code, 415);
        let body = r#"{"n":7}"#;
        let (code, res) = http(port, &format!("POST /sync/upload HTTP/1.1\r\nHost: x\r\nx-auth-pin: {pin}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()));
        assert_eq!((code, res.as_str()), (200, r#"{"success":true}"#));
        let (code, res) = http(port, &format!("GET /sync/download HTTP/1.1\r\nHost: x\r\nx-auth-pin: {pin}\r\nConnection: close\r\n\r\n"));
        assert_eq!(code, 200);
        assert!(res.contains(r#""version":1"#));
        // Stops by itself a second after a complete sync (the 415 upload also said "uploading", as in Electron)
        std::thread::sleep(Duration::from_millis(1600));
        assert_eq!(*log.lock().unwrap(), vec!["uploading", "uploading", "import 7", "downloading", "completed", "stopped"]);
        assert!(TcpStream::connect(("127.0.0.1", port)).is_err());
        running.stop();
    }

    #[test]
    fn locks_out_wrong_tokens() {
        let hooks = Hooks {
            export: Box::new(|| Ok(json!({}))),
            import: Box::new(|_| json!({})),
            status: Box::new(|_, _| {}),
            stopped: Box::new(|| {}),
        };
        let (running, info) = start("127.0.0.1", hooks).unwrap();
        let port = info["port"].as_u64().unwrap() as u16;
        let pin = info["pin"].as_str().unwrap().to_string();
        for _ in 0..5 {
            assert_eq!(http(port, "GET /sync/handshake HTTP/1.1\r\nHost: x\r\nx-auth-pin: nope\r\nConnection: close\r\n\r\n").0, 401);
        }
        // Even the right token is refused from this address now
        assert_eq!(http(port, &format!("GET /sync/handshake HTTP/1.1\r\nHost: x\r\nx-auth-pin: {pin}\r\nConnection: close\r\n\r\n")).0, 429);
        running.stop();
    }
}
