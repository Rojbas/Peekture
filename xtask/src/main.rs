//! `cargo xtask <task>`
//!
//! * `dist` — release build, then `target/dist/`:
//!   * `Peekture-<ver>-windows-x64-portable.zip` (programs, text
//!     recognition models and `portable.txt`)
//!   * `Peekture-<ver>-windows-x64.msi` (per-user install, no admin needed) and
//!     `Peekture-<ver>-windows-x64-setup.exe` (the same as a program) when the
//!     WiX v5 CLI (`wix`) is available (see `docs/development.md`).
//! * `icon` — regenerate `assets/peekture.ico` and `assets/peekture-capture.ico`
//!   from the procedural icons.
//! * `layers` — check the crate layering (see `layers.rs`).
//! * `parity` — regenerate `docs/commands.md` from the command catalogue.
//! * `assets` — check that `ATTRIBUTION.md` lists every asset file (see `assets.rs`).
//! * `names` — no tracked file names the reference app or its vendor; with
//!   `--message FILE`, check a commit message instead (see `names.rs`).
//! * `deny` — `cargo deny check` (advisories, licences, bans, sources; see `deny.toml`).
//! * `machete` — `cargo machete`: dependencies a crate lists but does not use.
//! * `coverage` — test coverage with cargo-llvm-cov (`target/llvm-cov/html/`).
//! * `test` — `cargo test --workspace`, the test programs run side by side.
//! * `ci` — the full local gate: fmt, clippy (warnings are errors), layers, assets,
//!   names, deny, machete, tests. Run it before committing; `.githooks/pre-commit` runs it
//!   automatically once enabled with `git config core.hooksPath .githooks`.

use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::process::Command;

mod assets;
mod layers;
mod names;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let task = args.first().map_or("", String::as_str);
    match task {
        "dist" => dist(),
        "icon" => icon(),
        "layers" => layers::check(cargo_in_root()),
        "parity" => parity(),
        "assets" => assets::check(&root()),
        "names" => match args.get(1..) {
            Some([flag, file]) if flag == "--message" => names::check_message(Path::new(file)),
            _ => names::check(&root()),
        },
        "deny" => deny(),
        "machete" => machete(),
        "coverage" => coverage(),
        "ci" => ci(),
        "test" => test(),
        _ => {
            eprintln!(
                "usage: cargo xtask <dist|icon|layers|parity|assets|names [--message FILE]|deny|machete|coverage|test|ci>"
            );
            std::process::exit(2)
        }
    }
}

fn root() -> PathBuf {
    let xtask = Path::new(env!("CARGO_MANIFEST_DIR"));
    xtask.parent().unwrap_or(xtask).to_path_buf()
}

fn cargo() -> Command {
    Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()))
}

fn cargo_in_root() -> Command {
    let mut c = cargo();
    c.current_dir(root());
    c
}

fn ci() -> Result<()> {
    run(cargo_in_root().args(["fmt", "--all", "--check"]))?;
    run(cargo_in_root().args([
        "clippy",
        "--workspace",
        "--all-targets",
        "--locked",
        "--",
        "-D",
        "warnings",
    ]))?;
    layers::check(cargo_in_root())?;
    assets::check(&root())?;
    names::check(&root())?;
    deny()?;
    machete()?;
    test()?;
    eprintln!("ci: all checks passed");
    Ok(())
}

/// `cargo test --workspace`, with the test programs run side by side: one after
/// another they took ~30 s, most of it waiting on the slowest few. The tests
/// keep their files apart (temporary folders carry the process id), so the
/// programs do not disturb each other.
fn test() -> Result<()> {
    let start = std::time::Instant::now();
    let mut build = cargo_in_root();
    build.args([
        "test",
        "--workspace",
        "--locked",
        "--no-run",
        "--message-format=json-render-diagnostics",
    ]);
    eprintln!("> {build:?}");
    let out = build
        .stderr(std::process::Stdio::inherit())
        .output()
        .with_context(|| format!("failed to run {build:?}"))?;
    if !out.status.success() {
        bail!("{build:?} failed with {}", out.status);
    }
    let programs = test_programs(&String::from_utf8_lossy(&out.stdout));
    eprintln!("running {} test programs side by side", programs.len());
    let running: Vec<_> = programs
        .into_iter()
        .map(|(exe, dir)| {
            std::thread::spawn(move || {
                let out = Command::new(&exe).current_dir(&dir).output();
                (exe, out)
            })
        })
        .collect();
    let mut failed = Vec::new();
    for job in running {
        let Ok((exe, out)) = job.join() else {
            bail!("a test runner thread panicked");
        };
        let name = exe
            .file_stem()
            .map_or_else(String::new, |s| s.to_string_lossy().into_owned());
        let out = out.with_context(|| format!("failed to run {}", exe.display()))?;
        let stdout = String::from_utf8_lossy(&out.stdout);
        let result = stdout.lines().rev().find(|l| l.starts_with("test result:"));
        eprintln!("{name}: {}", result.unwrap_or("no test result"));
        if !out.status.success() {
            eprintln!("{stdout}{}", String::from_utf8_lossy(&out.stderr));
            failed.push(name);
        }
    }
    if !failed.is_empty() {
        bail!("tests failed in {}", failed.join(", "));
    }
    // `cargo test --doc` on its own builds the libraries under another profile,
    // and the next test build then rebuilds them (~10 s or more): only when
    // there is a doc test to run.
    if has_doc_tests(&root())? {
        run(cargo_in_root().args(["test", "--workspace", "--locked", "--doc"]))?;
    } else {
        eprintln!("doc tests: none in the workspace");
    }
    eprintln!("tests: {:.1} s", start.elapsed().as_secs_f32());
    Ok(())
}

/// Whether a tracked Rust file has a doc test.
fn has_doc_tests(root: &Path) -> Result<bool> {
    let out = Command::new("git")
        .current_dir(root)
        .args(["ls-files", "-z", "*.rs"])
        .output()
        .context("failed to run git ls-files")?;
    if !out.status.success() {
        bail!("git ls-files failed");
    }
    Ok(String::from_utf8_lossy(&out.stdout)
        .split('\0')
        .filter(|p| !p.is_empty())
        .filter_map(|p| std::fs::read_to_string(root.join(p)).ok())
        .any(|source| doc_test_in(&source)))
}

/// Whether `source` has a code block in a doc comment that rustdoc tests: one
/// marked as Rust or not marked at all (```` ```text ````, `ignore`, `json` and
/// the like are not tested).
fn doc_test_in(source: &str) -> bool {
    let mut in_block = false;
    for line in source.lines() {
        let line = line.trim_start();
        let Some(doc) = line
            .strip_prefix("///")
            .or_else(|| line.strip_prefix("//!"))
        else {
            continue;
        };
        let Some(info) = doc.trim_start().strip_prefix("```") else {
            continue;
        };
        in_block = !in_block;
        if !in_block {
            continue; // the block's end
        }
        let mut words = info
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|w| !w.is_empty());
        if words.all(|w| {
            matches!(w, "rust" | "should_panic" | "no_run" | "compile_fail")
                || w.starts_with("edition")
        }) {
            return true;
        }
    }
    false
}

/// The test programs (and the folder each runs in, its package's, as under
/// `cargo test`) in cargo's `--message-format=json` output.
fn test_programs(json_lines: &str) -> Vec<(PathBuf, PathBuf)> {
    json_lines
        .lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .filter(|m| {
            m.get("reason").and_then(|r| r.as_str()) == Some("compiler-artifact")
                && m.pointer("/profile/test").and_then(|t| t.as_bool()) == Some(true)
        })
        .filter_map(|m| {
            let exe = PathBuf::from(m.get("executable")?.as_str()?);
            let dir = Path::new(m.get("manifest_path")?.as_str()?)
                .parent()?
                .to_path_buf();
            Some((exe, dir))
        })
        .collect()
}

/// Whether cargo-`tool` is installed; prints how to install it when not, so a
/// fresh clone still passes `ci`.
fn installed(tool: &str) -> bool {
    let ok = Command::new(format!("cargo-{tool}"))
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success());
    if !ok {
        eprintln!(
            "{tool}: skipped, cargo-{tool} is not installed (`cargo install --locked cargo-{tool}`)"
        );
    }
    ok
}

fn deny() -> Result<()> {
    if !installed("deny") {
        return Ok(());
    }
    run(cargo_in_root().args(["deny", "--locked", "check"]))
}

/// Dependencies listed in a `Cargo.toml` but never used in that crate's code.
fn machete() -> Result<()> {
    if !installed("machete") {
        return Ok(());
    }
    // Run directly: under `cargo run` it takes `cargo machete`'s arguments for paths.
    run(Command::new("cargo-machete").current_dir(root()))
}

/// Test coverage report: `target/llvm-cov/html/index.html`. Needs cargo-llvm-cov
/// and `rustup component add llvm-tools-preview`. Not part of `ci` (it rebuilds
/// everything instrumented).
fn coverage() -> Result<()> {
    run(cargo_in_root().args(["llvm-cov", "--workspace", "--locked", "--html"]))?;
    run(cargo_in_root().args(["llvm-cov", "report", "--summary-only"]))
}

fn parity() -> Result<()> {
    run(cargo_in_root()
        .args(["test", "-p", "peekture-ui", "--test", "docs"])
        .env("PEEKTURE_UPDATE_DOCS", "1"))?;
    eprintln!("parity: docs/commands.md updated");
    Ok(())
}

fn run(cmd: &mut Command) -> Result<()> {
    eprintln!("> {cmd:?}");
    let start = std::time::Instant::now();
    let st = cmd
        .status()
        .with_context(|| format!("failed to run {cmd:?}"))?;
    if !st.success() {
        bail!("{cmd:?} failed with {st}");
    }
    eprintln!("< {:.1} s", start.elapsed().as_secs_f32());
    Ok(())
}

fn version() -> Result<String> {
    let toml = std::fs::read_to_string(root().join("Cargo.toml"))?;
    let in_ws_pkg = toml
        .split("[workspace.package]")
        .nth(1)
        .context("no [workspace.package]")?;
    let line = in_ws_pkg
        .lines()
        .find(|l| l.trim_start().starts_with("version"))
        .context("no version")?;
    Ok(line
        .split('"')
        .nth(1)
        .context("bad version line")?
        .to_owned())
}

fn exe(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_owned()
    }
}

fn icon() -> Result<()> {
    let assets = root().join("assets");
    std::fs::create_dir_all(&assets)?;
    for (file, which) in [
        ("peekture.ico", None),
        ("peekture-capture.ico", Some("--capture")),
    ] {
        run(cargo()
            .current_dir(root())
            .args(["run", "--release", "-p", "peekture-cli", "--", "icon"])
            .args(which)
            .arg("-o")
            .arg(assets.join(file)))?;
    }
    for (file, which) in [
        ("setup.png", "setup"),
        ("page.jpg", "page"),
        ("banner.jpg", "banner"),
    ] {
        run(cargo()
            .current_dir(root())
            .args(["run", "--release", "-p", "peekture-cli", "--"])
            .args(["installer-picture", which, "-o"])
            .arg(root().join("packaging/windows").join(file)))?;
    }
    Ok(())
}

fn dist() -> Result<()> {
    let root = root();
    let ver = version()?;
    run(cargo().current_dir(&root).args([
        "build",
        "--release",
        "-p",
        "peekture",
        "-p",
        "peekture-capture-app",
        "-p",
        "peekture-cli",
        "-p",
        "peekture-ocr",
        "--bins",
        "--example",
        "fetch-models",
    ]))?;

    // Below the root when relative, as for the cargo above; tar runs elsewhere.
    let target_dir =
        root.join(std::env::var_os("CARGO_TARGET_DIR").unwrap_or_else(|| "target".into()));
    let bin = target_dir.join("release");
    let dist = target_dir.join("dist");
    let os = if cfg!(windows) {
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
    let name = format!("Peekture-{ver}-{os}-{arch}-portable");
    let stage = dist.join(&name);
    if stage.exists() {
        std::fs::remove_dir_all(&stage)?;
    }
    std::fs::create_dir_all(&stage)?;

    for f in [
        exe("peekture"),
        exe("peekture-capture"),
        exe("peekture-cli"),
    ] {
        std::fs::copy(bin.join(&f), stage.join(&f)).with_context(|| format!("copy {f}"))?;
    }
    for f in [
        "LICENSE-MIT",
        "LICENSE-APACHE",
        "README.md",
        "ATTRIBUTION.md",
    ] {
        std::fs::copy(root.join(f), stage.join(f)).with_context(|| format!("copy {f}"))?;
    }
    std::fs::write(
        stage.join("portable.txt"),
        "This file switches Peekture to portable mode:\r\n\
         settings and the capture library are stored in the 'data' folder next to the programs.\r\n\
         Delete this file to use the per-user application data folder instead.\r\n",
    )?;
    font_licenses(&stage.join("licenses").join("fonts"))?;
    // Kept from one dist to the next; the files are checked each time.
    let cache = target_dir.join("ocr-models");
    run(Command::new(bin.join("examples").join(exe("fetch-models"))).arg(&cache))?;
    let models = stage.join("models");
    ship_models(&root, &cache, &models)?;

    let zip = dist.join(format!("{name}.zip"));
    if zip.exists() {
        std::fs::remove_file(&zip)?;
    }
    if cfg!(windows) {
        // bsdtar ships with Windows 10+ and writes zip archives.
        run(Command::new("tar")
            .current_dir(&dist)
            .args(["-a", "-c", "-f"])
            .arg(&zip)
            .arg(&name))?;
    } else {
        run(Command::new("zip")
            .current_dir(&dist)
            .args(["-r", "-q"])
            .arg(&zip)
            .arg(&name))?;
    }
    eprintln!("portable: {}", zip.display());

    if cfg!(windows) {
        match msi(&root, &bin, &models, &dist, &ver) {
            Ok(p) => {
                eprintln!("installer: {}", p.display());
                match setup(&root, &p, &dist, &ver) {
                    Ok(p) => eprintln!("setup program: {}", p.display()),
                    Err(e) => eprintln!(
                        "setup program skipped: {e:#}\n  (it needs `wix extension add -g {WIX_SETUP}/<version of wix>`)"
                    ),
                }
            }
            Err(e) => eprintln!(
                "installer skipped: {e:#}\n  (install WiX with `dotnet tool install --global wix`)"
            ),
        }
    }
    Ok(())
}

/// The licence texts of egui's built-in fonts, which are compiled into the
/// executable (see ATTRIBUTION.md).
fn font_licenses(out: &Path) -> Result<()> {
    let meta = cargo_in_root()
        .args(["metadata", "--format-version", "1", "--locked"])
        .output()
        .context("failed to run cargo metadata")?;
    let meta: serde_json::Value = serde_json::from_slice(&meta.stdout)?;
    let manifest = meta
        .get("packages")
        .and_then(serde_json::Value::as_array)
        .and_then(|p| {
            p.iter().find(|p| {
                p.get("name").and_then(serde_json::Value::as_str) == Some("epaint_default_fonts")
            })
        })
        .and_then(|p| p.get("manifest_path")?.as_str())
        .context("epaint_default_fonts not in cargo metadata")?;
    let fonts = Path::new(manifest)
        .parent()
        .context("bad manifest path")?
        .join("fonts");
    std::fs::create_dir_all(out)?;
    for entry in std::fs::read_dir(&fonts).with_context(|| format!("read {}", fonts.display()))? {
        let path = entry?.path();
        if path.extension().is_some_and(|e| e == "txt")
            && let Some(name) = path.file_name()
        {
            std::fs::copy(&path, out.join(name))?;
        }
    }
    Ok(())
}

/// The text recognition models with their licence and notice, as the `models`
/// folder beside the program (`ModelDirs::beside_program` in peekture-ocr).
fn ship_models(root: &Path, cache: &Path, out: &Path) -> Result<()> {
    std::fs::create_dir_all(out)?;
    let list = std::fs::read_to_string(root.join(assets::MODELS))?;
    let files = assets::model_files(&list)
        .into_iter()
        .map(|f| (cache.join(&f), f))
        .chain([
            (root.join("LICENSE-APACHE"), "LICENSE.txt".to_owned()),
            (
                root.join("packaging/models/NOTICE.txt"),
                "NOTICE.txt".to_owned(),
            ),
        ]);
    for (from, name) in files {
        std::fs::copy(&from, out.join(name)).with_context(|| format!("copy {}", from.display()))?;
    }
    Ok(())
}

fn msi(root: &Path, bin: &Path, models: &Path, dist: &Path, ver: &str) -> Result<PathBuf> {
    let wix = which("wix").context("WiX CLI `wix` not found on PATH")?;
    let out = dist.join(format!("Peekture-{ver}-windows-x64.msi"));
    run(Command::new(wix)
        .arg("build")
        .arg(root.join("packaging/windows/peekture.wxs"))
        .args(["-arch", "x64", "-ext", WIX_PAGES])
        .arg("-loc")
        .arg(root.join("packaging/windows/pages.wxl"))
        .arg("-d")
        .arg(format!("Version={ver}"))
        .arg("-d")
        .arg(format!("BinDir={}", bin.display()))
        .arg("-d")
        .arg(format!("RootDir={}", root.display()))
        .arg("-d")
        .arg(format!("ModelsDir={}", models.display()))
        .arg("-o")
        .arg(&out))?;
    Ok(out)
}

/// The WiX extension with the pages of the MSI.
const WIX_PAGES: &str = "WixToolset.UI.wixext";
/// The one that finds the folder of an earlier version.
const WIX_UTIL: &str = "WixToolset.Util.wixext";
/// The one with the window of the setup program.
const WIX_SETUP: &str = "WixToolset.BootstrapperApplications.wixext";

/// An `.exe` that installs `msi`.
fn setup(root: &Path, msi: &Path, dist: &Path, ver: &str) -> Result<PathBuf> {
    let wix = which("wix").context("WiX CLI `wix` not found on PATH")?;
    let out = dist.join(format!("Peekture-{ver}-windows-x64-setup.exe"));
    run(Command::new(wix)
        .arg("build")
        .arg(root.join("packaging/windows/setup.wxs"))
        .args(["-arch", "x64", "-ext", WIX_SETUP, "-ext", WIX_UTIL])
        .arg("-d")
        .arg(format!("Version={ver}"))
        .arg("-d")
        .arg(format!("RootDir={}", root.display()))
        .arg("-d")
        .arg(format!("Msi={}", msi.display()))
        .arg("-o")
        .arg(&out))?;
    Ok(out)
}

fn which(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let exts = if cfg!(windows) {
        vec![".exe", ".cmd", ".bat", ""]
    } else {
        vec![""]
    };
    for dir in std::env::split_paths(&path) {
        for ext in &exts {
            let p = dir.join(format!("{name}{ext}"));
            if p.is_file() {
                return Some(p);
            }
        }
    }
    // dotnet global tools location.
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
    let p = PathBuf::from(home)
        .join(".dotnet")
        .join("tools")
        .join(exe(name));
    p.is_file().then_some(p)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    /// The zip and the installer carry the same `models` folder: every model
    /// file, the licence and the notice.
    #[test]
    fn the_models_ship_in_the_zip_and_the_installer() {
        let root = super::root();
        let tmp = std::env::temp_dir().join(format!("peekture-xtask-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let (cache, out) = (tmp.join("cache"), tmp.join("stage").join("models"));
        std::fs::create_dir_all(&cache).unwrap();
        let list = std::fs::read_to_string(root.join(super::assets::MODELS)).unwrap();
        let models = super::assets::model_files(&list);
        assert_eq!(models.len(), 3);
        for m in &models {
            std::fs::write(cache.join(m), m).unwrap();
        }
        // Left by a download that was stopped: not shipped.
        std::fs::write(cache.join("x.tar.part"), "").unwrap();
        super::ship_models(&root, &cache, &out).unwrap();
        let mut shipped: Vec<String> = std::fs::read_dir(&out)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        shipped.sort();
        std::fs::remove_dir_all(&tmp).ok();
        let mut want = models;
        want.extend(["LICENSE.txt".into(), "NOTICE.txt".into()]);
        want.sort();
        assert_eq!(shipped, want);
        let wxs = std::fs::read_to_string(root.join("packaging/windows/peekture.wxs")).unwrap();
        for f in want {
            let source = format!("Source=\"$(var.ModelsDir)\\{f}\"");
            assert!(wxs.contains(&source), "{source} not in the installer");
        }
    }

    #[test]
    fn doc_tests_are_rust_code_blocks_in_doc_comments() {
        use super::doc_test_in;
        let src = |lines: &[&str]| lines.join("\n");
        assert!(doc_test_in(&src(&["/// ```", "/// let a = 1;", "/// ```"])));
        assert!(doc_test_in(&src(&[
            "//! ```rust,no_run",
            "//! x();",
            "//! ```"
        ])));
        assert!(doc_test_in(&src(&[
            "    /// ```should_panic",
            "    /// ```"
        ])));
        // Not tested: text, ignored or another language; not a doc comment.
        assert!(!doc_test_in(&src(&["//! ```text", "//! a b", "//! ```"])));
        assert!(!doc_test_in(&src(&[
            "/// ```ignore",
            "/// ```",
            "/// ```json",
            "/// ```"
        ])));
        assert!(!doc_test_in(&src(&["// ```", "// let a = 1;", "// ```"])));
        // The end of a text block does not start a tested one.
        assert!(!doc_test_in(&src(&["/// ```text", "/// ```", "fn f() {}"])));
    }

    #[test]
    fn test_programs_are_the_test_artifacts_run_in_their_package() {
        let lines = [
            // A test program: kept, run in its package's folder.
            r#"{"reason":"compiler-artifact","manifest_path":"C:/ws/crates/geom/Cargo.toml","profile":{"test":true},"executable":"C:/t/deps/geom-1.exe"}"#,
            // A library and an example: built, but not tests.
            r#"{"reason":"compiler-artifact","manifest_path":"C:/ws/crates/geom/Cargo.toml","profile":{"test":false},"executable":null}"#,
            r#"{"reason":"compiler-artifact","manifest_path":"C:/ws/crates/ui/Cargo.toml","profile":{"test":false},"executable":"C:/t/examples/snapshot.exe"}"#,
            r#"{"reason":"build-finished","success":true}"#,
            "not json",
        ]
        .join("\n");
        assert_eq!(
            super::test_programs(&lines),
            vec![(
                PathBuf::from("C:/t/deps/geom-1.exe"),
                PathBuf::from("C:/ws/crates/geom")
            )]
        );
    }
}
