//! PaddleOCR model files: where they come from, how they are downloaded and
//! verified, and where they live on disk.
//!
//! The models are the official PP-OCRv6 *small* ONNX exports published by
//! PaddlePaddle (Apache-2.0). They are not shipped with SnapCraft: the first
//! OCR use downloads the two archives (~31 MB), checks every extracted file
//! against a pinned SHA-256 and keeps only the files we need.

use crate::{OcrError, Result};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::Path;
use std::time::Duration;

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
    /// Expected SHA-256 (hex) of the extracted file.
    pub sha256: &'static str,
}

pub const DETECTION: ModelFile = ModelFile {
    archive: "PP-OCRv6_small_det_onnx_infer.tar",
    member: "PP-OCRv6_small_det_onnx_infer/inference.onnx",
    dest: "ppocrv6_small_det.onnx",
    sha256: "d73e0058b7a8086bbd57f3d10b8bcd4ff95363f67e06e2762b5e814fe9c9410e",
};

pub const RECOGNITION: ModelFile = ModelFile {
    archive: "PP-OCRv6_small_rec_onnx_infer.tar",
    member: "PP-OCRv6_small_rec_onnx_infer/inference.onnx",
    dest: "ppocrv6_small_rec.onnx",
    sha256: "5435fd747c9e0efe15a96d0b378d5bd157e9492ed8fd80edf08f30d02fa24634",
};

/// The recognizer's config; its `PostProcess.character_dict` is the alphabet.
pub const RECOGNITION_CONFIG: ModelFile = ModelFile {
    archive: "PP-OCRv6_small_rec_onnx_infer.tar",
    member: "PP-OCRv6_small_rec_onnx_infer/inference.yml",
    dest: "ppocrv6_small_rec.yml",
    sha256: "ab078671bb49f06228eadccd34f1bb501e157f7a047095ffb943ba81512c77d1",
};

pub const FILES: [ModelFile; 3] = [DETECTION, RECOGNITION, RECOGNITION_CONFIG];

/// Model files of the previous engine (ocrs); removed once the new ones exist.
const LEGACY_FILES: [&str; 2] = ["text-detection.rten", "text-recognition.rten"];

/// Whether all model files are already present.
pub fn models_present(models_dir: &Path) -> bool {
    FILES.iter().all(|f| models_dir.join(f.dest).is_file())
}

/// Download and verify any missing model file. `progress` receives
/// human-readable status messages.
pub fn ensure_models(models_dir: &Path, progress: &mut dyn FnMut(&str)) -> Result<()> {
    std::fs::create_dir_all(models_dir)?;
    let mut agent: Option<ureq::Agent> = None;
    for archive in [DETECTION.archive, RECOGNITION.archive] {
        let wanted: Vec<&ModelFile> = FILES
            .iter()
            .filter(|f| f.archive == archive && !models_dir.join(f.dest).is_file())
            .collect();
        if wanted.is_empty() {
            continue;
        }
        progress(&format!("Downloading OCR model {archive}…"));
        let url = format!("{BASE}{archive}");
        log::info!("downloading {url}");
        let agent = agent.get_or_insert_with(http_agent);
        let tmp = models_dir.join(format!("{archive}.part"));
        let result = download(agent, &url, &tmp).and_then(|()| extract(&tmp, models_dir, &wanted));
        let _ = std::fs::remove_file(&tmp);
        result.map_err(|msg| OcrError::Download {
            file: archive.into(),
            msg,
        })?;
    }
    for old in LEGACY_FILES {
        let _ = std::fs::remove_file(models_dir.join(old));
    }
    Ok(())
}

fn http_agent() -> ureq::Agent {
    use ureq::tls::{RootCerts, TlsConfig};
    // Use the OS certificate store so corporate TLS proxies work too.
    let tls = TlsConfig::builder()
        .root_certs(RootCerts::PlatformVerifier)
        .build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_connect(Some(Duration::from_secs(20)))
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

fn download(agent: &ureq::Agent, url: &str, dest: &Path) -> std::result::Result<(), String> {
    let mut out = std::fs::File::create(dest).map_err(|e| e.to_string())?;
    let mut done: u64 = 0;
    let mut reconnects = 0;
    loop {
        let mut req = agent.get(url);
        if done > 0 {
            req = req.header("Range", format!("bytes={done}-"));
        }
        let res = req.call().map_err(|e| e.to_string())?;
        let resumed = res.status().as_u16() == 206;
        if done > 0 && !resumed {
            // Server ignored the range: start over.
            out.set_len(0).map_err(|e| e.to_string())?;
            std::io::Seek::rewind(&mut out).map_err(|e| e.to_string())?;
            done = 0;
        }
        let mut reader = res.into_body().into_reader();
        let mut buf = vec![0u8; 64 * 1024];
        let (mut window_start, mut window_bytes) = (std::time::Instant::now(), 0u64);
        let finished = loop {
            let n = reader.read(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 {
                break true;
            }
            let chunk = buf.get(..n).ok_or("reader overran its buffer")?;
            out.write_all(chunk).map_err(|e| e.to_string())?;
            done += n as u64;
            window_bytes += n as u64;
            let elapsed = window_start.elapsed();
            if elapsed >= WATCH_WINDOW {
                let speed = window_bytes * 1000 / elapsed.as_millis().max(1) as u64;
                if speed < MIN_SPEED && reconnects < MAX_RECONNECTS {
                    log::info!(
                        "slow connection ({} KB/s), reconnecting at byte {done}",
                        speed / 1024
                    );
                    break false;
                }
                (window_start, window_bytes) = (std::time::Instant::now(), 0);
            }
        };
        if finished {
            return out.flush().map_err(|e| e.to_string());
        }
        reconnects += 1;
    }
}

/// Extract `wanted` from the tar at `archive`, verifying each SHA-256. A
/// file is only renamed into place after its checksum matched.
fn extract(archive: &Path, dir: &Path, wanted: &[&ModelFile]) -> std::result::Result<(), String> {
    let file = std::fs::File::open(archive).map_err(|e| e.to_string())?;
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
        let mut out = std::fs::File::create(&part).map_err(|e| e.to_string())?;
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = entry.read(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            let chunk = buf.get(..n).ok_or("reader overran its buffer")?;
            hasher.update(chunk);
            out.write_all(chunk).map_err(|e| e.to_string())?;
        }
        out.flush().map_err(|e| e.to_string())?;
        drop(out);
        let got = hex(&hasher.finalize());
        if got != m.sha256 {
            let _ = std::fs::remove_file(&part);
            return Err(format!("{} failed verification (sha256 {got})", m.dest));
        }
        std::fs::rename(&part, dir.join(m.dest)).map_err(|e| e.to_string())?;
        done += 1;
    }
    if done == wanted.len() {
        Ok(())
    } else {
        Err(format!(
            "archive is missing {} expected file(s)",
            wanted.len() - done
        ))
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
