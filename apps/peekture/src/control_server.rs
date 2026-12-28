//! The control channel's transport: JSON lines on `127.0.0.1`.
//!
//! Off unless Peekture starts with `--control PORT`. Each launch makes a
//! fresh 256-bit token and writes `{port, token, pid}` to
//! `<data>/control.json`, which only the user may read; the file is removed on
//! exit. The first line of every connection must be
//! `{"method":"auth","params":{"token":"…"}}`, within a few seconds; anything
//! else closes the connection. Then each line is a request
//! `{"id":…,"method":…,"params":…}` and gets one reply line
//! `{"id":…,"ok":true,"result":…}` or `{"id":…,"ok":false,"error":"…"}`.
//! `peekture-cli control` is a client.

use peekture_ui::{ControlReply, ControlRequest};
use peekture_ui_common::wire::{new_token, read_line, same_token, send, write_info};
use serde_json::{Value, json};
use std::io::BufReader;
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::time::Duration;

/// Time a new connection has to authenticate.
const AUTH_DEADLINE: Duration = Duration::from_secs(5);
/// Time a request may wait for the UI.
const REPLY_DEADLINE: Duration = Duration::from_secs(30);
/// Most connections served at once.
const MAX_CONNECTIONS: usize = 8;

pub struct ControlServer {
    pub port: u16,
    info_file: PathBuf,
}

impl Drop for ControlServer {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.info_file);
    }
}

/// Listen on `127.0.0.1:port` (0 = any free port) and forward requests to
/// `tx`; `wake` makes the UI handle them.
pub fn start(
    port: u16,
    data_dir: &Path,
    tx: Sender<ControlRequest>,
    wake: fn(),
) -> std::io::Result<ControlServer> {
    let token = new_token()?;
    let listener = TcpListener::bind(("127.0.0.1", port))?;
    let port = listener.local_addr()?.port();
    std::fs::create_dir_all(data_dir)?;
    let info_file = data_dir.join("control.json");
    let info = json!({ "port": port, "token": token, "pid": std::process::id() });
    write_info(&info_file, &info)?;
    serve_listener(listener, token, tx, wake, AUTH_DEADLINE);
    Ok(ControlServer { port, info_file })
}

fn serve_listener(
    listener: TcpListener,
    token: String,
    tx: Sender<ControlRequest>,
    wake: fn(),
    auth_deadline: Duration,
) {
    let token = Arc::new(token);
    let open = Arc::new(AtomicUsize::new(0));
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            if open.load(Ordering::SeqCst) >= MAX_CONNECTIONS {
                continue;
            }
            open.fetch_add(1, Ordering::SeqCst);
            let (token, tx, open) = (Arc::clone(&token), tx.clone(), Arc::clone(&open));
            std::thread::spawn(move || {
                if let Err(e) = serve(stream, &token, &tx, wake, auth_deadline) {
                    log::debug!("control connection: {e}");
                }
                open.fetch_sub(1, Ordering::SeqCst);
            });
        }
    });
}

fn serve(
    stream: TcpStream,
    token: &str,
    tx: &Sender<ControlRequest>,
    wake: fn(),
    auth_deadline: Duration,
) -> std::io::Result<()> {
    let mut out = stream.try_clone()?;
    let mut lines = BufReader::new(stream);
    // Authenticate first; anything else (an HTTP request from a browser, a
    // wrong token, silence) ends the connection.
    lines.get_ref().set_read_timeout(Some(auth_deadline))?;
    let first = read_line(&mut lines)?.unwrap_or_default();
    let req: Value = serde_json::from_str(&first).unwrap_or(Value::Null);
    let id = req.get("id").cloned().unwrap_or(Value::Null);
    let given = req
        .get("params")
        .and_then(|p| p.get("token"))
        .and_then(Value::as_str)
        .unwrap_or("");
    if req.get("method").and_then(Value::as_str) != Some("auth") || !same_token(given, token) {
        // Only answer what looks like our protocol.
        if req.is_object() {
            send(
                &mut out,
                &json!({ "id": id, "ok": false, "error": "not authenticated" }),
            )?;
        }
        return Ok(());
    }
    send(&mut out, &json!({ "id": id, "ok": true, "result": null }))?;
    lines.get_ref().set_read_timeout(None)?;

    while let Some(line) = read_line(&mut lines)? {
        if line.is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Err(e) => json!({ "id": null, "ok": false, "error": format!("bad JSON: {e}") }),
            Ok(req) => {
                let id = req.get("id").cloned().unwrap_or(Value::Null);
                let answer = match req.get("method").and_then(Value::as_str) {
                    None => Err("missing “method”".to_owned()),
                    Some("auth") => Err("already authenticated".to_owned()),
                    Some(m) => {
                        let params = req.get("params").cloned().unwrap_or(Value::Null);
                        forward(tx, wake, m, params)
                    }
                };
                match answer {
                    Ok(result) => json!({ "id": id, "ok": true, "result": result }),
                    Err(e) => json!({ "id": id, "ok": false, "error": e }),
                }
            }
        };
        send(&mut out, &reply)?;
    }
    Ok(())
}

/// Hand a request to the UI thread and wait for its answer.
fn forward(tx: &Sender<ControlRequest>, wake: fn(), method: &str, params: Value) -> ControlReply {
    let (reply, answer) = channel();
    tx.send(ControlRequest {
        method: method.to_owned(),
        params,
        reply,
    })
    .map_err(|_| "Peekture is closing".to_owned())?;
    wake();
    answer
        .recv_timeout(REPLY_DEADLINE)
        .map_err(|_| "timeout: Peekture did not answer in time".to_owned())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, Write};
    use std::sync::mpsc::Receiver;

    const TOKEN: &str = "ab12";

    fn nothing() {}

    /// A server whose "UI" echoes the method, on a free port.
    fn server(auth: Duration) -> u16 {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx): (_, Receiver<ControlRequest>) = channel();
        serve_listener(listener, TOKEN.into(), tx, nothing, auth);
        std::thread::spawn(move || {
            for r in rx {
                let _ = r.reply.send(match r.method.as_str() {
                    "fail" => Err("no".into()),
                    m => Ok(json!({ "method": m, "params": r.params })),
                });
            }
        });
        port
    }

    fn connect(port: u16) -> (TcpStream, BufReader<TcpStream>) {
        let s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let r = BufReader::new(s.try_clone().unwrap());
        (s, r)
    }

    fn reply(r: &mut BufReader<TcpStream>) -> Option<Value> {
        let mut line = String::new();
        match r.read_line(&mut line) {
            Ok(0) | Err(_) => None,
            Ok(_) => serde_json::from_str(&line).ok(),
        }
    }

    /// Written over the old file, a client at that moment read half of it.
    #[test]
    fn the_token_file_is_replaced_at_once() {
        let dir = std::env::temp_dir().join(format!("peekture-control-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let info = dir.join("control.json");
        std::fs::write(&info, "old").unwrap();
        let mut reader = std::fs::File::open(&info).unwrap();
        let server = start(0, &dir, channel().0, nothing).unwrap();
        let mut read = String::new();
        std::io::Read::read_to_string(&mut reader, &mut read).unwrap();
        assert_eq!(read, "old");
        let v: Value = serde_json::from_slice(&std::fs::read(&info).unwrap()).unwrap();
        assert_eq!(v["port"], server.port);
        drop(server);
        assert!(!info.exists());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn requests_after_auth_reach_the_ui() {
        let port = server(AUTH_DEADLINE);
        let (mut s, mut r) = connect(port);
        writeln!(
            s,
            r#"{{"id":"a","method":"auth","params":{{"token":"{TOKEN}"}}}}"#
        )
        .unwrap();
        assert_eq!(reply(&mut r).unwrap()["ok"], true);
        writeln!(s, r#"{{"id":1,"method":"ui.inspect","params":{{"x":2}}}}"#).unwrap();
        let v = reply(&mut r).unwrap();
        assert_eq!((v["id"].clone(), v["ok"].clone()), (json!(1), json!(true)));
        assert_eq!(v["result"]["params"]["x"], 2);
        writeln!(s, r#"{{"id":2,"method":"fail"}}"#).unwrap();
        assert_eq!(reply(&mut r).unwrap()["error"], "no");
        writeln!(s, "not json").unwrap();
        assert_eq!(reply(&mut r).unwrap()["ok"], false);
        writeln!(
            s,
            r#"{{"id":3,"method":"auth","params":{{"token":"{TOKEN}"}}}}"#
        )
        .unwrap();
        assert_eq!(reply(&mut r).unwrap()["error"], "already authenticated");
    }

    #[test]
    fn wrong_or_missing_auth_closes_the_connection() {
        let port = server(AUTH_DEADLINE);
        for first in [
            r#"{"id":1,"method":"auth","params":{"token":"ab13"}}"#.to_owned(),
            r#"{"id":1,"method":"auth","params":{"token":"ab1"}}"#.to_owned(),
            r#"{"id":1,"method":"ui.inspect"}"#.to_owned(),
        ] {
            let (mut s, mut r) = connect(port);
            writeln!(s, "{first}").unwrap();
            assert_eq!(reply(&mut r).unwrap()["ok"], false, "{first}");
            // Closed: a request after that gets nothing back.
            let _ = writeln!(s, r#"{{"id":2,"method":"ui.inspect"}}"#);
            assert!(reply(&mut r).is_none(), "{first}");
        }
        // A browser's HTTP request gets no answer at all.
        let (mut s, mut r) = connect(port);
        write!(s, "POST / HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n{{}}\n").unwrap();
        assert!(reply(&mut r).is_none());
    }

    #[test]
    fn silence_times_out() {
        let port = server(Duration::from_millis(200));
        let (_s, mut r) = connect(port);
        assert!(reply(&mut r).is_none());
    }
}
