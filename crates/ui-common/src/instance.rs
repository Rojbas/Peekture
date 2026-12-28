//! One Editor and one Capture program at a time, per data folder, and the
//! link between them.
//!
//! The first `peekture` takes an exclusive lock on `<data>/editor.lock` (the
//! Capture program: `capture.lock`) and keeps it while it runs; the OS drops
//! it when the process ends, crash included, so nothing stale can block a
//! start. It listens on `127.0.0.1` and writes `{port, token, pid, exe}` to
//! `<data>/editor.json` (`capture.json`).
//!
//! Anyone else connects, sends `{"method":"auth","params":{"token":…}}` and
//! then one [`Request`]: a later launch hands over its files, the Capture
//! program says a capture waits in the inbox, the Editor asks for a capture.
//! When the running program comes from a different folder (an older build,
//! another copy), [`hand_over`] says so instead of handing over silently:
//! otherwise starting a fresh build would show the old one.
//!
//! A portable copy has its own data folder and so its own locks: it runs next
//! to the installed one.

use crate::settings::CaptureMode;
use crate::wire::{new_token, read_line, same_token, send, write_info};
use serde_json::{Value, json};
use std::fs::{File, OpenOptions, TryLockError};
use std::io::BufReader;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// The Editor's lock and info files in the data folder.
pub const EDITOR: &str = "editor";
/// The Capture program's.
pub const CAPTURE: &str = "capture";
/// The lock of the copy of the Editor that installs an update.
pub const UPDATE: &str = "update";
/// The executables, without extension.
pub const EDITOR_EXE: &str = "peekture";
pub const CAPTURE_EXE: &str = "peekture-capture";
/// Most files one launch may hand over.
const MAX_PATHS: usize = 256;
/// Time a connection has for the whole exchange.
const DEADLINE: Duration = Duration::from_secs(5);
/// How long a sender keeps trying: the program may hold the lock but not be
/// listening yet.
const FIND_FOR: Duration = Duration::from_secs(3);
/// Most connections served at once.
const MAX_CONNECTIONS: usize = 8;

/// What one program asks of the other.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    /// Editor: open these files (absolute paths) and come to the front; with
    /// none, just come to the front.
    Open(Vec<PathBuf>),
    /// Editor: captures wait in the inbox; take them as just captured.
    Captured,
    /// Capture program: start a capture, in this mode or with the Capture
    /// Window's options.
    Capture(Option<CaptureMode>),
    /// Capture program: show the Capture Window.
    ShowWindow,
    /// Capture program: end, once no capture is going on (for an update).
    Quit,
    /// Capture program: do not end after all, the update did not happen.
    Stay,
}

impl Request {
    fn to_json(&self) -> Value {
        match self {
            Request::Open(paths) => {
                let paths: Vec<String> = paths
                    .iter()
                    .map(|p| p.to_string_lossy().into_owned())
                    .collect();
                json!({ "method": "open", "params": { "paths": paths } })
            }
            Request::Captured => json!({ "method": "captured" }),
            Request::Capture(mode) => json!({ "method": "capture", "params": { "mode": mode } }),
            Request::ShowWindow => json!({ "method": "show_window" }),
            Request::Quit => json!({ "method": "quit" }),
            Request::Stay => json!({ "method": "stay" }),
        }
    }

    /// A request from the wire; anything unexpected is an error.
    fn parse(req: &Value) -> Result<Self, String> {
        let params = req.get("params").filter(|p| !p.is_null());
        match req.get("method").and_then(Value::as_str) {
            Some("open") => parse_paths(params.and_then(|p| p.get("paths"))).map(Request::Open),
            Some("captured") => Ok(Request::Captured),
            Some("show_window") => Ok(Request::ShowWindow),
            Some("quit") => Ok(Request::Quit),
            Some("stay") => Ok(Request::Stay),
            Some("capture") => match params.and_then(|p| p.get("mode")) {
                None | Some(Value::Null) => Ok(Request::Capture(None)),
                Some(m) => serde_json::from_value(m.clone())
                    .map(|m| Request::Capture(Some(m)))
                    .map_err(|_| format!("unknown capture mode: {m}")),
            },
            Some(m) => Err(format!("unknown request “{m}”")),
            None => Err("missing “method”".into()),
        }
    }
}

/// At most [`MAX_PATHS`] absolute paths.
fn parse_paths(list: Option<&Value>) -> Result<Vec<PathBuf>, String> {
    let list = match list {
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

/// Whether a process holds `<dir>/<name>.lock` right now.
pub fn is_running(dir: &Path, name: &str) -> bool {
    matches!(claim(dir, name), Ok(Claim::Running))
}

/// Whether an update is being put in place. A program started now would run
/// old files, or half of the new ones, and be in the way of the installer: it
/// ends without a word, as the update starts Peekture in a moment.
pub fn updating(dir: &Path) -> bool {
    // Another program that starts asks at the same moment, and holds the lock
    // for that moment (`two_starts_at_once_are_no_update`).
    (0..6).all(|i| {
        if i > 0 {
            std::thread::sleep(Duration::from_millis(50));
        }
        is_running(dir, UPDATE)
    })
}

impl Lock {
    /// Listen for requests; `handle` gets each one (on a connection thread)
    /// and says whether this program takes it.
    pub fn serve(
        self,
        handle: impl Fn(Request) -> Result<(), String> + Send + Sync + 'static,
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
        write_info(&info, &body)?;
        serve_listener(listener, token, Arc::new(handle));
        Ok(Instance {
            info,
            _lock: self.file,
        })
    }
}

type Handler = Arc<dyn Fn(Request) -> Result<(), String> + Send + Sync>;

fn serve_listener(listener: TcpListener, token: String, handle: Handler) {
    let token = Arc::new(token);
    let busy = Arc::new(AtomicUsize::new(0));
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            if busy.load(Ordering::SeqCst) >= MAX_CONNECTIONS {
                continue;
            }
            busy.fetch_add(1, Ordering::SeqCst);
            let (token, handle, busy) =
                (Arc::clone(&token), Arc::clone(&handle), Arc::clone(&busy));
            std::thread::spawn(move || {
                if let Err(e) = serve(stream, &token, handle.as_ref()) {
                    log::debug!("instance connection: {e}");
                }
                busy.fetch_sub(1, Ordering::SeqCst);
            });
        }
    });
}

/// One connection: auth, then one request.
fn serve(
    stream: TcpStream,
    token: &str,
    handle: &(dyn Fn(Request) -> Result<(), String> + Send + Sync),
) -> std::io::Result<()> {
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
        return Ok(());
    }
    send(&mut out, &json!({ "ok": true }))?;
    let req: Value =
        serde_json::from_str(&read_line(&mut lines)?.unwrap_or_default()).unwrap_or(Value::Null);
    let reply = match Request::parse(&req).and_then(handle) {
        Ok(()) => json!({ "ok": true }),
        Err(e) => json!({ "ok": false, "error": e }),
    };
    send(&mut out, &reply)
}

/// Why a hand-over did not happen.
#[derive(Debug)]
pub enum HandOverError {
    /// The running program was started from another folder (another build
    /// or copy).
    OtherExe(PathBuf),
    /// No answer, or a refusal.
    NoAnswer(String),
}

impl std::fmt::Display for HandOverError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HandOverError::OtherExe(exe) => {
                write!(f, "Peekture is already running from {}", exe.display())
            }
            HandOverError::NoAnswer(e) => write!(f, "Peekture does not respond ({e})"),
        }
    }
}

/// Send `req` to the program holding `<dir>/<name>.lock` and let it come to
/// the front. Relative paths in [`Request::Open`] are made absolute here,
/// against this process's working folder.
pub fn hand_over(dir: &Path, name: &str, req: &Request) -> Result<(), HandOverError> {
    let req = match req {
        Request::Open(paths) => Request::Open(
            paths
                .iter()
                .filter_map(|p| std::path::absolute(p).ok())
                .collect(),
        ),
        other => other.clone(),
    };
    let own = std::env::current_exe().ok();
    let info_file = dir.join(format!("{name}.json"));
    let start = Instant::now();
    loop {
        match try_hand_over(&info_file, own.as_deref(), &req) {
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

fn try_hand_over(info_file: &Path, own: Option<&Path>, req: &Request) -> Result<(), HandOverError> {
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
        && !same_folder(Path::new(theirs), own)
    {
        return Err(HandOverError::OtherExe(PathBuf::from(theirs)));
    }
    if let Some(pid) = info
        .get("pid")
        .and_then(Value::as_u64)
        .and_then(|p| u32::try_from(p).ok())
    {
        peekture_capture::allow_set_foreground(pid);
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
    ask(req.to_json())
}

/// Two executables of one build: the same folder, ignoring letter case on
/// Windows. (The Editor and the Capture program are different files side by
/// side.)
fn same_folder(a: &Path, b: &Path) -> bool {
    // The folder, not the file: it exists even when the executable was
    // replaced or renamed since, so both sides canonicalise the same way.
    let norm = |p: &Path| {
        let dir = p.parent().unwrap_or(p);
        let dir = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        let s = dir.to_string_lossy().into_owned();
        if cfg!(windows) { s.to_lowercase() } else { s }
    };
    norm(a) == norm(b)
}

/// The executable `stem` next to this one (the same build).
pub fn sibling_exe(stem: &str) -> Option<PathBuf> {
    let me = std::env::current_exe().ok()?;
    let name = if cfg!(windows) {
        format!("{stem}.exe")
    } else {
        stem.to_owned()
    };
    Some(me.parent()?.join(name))
}

/// Start the executable `stem` next to this one with `args`, without waiting.
pub fn launch(stem: &str, args: &[&str]) -> std::io::Result<()> {
    let exe = sibling_exe(stem).ok_or_else(|| std::io::Error::other("no executable path"))?;
    std::process::Command::new(&exe).args(args).spawn()?;
    Ok(())
}

/// Send `req` to program `name`, or start it (executable `stem` with `args`)
/// when it is not running; the new process handles `args` itself.
pub fn ask_or_launch(
    dir: &Path,
    name: &str,
    req: &Request,
    stem: &str,
    args: &[&str],
) -> Result<(), String> {
    if is_running(dir, name) {
        hand_over(dir, name, req).map_err(|e| e.to_string())
    } else {
        launch(stem, args).map_err(|e| format!("could not start {stem}: {e}"))
    }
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

    /// An Editor stand-in: takes Open and Captured, refuses the rest.
    fn first(dir: &Path) -> (Instance, Receiver<Request>) {
        let Ok(Claim::First(lock)) = claim(dir, EDITOR) else {
            panic!("lock not free");
        };
        let (tx, rx) = channel();
        let tx = Mutex::new(tx);
        let inst = lock
            .serve(move |r| match r {
                Request::Open(_) | Request::Captured => {
                    let _ = tx.lock().unwrap().send(r);
                    Ok(())
                }
                _ => Err("not the Capture program".into()),
            })
            .unwrap();
        (inst, rx)
    }

    #[test]
    fn the_lock_is_held_until_the_instance_ends() {
        let dir = temp("lock");
        assert!(!is_running(&dir, EDITOR));
        let (inst, _rx) = first(&dir);
        assert!(matches!(claim(&dir, EDITOR).unwrap(), Claim::Running));
        assert!(is_running(&dir, EDITOR));
        assert!(!is_running(&dir, CAPTURE), "each program has its own lock");
        assert!(dir.join("editor.json").exists());
        drop(inst);
        assert!(!dir.join("editor.json").exists());
        assert!(!is_running(&dir, EDITOR));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The Editor and the Capture program, started together after an update:
    /// one of them took the other's question for an update, and ended.
    #[test]
    fn two_starts_at_once_are_no_update() {
        let dir = temp("update");
        let asked = claim(&dir, UPDATE).unwrap();
        let soon = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(60));
            drop(asked);
        });
        assert!(!updating(&dir));
        soon.join().unwrap();
        let _update = claim(&dir, UPDATE).unwrap();
        assert!(updating(&dir));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Written over the old file, a launch at that moment read half of it.
    #[test]
    fn the_info_file_is_replaced_at_once() {
        let dir = temp("info");
        std::fs::create_dir_all(&dir).unwrap();
        let info = dir.join("editor.json");
        std::fs::write(&info, "old").unwrap();
        let mut reader = File::open(&info).unwrap();
        let (_inst, _rx) = first(&dir);
        let mut read = String::new();
        std::io::Read::read_to_string(&mut reader, &mut read).unwrap();
        assert_eq!(read, "old");
        assert_ne!(port_of(&dir), 0);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&info).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn requests_reach_the_running_program() {
        let dir = temp("hand");
        let (_inst, rx) = first(&dir);
        let file = dir.join("a.png");
        hand_over(&dir, EDITOR, &Request::Open(vec![file.clone()])).unwrap();
        assert_eq!(
            rx.recv_timeout(DEADLINE).unwrap(),
            Request::Open(vec![file])
        );
        // No files: just come to the front.
        hand_over(&dir, EDITOR, &Request::Open(Vec::new())).unwrap();
        assert_eq!(
            rx.recv_timeout(DEADLINE).unwrap(),
            Request::Open(Vec::new())
        );
        // Relative paths arrive absolute.
        hand_over(&dir, EDITOR, &Request::Open(vec![PathBuf::from("rel.png")])).unwrap();
        let Request::Open(got) = rx.recv_timeout(DEADLINE).unwrap() else {
            panic!("not open");
        };
        assert!(got.iter().all(|p| p.is_absolute()), "{got:?}");
        hand_over(&dir, EDITOR, &Request::Captured).unwrap();
        assert_eq!(rx.recv_timeout(DEADLINE).unwrap(), Request::Captured);
        // A request the program does not take is an error for the sender.
        let err = hand_over(&dir, EDITOR, &Request::ShowWindow).unwrap_err();
        assert!(err.to_string().contains("not the Capture program"), "{err}");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn every_request_survives_the_wire() {
        for r in [
            Request::Open(vec![PathBuf::from(if cfg!(windows) {
                "C:\\a b.png"
            } else {
                "/a b.png"
            })]),
            Request::Open(Vec::new()),
            Request::Captured,
            Request::Capture(None),
            Request::Capture(Some(CaptureMode::Fullscreen)),
            Request::ShowWindow,
            Request::Quit,
            Request::Stay,
        ] {
            assert_eq!(Request::parse(&r.to_json()), Ok(r.clone()), "{r:?}");
        }
    }

    #[test]
    fn another_build_is_reported_not_handed_over() {
        let dir = temp("exe");
        let (_inst, rx) = first(&dir);
        let info = dir.join("editor.json");
        let mut v: Value = serde_json::from_slice(&std::fs::read(&info).unwrap()).unwrap();
        v["exe"] = json!("C:/Elsewhere/peekture.exe");
        std::fs::write(&info, v.to_string()).unwrap();
        match hand_over(&dir, EDITOR, &Request::Open(Vec::new())) {
            Err(HandOverError::OtherExe(p)) => assert!(p.ends_with("peekture.exe")),
            other => panic!("{other:?}"),
        }
        assert!(rx.try_recv().is_err());
        // A sibling executable in the same folder is the same build.
        let sibling = sibling_exe(CAPTURE_EXE).unwrap();
        v["exe"] = json!(sibling.to_string_lossy());
        std::fs::write(&info, v.to_string()).unwrap();
        hand_over(&dir, EDITOR, &Request::Captured).unwrap();
        assert_eq!(rx.recv_timeout(DEADLINE).unwrap(), Request::Captured);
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
            hand_over(&dir, EDITOR, &Request::Open(Vec::new())),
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
            r#"{"method":"capture","params":{"mode":"Sideways"}}"#.to_owned(),
            r#"{"method":"capture","params":{"mode":7}}"#.to_owned(),
            r#"{"method":"quit"}"#.to_owned(),
            r#"{"params":{}}"#.to_owned(),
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
