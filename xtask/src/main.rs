//! `cargo xtask <task>`
//!
//! * `dist` — release build, then `target/dist/`:
//!   * `Peekture-<ver>-windows-x64-portable.zip` (exe + `portable.txt`)
//!   * `Peekture-<ver>-windows-x64.msi` (per-user install, no admin needed)
//!     when the WiX v4+ CLI (`wix`) is available
//!     (`dotnet tool install --global wix`).
//! * `icon` — regenerate `assets/peekture.ico` from the procedural app icon.
//! * `layers` — check the crate layering (see `layers.rs`).
//! * `parity` — regenerate `docs/commands.md` from the command catalogue.
//! * `assets` — check that `ATTRIBUTION.md` lists every asset file (see `assets.rs`).
//! * `names` — no tracked file names the reference app or its vendor; with
//!   `--message FILE`, check a commit message instead (see `names.rs`).
//! * `deny` — `cargo deny check` (advisories, licences, bans, sources; see `deny.toml`).
//! * `machete` — `cargo machete`: dependencies a crate lists but does not use.
//! * `coverage` — test coverage with cargo-llvm-cov (`target/llvm-cov/html/`).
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
        _ => {
            eprintln!(
                "usage: cargo xtask <dist|icon|layers|parity|assets|names [--message FILE]|deny|machete|coverage|ci>"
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
    run(cargo_in_root().args(["test", "--workspace", "--locked"]))?;
    eprintln!("ci: all checks passed");
    Ok(())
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
    let st = cmd
        .status()
        .with_context(|| format!("failed to run {cmd:?}"))?;
    if !st.success() {
        bail!("{cmd:?} failed with {st}");
    }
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
    let out = root().join("assets").join("peekture.ico");
    run(cargo()
        .current_dir(root())
        .args(["run", "--release", "-p", "peekture-cli", "--", "icon", "-o"])
        .arg(&out))?;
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
    ]))?;

    let target_dir = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("target"));
    let bin = target_dir.join("release");
    let dist = target_dir.join("dist");
    let os = if cfg!(windows) {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    };
    let name = format!("Peekture-{ver}-{os}-x64-portable");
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
         settings and the capture library are stored in the 'data' folder next to peekture.exe.\r\n\
         Delete this file to use the per-user application data folder instead.\r\n",
    )?;
    font_licenses(&stage.join("licenses").join("fonts"))?;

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
        match msi(&root, &bin, &dist, &ver) {
            Ok(p) => eprintln!("installer: {}", p.display()),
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

fn msi(root: &Path, bin: &Path, dist: &Path, ver: &str) -> Result<PathBuf> {
    let wix = which("wix").context("WiX CLI `wix` not found on PATH")?;
    let out = dist.join(format!("Peekture-{ver}-windows-x64.msi"));
    run(Command::new(wix)
        .arg("build")
        .arg(root.join("packaging/windows/peekture.wxs"))
        .args(["-arch", "x64"])
        .arg("-d")
        .arg(format!("Version={ver}"))
        .arg("-d")
        .arg(format!("BinDir={}", bin.display()))
        .arg("-d")
        .arg(format!("RootDir={}", root.display()))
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
