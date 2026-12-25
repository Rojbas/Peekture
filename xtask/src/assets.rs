//! `cargo xtask assets`: every asset file has a row in `ATTRIBUTION.md`.
//!
//! An asset is a tracked file below `assets/`, a tracked file with a media
//! extension (image, font, model, sound, archive), or a file pulled into the
//! binary by an include macro. `ATTRIBUTION.md` lists them in tables whose
//! first column is the path in backticks:
//! * `## In the repository`: the file must exist;
//! * `## Generated`: the second column names the generator source, which must exist;
//! * `## Text recognition models`: every OCR model file (`dest` in
//!   `crates/ocr/src/models.rs`) must be listed.

use anyhow::{Context, Result, bail};
use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

const MEDIA: [&str; 26] = [
    "png", "jpg", "jpeg", "gif", "bmp", "ico", "icns", "cur", "svg", "webp", "tif", "tiff", "ttf",
    "otf", "woff", "woff2", "onnx", "rten", "bin", "wav", "mp3", "ogg", "zip", "tar", "pdf", "psd",
];
const MACROS: [&str; 2] = ["include_bytes", "include_str"];
pub const MODELS: &str = "crates/ocr/src/models.rs";

pub fn check(root: &Path) -> Result<()> {
    let out = Command::new("git")
        .current_dir(root)
        .args(["ls-files", "-z"])
        .output()
        .context("failed to run git ls-files")?;
    if !out.status.success() {
        bail!("git ls-files failed");
    }
    let tracked: Vec<String> = String::from_utf8_lossy(&out.stdout)
        .split('\0')
        .filter(|p| !p.is_empty())
        .map(str::to_owned)
        .collect();
    let mut sources = Vec::new();
    for p in tracked.iter().filter(|p| p.ends_with(".rs")) {
        let text = std::fs::read_to_string(root.join(p)).with_context(|| format!("read {p}"))?;
        sources.push((p.clone(), text));
    }
    let models = std::fs::read_to_string(root.join(MODELS)).unwrap_or_default();
    let attribution = std::fs::read_to_string(root.join("ATTRIBUTION.md"))
        .context("ATTRIBUTION.md is missing")?;
    let errors = problems(
        &assets(&tracked, &sources),
        &model_files(&models),
        &attribution,
        &|p| root.join(p).exists(),
    );
    if !errors.is_empty() {
        bail!("ATTRIBUTION.md:\n  {}", errors.join("\n  "));
    }
    eprintln!("assets: ATTRIBUTION.md covers every asset");
    Ok(())
}

/// Tracked asset files plus include-macro targets, as repository paths.
fn assets(tracked: &[String], sources: &[(String, String)]) -> BTreeSet<String> {
    let mut out: BTreeSet<String> = tracked
        .iter()
        .filter(|p| {
            p.starts_with("assets/")
                || Path::new(p)
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| MEDIA.contains(&e.to_ascii_lowercase().as_str()))
        })
        .cloned()
        .collect();
    for (file, text) in sources {
        let dir = file.rsplit_once('/').map_or("", |(d, _)| d);
        for m in MACROS {
            let open = format!("{m}!(\"");
            for (at, _) in text.match_indices(&open) {
                let rest = text.get(at + open.len()..).unwrap_or_default();
                if let Some((name, _)) = rest.split_once('"') {
                    out.insert(join(dir, name));
                }
            }
        }
    }
    out
}

/// `dir/rel` with `.` and `..` resolved, forward slashes.
fn join(dir: &str, rel: &str) -> String {
    let mut parts: Vec<&str> = dir.split('/').filter(|s| !s.is_empty()).collect();
    for s in rel.split(['/', '\\']) {
        match s {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    parts.join("/")
}

/// The `dest: "…"` file names in the OCR model list (its tests have others).
pub fn model_files(source: &str) -> Vec<String> {
    let models = source.split("#[cfg(test)]").next().unwrap_or_default();
    models
        .match_indices("dest: \"")
        .filter_map(|(at, m)| {
            let rest = models.get(at + m.len()..)?;
            rest.split_once('"').map(|(name, _)| name.to_owned())
        })
        .collect()
}

/// Rows of ATTRIBUTION.md: (section, first-column path, second column).
fn rows(attribution: &str) -> Vec<(String, String, String)> {
    let mut section = String::new();
    let mut out = Vec::new();
    for line in attribution.lines() {
        if let Some(h) = line.strip_prefix("## ") {
            section = h.trim().to_owned();
            continue;
        }
        let cells: Vec<&str> = line.trim().split('|').map(str::trim).collect();
        // "| `a` | b |" splits into ["", "`a`", "b", ""].
        let [first, path, what, _, ..] = cells.as_slice() else {
            continue;
        };
        if !first.is_empty() {
            continue;
        }
        if let Some(path) = ticked(path) {
            out.push((section.clone(), path, (*what).to_owned()));
        }
    }
    out
}

fn ticked(cell: &str) -> Option<String> {
    let inner = cell.strip_prefix('`')?.strip_suffix('`')?;
    (!inner.is_empty() && !inner.contains('`')).then(|| inner.to_owned())
}

fn problems(
    assets: &BTreeSet<String>,
    models: &[String],
    attribution: &str,
    exists: &dyn Fn(&str) -> bool,
) -> Vec<String> {
    let rows = rows(attribution);
    let listed: BTreeSet<&str> = rows.iter().map(|(_, p, _)| p.as_str()).collect();
    let mut errors = Vec::new();
    for a in assets {
        if !listed.contains(a.as_str()) {
            errors.push(format!(
                "`{a}` has no row (where does it come from, under which licence?)"
            ));
        }
    }
    for m in models {
        if !rows
            .iter()
            .any(|(s, p, _)| s == "Text recognition models" && p == m)
        {
            errors.push(format!(
                "OCR model `{m}` has no row under Text recognition models"
            ));
        }
    }
    for (section, path, second) in &rows {
        match section.as_str() {
            "In the repository" if !exists(path) => {
                errors.push(format!("`{path}` is listed but does not exist"));
            }
            "Generated" => match ticked(second) {
                Some(src) if exists(&src) => {}
                _ => errors.push(format!(
                    "`{path}`: the second column must name its generator source in backticks"
                )),
            },
            _ => {}
        }
    }
    errors
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOC: &str = "\
# Attribution

## In the repository

| File | Origin | Licence |
|---|---|---|
| `assets/logo.png` | drawn by us | MIT |

## Generated

| File | Made by | Licence |
|---|---|---|
| `assets/app.ico` | `crates/render/src/icon.rs` | MIT |

## Text recognition models

| File | Origin | Licence |
|---|---|---|
| `model.onnx` | upstream | Apache-2.0 |
";

    fn tracked(paths: &[&str]) -> Vec<String> {
        paths.iter().map(|p| (*p).to_owned()).collect()
    }

    #[test]
    fn finds_media_files_and_include_targets() {
        let src = vec![(
            "crates/x/src/lib.rs".to_owned(),
            "static A: &[u8] = include_bytes!(\"../data/a.ttf\");\n\
             let s = include_str!(\"./b.txt\"); let t = include_str!(concat!(\"x\"));"
                .to_owned(),
        )];
        let found = assets(
            &tracked(&["README.md", "src/a.rs", "docs/shot.PNG", "assets/x.txt"]),
            &src,
        );
        let want: BTreeSet<String> = [
            "assets/x.txt",
            "crates/x/data/a.ttf",
            "crates/x/src/b.txt",
            "docs/shot.PNG",
        ]
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
        assert_eq!(found, want);
    }

    #[test]
    fn a_complete_list_passes() {
        let assets: BTreeSet<String> = ["assets/logo.png".to_owned()].into();
        let exists = |p: &str| p == "assets/logo.png" || p == "crates/render/src/icon.rs";
        let errors = problems(&assets, &["model.onnx".into()], DOC, &exists);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(
            model_files("dest: \"a.onnx\",\n dest: \"b.yml\",\n#[cfg(test)]\n dest: \"c\","),
            ["a.onnx", "b.yml"]
        );
    }

    #[test]
    fn missing_stale_and_unsourced_rows_fail() {
        let assets: BTreeSet<String> = ["assets/new.png".to_owned()].into();
        let errors = problems(&assets, &["other.onnx".into()], DOC, &|_| false);
        let all = errors.join("\n");
        for want in [
            "`assets/new.png` has no row",
            "`other.onnx` has no row",
            "`assets/logo.png` is listed but does not exist",
            "`assets/app.ico`: the second column",
        ] {
            assert!(all.contains(want), "{want} not in {all}");
        }
    }
}
