//! What went wrong, kept in files: a released program has no console, so a
//! failed autosave or a crash could not be looked into afterwards.
//!
//! Messages go to `<data>/logs/<program>.log` (and to stderr in debug builds),
//! crashes with their backtrace to `<data>/<crash file>`. Each file is set
//! aside as `.1` when it is full, the one before as `.2`, and older ones go.

use std::fs::File;
use std::io::Write;
use std::panic::PanicHookInfo;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// A file is set aside before it grows past this.
const FULL: u64 = 2 * 1024 * 1024;

/// Our own messages, and only the problems of the libraries (the graphics
/// ones report every start in detail). `RUST_LOG` overrides it.
const DEFAULT_FILTER: &str = "warn,peekture=info";

/// Log messages of this program to `<root>/logs/<name>.log`.
pub fn start(root: &Path, name: &str) {
    let file = LogFile::new(root.join("logs").join(format!("{name}.log")), FULL);
    let env = env_logger::Env::default().default_filter_or(DEFAULT_FILTER);
    let started = env_logger::Builder::from_env(env)
        .target(env_logger::Target::Pipe(Box::new(file)))
        // No colour codes in a file.
        .write_style(env_logger::WriteStyle::Never)
        .try_init();
    if started.is_ok() {
        log::info!("{name} {} started", env!("CARGO_PKG_VERSION"));
    }
}

/// Write panics (message, location, backtrace), also those that are caught, to
/// `<root>/<file>` and in short to the log. Not those `ignored` says are no
/// crash, and one that comes again and again (caught in every frame) only the
/// first time: it would push the first ones out of the files.
pub fn keep_crashes(
    root: &Path,
    program: &'static str,
    file: &str,
    ignored: impl Fn(&PanicHookInfo<'_>) -> bool + Send + Sync + 'static,
) {
    let file = LogFile::new(root.join(file), FULL);
    let last = Mutex::new(String::new());
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if ignored(info) {
            return;
        }
        let at = info.location().map(ToString::to_string).unwrap_or_default();
        // Never waiting here: another thread may be in the middle of its panic.
        let again = last
            .try_lock()
            .is_ok_and(|mut last| std::mem::replace(&mut *last, at.clone()) == at);
        if again {
            default(info);
            return;
        }
        let report = format!(
            "{program} {} crashed at {:?}\n{info}\n\n{}\n\n",
            env!("CARGO_PKG_VERSION"),
            std::time::SystemTime::now(),
            std::backtrace::Backtrace::force_capture(),
        );
        let _ = file.append(report.as_bytes());
        log::error!("{info}");
        default(info);
    }));
}

/// A file that is appended to and set aside when full. Opened for each
/// message: another start of the program may have set it aside meanwhile, and
/// the user may have deleted it.
struct LogFile {
    path: PathBuf,
    full: u64,
}

impl LogFile {
    fn new(path: PathBuf, full: u64) -> Self {
        Self { path, full }
    }

    fn append(&self, text: &[u8]) -> std::io::Result<()> {
        let size = std::fs::metadata(&self.path).map_or(0, |m| m.len());
        if size > 0 && size.saturating_add(text.len() as u64) > self.full {
            self.set_aside();
        }
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut file = File::options().create(true).append(true).open(&self.path)?;
        file.write_all(text)
    }

    /// `x.log` becomes `x.log.1`, that one `x.log.2`.
    fn set_aside(&self) {
        let old = |n: u8| {
            let mut name = self.path.clone().into_os_string();
            name.push(format!(".{n}"));
            PathBuf::from(name)
        };
        let _ = std::fs::rename(old(1), old(2));
        // Another program holds it: emptied instead, so that it never grows
        // without limit.
        if std::fs::rename(&self.path, old(1)).is_err() {
            let _ = File::create(&self.path);
        }
    }
}

/// A message that cannot be written is dropped: nothing else depends on it.
impl Write for LogFile {
    fn write(&mut self, text: &[u8]) -> std::io::Result<usize> {
        if cfg!(debug_assertions) {
            let _ = std::io::stderr().write_all(text);
        }
        let _ = self.append(text);
        Ok(text.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("peekture-logs-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn a_full_log_is_set_aside_and_the_oldest_goes() {
        let dir = folder("full");
        let path = dir.join("logs").join("x.log");
        // Two starts of the program, writing in turn.
        let logs = [(); 2].map(|()| LogFile::new(path.clone(), 20));
        for n in 0..9 {
            logs[n % 2]
                .append(format!("message {n}\n").as_bytes())
                .unwrap();
        }
        let read = |name: &str| std::fs::read_to_string(dir.join("logs").join(name)).unwrap();
        assert_eq!(read("x.log"), "message 8\n");
        assert_eq!(read("x.log.1"), "message 6\nmessage 7\n");
        assert_eq!(read("x.log.2"), "message 4\nmessage 5\n");
        let files = std::fs::read_dir(dir.join("logs")).unwrap().count();
        assert_eq!(files, 3, "older ones are gone");

        // One message larger than a whole file is kept.
        let log = LogFile::new(path, 20);
        log.append(&[b'x'; 50]).unwrap();
        log.append(b"next\n").unwrap();
        assert_eq!(read("x.log.1").len(), 50);
        assert_eq!(read("x.log"), "next\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Also one that is caught, in the crash file and in the log.
    #[test]
    fn a_crash_is_kept_in_both_files() {
        let dir = folder("crash");
        start(&dir, "test");
        let ignored = |info: &PanicHookInfo<'_>| info.to_string().contains("no crash");
        keep_crashes(&dir, "Peekture", "crash.log", ignored);
        for message in ["for the test", "no crash", "for the test"] {
            let _ = std::panic::catch_unwind(|| std::panic::panic_any(message));
        }
        let _ = std::panic::take_hook();
        for file in [dir.join("crash.log"), dir.join("logs").join("test.log")] {
            let text = std::fs::read_to_string(&file).unwrap();
            let times = text.matches("for the test").count();
            assert_eq!(times, 1, "{file:?}: {text}");
            assert!(!text.contains("no crash"), "{file:?}: {text}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
