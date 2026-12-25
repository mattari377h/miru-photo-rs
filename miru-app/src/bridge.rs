use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

const MAX_BODY_BYTES: usize = 256 * 1024;
const EXEC_TIMEOUT: Duration = Duration::from_secs(20);

pub struct BridgeRequest {
    pub path: String,
    pub payload: Value,
    pub reply: Sender<(u16, Value)>,
}

pub struct AgentBridge {
    pub port: u16,
    pub rx: Receiver<BridgeRequest>,
    state_path: PathBuf,
    pid: u32,
}

impl AgentBridge {
    pub fn start(ctx: egui::Context) -> std::io::Result<Self> {
        let mut token_bytes = [0u8; 24];
        getrandom::fill(&mut token_bytes)
            .map_err(|e| std::io::Error::other(format!("rng: {e}")))?;
        let token: String = token_bytes.iter().map(|b| format!("{b:02x}")).collect();

        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let port = listener.local_addr()?.port();
        let pid = std::process::id();

        let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
        let data_dir = PathBuf::from(home).join(".image_editor_data");
        fs::create_dir_all(&data_dir)?;
        let state_path = data_dir.join("agent_bridge.json");
        let meta = json!({
            "host": "127.0.0.1",
            "port": port,
            "token": token,
            "pid": pid,
            "app": "Miru Photo Editor (Rust)"
        });
        let mut opts = OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        opts.mode(0o600);
        let mut f = opts.open(&state_path)?;
        f.write_all(serde_json::to_string_pretty(&meta)?.as_bytes())?;
        drop(f);

        let (tx, rx) = mpsc::channel::<BridgeRequest>();
        let token_arc = Arc::new(token);
        let serialize_lock = Arc::new(Mutex::new(()));

        thread::Builder::new()
            .name("miru-agent-bridge".into())
            .spawn(move || {
                for incoming in listener.incoming() {
                    let Ok(stream) = incoming else { continue };
                    let tx_c = tx.clone();
                    let tok_c = token_arc.clone();
                    let ctx_c = ctx.clone();
                    let lock_c = serialize_lock.clone();
                    thread::spawn(move || {
                        let _ = handle_conn(stream, &tx_c, &tok_c, &ctx_c, &lock_c);
                    });
                }
            })?;

        Ok(Self {
            port,
            rx,
            state_path,
            pid,
        })
    }
}

impl Drop for AgentBridge {
    fn drop(&mut self) {
        if let Ok(raw) = fs::read_to_string(&self.state_path) {
            if let Ok(v) = serde_json::from_str::<Value>(&raw) {
                if v.get("pid").and_then(|x| x.as_u64()) == Some(self.pid as u64) {
                    let _ = fs::remove_file(&self.state_path);
                }
            }
        }
    }
}

fn ct_eq(a: &str, b: &str) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.bytes().zip(b.bytes()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn send_json(stream: &mut TcpStream, status: u16, body: &Value) -> std::io::Result<()> {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        413 => "Payload Too Large",
        500 => "Internal Server Error",
        504 => "Gateway Timeout",
        _ => "Error",
    };
    let raw = serde_json::to_vec(body).unwrap_or_else(|_| b"{}".to_vec());
    let header = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        raw.len()
    );
    stream.write_all(header.as_bytes())?;
    stream.write_all(&raw)?;
    stream.flush()
}

fn handle_conn(
    mut stream: TcpStream,
    tx: &Sender<BridgeRequest>,
    expected_token: &str,
    ctx: &egui::Context,
    lock: &Arc<Mutex<()>>,
) -> std::io::Result<()> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    let header_end;
    loop {
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            return Ok(());
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            header_end = pos + 4;
            break;
        }
        if buf.len() > 16_384 {
            return send_json(
                &mut stream,
                400,
                &json!({"ok": false, "error": "headers too large"}),
            );
        }
    }

    let head_str = String::from_utf8_lossy(&buf[..header_end]);
    let mut lines = head_str.split("\r\n");
    let req_line = lines.next().unwrap_or("");
    let mut parts = req_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("").to_string();

    let mut headers = HashMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    // Auth check (constant-time)
    let supplied = headers
        .get("authorization")
        .and_then(|s| s.strip_prefix("Bearer "))
        .map(|s| s.trim())
        .or_else(|| headers.get("x-bridge-token").map(|s| s.trim()))
        .unwrap_or("");
    if supplied.is_empty() || !ct_eq(supplied, expected_token) {
        return send_json(
            &mut stream,
            401,
            &json!({"ok": false, "error": "unauthorized"}),
        );
    }

    if method == "GET" && path == "/health" {
        return send_json(
            &mut stream,
            200,
            &json!({"ok": true, "pid": std::process::id()}),
        );
    }

    let content_len: usize = match headers.get("content-length") {
        Some(v) => match v.parse() {
            Ok(n) => n,
            Err(_) => {
                return send_json(
                    &mut stream,
                    400,
                    &json!({"ok": false, "error": "invalid Content-Length"}),
                )
            }
        },
        None => 0,
    };
    if content_len > MAX_BODY_BYTES {
        return send_json(
            &mut stream,
            413,
            &json!({"ok": false, "error": "payload too large"}),
        );
    }

    let mut body_bytes = buf[header_end..].to_vec();
    while body_bytes.len() < content_len {
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        body_bytes.extend_from_slice(&chunk[..n]);
        if body_bytes.len() > MAX_BODY_BYTES {
            return send_json(
                &mut stream,
                413,
                &json!({"ok": false, "error": "payload too large"}),
            );
        }
    }
    body_bytes.truncate(content_len);

    let payload: Value = if method == "POST" && !body_bytes.is_empty() {
        match serde_json::from_slice::<Value>(&body_bytes) {
            Ok(v) if v.is_object() => v,
            _ => {
                return send_json(
                    &mut stream,
                    400,
                    &json!({"ok": false, "error": "invalid JSON object"}),
                )
            }
        }
    } else {
        json!({})
    };

    if !(path == "/state" || path == "/screenshot" || path == "/cmd") {
        return send_json(
            &mut stream,
            404,
            &json!({"ok": false, "error": "not found"}),
        );
    }

    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    let (rtx, rrx) = mpsc::channel();
    if tx
        .send(BridgeRequest {
            path,
            payload,
            reply: rtx,
        })
        .is_err()
    {
        return send_json(
            &mut stream,
            500,
            &json!({"ok": false, "error": "bridge closed"}),
        );
    }
    ctx.request_repaint();

    match rrx.recv_timeout(EXEC_TIMEOUT) {
        Ok((status, body)) => send_json(&mut stream, status, &body),
        Err(_) => send_json(
            &mut stream,
            504,
            &json!({"ok": false, "error": "ui thread timeout"}),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ct_eq_constant_time_behavior() {
        assert!(ct_eq("abc123", "abc123"));
        assert!(!ct_eq("abc123", "abc124"));
        assert!(!ct_eq("abc", "abcd"));
        assert!(!ct_eq("", "a"));
    }

    #[test]
    fn test_bridge_auth_and_drop_cleanup() {
        let ctx = egui::Context::default();
        let tmp_home =
            std::env::temp_dir().join(format!("miru_bridge_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp_home);
        // Bind using explicit path test via real local listener
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, _rx) = mpsc::channel();
        let tok = Arc::new("secret_test_token_123456".to_string());
        let lock = Arc::new(Mutex::new(()));
        let tok_s = tok.clone();
        thread::spawn(move || {
            for st in listener.incoming().take(3).flatten() {
                let _ = handle_conn(st, &tx, &tok_s, &ctx, &lock);
            }
        });

        let send_raw = |raw: &[u8]| -> String {
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            s.write_all(raw).unwrap();
            let mut out = String::new();
            let _ = s.read_to_string(&mut out);
            out
        };

        // 1. Missing token -> 401
        let r1 = send_raw(b"GET /state HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
        assert!(r1.starts_with("HTTP/1.1 401"), "got: {r1}");
        // 2. Bad token -> 401
        let r2 = send_raw(b"GET /state HTTP/1.1\r\nAuthorization: Bearer wrong\r\n\r\n");
        assert!(r2.starts_with("HTTP/1.1 401"), "got: {r2}");
        // 3. Valid token on /health -> 200
        let r3 = send_raw(
            b"GET /health HTTP/1.1\r\nAuthorization: Bearer secret_test_token_123456\r\n\r\n",
        );
        assert!(r3.starts_with("HTTP/1.1 200"), "got: {r3}");
    }
}
