//! `cargo xtask layers` — enforce the crate layering from `CLAUDE.md`:
//! `geom → doc → render → engine → io/library → ui-egui → apps`.
//!
//! A crate may depend only on workspace crates in a strictly lower layer, and
//! nothing below the UI layer may pull in a UI toolkit. Dev-dependencies are
//! not checked: tests may reach upwards (the OCR tests render documents).
//!
//! The rules work on a small model so they can be unit-tested; `check` builds
//! that model from `cargo metadata`.

use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    Layer(u8),
    /// Binaries and build tooling: exempt from the rules.
    Exempt,
}

/// First layer allowed to use UI crates.
const UI_LAYER: u8 = 6;

/// The layering table, by package name. A new crate must be added here.
const TABLE: &[(&str, Class)] = &[
    ("snapcraft-geom", Class::Layer(0)),
    // OS capture: depends on no workspace crate.
    ("snapcraft-capture", Class::Layer(0)),
    ("snapcraft-doc", Class::Layer(1)),
    // Text recognition works on plain images and geometry only.
    ("snapcraft-ocr", Class::Layer(1)),
    ("snapcraft-render", Class::Layer(2)),
    ("snapcraft-engine", Class::Layer(3)),
    ("snapcraft-io", Class::Layer(4)),
    ("snapcraft-library", Class::Layer(5)),
    ("snapcraft-ui", Class::Layer(UI_LAYER)),
    ("snapcraft", Class::Exempt),
    ("snapcraft-cli", Class::Exempt),
    ("xtask", Class::Exempt),
];

/// External crates that make up a UI toolkit or windowing dependency.
/// Entries ending in `*` are prefixes.
const UI_CRATES: &[&str] = &[
    "egui*",
    "eframe",
    "winit",
    "rfd",
    "tray-icon",
    "global-hotkey",
];

fn classify(pkg: &str) -> Option<Class> {
    TABLE.iter().find(|(n, _)| *n == pkg).map(|(_, c)| *c)
}

fn is_ui_crate(name: &str) -> bool {
    UI_CRATES.iter().any(|p| match p.strip_suffix('*') {
        Some(prefix) => name.starts_with(prefix),
        None => name == *p,
    })
}

/// A workspace crate and its normal and build dependencies.
#[derive(Debug, Clone)]
pub struct Crate {
    pub name: String,
    pub deps: Vec<String>,
}

pub fn violations(crates: &[Crate]) -> Vec<String> {
    let mut out = Vec::new();
    for c in crates {
        let layer = match classify(&c.name) {
            None => {
                out.push(format!("{}: not registered in xtask/src/layers.rs", c.name));
                continue;
            }
            Some(Class::Exempt) => continue,
            Some(Class::Layer(l)) => l,
        };
        for dep in &c.deps {
            match classify(dep) {
                Some(Class::Layer(to)) if to >= layer => {
                    out.push(format!(
                        "{} (L{layer}) must not depend on {dep} (L{to})",
                        c.name
                    ));
                }
                Some(Class::Exempt) => {
                    out.push(format!(
                        "{} (L{layer}) must not depend on the app/tool crate {dep}",
                        c.name
                    ));
                }
                None if layer < UI_LAYER && is_ui_crate(dep) => {
                    out.push(format!(
                        "{} (L{layer}) must not depend on the UI crate {dep} (allowed from L{UI_LAYER})",
                        c.name
                    ));
                }
                _ => {}
            }
        }
    }
    out
}

fn from_metadata(meta: &Value) -> Result<Vec<Crate>> {
    let packages = meta["packages"]
        .as_array()
        .context("cargo metadata: no packages")?;
    let mut crates = Vec::new();
    for p in packages {
        let name = p["name"]
            .as_str()
            .context("cargo metadata: package without a name")?;
        let deps = p["dependencies"]
            .as_array()
            .context("cargo metadata: no dependencies")?;
        let deps = deps
            .iter()
            .filter(|d| d["kind"].as_str() != Some("dev"))
            .filter_map(|d| d["name"].as_str().map(str::to_owned))
            .collect();
        crates.push(Crate {
            name: name.to_owned(),
            deps,
        });
    }
    Ok(crates)
}

pub fn check(mut cargo: Command) -> Result<()> {
    let out = cargo
        .args(["metadata", "--format-version", "1", "--no-deps"])
        .output()
        .context("failed to run cargo metadata")?;
    if !out.status.success() {
        bail!(
            "cargo metadata failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let crates = from_metadata(&serde_json::from_slice(&out.stdout)?)?;
    let found = violations(&crates);
    if found.is_empty() {
        eprintln!("layers: {} crates ok", crates.len());
        return Ok(());
    }
    for v in &found {
        eprintln!("layers: {v}");
    }
    bail!("{} layering violation(s)", found.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn krate(name: &str, deps: &[&str]) -> Crate {
        Crate {
            name: name.into(),
            deps: deps.iter().map(|d| (*d).to_owned()).collect(),
        }
    }

    #[test]
    fn downward_dependencies_pass() {
        let crates = [
            krate("snapcraft-doc", &["snapcraft-geom", "serde"]),
            krate("snapcraft-library", &["snapcraft-io", "snapcraft-doc"]),
            krate("snapcraft-ui", &["snapcraft-engine", "egui", "rfd"]),
            krate("snapcraft", &["snapcraft-ui", "eframe"]),
        ];
        assert_eq!(violations(&crates), Vec::<String>::new());
    }

    #[test]
    fn upward_and_same_layer_dependencies_fail() {
        let crates = [
            krate("snapcraft-doc", &["snapcraft-render"]),
            krate("snapcraft-ocr", &["snapcraft-doc"]),
        ];
        assert_eq!(violations(&crates).len(), 2);
    }

    #[test]
    fn ui_crates_below_the_ui_layer_fail() {
        let found = violations(&[krate("snapcraft-engine", &["egui_extras", "winit"])]);
        assert_eq!(found.len(), 2, "{found:?}");
    }

    #[test]
    fn unregistered_and_app_dependencies_fail() {
        let crates = [
            krate("snapcraft-new", &[]),
            krate("snapcraft-io", &["snapcraft-cli"]),
        ];
        assert_eq!(violations(&crates).len(), 2);
    }
}
