//! `cargo xtask names`: the reference app's name and its vendor's name appear
//! nowhere in the repository, and nowhere in a commit message.
//!
//! Peekture is a clean-room alternative to another product. Docs, code and
//! commits call that product "the reference app" and its maker "the reference
//! vendor", never by name. This check fails on any tracked file whose path or
//! contents contain either name in any letter case, binary files included.
//! `cargo xtask names --message FILE` checks a commit message;
//! `.githooks/commit-msg` runs it on every commit.
//!
//! The two names are stored reversed in [`REVERSED`], so this file passes its
//! own check.

use anyhow::{Context, Result, bail};
use std::path::Path;
use std::process::Command;

/// The banned names, each written backwards.
const REVERSED: [&str; 2] = ["tigans", "htimshcet"];

/// The banned names, lower case.
fn banned() -> Vec<Vec<u8>> {
    REVERSED.iter().map(|w| w.bytes().rev().collect()).collect()
}

fn names(bytes: &[u8], banned: &[Vec<u8>]) -> bool {
    let lower = bytes.to_ascii_lowercase();
    banned
        .iter()
        .any(|w| lower.windows(w.len()).any(|win| win == w.as_slice()))
}

/// Where `bytes` name a banned word: 1-based line numbers for text, `[0]` for a
/// binary file (one that contains a NUL byte); empty when it is clean.
fn hits(bytes: &[u8], banned: &[Vec<u8>]) -> Vec<usize> {
    if !names(bytes, banned) {
        return Vec::new();
    }
    if bytes.contains(&0) {
        return vec![0];
    }
    bytes
        .split(|&b| b == b'\n')
        .enumerate()
        .filter(|(_, line)| names(line, banned))
        .map(|(i, _)| i + 1)
        .collect()
}

/// Every tracked file: its path and its contents.
pub fn check(root: &Path) -> Result<()> {
    let out = Command::new("git")
        .current_dir(root)
        .args(["ls-files", "-z"])
        .output()
        .context("failed to run git ls-files")?;
    if !out.status.success() {
        bail!("git ls-files failed");
    }
    let banned = banned();
    let mut errors = Vec::new();
    for path in String::from_utf8_lossy(&out.stdout)
        .split('\0')
        .filter(|p| !p.is_empty())
    {
        if names(path.as_bytes(), &banned) {
            errors.push(format!("{path}: the path names it"));
        }
        // A tracked file deleted in the working tree has nothing to check.
        let Ok(bytes) = std::fs::read(root.join(path)) else {
            continue;
        };
        for line in hits(&bytes, &banned) {
            errors.push(match line {
                0 => format!("{path}: binary file names it"),
                n => format!("{path}:{n}"),
            });
        }
    }
    if !errors.is_empty() {
        bail!(
            "the reference app or its vendor is named (write \"the reference app\" / \
             \"the reference vendor\"):\n  {}",
            errors.join("\n  ")
        );
    }
    eprintln!("names: no file names the reference app or its vendor");
    Ok(())
}

/// A commit message (the `commit-msg` hook passes its file).
pub fn check_message(file: &Path) -> Result<()> {
    let bytes = std::fs::read(file).with_context(|| format!("read {}", file.display()))?;
    let lines = hits(&bytes, &banned());
    if !lines.is_empty() {
        let at: Vec<String> = lines.iter().map(ToString::to_string).collect();
        bail!(
            "the commit message names the reference app or its vendor (line {}); write \
             \"the reference app\" / \"the reference vendor\"",
            at.join(", ")
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The real names, built at run time so this file never contains them.
    fn word(i: usize) -> String {
        REVERSED[i].chars().rev().collect()
    }

    #[test]
    fn finds_the_names_in_any_case_and_reports_lines() {
        let b = banned();
        let upper = word(0).to_uppercase();
        let text = format!("fine\nlike {}'s panel\nfine\n{upper}\n", word(0));
        assert_eq!(hits(text.as_bytes(), &b), vec![2, 4]);
        let vendor = format!("made by {}", word(1).to_uppercase());
        assert_eq!(hits(vendor.as_bytes(), &b), vec![1]);
        assert!(hits(b"the reference app's panel", &b).is_empty());
    }

    #[test]
    fn binary_files_are_checked_too() {
        let b = banned();
        let mut bytes = vec![0x89, b'P', b'N', b'G', 0];
        bytes.extend(word(0).bytes());
        assert_eq!(hits(&bytes, &b), vec![0]);
        assert!(hits(&[0, 1, 2, 3], &b).is_empty());
    }

    #[test]
    fn commit_messages_are_checked() {
        let dir = std::env::temp_dir().join(format!("peekture-names-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let bad = dir.join("bad");
        std::fs::write(&bad, format!("Toolbar\n\nLaid out like {}.\n", word(0))).unwrap();
        let err = check_message(&bad).unwrap_err().to_string();
        assert!(err.contains("line 3"), "{err}");
        let good = dir.join("good");
        std::fs::write(&good, "Toolbar laid out like the reference app's\n").unwrap();
        check_message(&good).unwrap();
        std::fs::remove_dir_all(&dir).ok();
    }
}
