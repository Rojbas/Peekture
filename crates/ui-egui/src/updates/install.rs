//! Putting a newer version in place of this one, once the user said so.
//!
//! The Editor downloads the release's file to `<data>/update/<number>/`, checks it
//! ([`prepare`]), and at its end starts a copy of itself from that folder with
//! `--finish-update` ([`start`]). The copy ([`finish`]) waits until both
//! programs have ended and keeps them from starting, runs the installer or
//! replaces the files of a portable copy, and starts Peekture again. What went
//! wrong is told by the next Editor ([`left_over`]).

use super::Version;
use peekture_ocr::OcrError;
use peekture_ui_common::instance::{self, CAPTURE, CAPTURE_EXE, Claim, EDITOR, EDITOR_EXE, UPDATE};
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

const FILES: &str = "https://github.com/Rojbas/Peekture/releases/download";
/// Ours have 60 MB.
const LARGEST: u64 = 500 * 1024 * 1024;
/// How long the programs have to end: a capture may be going on.
const PATIENCE: Duration = Duration::from_secs(120);

/// How this copy of Peekture is replaced.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Way {
    /// By the setup program, which knows the folder.
    Setup,
    /// By the files of the portable zip.
    Files,
}

impl Way {
    /// For the running program; `None` when it is not one of a release (a
    /// developer's, a package's), or its folder cannot be written.
    pub fn here() -> Option<Self> {
        if cfg!(debug_assertions) {
            return None;
        }
        let folder = program_folder()?;
        Self::of(&folder, peekture_capture::installed_in().as_deref())
    }

    fn of(folder: &Path, installed_in: Option<&Path>) -> Option<Self> {
        let same = |a: &Path| {
            let real = std::fs::canonicalize(folder);
            std::fs::canonicalize(a).is_ok_and(|a| real.is_ok_and(|b| a == b))
        };
        if installed_in.is_some_and(same) {
            return Some(Self::Setup);
        }
        // What the zip has and a package or a build has not.
        let all = [EDITOR_EXE, CAPTURE_EXE].map(program);
        let ours = all.iter().map(String::as_str).chain(["LICENSE-MIT"]);
        let whole = ours.into_iter().all(|f| folder.join(f).is_file());
        let probe = folder.join("update-probe");
        let writable = std::fs::write(&probe, "").is_ok();
        let _ = std::fs::remove_file(&probe);
        (whole && writable).then_some(Self::Files)
    }

    /// The release's file, named by `cargo xtask dist`.
    fn file(self, version: Version) -> String {
        let system = if cfg!(windows) {
            "windows"
        } else if cfg!(target_os = "macos") {
            "macos"
        } else {
            "linux"
        };
        let arch = if cfg!(target_arch = "aarch64") {
            "arm64"
        } else {
            "x64"
        };
        let kind = match self {
            Self::Setup => "setup.exe",
            Self::Files => "portable.zip",
        };
        format!("Peekture-{version}-{system}-{arch}-{kind}")
    }
}

fn program(stem: &str) -> String {
    format!("{stem}{}", std::env::consts::EXE_SUFFIX)
}

fn program_folder() -> Option<PathBuf> {
    Some(std::env::current_exe().ok()?.parent()?.to_owned())
}

fn update_folder(data: &Path) -> PathBuf {
    data.join("update")
}

/// What [`finish`] is to do; written to a file beside the download.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    way: Way,
    file: PathBuf,
    /// Where the programs are.
    folder: PathBuf,
    data: PathBuf,
    /// Peekture Capture ran, and is to run again.
    capture: bool,
}

/// A file of a release, as GitHub describes it.
#[derive(Debug, PartialEq)]
struct Asset {
    url: String,
    size: u64,
    sha256: String,
}

/// The newest version in GitHub's `answer`, and its file for `way`. The address
/// is made here: of the answer, only the size and checksum are used.
fn asset(answer: &str, way: Way) -> Result<(Version, Asset), String> {
    let json: serde_json::Value = serde_json::from_str(answer).map_err(|e| e.to_string())?;
    let version = super::version_in(answer).ok_or("the answer names no version")?;
    let name = way.file(version);
    let assets = json.get("assets").and_then(|a| a.as_array());
    let found = assets
        .into_iter()
        .flatten()
        .find(|a| a.get("name").and_then(|n| n.as_str()) == Some(&name))
        .ok_or_else(|| format!("version {version} has no file {name}"))?;
    let size = found.get("size").and_then(serde_json::Value::as_u64);
    let size = size.filter(|s| (1..=LARGEST).contains(s));
    let sha256 = found
        .get("digest")
        .and_then(|d| d.as_str()?.strip_prefix("sha256:"))
        .filter(|d| d.len() == 64);
    let (Some(size), Some(sha256)) = (size, sha256) else {
        return Err(format!("{name} has no size or checksum to check it by"));
    };
    let asset = Asset {
        url: format!("{FILES}/v{version}/{name}"),
        size,
        sha256: sha256.to_ascii_lowercase(),
    };
    Ok((version, asset))
}

/// Download the newest version and check it. `got` is told the bytes so far
/// and in all, and ends it with `false`.
pub fn prepare(
    data: &Path,
    way: Way,
    got: &mut dyn FnMut(u64, u64) -> bool,
) -> Result<Plan, String> {
    let answer = super::answer(super::LATEST, super::PATIENCE)?;
    // Cancelled while GitHub took its time.
    if !got(0, 0) {
        return Err(OcrError::Cancelled.to_string());
    }
    let (version, asset) = asset(&answer, way)?;
    if version <= Version::current() {
        return Err(format!("{version} is not newer than this version"));
    }
    let folder = program_folder().ok_or("the folder of the program is not known")?;
    // One of its own for each try: a cancelled one may still be at its file.
    let number = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    let number = number.unwrap_or_default().as_millis();
    let update = update_folder(data).join(number.to_string());
    std::fs::create_dir_all(&update).map_err(|e| e.to_string())?;
    let file = update.join(way.file(version));
    fetch(&asset, &file, got)?;
    Ok(Plan {
        way,
        file,
        folder,
        data: data.to_owned(),
        capture: false,
    })
}

fn fetch(asset: &Asset, to: &Path, got: &mut dyn FnMut(u64, u64) -> bool) -> Result<(), String> {
    let mut watch = |done: u64| {
        if got(done.min(asset.size), asset.size) {
            Ok(())
        } else {
            Err(OcrError::Cancelled)
        }
    };
    peekture_ocr::models::fetch(&asset.url, to, asset.size, &asset.sha256, &mut watch)
        .map_err(|e| e.to_string())
}

/// How long the copy may take to show that it runs: a virus scanner may read
/// it first.
const START: Duration = Duration::from_secs(10);

/// The Editor is about to end: have a copy of this program do the rest, and
/// let Peekture Capture end too. After an error nothing has changed.
pub fn start(plan: &Plan) -> Result<(), String> {
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    start_with(plan, &me)
}

fn start_with(plan: &Plan, me: &Path) -> Result<(), String> {
    let mut plan = plan.clone();
    plan.capture = instance::is_running(&plan.data, CAPTURE);
    let go = || -> std::io::Result<std::process::Child> {
        // Beside the download.
        let folder = plan.file.parent().unwrap_or(&plan.data);
        let json = serde_json::to_vec(&plan)?;
        let file = folder.join("plan.json");
        std::fs::write(&file, json)?;
        let helper = folder.join(program("peekture-update"));
        std::fs::copy(me, &helper)?;
        std::process::Command::new(&helper)
            .arg("--finish-update")
            .arg(&file)
            // Not in the folder that is replaced.
            .current_dir(folder)
            .spawn()
    };
    let mut helper = go().map_err(|e| e.to_string())?;
    let mut running = || {
        let start = Instant::now();
        while !instance::is_running(&plan.data, UPDATE) {
            if start.elapsed() > START || helper.try_wait().is_ok_and(|end| end.is_some()) {
                return Err("the updater did not start".to_owned());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        Ok(())
    };
    // Last: Capture would be gone, with its hotkeys, when the rest fails
    // (`an_update_that_does_not_start_leaves_capture_running`).
    let done = running().and_then(|()| {
        if plan.capture {
            instance::hand_over(&plan.data, CAPTURE, &instance::Request::Quit)
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    });
    if done.is_err() {
        // It still waits for this program to end.
        let _ = helper.kill();
        let _ = helper.wait();
        // It may have heard, though its answer did not come.
        if plan.capture {
            let _ = instance::hand_over(&plan.data, CAPTURE, &instance::Request::Stay);
        }
    }
    done
}

/// `--finish-update PLAN`, in the copy. Returns when Peekture has been started
/// again, the new version or, when that failed, the old one.
pub fn finish(plan: &Path) {
    let read = || -> std::io::Result<Plan> { Ok(serde_json::from_slice(&std::fs::read(plan)?)?) };
    let plan = match read() {
        Ok(plan) => plan,
        Err(e) => return log::error!("the update has no plan: {e}"),
    };
    let done = finish_with(&plan, PATIENCE, &mut |command| command.spawn().map(|_| ()));
    match done {
        Ok(()) => log::info!("updated with {}", plan.file.display()),
        Err(e) => log::error!("the update failed: {e}"),
    }
}

type Launch<'a> = dyn FnMut(&mut std::process::Command) -> std::io::Result<()> + 'a;

fn finish_with(plan: &Plan, patience: Duration, launch: &mut Launch) -> Result<(), String> {
    // Until the programs may start again (`instance::updating`).
    let updating = ended(&plan.data, UPDATE, "another update", START)?;
    let done = replace(plan, patience);
    if let Err(e) = &done {
        let _ = std::fs::write(update_folder(&plan.data).join(FAILED), e);
    }
    drop(updating);
    let capture = plan.capture.then_some((CAPTURE_EXE, Some("--in-tray")));
    for (stem, arg) in [Some((EDITOR_EXE, None)), capture].into_iter().flatten() {
        let mut command = std::process::Command::new(plan.folder.join(program(stem)));
        command.args(arg).current_dir(&plan.folder);
        if let Err(e) = launch(&mut command) {
            log::error!("could not start {stem}: {e}");
        }
    }
    done
}

const FAILED: &str = "failed.txt";

fn replace(plan: &Plan, patience: Duration) -> Result<(), String> {
    // Held until the new files are there: a start in between would run old
    // files, or half of the new ones.
    let _editor = ended(&plan.data, EDITOR, "the Editor", patience)?;
    let _capture = ended(&plan.data, CAPTURE, "Peekture Capture", patience)?;
    match plan.way {
        Way::Setup => {
            // Shows how far it is, and asks nothing.
            let status = std::process::Command::new(&plan.file)
                .args(["/passive", "/norestart"])
                .status()
                .map_err(|e| format!("the setup program did not start: {e}"))?;
            match status.code() {
                Some(0) => Ok(()),
                Some(3010) => Err("restart Windows to complete the update".into()),
                Some(1602) => Err("the setup program was cancelled".into()),
                _ => Err(format!("the setup program ended with {status}")),
            }
        }
        Way::Files => replace_files(&plan.file, &plan.folder),
    }
}

/// Wait for the program `name` to end, and keep it from starting.
fn ended(data: &Path, name: &str, who: &str, patience: Duration) -> Result<instance::Lock, String> {
    let start = Instant::now();
    loop {
        match instance::claim(data, name) {
            Ok(Claim::First(lock)) => return Ok(lock),
            Ok(Claim::Running) if start.elapsed() < patience => {}
            Ok(Claim::Running) => return Err(format!("{who} is still running")),
            Err(e) => return Err(e.to_string()),
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Put what is in `zip` in place of what `folder` has: all of it, or, when
/// something fails, nothing. Ended in the middle (a power cut), the old files
/// not yet replaced are in place, and the others in `update-old`.
fn replace_files(zip: &Path, folder: &Path) -> Result<(), String> {
    // In the folder itself: a move within one drive is one step.
    let [new, old] = ["update-new", "update-old"].map(|n| folder.join(n));
    for left in [&new, &old] {
        if left.exists() {
            std::fs::remove_dir_all(left).map_err(|e| e.to_string())?;
        }
        std::fs::create_dir(left).map_err(|e| e.to_string())?;
    }
    let mut moved = Vec::new();
    let done = unpack(zip, &new).and_then(|()| {
        let all = std::fs::read_dir(&new).map_err(|e| e.to_string())?;
        let names = all.map(|e| Ok(e.map_err(|e| e.to_string())?.file_name()));
        let mut names = names.collect::<Result<Vec<_>, String>>()?;
        // The programs last, in quick succession.
        names.sort_by_key(|n| n.to_string_lossy().starts_with(EDITOR_EXE));
        for name in names {
            let here = folder.join(&name);
            // The user's data; and the file that says it is kept here, which
            // the user may have deleted to keep it elsewhere.
            if name == "data" || (name == "portable.txt" && !here.exists()) {
                continue;
            }
            let there = here.exists();
            if there {
                std::fs::rename(&here, old.join(&name))
                    .map_err(|e| format!("{} cannot be replaced: {e}", here.display()))?;
            }
            moved.push((name.clone(), there));
            std::fs::rename(new.join(&name), &here)
                .map_err(|e| format!("{} cannot be written: {e}", here.display()))?;
        }
        Ok(())
    });
    let mut back = true;
    if done.is_err() {
        for (name, there) in moved.iter().rev() {
            let here = folder.join(name);
            let _ = std::fs::rename(&here, new.join(name));
            back &= !there || std::fs::rename(old.join(name), &here).is_ok();
        }
    }
    let _ = std::fs::remove_dir_all(&new);
    // What could not go back is still there.
    if back {
        let _ = std::fs::remove_dir_all(&old);
    }
    done
}

/// Unpack the only folder of `zip` as `to`.
fn unpack(zip: &Path, to: &Path) -> Result<(), String> {
    let file = std::fs::File::open(zip).map_err(|e| e.to_string())?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
    let mut room = 4 * LARGEST;
    for i in 0..zip.len() {
        let entry = zip.by_index(i).map_err(|e| e.to_string())?;
        let path = entry.enclosed_name().ok_or("a file outside its folder")?;
        let path: PathBuf = path
            .components()
            .filter(|c| matches!(c, Component::Normal(_)))
            .skip(1)
            .collect();
        let out = to.join(&path);
        if entry.is_dir() {
            std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
            continue;
        }
        if path.as_os_str().is_empty() {
            return Err("a file outside its folder".into());
        }
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        #[cfg(unix)]
        let mode = entry.unix_mode();
        let mut file = std::fs::File::create(&out).map_err(|e| e.to_string())?;
        let size = std::io::copy(&mut entry.take(room), &mut file).map_err(|e| e.to_string())?;
        room -= size;
        if room == 0 {
            return Err("too much to unpack".into());
        }
        file.sync_all().map_err(|e| e.to_string())?;
        #[cfg(unix)]
        if let Some(mode) = mode {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::Permissions::from_mode(mode & 0o777);
            std::fs::set_permissions(&out, mode).map_err(|e| e.to_string())?;
        }
    }
    let whole = [EDITOR_EXE, CAPTURE_EXE].map(program);
    if whole.iter().all(|f| to.join(f).is_file()) {
        Ok(())
    } else {
        Err("the programs are not in it".into())
    }
}

/// At the Editor's start: why the last update failed, if it did. What it left
/// behind is deleted, off this thread: the copy that did it may not have ended.
/// Only what is there now, not the next download.
pub fn left_over(data: &Path) -> Option<String> {
    let update = update_folder(data);
    if !update.exists() {
        return None;
    }
    let failed = std::fs::read_to_string(update.join(FAILED)).ok();
    // Not a second time.
    let _ = std::fs::remove_file(update.join(FAILED));
    let left = std::fs::read_dir(&update).into_iter().flatten().flatten();
    let mut left: Vec<PathBuf> = left.map(|e| e.path()).collect();
    std::thread::spawn(move || {
        for _ in 0..50 {
            left.retain(|p| std::fs::remove_dir_all(p).is_err() && p.exists());
            if left.is_empty() {
                // Unless there is a new one.
                let _ = std::fs::remove_dir(&update);
                return;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    });
    failed
}

#[cfg(test)]
impl Plan {
    /// One that cannot start: the folder of its download is gone.
    pub fn broken(data: &Path) -> Self {
        Self {
            way: Way::Files,
            file: data.join("none").join("none.zip"),
            folder: data.join("none"),
            data: data.join("none"),
            capture: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn temp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("peekture-update-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn zip_of(at: &Path, files: &[(&str, &str)]) {
        let mut zip = zip::ZipWriter::new(std::fs::File::create(at).unwrap());
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored)
            .unix_permissions(0o755);
        for (name, text) in files {
            zip.start_file(*name, options).unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
    }

    /// A portable copy with the user's data, a zip with the next version, and
    /// the plan.
    fn copy(tag: &str) -> (PathBuf, Plan) {
        let root = temp(tag);
        let folder = root.join("app");
        std::fs::create_dir_all(folder.join("models")).unwrap();
        std::fs::create_dir_all(folder.join("data")).unwrap();
        for f in [EDITOR_EXE, CAPTURE_EXE].map(program) {
            std::fs::write(folder.join(f), "old").unwrap();
        }
        for f in ["LICENSE-MIT", "models/a", "data/mine", "notes.txt"] {
            std::fs::write(folder.join(f), "old").unwrap();
        }
        let [editor, capture] = [EDITOR_EXE, CAPTURE_EXE].map(|p| format!("P/{}", program(p)));
        let file = root.join("next.zip");
        zip_of(
            &file,
            &[
                (&editor, "new"),
                (&capture, "new"),
                ("P/models/b", "new"),
                ("P/data/mine", "new"),
                ("P/portable.txt", "new"),
            ],
        );
        let plan = Plan {
            way: Way::Files,
            file,
            data: folder.join("data"),
            folder,
            capture: true,
        };
        std::fs::create_dir_all(update_folder(&plan.data)).unwrap();
        (root, plan)
    }

    fn text(plan: &Plan, name: &str) -> Option<String> {
        std::fs::read_to_string(plan.folder.join(name)).ok()
    }

    /// Runs the end of an update; which programs it started.
    fn run(plan: &Plan, patience: Duration) -> (Result<(), String>, Vec<String>) {
        let mut started = Vec::new();
        let done = finish_with(plan, patience, &mut |c| {
            // Both can start: nothing holds them any more.
            for name in [UPDATE, EDITOR, CAPTURE] {
                assert!(matches!(
                    instance::claim(&plan.data, name).unwrap(),
                    Claim::First(_)
                ));
            }
            let program = Path::new(c.get_program()).file_stem().unwrap();
            let args = c.get_args().map(|a| a.to_string_lossy().into_owned());
            let all: Vec<_> = [program.to_string_lossy().into_owned()]
                .into_iter()
                .chain(args)
                .collect();
            started.push(all.join(" "));
            Ok(())
        });
        (done, started)
    }

    #[test]
    fn an_update_replaces_the_programs_and_keeps_the_data() {
        let (root, plan) = copy("files");
        let (done, started) = run(&plan, Duration::ZERO);
        assert_eq!(done, Ok(()));
        assert_eq!(started, ["peekture", "peekture-capture --in-tray"]);
        for (name, now) in [
            (program(EDITOR_EXE).as_str(), Some("new")),
            (program(CAPTURE_EXE).as_str(), Some("new")),
            ("models/b", Some("new")),
            ("models/a", None),
            ("data/mine", Some("old")),
            ("notes.txt", Some("old")),
            // The user keeps the data elsewhere.
            ("portable.txt", None),
            ("update-new", None),
        ] {
            assert_eq!(text(&plan, name).as_deref(), now, "{name}");
        }
        for gone in ["update-new", "update-old"] {
            assert!(!plan.folder.join(gone).exists(), "{gone}");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let program = std::fs::metadata(plan.folder.join(EDITOR_EXE)).unwrap();
            assert_eq!(program.permissions().mode() & 0o111, 0o111);
        }
        assert_eq!(left_over(&plan.data), None);
        std::fs::remove_dir_all(&root).ok();
    }

    /// The old version is whole and starts again, and says why.
    #[test]
    fn an_update_that_fails_changes_nothing() {
        let (root, plan) = copy("fails");
        let old = || {
            for f in [EDITOR_EXE, CAPTURE_EXE].map(program) {
                assert_eq!(text(&plan, &f).as_deref(), Some("old"), "{f}");
            }
            assert_eq!(text(&plan, "models/a").as_deref(), Some("old"));
            assert!(!plan.folder.join("models/b").exists());
            assert!(!plan.folder.join("update-old").exists());
        };
        let again = ["peekture", "peekture-capture --in-tray"];
        let good = std::fs::read(&plan.file).unwrap();

        std::fs::write(&plan.file, "damaged").unwrap();
        let (done, started) = run(&plan, Duration::ZERO);
        old();
        assert_eq!(
            (done.is_err(), started),
            (true, again.map(String::from).into())
        );
        assert_eq!(left_over(&plan.data), done.err());

        let editor = format!("P/{}", program(EDITOR_EXE));
        for bad in [
            vec![(editor.as_str(), "new")],
            vec![("../out", "new")],
            vec![("alone", "new")],
        ] {
            zip_of(&plan.file, &bad);
            assert!(run(&plan, Duration::ZERO).0.is_err(), "{bad:?}");
            old();
        }
        assert!(!root.join("out").exists());

        // In the middle: a program that cannot be replaced.
        std::fs::write(&plan.file, good).unwrap();
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            for held in [EDITOR_EXE, CAPTURE_EXE].map(program) {
                let mut open = std::fs::OpenOptions::new();
                let open = open.read(true).share_mode(1).open(plan.folder.join(&held));
                assert!(run(&plan, Duration::ZERO).0.is_err(), "{held}");
                old();
                drop(open);
            }
        }
        // Peekture Capture does not end.
        let running = instance::claim(&plan.data, CAPTURE).unwrap();
        let done = replace(&plan, Duration::from_millis(150));
        assert_eq!(done, Err("Peekture Capture is still running".into()));
        old();
        drop(running);
        assert_eq!(run(&plan, Duration::ZERO).0, Ok(()));
        std::fs::remove_dir_all(&root).ok();
    }

    /// Capture ended before the rest was sure, and its hotkeys were dead.
    #[test]
    fn an_update_that_does_not_start_leaves_capture_running() {
        let (root, plan) = copy("start");
        let Ok(Claim::First(lock)) = instance::claim(&plan.data, CAPTURE) else {
            panic!("lock not free");
        };
        // As Peekture Capture says who it is: from the same folder.
        let (tx, asked) = std::sync::mpsc::channel();
        let tx = std::sync::Mutex::new(tx);
        let capture = lock.serve(move |r| {
            let _ = tx.lock().unwrap().send(r);
            Ok(())
        });
        let capture = capture.unwrap();
        assert!(start_with(&plan, &root.join("none")).is_err());
        // One that ends at once: the tests' program knows no such argument.
        let me = std::env::current_exe().unwrap();
        assert_eq!(
            start_with(&plan, &me),
            Err("the updater did not start".into())
        );
        let asked_to = || asked.try_iter().collect::<Vec<_>>();
        assert_eq!(asked_to(), [instance::Request::Stay], "asked to end");

        // The updater runs: now it is.
        let updater = instance::claim(&plan.data, UPDATE).unwrap();
        assert!(instance::updating(&plan.data));
        assert_eq!(start_with(&plan, &me), Ok(()));
        assert_eq!(asked_to(), [instance::Request::Quit]);
        let written = std::fs::read(plan.file.with_file_name("plan.json")).unwrap();
        assert_eq!(serde_json::from_slice::<Plan>(&written).unwrap(), plan);
        drop((updater, capture));
        assert!(!instance::updating(&plan.data));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn how_a_copy_is_updated() {
        let (root, plan) = copy("way");
        let folder = &plan.folder;
        assert_eq!(Way::of(folder, None), Some(Way::Files));
        assert_eq!(Way::of(folder, Some(&root)), Some(Way::Files));
        assert_eq!(Way::of(folder, Some(folder)), Some(Way::Setup));
        assert_eq!(Way::of(folder, Some(&folder.join("."))), Some(Way::Setup));
        std::fs::remove_file(folder.join("LICENSE-MIT")).unwrap();
        assert_eq!(Way::of(folder, None), None, "not from our zip");
        assert_eq!(Way::here(), None, "a developer's build");
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn the_file_is_the_one_for_this_computer() {
        let version = Version(9, 1, 0);
        let name = Way::Files.file(version);
        let sha = "aB".repeat(32);
        let answer = |tag: &str, name: &str, size: u64, digest: &str| {
            serde_json::json!({ "tag_name": tag, "assets": [
                { "name": "SHA256SUMS.txt", "size": 5, "digest": "sha256:00" },
                { "name": name, "size": size, "digest": digest,
                  "browser_download_url": "https://example.com/other" },
            ]})
            .to_string()
        };
        let digest = format!("sha256:{sha}");
        let (v, found) = asset(&answer("v9.1.0", &name, 7, &digest), Way::Files).unwrap();
        assert_eq!(v, version);
        assert_eq!(found.url, format!("{FILES}/v9.1.0/{name}"));
        assert_eq!((found.size, found.sha256), (7, sha.to_lowercase()));
        for bad in [
            answer("v9.1.0", "other.zip", 7, &digest),
            answer("v9.2.0", &name, 7, &digest),
            answer("nine", &name, 7, &digest),
            answer("v9.1.0", &name, 0, &digest),
            answer("v9.1.0", &name, u64::MAX, &digest),
            answer("v9.1.0", &name, 7, ""),
            answer("v9.1.0", &name, 7, "sha256:12"),
            answer("v9.1.0", &name, 7, &format!("md5:{sha}")),
            "[]".into(),
        ] {
            assert!(asset(&bad, Way::Files).is_err(), "{bad}");
        }
    }
}
