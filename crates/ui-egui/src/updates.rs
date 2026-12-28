//! Whether a newer Peekture is out: once a day (Edit ▸ Editor Settings…
//! switches it off) and with Help ▸ Check for Updates…, GitHub is asked for the latest
//! release. Nothing about the user or the computer is sent, and nothing is
//! downloaded or installed: the user is told, and gets the release's page.

use crate::settings::Settings;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant, SystemTime};

const LATEST: &str = "https://api.github.com/repos/Rojbas/Peekture/releases/latest";
const PAGES: &str = "https://github.com/Rojbas/Peekture/releases/tag";

const DAY: u64 = 24 * 60 * 60;
/// Until the next try after a failed daily one.
const AGAIN: Duration = Duration::from_secs(60 * 60);
/// For the whole answer. The dialog waits for it, and the limit for our other
/// requests is one for large downloads.
const PATIENCE: Duration = Duration::from_secs(30);
/// The answer is a few kilobytes.
const LONGEST_ANSWER: u64 = 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(u32, u32, u32);

impl Version {
    /// "0.2.0", or a release's tag "v0.2.0".
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.strip_prefix('v').unwrap_or(text).split('.');
        let mut next = || parts.next()?.parse().ok();
        let version = Self(next()?, next()?, next()?);
        parts.next().is_none().then_some(version)
    }

    /// The running one.
    pub fn current() -> Self {
        Self::parse(env!("CARGO_PKG_VERSION")).unwrap_or(Self(0, 0, 0))
    }

    /// Where it can be downloaded. Made from the numbers alone: nothing else
    /// of the answer, or of the settings file, gets into it.
    pub fn page(self) -> String {
        format!("{PAGES}/v{self}")
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

type Answer = Result<Version, String>;

#[derive(Default)]
pub struct Updates {
    /// Ask once a day. Only the program itself does: no test and no picture
    /// of the app reaches the network.
    pub daily: bool,
    pub waiting: Option<Receiver<Answer>>,
    /// Why the last try found nothing out.
    pub failed: Option<String>,
    tried: Option<Instant>,
}

impl Updates {
    /// Take the answer when it is there, and ask when a day has passed. Every frame.
    pub fn tick(&mut self, ctx: &egui::Context, settings: &mut Settings) {
        if let Some(rx) = &self.waiting {
            let answer = match rx.try_recv() {
                Err(TryRecvError::Empty) => return,
                Ok(answer) => answer,
                Err(TryRecvError::Disconnected) => Err("it stopped unexpectedly".into()),
            };
            self.waiting = None;
            match answer {
                Ok(newest) => {
                    settings.newest_version = Some(newest.to_string());
                    settings.updates_checked = now();
                }
                Err(e) => {
                    log::warn!("looking for a new version: {e}");
                    self.failed = Some(e);
                }
            }
        }
        let due = self.daily
            && settings.check_for_updates
            // Also when the clock was set back.
            && now().abs_diff(settings.updates_checked) >= DAY
            && self.tried.is_none_or(|t| t.elapsed() >= AGAIN);
        if due {
            self.ask(ctx);
        }
    }

    pub fn ask(&mut self, ctx: &egui::Context) {
        if self.waiting.is_some() {
            return;
        }
        self.failed = None;
        self.tried = Some(Instant::now());
        let (tx, rx) = channel();
        self.waiting = Some(rx);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(latest(LATEST, PATIENCE));
            ctx.request_repaint();
        });
    }
}

fn now() -> u64 {
    let since = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    since.map_or(0, |d| d.as_secs())
}

/// The newest version seen, if it is newer than this one.
pub fn newer(settings: &Settings) -> Option<Version> {
    let newest = Version::parse(settings.newest_version.as_deref()?)?;
    (newest > Version::current()).then_some(newest)
}

/// The version to tell the user about unasked: not one they skipped.
pub fn notice(settings: &Settings) -> Option<Version> {
    let skipped = settings.skipped_version.as_deref().and_then(Version::parse);
    newer(settings).filter(|v| settings.check_for_updates && Some(*v) != skipped)
}

fn latest(url: &str, patience: Duration) -> Answer {
    let ask = || -> Result<String, Box<dyn std::error::Error>> {
        let mut answer = peekture_ocr::models::http_agent()
            .get(url)
            // GitHub refuses requests without a name.
            .header("User-Agent", "Peekture")
            .header("Accept", "application/vnd.github+json")
            .config()
            .timeout_global(Some(patience))
            .build()
            .call()?;
        let body = answer.body_mut().with_config().limit(LONGEST_ANSWER);
        Ok(body.read_to_string()?)
    };
    let text = ask().map_err(|e| e.to_string())?;
    version_in(&text).ok_or_else(|| "the answer names no version".to_owned())
}

fn version_in(answer: &str) -> Option<Version> {
    let json: serde_json::Value = serde_json::from_str(answer).ok()?;
    Version::parse(json.get("tag_name")?.as_str()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read as _, Write as _};

    #[test]
    fn versions_are_compared_by_their_numbers() {
        let v = |t: &str| Version::parse(t).unwrap();
        assert!(v("0.10.0") > v("0.9.9") && v("1.0.0") > v("0.99.99"));
        assert_eq!(v("v0.2.0"), v("0.2.0"));
        assert_eq!(v("v0.2.0").page(), format!("{PAGES}/v0.2.0"));
        assert_eq!(Version::current().to_string(), env!("CARGO_PKG_VERSION"));
        for text in [
            "",
            "v",
            "1.2",
            "1.2.3.4",
            "1.2.3-beta",
            "1.2.99999999999",
            "1.2.3 & x",
        ] {
            assert_eq!(Version::parse(text), None, "{text}");
        }
    }

    #[test]
    fn only_a_newer_version_not_skipped_is_told() {
        let told = |newest: Option<&str>, skipped: Option<&str>, on| {
            let settings = Settings {
                newest_version: newest.map(str::to_owned),
                skipped_version: skipped.map(str::to_owned),
                check_for_updates: on,
                ..Settings::default()
            };
            notice(&settings).is_some()
        };
        assert!(told(Some("999.0.0"), None, true));
        assert!(told(Some("999.0.1"), Some("999.0.0"), true), "newer again");
        assert!(!told(Some("999.0.0"), Some("999.0.0"), true));
        assert!(!told(Some("999.0.0"), None, false), "switched off");
        assert!(!told(Some(env!("CARGO_PKG_VERSION")), None, true));
        assert!(!told(Some("0.0.1"), None, true), "a newer build of our own");
        assert!(!told(Some("damaged"), None, true) && !told(None, None, true));
    }

    /// One answer from a server on this computer.
    fn serve(status: &str, body: &str) -> (String, std::thread::JoinHandle<String>) {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/latest", server.local_addr().unwrap());
        let answer = format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let served = std::thread::spawn(move || {
            let (mut stream, _) = server.accept().unwrap();
            let mut request = Vec::new();
            let mut part = [0u8; 1024];
            while !request.ends_with(b"\r\n\r\n") {
                let n = stream.read(&mut part).unwrap();
                request.extend_from_slice(&part[..n]);
            }
            stream.write_all(answer.as_bytes()).unwrap();
            String::from_utf8(request).unwrap()
        });
        (url, served)
    }

    #[test]
    fn the_latest_release_is_read_from_the_answer() {
        for (status, body, version) in [
            (
                "200 OK",
                r#"{"tag_name":"v0.3.1","body":"news"}"#,
                Some("0.3.1"),
            ),
            ("200 OK", r#"{"tag_name":"v1/../../x"}"#, None),
            ("200 OK", r#"{"tag_name":7}"#, None),
            ("200 OK", "<html>", None),
            ("404 Not Found", r#"{"tag_name":"v0.3.1"}"#, None),
        ] {
            let (url, served) = serve(status, body);
            let found = latest(&url, PATIENCE);
            assert_eq!(
                found.clone().ok().map(|v| v.to_string()).as_deref(),
                version
            );
            let request = served.join().unwrap().to_lowercase();
            assert!(request.contains("user-agent: peekture\r\n"), "{request}");
        }
    }

    /// The dialog said "Looking…" for a quarter of an hour.
    #[test]
    fn an_answer_that_stops_midway_is_given_up() {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/latest", server.local_addr().unwrap());
        let (done, wait) = channel::<()>();
        let served = std::thread::spawn(move || {
            let (mut stream, _) = server.accept().unwrap();
            let answer = br#"{"tag_name":"v0.3.1"}"#;
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n",
                answer.len()
            );
            stream.write_all(head.as_bytes()).unwrap();
            // The rest comes far too late, or nobody waits any more.
            let _ = wait.recv_timeout(Duration::from_secs(5));
            let _ = stream.write_all(answer);
        });
        assert!(latest(&url, Duration::from_millis(300)).is_err());
        drop(done);
        served.join().unwrap();
    }

    /// Asked once a day, never without being told to, and not again and again
    /// without a connection.
    #[test]
    fn the_daily_look_is_once_a_day() {
        let ctx = egui::Context::default();
        let mut settings = Settings::default();
        let mut updates = Updates::default();
        let answer = |a: Answer| {
            let (tx, rx) = channel();
            tx.send(a).unwrap();
            Some(rx)
        };
        updates.tick(&ctx, &mut settings);
        assert!(updates.tried.is_none(), "only the program itself asks");

        updates.waiting = answer(Ok(Version(999, 0, 0)));
        updates.tick(&ctx, &mut settings);
        assert_eq!(newer(&settings), Some(Version(999, 0, 0)));
        let checked = settings.updates_checked;
        assert!(checked > 0 && updates.waiting.is_none());

        // A failed look keeps what is known, and is not one.
        settings.updates_checked = 5;
        updates.waiting = answer(Err("no connection".into()));
        updates.tried = Some(Instant::now());
        updates.daily = true;
        updates.tick(&ctx, &mut settings);
        assert!(newer(&settings).is_some() && settings.updates_checked == 5);
        assert!(updates.failed.is_some() && updates.waiting.is_none());

        updates.tried = None;
        for (at, on) in [(checked, true), (5, false)] {
            settings.updates_checked = at;
            settings.check_for_updates = on;
            updates.tick(&ctx, &mut settings);
            assert!(updates.tried.is_none(), "{at} {on}");
        }
    }
}
