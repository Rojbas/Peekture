//! PaddleOCR model files: where they come from, where they live on disk, and
//! how they are verified and downloaded.
//!
//! The models are the official PP-OCRv6 *small* ONNX exports published by
//! PaddlePaddle (Apache-2.0). `cargo xtask dist` puts them in a `models` folder
//! beside the program. Where that is missing or damaged (a developer build, a
//! deleted folder), the first use downloads the two archives (~31 MB) into the
//! data folder and keeps only the files we need. Every file is checked against
//! a pinned SHA-256 before it is used.

use crate::{OcrError, Result, Step, Watch, tell};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, sync_channel};
use std::time::{Duration, Instant};

const BASE: &str =
    "https://paddle-model-ecology.bj.bcebos.com/paddlex/official_inference_model/paddle3.0.0/";

/// One file we keep, extracted from an official archive.
pub struct ModelFile {
    /// Archive name below [`BASE`].
    pub archive: &'static str,
    /// Path of the file inside the archive.
    pub member: &'static str,
    /// File name in the models directory.
    pub dest: &'static str,
    /// Its size in bytes.
    pub size: u64,
    /// Expected SHA-256 (hex) of the extracted file.
    pub sha256: &'static str,
}

pub const DETECTION: ModelFile = ModelFile {
    archive: "PP-OCRv6_small_det_onnx_infer.tar",
    member: "PP-OCRv6_small_det_onnx_infer/inference.onnx",
    dest: "ppocrv6_small_det.onnx",
    size: 9_880_512,
    sha256: "d73e0058b7a8086bbd57f3d10b8bcd4ff95363f67e06e2762b5e814fe9c9410e",
};

pub const RECOGNITION: ModelFile = ModelFile {
    archive: "PP-OCRv6_small_rec_onnx_infer.tar",
    member: "PP-OCRv6_small_rec_onnx_infer/inference.onnx",
    dest: "ppocrv6_small_rec.onnx",
    size: 21_159_378,
    sha256: "5435fd747c9e0efe15a96d0b378d5bd157e9492ed8fd80edf08f30d02fa24634",
};

/// The recognizer's config; its `PostProcess.character_dict` is the alphabet.
pub const RECOGNITION_CONFIG: ModelFile = ModelFile {
    archive: "PP-OCRv6_small_rec_onnx_infer.tar",
    member: "PP-OCRv6_small_rec_onnx_infer/inference.yml",
    dest: "ppocrv6_small_rec.yml",
    size: 150_579,
    sha256: "ab078671bb49f06228eadccd34f1bb501e157f7a047095ffb943ba81512c77d1",
};

pub const FILES: [ModelFile; 3] = [DETECTION, RECOGNITION, RECOGNITION_CONFIG];

/// Model files of the previous engine (ocrs); removed once the new ones exist.
const LEGACY_FILES: [&str; 2] = ["text-detection.rten", "text-recognition.rten"];

/// The folders the model files are looked for in.
#[derive(Clone, Debug)]
pub struct ModelDirs {
    /// The one that came with the program, looked in first. Only ever read: it
    /// may lie below Program Files.
    pub shipped: Option<PathBuf>,
    /// The one in the data folder, where missing files are downloaded to.
    pub downloaded: PathBuf,
}

impl ModelDirs {
    /// The `models` folder beside the running program, then `downloaded`.
    pub fn beside_program(downloaded: PathBuf) -> Self {
        let exe = std::env::current_exe().ok();
        Self {
            shipped: exe.and_then(|p| Some(p.parent()?.join("models"))),
            downloaded,
        }
    }

    /// Whether one of the folders is complete, going by the file sizes: cheap
    /// enough for every frame. Whether the files are intact is known only once
    /// they are loaded.
    pub fn present(&self) -> bool {
        self.first(&FILES, has_size).is_some()
    }

    /// The first folder in which every one of `files` passes `check`.
    fn first(&self, files: &[ModelFile], check: fn(&Path, &ModelFile) -> bool) -> Option<&Path> {
        [self.shipped.as_deref(), Some(&self.downloaded)]
            .into_iter()
            .flatten()
            .find(|dir| files.iter().all(|f| check(dir, f)))
    }

    /// The folder to load the models from, downloading them if none has them
    /// all intact.
    pub(crate) fn locate(&self, watch: &mut Watch) -> Result<&Path> {
        let dir = match self.first(&FILES, is_intact) {
            Some(dir) => dir,
            None => {
                if let Some(dir) = self.shipped.as_deref().filter(|d| d.is_dir()) {
                    log::warn!("the models in {} are damaged or incomplete", dir.display());
                }
                ensure_models(&self.downloaded, watch)?;
                &self.downloaded
            }
        };
        for old in LEGACY_FILES {
            let _ = std::fs::remove_file(self.downloaded.join(old));
        }
        Ok(dir)
    }
}

fn has_size(dir: &Path, file: &ModelFile) -> bool {
    std::fs::metadata(dir.join(file.dest)).is_ok_and(|m| m.is_file() && m.len() == file.size)
}

/// Whether `file` is in `dir` with the pinned checksum: a damaged model may
/// load and then miss text
/// (`damaged_or_incomplete_shipped_models_fall_back`).
fn is_intact(dir: &Path, file: &ModelFile) -> bool {
    has_size(dir, file)
        && std::fs::File::open(dir.join(file.dest)).is_ok_and(|mut f| {
            let mut hasher = Sha256::new();
            std::io::copy(&mut f, &mut hasher).is_ok() && hex(&hasher.finalize()) == file.sha256
        })
}

/// Download and verify every model file that is not in `models_dir` intact.
pub fn ensure_models(models_dir: &Path, watch: &mut Watch) -> Result<()> {
    std::fs::create_dir_all(models_dir)?;
    let wanted: Vec<&ModelFile> = FILES.iter().filter(|f| !is_intact(models_dir, f)).collect();
    let archives: Vec<(&str, u64)> = [DETECTION.archive, RECOGNITION.archive]
        .into_iter()
        .filter(|a| wanted.iter().any(|f| f.archive == *a))
        // An archive is little more than its files.
        .map(|a| {
            let files = FILES.iter().filter(|f| f.archive == a);
            (a, files.map(|f| f.size).sum())
        })
        .collect();
    let total = archives.iter().map(|(_, size)| size).sum();
    let mut before = 0;
    let agent = http_agent();
    for (archive, size) in archives {
        let url = format!("{BASE}{archive}");
        log::info!("downloading {url}");
        let tmp = models_dir.join(format!("{archive}.part"));
        let limits = Limits {
            // The archives hold a little more than the files.
            most: size.saturating_mul(2),
            window: WATCH_WINDOW,
        };
        let result = download(&agent, &url, &tmp, &limits, &mut |got| {
            let done = before + got.min(size);
            tell(watch, Step::Downloading { done, total })
        })
        .and_then(|()| {
            let wanted: Vec<_> = wanted.iter().filter(|f| f.archive == archive).collect();
            extract(&tmp, models_dir, &wanted)
        });
        let _ = std::fs::remove_file(&tmp);
        result.map_err(|stop| match stop {
            Stop::Told(e) => e,
            Stop::Failed(msg) => OcrError::Download {
                file: archive.into(),
                msg,
            },
        })?;
        before += size;
    }
    Ok(())
}

/// Download `url` to `dest`, a file of `size` bytes with this checksum;
/// another one is deleted. `got` is told the bytes so far, and ends it with an
/// error.
pub fn fetch(
    url: &str,
    dest: &Path,
    size: u64,
    sha256: &str,
    got: &mut dyn FnMut(u64) -> Result<()>,
) -> Result<()> {
    let limits = Limits {
        most: size,
        window: WATCH_WINDOW,
    };
    let done = download(&http_agent(), url, dest, &limits, got).and_then(|()| {
        let mut file = std::fs::File::open(dest)?;
        let mut hasher = Sha256::new();
        std::io::copy(&mut file, &mut hasher)?;
        if hex(&hasher.finalize()) == sha256 {
            Ok(())
        } else {
            Err("the file is damaged".to_owned().into())
        }
    });
    done.map_err(|stop| {
        let _ = std::fs::remove_file(dest);
        match stop {
            Stop::Told(e) => e,
            Stop::Failed(msg) => OcrError::Download {
                file: dest
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                msg,
            },
        }
    })
}

/// What every request of ours goes through.
pub fn http_agent() -> ureq::Agent {
    use ureq::tls::{RootCerts, TlsConfig};
    // Use the OS certificate store so corporate TLS proxies work too.
    let tls = TlsConfig::builder()
        .root_certs(RootCerts::PlatformVerifier)
        .build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_connect(Some(Duration::from_secs(20)))
        // A server that accepts and never answers
        // (`an_answer_is_not_waited_for_long`).
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .timeout_global(Some(Duration::from_secs(900)))
        .build()
        .into()
}

/// A connection slower than this over a [`WATCH_WINDOW`] is dropped and the
/// download resumes on a fresh one. PaddlePaddle's CDN hands out very
/// different speeds per connection (measured: 30 KB/s to 4.5 MB/s for the
/// same file), and a slow connection stays slow.
const MIN_SPEED: u64 = 256 * 1024;
const WATCH_WINDOW: Duration = Duration::from_secs(6);
const MAX_RECONNECTS: u32 = 12;

/// What a download may take.
struct Limits {
    /// Bytes. Far more than the file has is not the file.
    most: u64,
    /// Over what time the speed is measured ([`WATCH_WINDOW`]).
    window: Duration,
}

/// How long to wait for data before asking again whether to go on.
const TICK: Duration = Duration::from_millis(100);

/// Why a download ended early.
#[derive(Debug)]
enum Stop {
    /// Whoever watches said so, or the disk is full or cannot be written.
    Told(OcrError),
    /// The server or the connection.
    Failed(String),
}

impl From<std::io::Error> for Stop {
    fn from(e: std::io::Error) -> Self {
        Self::Told(e.into())
    }
}

impl From<String> for Stop {
    fn from(msg: String) -> Self {
        Self::Failed(msg)
    }
}

/// What a request brings, in order.
enum Part {
    /// The answer has come; whether it goes on where it was asked to.
    Answer {
        resumed: bool,
    },
    Data(Vec<u8>),
    End,
}

/// Why a request brought no more.
struct Broken {
    msg: String,
    /// The server does not go on where the file ends so far: only the whole
    /// file will do.
    start_over: bool,
}

impl Broken {
    fn off(e: &dyn std::fmt::Display) -> Self {
        Self {
            msg: e.to_string(),
            start_over: false,
        }
    }
}

/// The first byte of an answer, from its `Content-Range` (`bytes 5-9/10`).
fn range_start(content_range: &str) -> Option<u64> {
    let range = content_range.trim().strip_prefix("bytes ")?;
    range.split_once('-')?.0.trim().parse().ok()
}

/// Reads `url` from byte `from` on a thread of its own: connecting and
/// reading block for as long as nothing arrives, and Cancel must not wait for
/// that (`a_download_is_cancelled_while_nothing_arrives`). The thread ends
/// when the receiver is gone, or with the agent's time limits.
fn request(
    agent: &ureq::Agent,
    url: &str,
    from: u64,
) -> std::io::Result<Receiver<std::result::Result<Part, Broken>>> {
    let mut req = agent.get(url);
    if from > 0 {
        req = req.header("Range", format!("bytes={from}-"));
    }
    let (tx, rx) = sync_channel(16);
    std::thread::Builder::new()
        .name("peekture-download".into())
        .spawn(move || {
            // An error to send means that nobody listens any more.
            let read = || -> std::result::Result<(), Broken> {
                let res = req.call().map_err(|e| Broken {
                    // 416: there is nothing from that byte on.
                    start_over: matches!(e, ureq::Error::StatusCode(416)),
                    ..Broken::off(&e)
                })?;
                let resumed = res.status().as_u16() == 206;
                let range = res.headers().get("content-range");
                let range = range.and_then(|v| range_start(v.to_str().ok()?));
                if resumed && range != Some(from) {
                    return Err(Broken {
                        msg: "the server sent another part of the file".into(),
                        start_over: true,
                    });
                }
                let mut reader = res.into_body().into_reader();
                if tx.send(Ok(Part::Answer { resumed })).is_err() {
                    return Ok(());
                }
                loop {
                    let mut buf = vec![0u8; 64 * 1024];
                    let n = reader.read(&mut buf).map_err(|e| Broken::off(&e))?;
                    buf.truncate(n);
                    let part = if n == 0 { Part::End } else { Part::Data(buf) };
                    if tx.send(Ok(part)).is_err() || n == 0 {
                        return Ok(());
                    }
                }
            };
            if let Err(e) = read() {
                let _ = tx.send(Err(e));
            }
        })?;
    Ok(rx)
}

/// Downloads `url` to `dest`. `got` is told the bytes so far, at least every
/// [`TICK`], and ends the download with an error. A connection that is slow or
/// breaks off is replaced by a new one that goes on from there, up to
/// [`MAX_RECONNECTS`] times; one that brings nothing at all ends it.
fn download(
    agent: &ureq::Agent,
    url: &str,
    dest: &Path,
    limits: &Limits,
    got: &mut dyn FnMut(u64) -> Result<()>,
) -> std::result::Result<(), Stop> {
    let mut out = std::fs::File::create(dest)?;
    let mut done: u64 = 0;
    let mut reconnects = 0;
    loop {
        let parts = request(agent, url, done)?;
        let asked = Instant::now();
        // Since when the speed is measured (from the answer on), and the bytes since.
        let mut window: Option<(Instant, u64)> = None;
        let broken = loop {
            got(done).map_err(Stop::Told)?;
            match parts.recv_timeout(TICK) {
                Ok(Ok(Part::Answer { resumed })) => {
                    if done > 0 && !resumed {
                        // Server ignored the range: start over.
                        start_over(&mut out, &mut done)?;
                    }
                    window = Some((Instant::now(), 0));
                }
                Ok(Ok(Part::Data(chunk))) => {
                    out.write_all(&chunk)?;
                    done += chunk.len() as u64;
                    if done > limits.most {
                        return Err("far more data than the file has".to_owned().into());
                    }
                    if let Some((_, bytes)) = &mut window {
                        *bytes += chunk.len() as u64;
                    }
                }
                Ok(Ok(Part::End)) => return Ok(out.flush()?),
                Ok(Err(broken)) => break Some(broken),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    break Some(Broken::off(&"the connection broke off"));
                }
            }
            if let Some((start, bytes)) = window
                && start.elapsed() >= limits.window
            {
                let speed = bytes * 1000 / start.elapsed().as_millis().max(1) as u64;
                if speed < MIN_SPEED && reconnects < MAX_RECONNECTS {
                    log::info!(
                        "slow connection ({} KB/s), reconnecting at byte {done}",
                        speed / 1024
                    );
                    break None;
                }
                window = Some((Instant::now(), 0));
            }
        };
        if let Some(broken) = broken {
            if done == 0 || reconnects >= MAX_RECONNECTS {
                return Err(broken.msg.into());
            }
            log::info!("{}, reconnecting at byte {done}", broken.msg);
            if broken.start_over {
                start_over(&mut out, &mut done)?;
            }
            // Not all at once: the network may be gone for a few seconds.
            while asked.elapsed() < limits.window / 3 {
                got(done).map_err(Stop::Told)?;
                std::thread::sleep(TICK.min(limits.window / 3));
            }
        }
        reconnects += 1;
    }
}

fn start_over(out: &mut std::fs::File, done: &mut u64) -> std::io::Result<()> {
    out.set_len(0)?;
    std::io::Seek::rewind(out)?;
    *done = 0;
    Ok(())
}

/// Extract `wanted` from the tar at `archive`, verifying each SHA-256. A
/// file is only renamed into place after its checksum matched.
fn extract(archive: &Path, dir: &Path, wanted: &[&&ModelFile]) -> std::result::Result<(), Stop> {
    let file = std::fs::File::open(archive)?;
    let mut tar = tar::Archive::new(file);
    let mut done = 0;
    for entry in tar.entries().map_err(|e| e.to_string())? {
        let mut entry = entry.map_err(|e| e.to_string())?;
        let path = entry
            .path()
            .map_err(|e| e.to_string())?
            .to_string_lossy()
            .replace('\\', "/");
        let Some(m) = wanted.iter().find(|m| m.member == path) else {
            continue;
        };
        let part = dir.join(format!("{}.part", m.dest));
        let mut out = std::fs::File::create(&part)?;
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = entry.read(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            let chunk = buf
                .get(..n)
                .ok_or_else(|| "reader overran its buffer".to_owned())?;
            hasher.update(chunk);
            out.write_all(chunk)?;
        }
        out.flush()?;
        drop(out);
        let got = hex(&hasher.finalize());
        if got != m.sha256 {
            let _ = std::fs::remove_file(&part);
            return Err(format!("{} failed verification (sha256 {got})", m.dest).into());
        }
        std::fs::rename(&part, dir.join(m.dest))?;
        done += 1;
    }
    if done == wanted.len() {
        Ok(())
    } else {
        Err(format!(
            "archive is missing {} expected file(s)",
            wanted.len() - done
        )
        .into())
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The recognizer's alphabet from its official config file. Index `i` here is
/// model class `i + 1` (class 0 is the CTC blank; the class after the last
/// entry is a space).
pub fn load_alphabet(path: &Path) -> Result<Vec<String>> {
    let bad = |msg: String| OcrError::Model {
        file: RECOGNITION_CONFIG.dest.into(),
        msg,
    };
    let src = std::fs::read_to_string(path)?;
    let docs = yaml_rust2::YamlLoader::load_from_str(&src).map_err(|e| bad(e.to_string()))?;
    let dict = docs
        .first()
        .and_then(|d| d["PostProcess"]["character_dict"].as_vec())
        .ok_or_else(|| bad("no PostProcess.character_dict".into()))?;
    // YAML turns some one-character entries into numbers or booleans; keep
    // their original text so class indices stay aligned.
    let alphabet: Vec<String> = dict
        .iter()
        .map(|v| match v {
            yaml_rust2::Yaml::String(s) | yaml_rust2::Yaml::Real(s) => s.clone(),
            yaml_rust2::Yaml::Integer(i) => i.to_string(),
            yaml_rust2::Yaml::Boolean(b) => b.to_string(),
            _ => String::new(),
        })
        .collect();
    if alphabet.len() < 100 {
        return Err(bad(format!("alphabet has only {} entries", alphabet.len())));
    }
    Ok(alphabet)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ABC: ModelFile = ModelFile {
        archive: "",
        member: "",
        dest: "abc",
        size: 3,
        sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
    };
    const EMPTY: ModelFile = ModelFile {
        dest: "empty",
        size: 0,
        sha256: "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
        ..ABC
    };

    /// The shipped models are used when they are whole; else those downloaded
    /// before, and only when neither will do is anything downloaded.
    #[test]
    fn damaged_or_incomplete_shipped_models_fall_back() {
        let root = std::env::temp_dir().join(format!("peekture-models-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (shipped, downloaded) = (root.join("shipped"), root.join("downloaded"));
        for dir in [&shipped, &downloaded] {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::write(dir.join("empty"), "").unwrap();
        }
        let dirs = ModelDirs {
            shipped: Some(shipped.clone()),
            downloaded: downloaded.clone(),
        };
        let found = |check| dirs.first(&[ABC, EMPTY], check).map(Path::to_path_buf);
        assert_eq!(found(is_intact), None);

        std::fs::write(shipped.join("abc"), "abc").unwrap();
        assert_eq!(found(is_intact), Some(shipped.clone()), "nothing in <data>");
        std::fs::write(downloaded.join("abc"), "abc").unwrap();
        assert_eq!(found(is_intact), Some(shipped.clone()), "in both");

        // Altered with its size kept, cut off, gone.
        std::fs::write(shipped.join("abc"), "abd").unwrap();
        assert_eq!(found(is_intact), Some(downloaded.clone()));
        std::fs::write(shipped.join("abc"), "ab").unwrap();
        assert_eq!(found(is_intact), Some(downloaded.clone()));
        assert_eq!(
            found(has_size),
            Some(downloaded.clone()),
            "the panel's note"
        );
        std::fs::remove_dir_all(&shipped).unwrap();
        assert_eq!(found(is_intact), Some(downloaded.clone()));
        std::fs::write(downloaded.join("abc"), "").unwrap();
        assert_eq!(found(is_intact), None);
        assert_eq!(found(has_size), None);
        std::fs::remove_dir_all(&root).ok();
    }

    /// What the test server does with a connection after its answer.
    #[derive(Clone, Copy)]
    enum Then {
        /// Open and silent for as long as the test runs (10 s at most).
        Stay,
        Close,
    }
    use Then::{Close, Stay};

    /// Answers one connection after the other. Its address, and the first
    /// byte each request asked for.
    fn server(answers: Vec<(&'static str, Then)>) -> (String, Receiver<u64>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/m.tar", listener.local_addr().unwrap());
        let (asked, requests) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut open = Vec::new();
            for (answer, then) in answers {
                let (mut socket, _) = listener.accept().unwrap();
                let mut request = [0; 4096];
                let n = socket.read(&mut request).unwrap_or(0);
                let request = String::from_utf8_lossy(&request[..n]).to_lowercase();
                let from = request
                    .lines()
                    .find_map(|l| l.strip_prefix("range: bytes=")?.strip_suffix('-'));
                let _ = asked.send(from.map_or(0, |f| f.parse().unwrap()));
                let _ = socket.write_all(answer.as_bytes());
                if matches!(then, Stay) {
                    open.push(socket);
                }
            }
            std::thread::sleep(Duration::from_secs(10));
        });
        (url, requests)
    }

    const HALF: &str = "HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\n12345";
    const REST: &str = "HTTP/1.1 206 Partial Content\r\nContent-Length: 5\r\n\
                        Content-Range: bytes 5-9/10\r\n\r\n67890";
    const WHOLE: &str = "HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nabcdefghij";

    /// The file a download from such a server makes, and where its requests
    /// began.
    fn fetched(
        name: &str,
        answers: Vec<(&'static str, Then)>,
    ) -> (std::result::Result<String, Stop>, Vec<u64>) {
        let (url, requests) = server(answers);
        let dest = std::env::temp_dir().join(format!("peekture-dl-{name}-{}", std::process::id()));
        let limits = Limits {
            most: 20,
            window: Duration::from_millis(300),
        };
        let end = download(&local_agent(), &url, &dest, &limits, &mut |_| Ok(()));
        let file = std::fs::read_to_string(&dest).unwrap();
        std::fs::remove_file(&dest).ok();
        (end.map(|()| file), requests.try_iter().collect())
    }

    /// A download is kept only when it is the file that was announced: an
    /// update is run.
    #[test]
    fn a_file_with_another_checksum_is_not_kept() {
        let dest = std::env::temp_dir().join(format!("peekture-fetch-{}", std::process::id()));
        // Of "abcdefghij".
        let right = "72399361da6a7754fec986dca5b7cbaf1c810a28ded4abaf56b2106d06cb78b0";
        for (size, sum, kept) in [
            (10, right, true),
            (10, ABC.sha256, false),
            (9, right, false),
        ] {
            let (url, _requests) = server(vec![(WHOLE, Stay)]);
            let end = fetch(&url, &dest, size, sum, &mut |_| Ok(()));
            assert_eq!((end.is_ok(), dest.exists()), (kept, kept), "{size} {sum}");
        }
        std::fs::remove_file(&dest).ok();
    }

    /// A connection that is slow or breaks off costs nothing that has come.
    #[test]
    fn a_download_goes_on_where_it_stopped() {
        for (name, then) in [("slow", Stay), ("broken", Close)] {
            let (file, asked) = fetched(name, vec![(HALF, then), (REST, Stay)]);
            assert_eq!(file.unwrap(), "1234567890", "{name}");
            assert_eq!(asked, [0, 5], "{name}");
        }
        // The next connection breaks off too, before it says anything.
        let answers = vec![(HALF, Close), ("", Close), (REST, Stay)];
        let (file, asked) = fetched("twice", answers);
        assert_eq!(file.unwrap(), "1234567890");
        assert_eq!(asked, [0, 5, 5]);
    }

    /// A server that does not go on at the byte asked for: the file is not
    /// patched together from parts that do not fit.
    #[test]
    fn a_download_that_cannot_go_on_starts_over() {
        let (file, asked) = fetched("all", vec![(HALF, Close), (WHOLE, Stay)]);
        assert_eq!(file.unwrap(), "abcdefghij", "the range ignored");
        assert_eq!(asked, [0, 5]);
        let elsewhere = "HTTP/1.1 206 Partial Content\r\nContent-Length: 7\r\n\
                         Content-Range: bytes 3-9/10\r\n\r\n4567890";
        let unsaid = "HTTP/1.1 206 Partial Content\r\nContent-Length: 5\r\n\r\n67890";
        let none =
            "HTTP/1.1 416 Range Not Satisfiable\r\nConnection: close\r\nContent-Length: 0\r\n\r\n";
        for (name, answer) in [("elsewhere", elsewhere), ("unsaid", unsaid), ("416", none)] {
            let (file, asked) = fetched(name, vec![(HALF, Close), (answer, Stay), (WHOLE, Stay)]);
            assert_eq!(file.unwrap(), "abcdefghij", "{name}");
            assert_eq!(asked, [0, 5, 0], "{name}");
        }
    }

    /// It gives up in the end, and at once when more arrives than there is.
    #[test]
    fn a_download_does_not_go_on_for_ever() {
        let mut answers = vec![(HALF, Close)];
        answers.resize(40, ("", Close));
        let (file, asked) = fetched("never", answers);
        assert!(matches!(file, Err(Stop::Failed(_))));
        assert_eq!(asked.len(), 1 + MAX_RECONNECTS as usize);
        let long = "HTTP/1.1 200 OK\r\nContent-Length: 99\r\n\r\n\
                    1234567890123456789012345678901234567890";
        let (file, asked) = fetched("long", vec![(long, Stay)]);
        assert!(matches!(file, Err(Stop::Failed(m)) if m.contains("far more")));
        assert_eq!(asked.len(), 1);
    }

    #[test]
    fn an_answer_is_not_waited_for_long() {
        let wait = http_agent().config().timeouts().recv_response;
        assert!(wait.is_some_and(|w| w <= Duration::from_secs(30)));
    }

    const PATIENT: Limits = Limits {
        most: 100,
        window: WATCH_WINDOW,
    };

    fn local_agent() -> ureq::Agent {
        // A bug fails the test, it does not hang it.
        let config = ureq::Agent::config_builder()
            .proxy(None)
            .timeout_global(Some(Duration::from_secs(20)));
        config.build().into()
    }

    /// Cancel works at once also while the server says nothing, before its
    /// answer or in the middle of the file.
    #[test]
    fn a_download_is_cancelled_while_nothing_arrives() {
        for (name, head, bytes) in [("silent", "", 0), ("stalled", HALF, 5)] {
            let (url, _requests) = server(vec![(head, Stay)]);
            let dest =
                std::env::temp_dir().join(format!("peekture-dl-{name}-{}", std::process::id()));
            let start = Instant::now();
            let mut asked = 0;
            let end = download(&local_agent(), &url, &dest, &PATIENT, &mut |got| {
                // Not before the wait for more has begun.
                asked += usize::from(got == bytes);
                if asked < 4 {
                    Ok(())
                } else {
                    Err(OcrError::Cancelled)
                }
            });
            std::fs::remove_file(&dest).ok();
            assert!(
                matches!(end, Err(Stop::Told(OcrError::Cancelled))),
                "{name}"
            );
            assert!(start.elapsed() < Duration::from_secs(5), "{name}");
        }
    }

    /// A whole file arrives as it was sent; no server is an error, said.
    #[test]
    fn a_download_ends_or_says_why() {
        let (url, _requests) = server(vec![(WHOLE, Stay)]);
        let dest = std::env::temp_dir().join(format!("peekture-dl-{}", std::process::id()));
        let mut last = 0;
        let mut got = |n| {
            last = n;
            Ok(())
        };
        download(&local_agent(), &url, &dest, &PATIENT, &mut got).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"abcdefghij");
        // Nobody listens there any more.
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/m.tar", free.local_addr().unwrap());
        drop(free);
        let end = download(&local_agent(), &url, &dest, &PATIENT, &mut got);
        assert!(matches!(end, Err(Stop::Failed(m)) if !m.is_empty()));
        assert_eq!(last, 0, "told from the start of the second one");
        std::fs::remove_file(&dest).ok();
    }
}
