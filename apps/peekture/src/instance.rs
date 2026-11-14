//! One Editor at a time, per data folder.
//!
//! The first `peekture` takes an exclusive lock on `<data>/editor.lock` and
//! keeps it while it runs; the OS drops it when the process ends, crash
//! included, so nothing stale can block a start. It listens on `127.0.0.1`
//! and writes `{port, token, pid, exe}` to `<data>/editor.json`.
//!
//! A later launch finds the lock taken, connects, sends
//! `{"method":"auth","params":{"token":…}}` and then
//! `{"method":"open","params":{"paths":[…]}}` (absolute paths, possibly none),
//! and exits; the running Editor opens the files and comes to the front.
//! When the running Editor is a different executable (an older build, another
//! copy), the launch says so instead of handing over silently: otherwise
//! starting a fresh build shows the old one.
//!
//! A portable copy has its own data folder and so its own lock: it runs next
//! to the installed one.

use crate::control_server::{new_token, read_line, same_token, send};
use serde_json::{Value, json};
use std::fs::{File, OpenOptions, TryLockError};
use std::io::BufReader;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// The name of the Editor's lock and info files in the data folder.
pub const EDITOR: &str = "editor";
/// Most files one launch may hand over.
const MAX_PATHS: usize = 256;
/// Time a connection has for the whole exchange.
const DEADLINE: Duration = Duration::from_secs(5);
/// How long a later launch keeps trying: the first one may hold the lock but
/// not be listening yet.
const FIND_FOR: Duration = Duration::from_secs(3);
/// Most connections served at once.
const MAX_CONNECTIONS: usize = 8;

/// The outcome of [`claim`].
pub enum Claim {
    /// This process is the instance: serve it with [`Lock::serve`].
    First(Lock),
    /// Another process holds the lock: hand over with [`hand_over`].
    Running,
}

/// The held lock, not yet listening.
pub struct Lock {
    file: File,
    dir: PathBuf,
    name: String,
}

/// A listening instance. Dropping it removes the info file, then releases
/// the lock (field order).
pub struct Instance {
    info: PathBuf,
    _lock: File,
}

impl Drop for Instance {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.info);
    }
}

/// Take the lock `<dir>/<name>.lock`, or find that another process has it.
pub fn claim(dir: &Path, name: &str) -> std::io::Result<Claim> {
    std::fs::create_dir_all(dir)?;
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(dir.join(format!("{name}.lock")))?;
    match file.try_lock() {
        Ok(()) => Ok(Claim::First(Lock {
            file,
            dir: dir.to_path_buf(),
            name: name.to_owned(),
        })),
        Err(TryLockError::WouldBlock) => Ok(Claim::Running),
        Err(TryLockError::Error(e)) => Err(e),
    }
}

impl Lock {
    /// Listen for later launches; `open` gets each launch's files (on a
    /// connection thread).
    pub fn serve(
        self,
        open: impl Fn(Vec<PathBuf>) + Send + Sync + 'static,
    ) -> std::io::Result<Instance> {
        let token = new_token()?;
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let port = listener.local_addr()?.port();
        let exe = std::env::current_exe().unwrap_or_default();
        let info = self.dir.join(format!("{}.json", self.name));
        let body = json!({
            "port": port,
            "token": token,
            "pid": std::process::id(),
            "exe": exe.to_string_lossy(),
        });
        std::fs::write(&info, body.to_string())?;
        serve_listener(listener, token, Arc::new(open));
        Ok(Instance {
            info,
            _lock: self.file,
        })
    }
}

fn serve_listener(
    listener: TcpListener,
    token: String,
    open: Arc<dyn Fn(Vec<PathBuf>) + Send + Sync>,
) {
    let token = Arc::new(token);
    let busy = Arc::new(AtomicUsize::new(0));
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            if busy.load(Ordering::SeqCst) >= MAX_CONNECTIONS {
                continue;
            }
            busy.fetch_add(1, Ordering::SeqCst);
            let (token, open, busy) = (Arc::clone(&token), Arc::clone(&open), Arc::clone(&busy));
            std::thread::spawn(move || {
                match serve(stream, &token) {
                    Ok(Some(paths)) => open(paths),
                    Ok(None) => {}
                    Err(e) => log::debug!("instance connection: {e}"),
                }
                busy.fetch_sub(1, Ordering::SeqCst);
            });
        }
    });
}

/// One connection: auth, then one `open`. The files to open, or `None` when
/// the peer was refused.
fn serve(stream: TcpStream, token: &str) -> std::io::Result<Option<Vec<PathBuf>>> {
    stream.set_read_timeout(Some(DEADLINE))?;
    stream.set_write_timeout(Some(DEADLINE))?;
    let mut out = stream.try_clone()?;
    let mut lines = BufReader::new(stream);
    let first: Value =
        serde_json::from_str(&read_line(&mut lines)?.unwrap_or_default()).unwrap_or(Value::Null);
    let given = first
        .get("params")
        .and_then(|p| p.get("token"))
        .and_then(Value::as_str)
        .unwrap_or("");
    if first.get("method").and_then(Value::as_str) != Some("auth") || !same_token(given, token) {
        if first.is_object() {
            send(
                &mut out,
                &json!({ "ok": false, "error": "not authenticated" }),
            )?;
        }
        return Ok(None);
    }
    send(&mut out, &json!({ "ok": true }))?;
    let req: Value =
        serde_json::from_str(&read_line(&mut lines)?.unwrap_or_default()).unwrap_or(Value::Null);
    match parse_open(&req) {
        Ok(paths) => {
            send(&mut out, &json!({ "ok": true }))?;
            Ok(Some(paths))
        }
        Err(e) => {
            send(&mut out, &json!({ "ok": false, "error": e }))?;
            Ok(None)
        }
    }
}

/// `{"method":"open","params":{"paths":[…]}}`: at most [`MAX_PATHS`]
/// absolute paths.
fn parse_open(req: &Value) -> Result<Vec<PathBuf>, String> {
    if req.get("method").and_then(Value::as_str) != Some("open") {
        return Err("expected “open”".into());
    }
    let list = match req.get("params").and_then(|p| p.get("paths")) {
        None => return Ok(Vec::new()),
        Some(Value::Array(list)) => list,
        Some(_) => return Err("“paths” must be a list".into()),
    };
    if list.len() > MAX_PATHS {
        return Err(format!("at most {MAX_PATHS} files at once"));
    }
    list.iter()
        .map(|p| {
            let p = p.as_str().ok_or("each path must be a string")?;
            let path = PathBuf::from(p);
            if path.is_absolute() {
                Ok(path)
            } else {
                Err(format!("not an absolute path: {p}"))
            }
        })
        .collect()
}

/// Why a hand-over did not happen.
#[derive(Debug)]
pub enum HandOverError {
    /// The running Editor was started from another executable.
    OtherExe(PathBuf),
    /// No answer, or a refusal.
    NoAnswer(String),
}

/// Give `paths` to the instance holding `<dir>/<name>.lock` and bring it to
/// the front. Relative paths are made absolute here, against this process's
/// working folder.
pub fn hand_over(dir: &Path, name: &str, paths: &[PathBuf]) -> Result<(), HandOverError> {
    let paths: Vec<String> = paths
        .iter()
        .filter_map(|p| std::path::absolute(p).ok())
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    let own = std::env::current_exe().ok();
    let info_file = dir.join(format!("{name}.json"));
    let start = Instant::now();
    loop {
        match try_hand_over(&info_file, own.as_deref(), &paths) {
            Ok(()) => return Ok(()),
            Err(HandOverError::NoAnswer(e)) if start.elapsed() >= FIND_FOR => {
                return Err(HandOverError::NoAnswer(e));
            }
            Err(HandOverError::NoAnswer(_)) => {}
            Err(other) => return Err(other),
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn try_hand_over(
    info_file: &Path,
    own: Option<&Path>,
    paths: &[String],
) -> Result<(), HandOverError> {
    let no = |e: &dyn std::fmt::Display| HandOverError::NoAnswer(e.to_string());
    let bytes = std::fs::read(info_file).map_err(|e| no(&e))?;
    let info: Value = serde_json::from_slice(&bytes).map_err(|e| no(&e))?;
    let port = info
        .get("port")
        .and_then(Value::as_u64)
        .and_then(|p| u16::try_from(p).ok())
        .ok_or_else(|| no(&"no port in the info file"))?;
    let token = info.get("token").and_then(Value::as_str).unwrap_or("");
    if let (Some(theirs), Some(own)) = (info.get("exe").and_then(Value::as_str), own)
        && !same_exe(Path::new(theirs), own)
    {
        return Err(HandOverError::OtherExe(PathBuf::from(theirs)));
    }
    if let Some(pid) = info
        .get("pid")
        .and_then(Value::as_u64)
        .and_then(|p| u32::try_from(p).ok())
    {
        allow_set_foreground(pid);
    }
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let stream = TcpStream::connect_timeout(&addr, Duration::from_secs(1)).map_err(|e| no(&e))?;
    stream
        .set_read_timeout(Some(DEADLINE))
        .map_err(|e| no(&e))?;
    let mut out = stream.try_clone().map_err(|e| no(&e))?;
    let mut lines = BufReader::new(stream);
    let mut ask = |v: Value| -> Result<(), HandOverError> {
        send(&mut out, &v).map_err(|e| no(&e))?;
        let line = read_line(&mut lines)
            .map_err(|e| no(&e))?
            .unwrap_or_default();
        let reply: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
        if reply.get("ok").and_then(Value::as_bool) == Some(true) {
            Ok(())
        } else {
            let e = reply
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("no answer");
            Err(no(&e))
        }
    };
    ask(json!({ "method": "auth", "params": { "token": token } }))?;
    ask(json!({ "method": "open", "params": { "paths": paths } }))
}

/// Same executable file, ignoring letter case on Windows.
fn same_exe(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        let p = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        let s = p.to_string_lossy().into_owned();
        if cfg!(windows) { s.to_lowercase() } else { s }
    };
    norm(a) == norm(b)
}

fn allow_set_foreground(pid: u32) {
    #[cfg(windows)]
    peekture_capture::allow_set_foreground(pid);
    #[cfg(not(windows))]
    let _ = pid;
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]
    use super::*;
    use std::io::Write;
    use std::sync::Mutex;
    use std::sync::mpsc::{Receiver, channel};

    fn temp(tag: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("peekture-instance-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn first(dir: &Path) -> (Instance, Receiver<Vec<PathBuf>>) {
        let Ok(Claim::First(lock)) = claim(dir, EDITOR) else {
            panic!("lock not free");
        };
        let (tx, rx) = channel();
        let tx = Mutex::new(tx);
        let inst = lock
            .serve(move |p| {
                let _ = tx.lock().unwrap().send(p);
            })
            .unwrap();
        (inst, rx)
    }

    #[test]
    fn the_lock_is_held_until_the_instance_ends() {
        let dir = temp("lock");
        let (inst, _rx) = first(&dir);
        assert!(matches!(claim(&dir, EDITOR).unwrap(), Claim::Running));
        assert!(dir.join("editor.json").exists());
        drop(inst);
        assert!(!dir.join("editor.json").exists());
        assert!(matches!(claim(&dir, EDITOR).unwrap(), Claim::First(_)));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_later_launch_hands_its_files_over() {
        let dir = temp("hand");
        let (_inst, rx) = first(&dir);
        let file = dir.join("a.png");
        hand_over(&dir, EDITOR, std::slice::from_ref(&file)).unwrap();
        assert_eq!(rx.recv_timeout(DEADLINE).unwrap(), vec![file]);
        // No files: just come to the front.
        hand_over(&dir, EDITOR, &[]).unwrap();
        assert_eq!(rx.recv_timeout(DEADLINE).unwrap(), Vec::<PathBuf>::new());
        // Relative paths arrive absolute.
        hand_over(&dir, EDITOR, &[PathBuf::from("rel.png")]).unwrap();
        let got = rx.recv_timeout(DEADLINE).unwrap();
        assert!(got.iter().all(|p| p.is_absolute()), "{got:?}");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn another_executable_is_reported_not_handed_over() {
        let dir = temp("exe");
        let (_inst, rx) = first(&dir);
        let info = dir.join("editor.json");
        let mut v: Value = serde_json::from_slice(&std::fs::read(&info).unwrap()).unwrap();
        v["exe"] = json!("C:/Elsewhere/peekture.exe");
        std::fs::write(&info, v.to_string()).unwrap();
        match hand_over(&dir, EDITOR, &[]) {
            Err(HandOverError::OtherExe(p)) => assert!(p.ends_with("peekture.exe")),
            other => panic!("{other:?}"),
        }
        assert!(rx.try_recv().is_err());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn no_answer_is_an_error_not_a_second_editor() {
        let dir = temp("none");
        std::fs::create_dir_all(&dir).unwrap();
        // A stale info file whose port nobody listens on.
        let port = TcpListener::bind(("127.0.0.1", 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        std::fs::write(
            dir.join("editor.json"),
            json!({ "port": port, "token": "x" }).to_string(),
        )
        .unwrap();
        let t = Instant::now();
        assert!(matches!(
            hand_over(&dir, EDITOR, &[]),
            Err(HandOverError::NoAnswer(_))
        ));
        assert!(t.elapsed() >= FIND_FOR);
        std::fs::remove_dir_all(&dir).ok();
    }

    fn port_of(dir: &Path) -> u16 {
        let v: Value =
            serde_json::from_slice(&std::fs::read(dir.join("editor.json")).unwrap()).unwrap();
        u16::try_from(v["port"].as_u64().unwrap()).unwrap()
    }

    fn talk(port: u16, lines: &[&str]) -> Vec<Value> {
        let s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let mut w = s.try_clone().unwrap();
        let mut r = BufReader::new(s);
        let mut out = Vec::new();
        for l in lines {
            if writeln!(w, "{l}").is_err() {
                break;
            }
            match read_line(&mut r) {
                Ok(Some(line)) => out.push(serde_json::from_str(&line).unwrap_or(Value::Null)),
                _ => break,
            }
        }
        out
    }

    #[test]
    fn hostile_peers_are_refused() {
        let dir = temp("hostile");
        let (_inst, rx) = first(&dir);
        let port = port_of(&dir);
        let token =
            serde_json::from_slice::<Value>(&std::fs::read(dir.join("editor.json")).unwrap())
                .unwrap()["token"]
                .as_str()
                .unwrap()
                .to_owned();
        let auth = format!(r#"{{"method":"auth","params":{{"token":"{token}"}}}}"#);
        // Wrong token: refused, connection closed.
        let r = talk(
            port,
            &[
                r#"{"method":"auth","params":{"token":"nope"}}"#,
                r#"{"method":"open"}"#,
            ],
        );
        assert_eq!(r.len(), 1);
        assert_eq!(r[0]["ok"], false);
        // A browser's request gets nothing.
        assert!(talk(port, &["GET / HTTP/1.1"]).is_empty());
        // Bad requests after auth.
        let too_many =
            json!({ "method": "open", "params": { "paths": vec!["C:/x"; MAX_PATHS + 1] } });
        for bad in [
            r#"{"method":"open","params":{"paths":["relative.png"]}}"#.to_owned(),
            r#"{"method":"open","params":{"paths":[1]}}"#.to_owned(),
            r#"{"method":"open","params":{"paths":"C:/x"}}"#.to_owned(),
            r#"{"method":"quit"}"#.to_owned(),
            "not json".to_owned(),
            too_many.to_string(),
        ] {
            let r = talk(port, &[&auth, &bad]);
            assert_eq!(r.len(), 2, "{bad}");
            assert_eq!(r[1]["ok"], false, "{bad}");
        }
        assert!(rx.try_recv().is_err(), "nothing reached the Editor");
        std::fs::remove_dir_all(&dir).ok();
    }
}
