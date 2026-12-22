//! Smart Redact: find sensitive text (emails, phone numbers, card numbers,
//! IP addresses, URLs, postal addresses, keywords) in OCR output and return the rectangles to
//! cover. Pure functions — no model needed.

use crate::address;
use crate::{TextLine, Word};
use peekture_geom::Rect;
use regex::{Regex, RegexBuilder};
use std::ops::Range;
use std::sync::LazyLock;

/// What Smart Redact looks for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RedactOptions {
    pub emails: bool,
    pub phones: bool,
    pub cards: bool,
    pub ips: bool,
    pub urls: bool,
    /// Streets, and postcodes with their towns.
    pub addresses: bool,
    /// Comma- or newline-separated words/phrases, matched case-insensitively.
    pub keywords: String,
}

impl RedactOptions {
    pub fn any(&self) -> bool {
        self.emails
            || self.phones
            || self.cards
            || self.ips
            || self.urls
            || self.addresses
            || !self.keyword_list().is_empty()
    }

    pub fn keyword_list(&self) -> Vec<&str> {
        self.keywords
            .split([',', '\n', ';'])
            .map(str::trim)
            .filter(|k| !k.is_empty())
            .collect()
    }
}

/// Kind of sensitive item found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MatchKind {
    Email,
    Phone,
    Card,
    Ip,
    Url,
    Address,
    Keyword,
}

/// Compile one of the pattern literals below. They are constants, exercised by
/// the tests, so a failure here is a programming error rather than bad input.
#[allow(clippy::expect_used)]
pub(crate) fn re(pattern: &str) -> Regex {
    Regex::new(pattern).expect("built-in pattern")
}

static EMAIL: LazyLock<Regex> =
    LazyLock::new(|| re(r"[A-Za-z0-9._%+\-]+@[A-Za-z0-9\-]+(?:\.[A-Za-z0-9\-]+)*\.[A-Za-z]{2,}"));
/// Digit runs with common separators; validated by digit count afterwards.
static PHONE: LazyLock<Regex> = LazyLock::new(|| re(r"\+?\(?\d[\d\s().\-/]{5,}\d"));
static CARD: LazyLock<Regex> = LazyLock::new(|| re(r"\b\d(?:[ \-]?\d){12,18}\b"));
static IPV4: LazyLock<Regex> = LazyLock::new(|| {
    re(r"\b(?:(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)\.){3}(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)\b")
});
static IPV6: LazyLock<Regex> =
    LazyLock::new(|| re(r"(?i)\b(?:[0-9a-f]{0,4}:){2,7}[0-9a-f]{0,4}\b"));
static URL: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?i)\b(?:(?:https?|ftp)://|www\.)[^\s<>]+|\b[a-z0-9](?:[a-z0-9\-]*[a-z0-9])?(?:\.[a-z0-9](?:[a-z0-9\-]*[a-z0-9])?)*\.(?:com|org|net|edu|gov|io|dev|app|co|uk|de|fr|nl|ru|cn|jp|info|biz|me|tv|ai)\b(?:/[^\s<>]*)?",
    )
});

fn digits(s: &str) -> Vec<u32> {
    s.chars().filter_map(|c| c.to_digit(10)).collect()
}

/// Luhn checksum used by payment card numbers.
pub fn luhn_valid(number: &str) -> bool {
    let d = digits(number);
    if d.len() < 2 {
        return false;
    }
    let sum: u32 = d
        .iter()
        .rev()
        .enumerate()
        .map(|(i, &x)| {
            if i % 2 == 1 {
                let y = x * 2;
                if y > 9 { y - 9 } else { y }
            } else {
                x
            }
        })
        .sum();
    sum.is_multiple_of(10)
}

fn is_card(s: &str) -> bool {
    let n = digits(s).len();
    if !(13..=19).contains(&n) {
        return false;
    }
    // OCR can misread a digit and break the checksum; numbers printed in
    // groups of four are still treated as cards.
    let groups: Vec<&str> = s.split([' ', '-']).filter(|g| !g.is_empty()).collect();
    let grouped = groups.len() >= 3
        && groups
            .split_last()
            .is_some_and(|(_, init)| init.iter().all(|g| g.len() == 4));
    luhn_valid(s) || grouped
}

static DATE_LIKE: LazyLock<Regex> =
    LazyLock::new(|| re(r"^\d{4}[\-/.]\d{1,2}[\-/.]\d{1,2}$|^\d{1,2}[\-/.]\d{1,2}[\-/.]\d{2,4}$"));

fn is_phone(s: &str) -> bool {
    // 7–15 digits (E.164 allows 15), and not a date such as 2024-01-31.
    let n = digits(s).len();
    (7..=15).contains(&n)
        && !DATE_LIKE.is_match(s.trim())
        && !IPV4.find(s).is_some_and(|m| m.len() == s.len())
}

fn is_ipv6(s: &str) -> bool {
    let groups = s.split(':').filter(|g| !g.is_empty()).count();
    // Plain times (12:30:45) are not addresses: require hex letters, "::"
    // or the full eight groups.
    groups >= 2 && (s.contains("::") || s.chars().any(|c| c.is_ascii_alphabetic()) || groups == 8)
}

/// Byte ranges of sensitive items in `text`, one line; of an address, only
/// what is one without the lines around it (`address::across_lines`).
pub fn find_in_text(text: &str, opts: &RedactOptions) -> Vec<(Range<usize>, MatchKind)> {
    let mut out = Vec::new();
    if opts.emails {
        out.extend(EMAIL.find_iter(text).map(|m| (m.range(), MatchKind::Email)));
    }
    if opts.cards {
        out.extend(
            CARD.find_iter(text)
                .filter(|m| is_card(m.as_str()))
                .map(|m| (m.range(), MatchKind::Card)),
        );
    }
    if opts.phones {
        for m in PHONE.find_iter(text) {
            let s = m.as_str();
            if is_phone(s) && !(opts.cards && is_card(s)) {
                out.push((m.range(), MatchKind::Phone));
            }
        }
    }
    if opts.ips {
        out.extend(IPV4.find_iter(text).map(|m| (m.range(), MatchKind::Ip)));
        out.extend(
            IPV6.find_iter(text)
                .filter(|m| is_ipv6(m.as_str()))
                .map(|m| (m.range(), MatchKind::Ip)),
        );
    }
    if opts.urls {
        for m in URL.find_iter(text) {
            // The domain part of an e-mail address is not a URL.
            let after_at = text.get(..m.start()).is_some_and(|t| t.ends_with('@'));
            if !after_at {
                let s = m
                    .as_str()
                    .trim_end_matches(['.', ',', ';', ':', ')', '\'', '"']);
                out.push((m.start()..m.start() + s.len(), MatchKind::Url));
            }
        }
    }
    if opts.addresses {
        let found = address::find(text).sure.into_iter();
        out.extend(found.map(|r| (r, MatchKind::Address)));
    }
    for k in opts.keyword_list() {
        if let Ok(re) = RegexBuilder::new(&regex::escape(k))
            .case_insensitive(true)
            .build()
        {
            out.extend(re.find_iter(text).map(|m| (m.range(), MatchKind::Keyword)));
        }
    }
    out
}

/// The least blur radius, or pixel size, that hides text, as a part of the
/// height of its box (`the_least_strength_hides_text`). Measured, our text
/// recognition last reads blurred text at 0.1 and pixelated text at 0.25;
/// this leaves room for better readers. Someone who can guess at the text and blur each
/// guess the same way may still tell which is right: only a solid colour
/// rules that out.
pub const HIDING_STRENGTH: f32 = 0.5;

/// Rectangles (one per matched item, covering every word it touches) to
/// redact in the image the lines were recognized from.
pub fn find_redactions(lines: &[TextLine], opts: &RedactOptions) -> Vec<Rect> {
    let mut rects: Vec<Rect> = Vec::new();
    let mut cover = |line: &TextLine, spans: &[Range<usize>], range: Range<usize>| {
        let mut hit = line
            .words
            .iter()
            .zip(spans)
            .filter(|(_, s)| s.start < range.end && range.start < s.end)
            .map(|(w, _)| w.rect);
        if let Some(first) = hit.next() {
            push_unique(&mut rects, hit.fold(first, |a, r| a.union(&r)));
        }
    };
    let joined: Vec<_> = lines.iter().map(|l| join_words(&l.words)).collect();
    for (line, (text, spans)) in lines.iter().zip(&joined) {
        for (range, _) in find_in_text(text, opts) {
            cover(line, spans, range);
        }
    }
    if opts.addresses {
        let found: Vec<_> = joined.iter().map(|(text, _)| address::find(text)).collect();
        for (i, range) in address::across_lines(lines, &found) {
            if let (Some(line), Some((_, spans))) = (lines.get(i), joined.get(i)) {
                cover(line, spans, range);
            }
        }
    }
    rects
}

/// Line text built from its words, with each word's byte span.
fn join_words(words: &[Word]) -> (String, Vec<Range<usize>>) {
    let mut text = String::new();
    let mut spans = Vec::with_capacity(words.len());
    for w in words {
        if !text.is_empty() {
            text.push(' ');
        }
        let start = text.len();
        text.push_str(&w.text);
        spans.push(start..text.len());
    }
    (text, spans)
}

fn contains(a: &Rect, b: &Rect) -> bool {
    a.min.x <= b.min.x && a.min.y <= b.min.y && a.max.x >= b.max.x && a.max.y >= b.max.y
}

/// Add `r` unless an existing rect already covers it; drop rects it covers.
fn push_unique(rects: &mut Vec<Rect>, r: Rect) {
    if rects.iter().any(|e| contains(e, &r)) {
        return;
    }
    rects.retain(|e| !contains(&r, e));
    rects.push(r);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all() -> RedactOptions {
        RedactOptions {
            emails: true,
            phones: true,
            cards: true,
            ips: true,
            urls: true,
            addresses: true,
            keywords: String::new(),
        }
    }

    fn kinds(text: &str, opts: &RedactOptions) -> Vec<(String, MatchKind)> {
        find_in_text(text, opts)
            .into_iter()
            .map(|(r, k)| (text.get(r).unwrap().to_string(), k))
            .collect()
    }

    fn only(f: impl FnOnce(&mut RedactOptions)) -> RedactOptions {
        let mut o = RedactOptions::default();
        f(&mut o);
        o
    }

    /// Words laid out left to right, 10 px per character + 10 px gap.
    fn line(text: &str, y: f32) -> TextLine {
        let mut x = 0.0;
        let words = text
            .split(' ')
            .map(|w| {
                let width = w.chars().count() as f32 * 10.0;
                let r = Rect::from_xywh(x, y, width, 12.0);
                x += width + 10.0;
                Word {
                    text: w.to_string(),
                    rect: r,
                }
            })
            .collect::<Vec<_>>();
        let rect = words
            .iter()
            .skip(1)
            .fold(words[0].rect, |a, w| a.union(&w.rect));
        TextLine {
            text: text.to_string(),
            rect,
            words,
        }
    }

    #[test]
    fn emails() {
        let o = only(|o| o.emails = true);
        assert_eq!(
            kinds("Contact jane.doe+x@example.co.uk today", &o),
            vec![("jane.doe+x@example.co.uk".into(), MatchKind::Email)]
        );
        assert!(kinds("no at sign here", &o).is_empty());
        assert!(kinds("user@localhost", &o).is_empty());
    }

    #[test]
    fn phones() {
        let o = only(|o| o.phones = true);
        for p in [
            "+1 (555) 123-4567",
            "555-123-4567",
            "+49 30 1234567",
            "0212 555 12 34",
        ] {
            let k = kinds(&format!("Call {p} now"), &o);
            assert_eq!(k.len(), 1, "{p}: {k:?}");
            assert_eq!(k[0].1, MatchKind::Phone);
        }
        assert!(kinds("Version 1.2", &o).is_empty());
        assert!(kinds("on 2024-01-31", &o).is_empty());
        assert!(kinds("total 12345", &o).is_empty());
        assert!(kinds("host 192.168.100.1", &o).is_empty());
    }

    #[test]
    fn cards() {
        let o = only(|o| o.cards = true);
        assert_eq!(kinds("Card 4111 1111 1111 1111 exp", &o).len(), 1);
        assert_eq!(kinds("4111111111111111", &o).len(), 1);
        // Luhn-invalid, ungrouped: not a card.
        assert!(kinds("4111111111111112", &o).is_empty());
        // Grouped like a card but with one misread digit: still covered.
        assert_eq!(kinds("4111-1111-1111-1112", &o).len(), 1);
        assert!(luhn_valid("79927398713"));
        assert!(!luhn_valid("79927398710"));
    }

    #[test]
    fn card_is_not_also_a_phone() {
        let k = kinds("4111 1111 1111 1111", &all());
        assert_eq!(
            k.iter().filter(|(_, k)| *k == MatchKind::Phone).count(),
            0,
            "{k:?}"
        );
    }

    #[test]
    fn ips() {
        let o = only(|o| o.ips = true);
        assert_eq!(
            kinds("host 192.168.0.1 up", &o),
            vec![("192.168.0.1".into(), MatchKind::Ip)]
        );
        assert!(
            kinds("bad 300.1.1.1", &o)
                .iter()
                .all(|(s, _)| s != "300.1.1.1")
        );
        assert_eq!(kinds("addr fe80::1ff:fe23:4567:890a", &o).len(), 1);
        assert!(kinds("at 12:30:45", &o).is_empty());
    }

    #[test]
    fn urls() {
        let o = only(|o| o.urls = true);
        assert_eq!(
            kinds("see https://example.com/a?b=1.", &o),
            vec![("https://example.com/a?b=1".into(), MatchKind::Url)]
        );
        assert_eq!(kinds("www.rust-lang.org", &o).len(), 1);
        assert_eq!(
            kinds("visit docs.example.io/path", &o),
            vec![("docs.example.io/path".into(), MatchKind::Url)]
        );
        // The domain of an e-mail is not reported as a URL.
        assert!(kinds("mail bob@example.com", &o).is_empty());
        assert!(kinds("file.txt and v1.2", &o).is_empty());
    }

    #[test]
    fn keywords_case_insensitive() {
        let o = only(|o| o.keywords = "secret, Project X\n".into());
        let k = kinds("The SECRET plan for project x", &o);
        assert_eq!(k.len(), 2);
        assert!(k.iter().all(|(_, k)| *k == MatchKind::Keyword));
        assert!(
            only(|o| o.keywords = " , ".into())
                .keyword_list()
                .is_empty()
        );
        assert!(!RedactOptions::default().any());
    }

    #[test]
    fn redactions_cover_words() {
        let lines = [
            line("mail: jane@example.com please", 0.0),
            line("Call +1 555 123 4567", 20.0),
        ];
        let o = all();
        let r = find_redactions(&lines, &o);
        assert_eq!(r.len(), 2, "{r:?}");
        // The e-mail is the second word.
        assert_eq!(r[0], lines[0].words[1].rect);
        // The phone spans four words: "+1" .. "4567".
        let w = &lines[1].words;
        assert_eq!(r[1], w[1].rect.union(&w[4].rect));
    }

    /// A town under its street is covered with it, whether or not the street
    /// has a word that says so; not the same words elsewhere.
    #[test]
    fn an_address_on_two_lines_is_covered() {
        let o = only(|o| o.addresses = true);
        let found = |lines: &[TextLine]| find_redactions(lines, &o).len();
        for street in ["Hauptstraße 5", "Unter den Linden 77"] {
            let lines = [
                line("Erika Muster", 0.0),
                line(street, 16.0),
                line("10117 Berlin", 32.0),
            ];
            let r = find_redactions(&lines, &o);
            assert_eq!(r.len(), 2, "{street}: {r:?}");
            assert!(r.contains(&lines[1].rect) && r.contains(&lines[2].rect));
            assert_eq!(
                found(&[line("10117 Berlin", 0.0), line(street, 80.0)]),
                usize::from(street.starts_with('H'))
            );
        }
        assert_eq!(
            found(&[line("Files 12", 0.0), line("2024 January", 16.0)]),
            0
        );
        assert_eq!(found(&[line("Unter den Linden 77", 0.0)]), 0);
        for (street, town, both) in [
            ("Unter den Linden 77", "10117 Berlin, Germany", 2),
            ("Adresse: Unter den Linden 77", "D 10117 Berlin", 2),
            ("12345 Elm Cir", "Springfield, IL 62704", 2),
            ("Users 12", "20000 Downloads", 0),
            ("12 Users", "20000 Downloads", 0),
            ("Windows 11", "22631 Build", 0),
            ("Level 12", "1500 Points", 0),
            ("Block 12", "1500 Points", 0),
            ("20000 Downloads", "30000 Views", 0),
        ] {
            let lines = [line(street, 0.0), line(town, 16.0)];
            assert_eq!(found(&lines), both, "{street} / {town}");
        }
        // With a line between them, and in the next column.
        let apart = [
            line("Hauptstraße 5", 0.0),
            line("Hinterhaus", 18.0),
            line("10115 Berlin", 36.0),
        ];
        assert_eq!(found(&apart), 2);
        let mut beside = [line("Hauptstraße 5", 0.0), line("10115 Berlin", 0.0)];
        let w = beside[1].words.iter_mut().map(|w| &mut w.rect);
        for r in w.chain([&mut beside[1].rect]) {
            r.min.x += 400.0;
            r.max.x += 400.0;
        }
        assert_eq!(found(&beside), 2);
        // Four digits need a street that is surely one.
        assert_eq!(
            found(&[line("Dorfstrasse 5", 0.0), line("8001 Zürich", 16.0)]),
            2
        );
    }

    #[test]
    fn overlapping_matches_are_merged() {
        // A keyword inside an e-mail word gives the same rect once.
        let lines = [line("jane@example.com", 0.0)];
        let o = RedactOptions {
            emails: true,
            keywords: "jane".into(),
            ..Default::default()
        };
        assert_eq!(find_redactions(&lines, &o).len(), 1);
    }

    #[test]
    fn nothing_selected_finds_nothing() {
        let lines = [line("jane@example.com 192.168.1.1", 0.0)];
        assert!(find_redactions(&lines, &RedactOptions::default()).is_empty());
    }
}
