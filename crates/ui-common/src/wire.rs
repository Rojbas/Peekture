//! The wire format shared by Peekture's local channels (the control channel
//! and the single-instance link): JSON lines on `127.0.0.1`, guarded by a
//! fresh 256-bit token that the first line of each connection must carry.

use serde_json::Value;
use std::io::{BufRead, Read, Write};
use std::net::TcpStream;
use std::path::Path;

/// Longest request line.
pub const MAX_LINE: u64 = 1024 * 1024;

/// 32 random bytes as hex.
pub fn new_token() -> std::io::Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| std::io::Error::other(e.to_string()))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// Write `info` with its token to `path`: at once, so that nobody reads half of
/// it, and for this user only. In a portable copy's folder other users may read
/// what they can there, and the token lets them control the program.
pub fn write_info(path: &Path, info: &Value) -> std::io::Result<()> {
    let create = &peekture_capture::create_private;
    peekture_io::write_atomic_with(path, info.to_string().as_bytes(), create)
        .map_err(std::io::Error::other)
}

/// Compare without stopping at the first difference.
pub fn same_token(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

/// One line, at most [`MAX_LINE`] bytes; `None` at the end of the stream.
pub fn read_line(r: &mut impl BufRead) -> std::io::Result<Option<String>> {
    let mut buf = Vec::new();
    let n = r.by_ref().take(MAX_LINE).read_until(b'\n', &mut buf)?;
    if n == 0 {
        return Ok(None);
    }
    if !buf.ends_with(b"\n") && n as u64 >= MAX_LINE {
        return Err(std::io::Error::other("request line too long"));
    }
    String::from_utf8(buf)
        .map(|s| Some(s.trim_end().to_owned()))
        .map_err(|_| std::io::Error::other("request is not UTF-8"))
}

pub fn send(stream: &mut TcpStream, v: &Value) -> std::io::Result<()> {
    writeln!(stream, "{v}")?;
    stream.flush()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn tokens_are_fresh_and_compared_fully() {
        let (a, b) = (new_token().unwrap(), new_token().unwrap());
        assert_eq!(a.len(), 64);
        assert_ne!(a, b);
        assert!(same_token(&a, &a.clone()));
        assert!(!same_token(&a, &b));
        assert!(!same_token(&a, a.get(..63).unwrap()));
    }
}
