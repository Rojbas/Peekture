//! Smart Redact: find sensitive text (emails, phone numbers, card numbers,
//! IP addresses, URLs, postal addresses, keywords) in OCR output and return the rectangles to
//! cover. Pure functions — no model needed.

use crate::address::{self, is_under};
use crate::{TextLine, Word};
use peekture_geom::Rect;
use regex::Regex;
use std::collections::{BTreeSet, HashMap};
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
    /// Comma- or newline-separated words/phrases, found whole and in any case.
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

    /// Whether `kind` is looked for.
    pub fn looks_for(&self, kind: MatchKind) -> bool {
        match kind {
            MatchKind::Email => self.emails,
            MatchKind::Phone => self.phones,
            MatchKind::Card => self.cards,
            MatchKind::Ip => self.ips,
            MatchKind::Url => self.urls,
            MatchKind::Address => self.addresses,
            MatchKind::Keyword => !self.keyword_list().is_empty(),
        }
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
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum MatchKind {
    Email,
    Phone,
    Card,
    Ip,
    Url,
    Address,
    Keyword,
}

/// One sensitive item, as a person counts them.
#[derive(Clone, Debug, PartialEq)]
pub struct Redaction {
    pub kind: MatchKind,
    /// What covers it: several boxes where it goes on in another line.
    pub rects: Vec<Rect>,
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
    // Not columns of round amounts, nor of years, which begin no card.
    let year = |g: &&str| g.len() == 4 && (g.starts_with("19") || g.starts_with("20"));
    let table = groups.iter().all(|g| g.ends_with("00")) || groups.iter().all(year);
    let grouped = groups.len() >= 3
        && !table
        && groups
            .split_last()
            .is_some_and(|(_, init)| init.iter().all(|g| g.len() == 4));
    luhn_valid(s) || grouped
}

/// Numbers with one space or dash between them, a card perhaps among them.
static NUMBERS: LazyLock<Regex> = LazyLock::new(|| re(r"\b\d+(?:[ \-]\d+)*\b"));

/// Cards with other numbers beside them, which [`CARD`] takes for one with
/// them, or for none: "12 4111 1111 1111 1111". There are many ways to cut a
/// row of numbers, and one in ten has the checksum by chance, so only those
/// printed as cards are count, with the first digit of one, and no other
/// columns of four digits beside them. Four groups with dashes between them
/// are no row of a table: they count with a misread digit too.
fn cards_among_numbers(text: &str) -> Vec<Range<usize>> {
    // A date is no column of digits beside a card, 2024 of it no fifth group.
    let text = &without_words(text, |_, word, _| FULL_DATE.is_match(word));
    let first_digit = |card: &str| card.starts_with(['2', '3', '4', '5', '6']);
    let mut out: Vec<Range<usize>> = Vec::new();
    for numbers in NUMBERS.find_iter(text) {
        let groups: Vec<Range<usize>> = numbers
            .as_str()
            .split([' ', '-'])
            .scan(numbers.start(), |at, g| {
                let start = *at;
                *at += g.len() + 1;
                Some(start..start + g.len())
            })
            .collect();
        // How many groups of four there are together, before and from each.
        let fours = |i: usize| {
            let (before, from) = groups.split_at_checked(i).unwrap_or_default();
            let four = |g: &&Range<usize>| g.len() == 4;
            let before = before.iter().rev().take_while(four).count();
            (before, from.iter().take_while(four).count())
        };
        for i in 0..groups.len() {
            // The longest first: the last three of 19 digits belong to it.
            let card = [5, 4, 3, 1].into_iter().find_map(|n| {
                let part = groups.get(i..i + n)?;
                let range = part.first()?.start..part.last()?.end;
                let lengths: Vec<usize> = part.iter().map(ExactSizeIterator::len).collect();
                let card = text.get(range.clone())?;
                let dashed = lengths == [4; 4] && card.matches('-').count() == 3;
                let begins = match lengths.as_slice() {
                    [4, 4, 4, 4] | [4, 4, 4, 4, 3] => {
                        // Whole cards only, side by side.
                        let (before, from) = fours(i);
                        before % 4 == 0 && from % 4 == 0 && first_digit(card)
                    }
                    [14..=19] => first_digit(card),
                    [4, 6, 4 | 5] => card.starts_with('3'),
                    _ => false,
                };
                (begins && (dashed || luhn_valid(card))).then_some(range)
            });
            if let Some(card) = card
                && out.last().is_none_or(|last| last.end <= card.start)
            {
                out.push(card);
            }
        }
    }
    out
}

static DATE_LIKE: LazyLock<Regex> =
    LazyLock::new(|| re(r"^\d{4}[\-/.]\d{1,2}[\-/.]\d{1,2}$|^\d{1,2}[\-/.]\d{1,2}[\-/.]\d{2,4}$"));

/// Digits of the shortest and the longest phone number (E.164 allows 15).
const MIN_PHONE: usize = 7;
const MAX_PHONE: usize = 15;

fn is_phone(s: &str) -> bool {
    // Not a date such as 2024-01-31 either.
    (MIN_PHONE..=MAX_PHONE).contains(&digits(s).len())
        && !DATE_LIKE.is_match(s.trim())
        && !IPV4.find(s).is_some_and(|m| m.len() == s.len())
        && !is_no_phone(s)
}

/// A date with its whole year.
static FULL_DATE: LazyLock<Regex> = LazyLock::new(|| {
    let day = r"(?:0?[1-9]|[12]\d|3[01])";
    let year = r"(?:19|20)\d\d";
    re(&format!(
        r"^(?:{year}[-/.]{day}[-/.]{day}|{day}[-/.]{day}[-/.]{year})$"
    ))
});

/// A version (10.0.22621.1234, 17.9.34728.123) or an IP address, with its
/// mask or without.
static VERSION_OR_IP: LazyLock<Regex> = LazyLock::new(|| {
    let byte = r"(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)";
    let ip = format!(r"(?:{byte}\.){{3}}{byte}");
    re(&format!(
        r"^(?:[1-9]\d{{0,2}}\.(?:0\.\d{{4,5}}|\d\.\d{{5}})\.\d{{1,5}}|{ip}(?:/(?:{ip}|[12]?\d|3[0-2]))?)$"
    ))
});

/// Four pairs of digits: 12.34.56.78 is as well a phone number, of which
/// "06" may be before it.
static PAIRS: LazyLock<Regex> = LazyLock::new(|| re(r"^\d\d(?:\.\d\d){3}(?:/.*)?$"));

/// Whether `s` is dates, versions and IP addresses alone. With any other
/// digits beside them it may be a phone number: 555 10-12-1999.
fn is_no_phone(s: &str) -> bool {
    s.split_whitespace().all(|w| {
        let w = w.trim_matches(['(', ')', '.', '-', '/']);
        FULL_DATE.is_match(w) || (VERSION_OR_IP.is_match(w) && !PAIRS.is_match(w))
    })
}

/// A time with its colons: 12:30, 12:30:45.123, 12:30-14:00.
static TIME: LazyLock<Regex> =
    LazyLock::new(|| re(r"^\d{1,2}(?::\d\d){1,2}(?:[.,]\d+)?(?:[-–]\d{1,2}(?::\d\d){1,2})?,?$"));
static HOUR: LazyLock<Regex> = LazyLock::new(|| re(r"^(?:[01]?\d|2[0-3])$"));

/// `text` with each word `hide` tells, given the one before and the one after
/// it, replaced by as many bytes of no meaning.
fn without_words(text: &str, hide: impl Fn(&str, &str, &str) -> bool) -> String {
    let words: Vec<Range<usize>> = WORD.find_iter(text).map(|w| w.range()).collect();
    let word = |i: Option<usize>| {
        let range = i.and_then(|i| words.get(i));
        range.and_then(|r| text.get(r.clone())).unwrap_or_default()
    };
    let mut out = text.to_owned();
    for (i, range) in words.iter().enumerate() {
        if hide(
            word(i.checked_sub(1)),
            word(Some(i)),
            word(i.checked_add(1)),
        ) {
            out.replace_range(range.clone(), &"x".repeat(range.len()));
        }
    }
    out
}

/// `text` without the times beside a date: of "2024-01-31 12:30" the 12, read
/// with the date, had the digits of a phone number. An hour alone is one after
/// 2024-01-31 with no other digits after it.
fn without_times(text: &str) -> String {
    let date = |w: &str| DATE_LIKE.is_match(w.trim_end_matches(','));
    without_words(text, |before, word, after| {
        (TIME.is_match(word) && (date(before) || date(after)))
            || (HOUR.is_match(word)
                && FULL_DATE.is_match(before)
                && before
                    .get(..4)
                    .is_some_and(|year| !year.contains(['-', '/', '.']))
                && !after.contains(|c: char| c.is_ascii_digit()))
    })
}

static WORD: LazyLock<Regex> = LazyLock::new(|| re(r"\S+"));
static SLASH_OR_PIECE: LazyLock<Regex> = LazyLock::new(|| re(r"/|[^\s/]+"));

/// One word that has the digits of a phone number and is none: 12999.00,
/// 1.234.567, 2019-2020, and the version 10.0.22621.1234. See
/// [`is_other_number`].
static OTHER_NUMBER: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"^(?:0|[1-9]\d*)\.\d+$|^\d{1,3}(?:\.\d{3})+$|^(?:19|20)\d\d[-/](?:19|20)\d\d$|^[1-9]\d*\.(?:\d+\.)*\d(?:\.\d+)*$",
    )
});

/// Whether `word` is one of those, also as a negative amount: -12999.00,
/// (12999.00), 1.234.567-.
fn is_other_number(word: &str) -> bool {
    OTHER_NUMBER.is_match(word.trim_matches(['-', '(', ')']))
}

/// The phone numbers in `run`, a match of [`PHONE`]. One too long for a
/// single number is several, or numbers with a date or an ID beside them: it
/// is split at its slashes, dashes and dates, then at its spaces. What is
/// between spaces only may as well be a row of a table, so it must look like a
/// phone number (`rows_of_numbers_are_no_phones`).
fn phones_in(run: &str) -> Vec<Range<usize>> {
    if digits(run).len() <= MAX_PHONE {
        return is_phone(run).then_some(0..run.len()).into_iter().collect();
    }
    let part = |r: &Range<usize>| run.get(r.clone()).unwrap_or_default();
    let mut found = Vec::new();
    // 7 to 9 digits and nothing else: an amount, unless beside a sure number.
    let mut plain = Vec::new();
    for block in blocks(run) {
        let (Some(first), Some(last)) = (block.words.first(), block.words.last()) else {
            continue;
        };
        let all = first.start..last.end;
        if !block.slash || digits(part(&all)).len() > MAX_PHONE {
            found.extend(split_at_spaces(run, &block.words));
        } else if one_number(part(&all)) || (block.words.len() > 1 && is_phone(part(&all))) {
            found.push(all);
        } else if part(&all).chars().all(|c| c.is_ascii_digit()) && is_phone(part(&all)) {
            plain.push(all);
        }
    }
    if !found.is_empty() {
        found.append(&mut plain);
    }
    found
}

/// Words of a run of digits with no slash, dash or date between them.
#[derive(Default)]
struct Block {
    words: Vec<Range<usize>>,
    /// A slash is beside it: a list of numbers, not a row of a table.
    slash: bool,
}

fn blocks(run: &str) -> Vec<Block> {
    let mut done = Vec::new();
    let mut now = Block::default();
    let mut end = |now: &mut Block, slash: bool| {
        now.slash |= slash;
        done.push(std::mem::take(now));
        now.slash = slash;
    };
    // The block has its area code before a slash: "030 / 1234567".
    let mut area_code = false;
    for word in WORD.find_iter(run) {
        let w = word.as_str();
        // "030/1234567" is one word, two numbers with a slash are not.
        let whole = digits(w).len() <= MAX_PHONE && !w.starts_with('/') && !w.ends_with('/');
        let pieces = if whole {
            vec![word.range()]
        } else {
            let pieces = SLASH_OR_PIECE.find_iter(w);
            pieces
                .map(|m| word.start() + m.start()..word.start() + m.end())
                .collect()
        };
        for piece in pieces {
            let text = run.get(piece.clone()).unwrap_or_default();
            if text == "/" {
                let so_far = now
                    .words
                    .first()
                    .and_then(|f| run.get(f.start..piece.start));
                if !area_code && so_far.is_some_and(is_prefix) {
                    area_code = true;
                    continue;
                }
                end(&mut now, true);
            } else if text == "-" || DATE_LIKE.is_match(text) {
                end(&mut now, false);
            } else {
                if text.contains(|c: char| c.is_ascii_digit()) {
                    now.words.push(piece);
                }
                continue;
            }
            area_code = false;
        }
    }
    end(&mut now, false);
    done
}

/// Whether `s` is how a number begins, and too short for all of it: +49, 030,
/// 1 (555).
fn is_prefix(s: &str) -> bool {
    digits(s).len() < MIN_PHONE && (begins_number(s) || s.contains('('))
}

/// Whether `s` begins with what only phone numbers have: +, a bracket, or
/// the 0 of an area code (not 01, a day or a row number).
fn begins_number(s: &str) -> bool {
    s.starts_with(['+', '('])
        || (s.starts_with('0') && s.chars().take_while(char::is_ascii_digit).count() >= 3)
}

/// Whether the word `s` is a phone number by itself.
fn one_number(s: &str) -> bool {
    let plain = s.chars().all(|c| c.is_ascii_digit());
    is_phone(s)
        && !s.contains(char::is_whitespace)
        && !is_other_number(s)
        && (!plain || digits(s).len() >= 10 || begins_number(s))
}

/// The phone numbers in `words` of `run`, which have only spaces between them.
fn split_at_spaces(run: &str, words: &[Range<usize>]) -> Vec<Range<usize>> {
    let part = |r: &Range<usize>| run.get(r.clone()).unwrap_or_default();
    let mut parts: Vec<Range<usize>> = Vec::new();
    // The last part has all of its number.
    let mut complete = false;
    for word in words {
        let one = one_number(part(word));
        let goes_on = parts.last_mut().filter(|now| {
            let n = digits(part(now)).len();
            let short = n <= 3 || is_prefix(part(now));
            // No 0 of an area code follows a country code: "78 040 123456".
            let zero = part(word).starts_with('0') && !is_prefix(part(now));
            let begins = (one && !short) || (begins_number(part(word)) && (!short || zero));
            !complete && !begins
        });
        match goes_on {
            Some(now) => now.end = word.end,
            None => parts.push(word.clone()),
        }
        complete = one || parts.last().is_some_and(|now| is_us_number(part(now)));
    }
    parts.retain(|p| {
        let s = part(p);
        one_number(s) || is_us_number(s) || is_spaced_number(s)
    });
    // What has the form of a number, whatever is beside it, may reach into
    // one found above ("+1 247 240", then 0059): it is covered as well.
    for form in numbers_within(run, words, has_form) {
        if !within(&parts, &form) {
            parts.retain(|p| !within(std::slice::from_ref(&form), p));
            parts.push(form);
        }
    }
    // What only begins as one, in the words of none: "0171 1234567 10115".
    let more: Vec<Range<usize>> = words
        .chunk_by(|a, b| within(&parts, a) == within(&parts, b))
        .filter(|chunk| chunk.first().is_some_and(|w| !within(&parts, w)))
        .flat_map(|chunk| numbers_within(run, chunk, |s, _| is_spaced_number(s)))
        .collect();
    parts.extend(more);
    parts.sort_by_key(|p| p.start);
    parts
}

/// Whether one of `parts` has all of `r` in it.
fn within(parts: &[Range<usize>], r: &Range<usize>) -> bool {
    parts.iter().any(|p| p.start <= r.start && r.end <= p.end)
}

/// The numbers among `words` of `run`, each as long as `is_number`, given the
/// words of one, allows.
fn numbers_within(
    run: &str,
    words: &[Range<usize>],
    is_number: fn(&str, &[&str]) -> bool,
) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mut rest = words;
    while let Some(first) = rest.first() {
        let number = (1..=rest.len().min(MAX_PHONE)).rev().find_map(|n| {
            let part = rest.get(..n)?;
            let range = first.start..part.last()?.end;
            let texts: Vec<&str> = part.iter().filter_map(|w| run.get(w.clone())).collect();
            is_number(run.get(range.clone())?, &texts).then_some((n, range))
        });
        let taken = number.as_ref().map_or(1, |(n, _)| *n);
        found.extend(number.map(|(_, range)| range));
        rest = rest.get(taken..).unwrap_or_default();
    }
    found
}

/// Digits of a number with its country code, of the countries whose numbers
/// are of one length, or nearly.
static COUNTRY_NUMBER: LazyLock<Regex> = LazyLock::new(|| {
    re(concat!(
        r"^(?:7[3-9]\d{9}|31[1-9]\d{8}|32[1-9]\d{7,8}|33[1-9]\d{8}",
        r"|34[6-9]\d{8}|39[03]\d{8,9}|41[2-9]\d{8}|43[1-7]\d{8,10}|44[127]\d{9}",
        r"|48[1-9]\d{8}|49(?:1[5-7]|[2-9]\d)\d{7,9}|55[1-9]\d9\d{8}|61[2-478]\d{8}",
        r"|861[3-9]\d{9}|90[2-5]\d{9}|91[6-9]\d{9})$"
    ))
});

/// Whether `s` is a number with its country code first, the + left out or
/// not: 49 171 123 4567.
fn has_country_code(s: &str) -> bool {
    const CODES: [&str; 16] = [
        "7", "31", "32", "33", "34", "39", "41", "43", "44", "48", "49", "55", "61", "86", "90",
        "91",
    ];
    let first = s.split_whitespace().next().unwrap_or_default();
    let all: String = s.chars().filter(char::is_ascii_digit).collect();
    CODES.contains(&first.trim_start_matches('+')) && COUNTRY_NUMBER.is_match(&all)
}

/// Whether `s`, the `words` with spaces between them, has the form of a phone
/// number, whatever is beside it.
fn has_form(s: &str, words: &[&str]) -> bool {
    let [first, others @ ..] = words else {
        return false;
    };
    if others.is_empty() {
        return one_number(s);
    }
    // Amounts, such as 200 300 4000.
    if words.iter().filter(|w| w.ends_with("00")).count() >= 2 {
        return false;
    }
    let plain = |w: &str| w.chars().all(|c| c.is_ascii_digit());
    let lengths: Vec<usize> = words.iter().map(|w| w.len()).collect();
    match lengths.as_slice() {
        // 01 23 45 67 89, but not the rows 01 02 03 04 05.
        [2, 2, 2, 2, 2] if words.iter().all(|w| plain(w)) => {
            let values: Vec<i32> = words.iter().filter_map(|w| w.parse().ok()).collect();
            let steps = values.iter().zip(values.iter().skip(1)).map(|(a, b)| b - a);
            let mut steps = steps.collect::<Vec<_>>();
            steps.dedup();
            // Counting in steps; 22 is the number everybody makes up.
            let row = matches!(steps.as_slice(), [-10..=10]);
            first.starts_with('0') && !row
        }
        // 98765 43210
        [5, 5] if words.iter().all(|w| plain(w)) => first.starts_with(['6', '7', '8', '9']),
        _ => {
            is_us_number(s)
                || has_country_code(s)
                || (first.starts_with('+') && is_spaced_number(s))
        }
    }
}

/// The digits of `s`, a group between any two separators each.
fn groups(s: &str) -> impl Iterator<Item = usize> {
    s.split(|c: char| !c.is_ascii_digit())
        .map(str::len)
        .filter(|n| *n > 0)
}

/// 555 123 4567, with or without a country code. No area code begins with 0
/// or 1, as in a row of "100 200 3000 400 500 6000".
fn is_us_number(s: &str) -> bool {
    let groups: Vec<&str> = s
        .split(|c: char| !c.is_ascii_digit())
        .filter(|g| !g.is_empty())
        .collect();
    let lengths: Vec<usize> = groups.iter().map(|g| g.len()).collect();
    matches!(lengths.as_slice(), [3, 3, 4] | [1..=3, 3, 3, 4])
        && groups
            .iter()
            .rev()
            .nth(2)
            .is_some_and(|area| !area.starts_with(['0', '1']))
}

/// 0212 555 12 34, but not 0012 0034 0056: groups all of one length are
/// columns of a table, unless there is a +. Nor with an amount in it:
/// (12999.00) 14999.00.
fn is_spaced_number(s: &str) -> bool {
    let mut lengths = groups(s);
    let first = lengths.next();
    is_phone(s)
        && begins_number(s)
        && s.matches('(').count() <= 1
        && !s.split_whitespace().any(is_other_number)
        && (s.starts_with('+') || lengths.any(|n| Some(n) != first))
}

fn is_ipv6(s: &str) -> bool {
    let groups = s.split(':').filter(|g| !g.is_empty()).count();
    // Plain times (12:30:45) are not addresses: require hex letters, "::"
    // or the full eight groups.
    groups >= 2 && (s.contains("::") || s.chars().any(|c| c.is_ascii_alphabetic()) || groups == 8)
}

/// `c`, but one kind of single and one of double quote: "O'Brien" is typed
/// with a straight one and printed with a curly one, and OCR reads accents
/// and primes for them.
fn plain_quote(c: char) -> char {
    match c {
        '‘' | '’' | '‚' | '‛' | '′' | '`' | '´' | 'ʹ' | 'ʻ' | 'ʼ' | '＇' => '\'',
        '“' | '”' | '„' | '‟' | '″' | '＂' => '"',
        _ => c,
    }
}

/// The letters `c` is compared as: without case, and with every Turkish i
/// (I, ı, İ, i) alike, as OCR and people mix them up. By way of the capital,
/// which ς and σ share; ß is SS.
fn fold(c: char) -> impl Iterator<Item = char> {
    plain_quote(c)
        .to_uppercase()
        .flat_map(char::to_lowercase)
        // The dot of İ, which is a letter of its own once in lower case.
        .filter(|c| *c != '\u{307}')
}

/// Scripts that write words with nothing between them, or (Korean) with
/// endings attached: a name there has letters right beside it.
fn runs_on(c: char) -> bool {
    matches!(c,
        '\u{0e00}'..='\u{0eff}' // Thai, Lao
        | '\u{1000}'..='\u{109f}' // Burmese
        | '\u{1100}'..='\u{11ff}' // Korean
        | '\u{1780}'..='\u{17ff}' // Khmer
        | '\u{3005}'..='\u{3007}' // Chinese, Japanese
        | '\u{3040}'..='\u{30ff}'
        | '\u{3400}'..='\u{4dbf}'
        | '\u{4e00}'..='\u{9fff}'
        | '\u{ac00}'..='\u{d7af}' // Korean
        | '\u{f900}'..='\u{faff}'
        | '\u{20000}'..='\u{3ffff}')
}

/// Whether `a` and `b`, side by side, are inside one word or one number.
/// A digit beside a letter is not: "jane85" has the name "jane" in it. Nor is
/// a capital after a small letter: OCR loses spaces, and "JohnSmith" has the
/// name "Smith" in it (`keywords_are_found_in_words_run_together`).
fn same_word(a: char, b: char) -> bool {
    let letter = |c: char| c.is_alphabetic() || ('\u{300}'..='\u{36f}').contains(&c);
    let joined = a.is_lowercase() && b.is_uppercase();
    (letter(a) && letter(b) && !joined && !runs_on(a) && !runs_on(b))
        || (a.is_numeric() && b.is_numeric())
}

/// The custom words and phrases, ready to look for in many lines. Built once
/// for all of them: a regex per word and line froze the window for minutes
/// with a long list (`thousands_of_keywords_are_quick`).
///
/// A word is found whatever its case, but not inside another word (Ann in
/// "Annual"), and a phrase whatever space is between its words, even none,
/// as OCR may lose or add some.
struct Keywords {
    /// By their first letter, each folded, with ' ' for a space.
    by_first: HashMap<char, Vec<Vec<char>>>,
    /// Those with a space, which may go on in the next line; the same way.
    phrases: HashMap<char, Vec<Vec<char>>>,
    /// Letters of the longest phrase.
    longest: usize,
}

impl Keywords {
    fn new(opts: &RedactOptions) -> Self {
        // A set: a word given twice is looked for once.
        let words: BTreeSet<Vec<char>> = opts
            .keyword_list()
            .into_iter()
            .map(|k| {
                let parts: Vec<&str> = k.split_whitespace().collect();
                parts.join(" ").chars().flat_map(fold).collect()
            })
            .collect();
        let mut all = Self {
            by_first: HashMap::new(),
            phrases: HashMap::new(),
            longest: 0,
        };
        for w in words {
            let Some(&first) = w.first() else { continue };
            if w.contains(&' ') {
                all.longest = all.longest.max(w.len());
                all.phrases.entry(first).or_default().push(w.clone());
            }
            all.by_first.entry(first).or_default().push(w);
        }
        all
    }

    /// Byte ranges of the words in `text`; they may overlap.
    fn find(&self, text: &str) -> Vec<Range<usize>> {
        if self.by_first.is_empty() {
            return Vec::new();
        }
        find_words(&self.by_first, &letters(text), 0)
    }

    /// The phrases that begin at the end of the line `over` and go on in the
    /// line `under` it: their byte ranges in the one and in the other.
    fn find_wrapped(&self, over: &str, under: &str) -> Vec<(Range<usize>, Range<usize>)> {
        if self.phrases.is_empty() {
            return Vec::new();
        }
        let end = over.len();
        let letters = letters(&format!("{over} {under}"));
        let in_over = letters.iter().take_while(|l| l.at.start < end).count();
        // Only as far back as a phrase reaches.
        find_words(
            &self.phrases,
            &letters,
            in_over.saturating_sub(self.longest),
        )
        .into_iter()
        .filter_map(|r| {
            let rest = r.end.checked_sub(end + 1).filter(|n| *n > 0)?;
            (r.start < end).then_some((r.start..end, 0..rest))
        })
        .collect()
    }
}

fn letters(text: &str) -> Vec<Letter> {
    text.char_indices()
        .flat_map(|(i, c)| {
            fold(c).map(move |folded| Letter {
                folded,
                drawn: plain_quote(c),
                at: i..i + c.len_utf8(),
            })
        })
        .collect()
}

/// Byte ranges of `words` (see [`Keywords`]) that start in `letters` from
/// the one at `from` on.
fn find_words(
    words: &HashMap<char, Vec<Vec<char>>>,
    letters: &[Letter],
    from: usize,
) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut before: Option<char> = None;
    for (i, l) in letters.iter().enumerate() {
        let starts = i >= from && before.is_none_or(|b| !same_word(b, l.drawn));
        before = Some(l.drawn);
        let Some(words) = words.get(&l.folded).filter(|_| starts) else {
            continue;
        };
        let rest = letters.get(i..).unwrap_or_default();
        out.extend(
            words
                .iter()
                .filter_map(|w| Some(l.at.start..match_end(w, rest)?)),
        );
    }
    out
}

/// A letter of the text: as it is compared, as it is, and its bytes.
struct Letter {
    folded: char,
    drawn: char,
    at: Range<usize>,
}

/// Where `word` ends in the text when `letters`, from there on, start with it
/// and it does not go on.
fn match_end(word: &[char], letters: &[Letter]) -> Option<usize> {
    let mut left = letters.iter().peekable();
    let mut last: Option<&Letter> = None;
    for w in word {
        if *w == ' ' {
            while left.next_if(|l| l.folded.is_whitespace()).is_some() {}
        } else {
            last = Some(left.next_if(|l| l.folded == *w)?);
        }
    }
    let last = last?;
    let goes_on = left
        .peek()
        .is_some_and(|next| same_word(last.drawn, next.drawn));
    (!goes_on).then_some(last.at.end)
}

/// Byte ranges of sensitive items in `text`, one line, but for addresses,
/// which need the lines around it ([`find_redactions`]).
/// `keywords` are those of `opts`.
fn find_in_text(
    text: &str,
    opts: &RedactOptions,
    keywords: &Keywords,
) -> Vec<(Range<usize>, MatchKind)> {
    let mut out = Vec::new();
    if opts.emails {
        out.extend(EMAIL.find_iter(text).map(|m| (m.range(), MatchKind::Email)));
    }
    let mut among = Vec::new();
    if opts.cards {
        out.extend(
            CARD.find_iter(text)
                .filter(|m| is_card(m.as_str()))
                .map(|m| (m.range(), MatchKind::Card)),
        );
        among = cards_among_numbers(text);
        for card in &among {
            let known =
                |(r, _): &(Range<usize>, MatchKind)| r.start <= card.start && card.end <= r.end;
            if !out.iter().any(known) {
                out.push((card.clone(), MatchKind::Card));
            }
        }
    }
    if opts.phones {
        // A card found above is no phone too, unless it can be one: about one
        // number in ten has the checksum of a card by chance, and must stay
        // covered with the cards left out
        // (`a_phone_with_the_checksum_of_a_card_is_found`).
        let cards: Vec<Range<usize>> = out
            .iter()
            .filter(|(_, kind)| *kind == MatchKind::Card)
            .map(|(r, _)| r.clone())
            .filter(|r| !text.get(r.clone()).is_some_and(is_phone))
            .collect();
        let mut phones: Vec<Range<usize>> = Vec::new();
        let text = &without_times(text);
        // What is between the cards, as in "0171 1234567 4111 1111 1111 1111"
        // some of the card may be taken for the end of the phone, then the
        // whole text.
        let ends = among.iter().map(|c| c.start).chain([text.len()]);
        let starts = std::iter::once(0).chain(among.iter().map(|c| c.end));
        let between = starts.zip(ends).filter(|_| !among.is_empty());
        for (from, to) in between.chain([(0, text.len())]) {
            for m in PHONE.find_iter(text.get(from..to).unwrap_or_default()) {
                for r in phones_in(m.as_str()) {
                    let at = from + m.start();
                    let r = at + r.start..at + r.end;
                    if !cards
                        .iter()
                        .chain(&phones)
                        .any(|c| c.start <= r.start && r.end <= c.end)
                    {
                        phones.push(r);
                    }
                }
            }
        }
        out.extend(phones.into_iter().map(|r| (r, MatchKind::Phone)));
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
    let words = keywords.find(text).into_iter();
    out.extend(words.map(|r| (r, MatchKind::Keyword)));
    out
}

/// The least blur radius, or pixel size, that hides text, as a part of the
/// height of its box (`the_least_strength_hides_text`). Measured, our text
/// recognition last reads blurred text at 0.1 and pixelated text at 0.25;
/// this leaves room for better readers. Someone who can guess at the text and blur each
/// guess the same way may still tell which is right: only a solid colour
/// rules that out.
pub const HIDING_STRENGTH: f32 = 0.5;

/// Rectangles to redact in the image the lines were recognized from.
pub fn find_redactions(lines: &[TextLine], opts: &RedactOptions) -> Vec<Rect> {
    cover(&find_matches(lines, opts))
}

/// The boxes that cover all of `found`: those of its items, but for the ones
/// inside another.
pub fn cover<'a>(found: impl IntoIterator<Item = &'a Redaction>) -> Vec<Rect> {
    let mut rects = Vec::new();
    for r in found.into_iter().flat_map(|f| &f.rects) {
        push_unique(&mut rects, *r);
    }
    rects
}

/// A part of the text of a line, by the line's place in `lines`.
struct Span {
    line: usize,
    range: Range<usize>,
}

/// The sensitive items in `lines`, each once for every kind that claims it. A
/// box covers every word its item touches.
pub fn find_matches(lines: &[TextLine], opts: &RedactOptions) -> Vec<Redaction> {
    let mut matches: Vec<(MatchKind, Vec<Span>)> = Vec::new();
    let joined: Vec<_> = lines.iter().map(|l| join_words(&l.words)).collect();
    let keywords = Keywords::new(opts);
    for (line, (text, _)) in joined.iter().enumerate() {
        for (range, kind) in find_in_text(text, opts, &keywords) {
            matches.push((kind, vec![Span { line, range }]));
        }
    }
    if !keywords.phrases.is_empty() {
        for (line, (over, (text, _))) in lines.iter().zip(&joined).enumerate() {
            // By where they are: other columns may come between in `lines`.
            let below = lines.iter().zip(&joined).enumerate();
            for (line2, (_, (text2, _))) in below.filter(|(_, (l, _))| is_under(l, over, 1.2)) {
                for (range, range2) in keywords.find_wrapped(text, text2) {
                    let (range, range2) = (
                        Span { line, range },
                        Span {
                            line: line2,
                            range: range2,
                        },
                    );
                    matches.push((MatchKind::Keyword, vec![range, range2]));
                }
            }
        }
    }
    if opts.addresses {
        let found: Vec<_> = joined.iter().map(|(text, _)| address::find(text)).collect();
        let sure = found
            .iter()
            .enumerate()
            .flat_map(|(i, f)| f.sure.iter().map(move |r| vec![(i, r.clone())]));
        for parts in sure.chain(address::across_lines(lines, &found)) {
            let spans = parts.into_iter().map(|(line, range)| Span { line, range });
            matches.push((MatchKind::Address, spans.collect()));
        }
    }
    let boxed = |span: &Span| {
        let (line, (_, spans)) = (lines.get(span.line)?, joined.get(span.line)?);
        let range = &span.range;
        let mut hit = line
            .words
            .iter()
            .zip(spans)
            .filter(|(_, s)| s.start < range.end && range.start < s.end)
            .map(|(w, _)| w.rect);
        let first = hit.next()?;
        Some(hit.fold(first, |a, r| a.union(&r)))
    };
    let item_of = items(&matches, &joined);
    let mut found: Vec<Redaction> = Vec::new();
    // The item of each match that began one, by its place in `found`.
    let mut places: HashMap<usize, usize> = HashMap::new();
    for ((kind, spans), item) in matches.iter().zip(item_of) {
        let rects: Vec<Rect> = spans.iter().filter_map(boxed).collect();
        if rects.is_empty() {
            continue;
        }
        let place = *places.entry(item).or_insert(found.len());
        match found.get_mut(place) {
            Some(f) => rects.into_iter().for_each(|r| push_unique(&mut f.rects, r)),
            None => found.push(Redaction { kind: *kind, rects }),
        }
    }
    found
}

/// Which item each of `matches` belongs to, as the place of the first match
/// of it. Matches of one kind that share letters are one item to a person:
/// "Ann" and "Ann Smith", both custom text. So are a street and a town with
/// only a comma between them. `joined` has the text of each line.
fn items(matches: &[(MatchKind, Vec<Span>)], joined: &[(String, Vec<Range<usize>>)]) -> Vec<usize> {
    let mut first: Vec<usize> = (0..matches.len()).collect();
    fn root(first: &mut [usize], mut i: usize) -> usize {
        while let Some(up) = first.get(i).copied().filter(|up| *up != i) {
            // Shorter for the next one: a long chain is walked once.
            let upper = first.get(up).copied().unwrap_or(up);
            if let Some(f) = first.get_mut(i) {
                *f = upper;
            }
            i = upper;
        }
        i
    }
    let mut spans: Vec<(MatchKind, &Span, usize)> = matches
        .iter()
        .enumerate()
        .flat_map(|(i, (kind, spans))| spans.iter().map(move |s| (*kind, s, i)))
        .collect();
    spans.sort_by_key(|(kind, s, i)| (*kind, s.line, s.range.start, *i));
    // The match that reaches farthest so far, and to where.
    let mut last: Option<(MatchKind, usize, usize, usize)> = None;
    for (kind, span, i) in spans {
        let (line, start, end) = (span.line, span.range.start, span.range.end);
        let beside = |to: usize| {
            let between = joined.get(line).and_then(|(text, _)| text.get(to..start));
            kind == MatchKind::Address
                && between.is_some_and(|t| !t.contains(char::is_alphanumeric))
        };
        last = match last {
            Some((k, l, to, of)) if (k, l) == (kind, line) && (start < to || beside(to)) => {
                let (a, b) = (root(&mut first, of), root(&mut first, i));
                if let Some(f) = first.get_mut(a.max(b)) {
                    *f = a.min(b);
                }
                Some((kind, line, to.max(end), i))
            }
            _ => Some((kind, line, end, i)),
        };
    }
    (0..matches.len()).map(|i| root(&mut first, i)).collect()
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
        find_in_text(text, opts, &Keywords::new(opts))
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

    /// Side by side they were one run of too many digits, and all readable.
    #[test]
    fn phones_beside_other_numbers_are_each_found() {
        let o = only(|o| o.phones = true);
        for (text, found) in [
            (
                "555-123-4567 / 555-987-6543",
                &["555-123-4567", "555-987-6543"][..],
            ),
            (
                "Tel. 555-123-4567/555-987-6543",
                &["555-123-4567", "555-987-6543"],
            ),
            (
                "555-123-4567 555-987-6543",
                &["555-123-4567", "555-987-6543"],
            ),
            (
                "555 123 4567 - 555 987 6543",
                &["555 123 4567", "555 987 6543"],
            ),
            (
                "555 123 4567 555 987 6543",
                &["555 123 4567", "555 987 6543"],
            ),
            (
                "(555) 123-4567 (555) 987-6543",
                &["(555) 123-4567", "(555) 987-6543"],
            ),
            (
                "1 (555) 123-4567 1 (555) 987-6543",
                &["1 (555) 123-4567", "1 (555) 987-6543"],
            ),
            ("5551234567 5559876543", &["5551234567", "5559876543"]),
            (
                "555-1234 555-4321 555-9999",
                &["555-1234", "555-4321", "555-9999"],
            ),
            (
                "0212 555 12 34 / 0216 555 43 21",
                &["0212 555 12 34", "0216 555 43 21"],
            ),
            (
                "0212 555 12 34 0216 555 43 21",
                &["0212 555 12 34", "0216 555 43 21"],
            ),
            (
                "030/1234567 / 0171 123 45 67",
                &["030/1234567", "0171 123 45 67"],
            ),
            ("030/1234567 030/7654321", &["030/1234567", "030/7654321"]),
            (
                "030 / 1234567 / 030 / 7654321",
                &["030 / 1234567", "030 / 7654321"],
            ),
            ("030 / 1234567 / 7654321", &["030 / 1234567", "7654321"]),
            (
                "+49 (0)30 / 123 45 67 / 765 43 21",
                &["+49 (0)30 / 123 45 67", "765 43 21"],
            ),
            (
                "+49 30 1234567 +49 30 7654321",
                &["+49 30 1234567", "+49 30 7654321"],
            ),
            ("22 33 44 55 / 99 88 77 66", &["22 33 44 55", "99 88 77 66"]),
            // With no sign between them of where the one ends.
            (
                "01 23 45 67 89 01 98 76 54 32",
                &["01 23 45 67 89", "01 98 76 54 32"],
            ),
            ("98765 43210 98765 43211", &["98765 43210", "98765 43211"]),
            ("0171 1234567 10115", &["0171 1234567"]),
            ("0171 1234567 10115 4711", &["0171 1234567"]),
            (
                "0171 1234567 10115 0172 7654321",
                &["0171 1234567", "0172 7654321"],
            ),
            ("+49 (0) 171 1234567 10115", &["+49 (0) 171 1234567"]),
            ("49 171 123 4567 10115", &["49 171 123 4567"]),
            ("4711 49 171 123 4567", &["49 171 123 4567"]),
            ("007 49 171 123 4567 12", &["49 171 123 4567"]),
            ("+1 555 234 0059 12.12.2012", &["+1 555 234 0059"]),
            ("+91 98765 43210 10115", &["+91 98765 43210"]),
            ("+86 138 1234 5678 10115", &["+86 138 1234 5678"]),
            ("+45 12 34 56 78 2024-01-31", &["+45 12 34 56 78"]),
            (
                "+41 44.123.45.67 / 044 123 45 68",
                &["+41 44.123.45.67", "044 123 45 68"],
            ),
            ("192.168.100.10/24 1 (555) 234-5678", &["1 (555) 234-5678"]),
            ("12 5552345678 4711 12", &["5552345678"]),
            ("10115 555 123 4567 12", &["555 123 4567"]),
            // One of each country.
            ("7 912 345 67 89 10115", &["7 912 345 67 89"]),
            ("31 6 12345678 10115", &["31 6 12345678"]),
            ("32 470 12 34 56 10115", &["32 470 12 34 56"]),
            ("33 6 12 34 56 78 10115", &["33 6 12 34 56 78"]),
            ("34 612 345 678 10115", &["34 612 345 678"]),
            ("39 312 3456789 10115", &["39 312 3456789"]),
            ("41 79 123 45 67 10115", &["41 79 123 45 67"]),
            ("43 664 1234567 10115", &["43 664 1234567"]),
            ("44 7123 456789 10115", &["44 7123 456789"]),
            ("48 512 345 678 10115", &["48 512 345 678"]),
            ("49 30 12345678 10115", &["49 30 12345678"]),
            ("55 11 91234 5678 10115", &["55 11 91234 5678"]),
            ("61 412 345 678 10115", &["61 412 345 678"]),
            ("86 138 1234 5678 10115", &["86 138 1234 5678"]),
            ("90 532 123 45 67 10115", &["90 532 123 45 67"]),
            ("91 98765 43210 10115", &["91 98765 43210"]),
            // With the + of any other, not the last ten digits alone.
            ("+62 81234 56789 10115", &["+62 81234 56789"]),
            // A date or an ID beside one.
            ("2024-01-31 555-123-4567", &["555-123-4567"]),
            ("2024-01-31/555-123-4567", &["555-123-4567"]),
            ("0212 555 12 34 31.01.2024", &["0212 555 12 34"]),
            ("4711 0815 555-123-4567", &["0815 555-123-4567"]),
            ("4711 1815 555-123-4567", &["555-123-4567"]),
            ("10023 0171 1234567", &["0171 1234567"]),
            ("10023 030 1234567 10115", &["030 1234567 10115"]),
            ("2024 0171 123 45 67 8001", &["0171 123 45 67 8001"]),
            ("12345 0171 1234567 2024-01-31", &["0171 1234567"]),
            (
                "040 123456 - 78 040 123456 - 79",
                &["040 123456", "040 123456"],
            ),
            (
                "(030) 1234567 (030) 7654321",
                &["(030) 1234567", "(030) 7654321"],
            ),
            (
                "(555)123-4567 (555)987-6543",
                &["(555)123-4567", "(555)987-6543"],
            ),
        ] {
            let k: Vec<String> = kinds(text, &o).into_iter().map(|(s, _)| s).collect();
            assert_eq!(k, found, "{text}");
        }
        // Few enough digits for one number: with what is beside it.
        for all in [
            "2024-01-31 5551234",
            "0171 2024-01-31",
            "+49 30 31.01.2024",
            "41 44.123.45.67",
            "2024-01-31 123456",
            "2024-01-31 12 34 56",
            "31.01.2024 45 67 89",
            "49 171 12.12.2012",
            "555 10-12-1999",
            "10-12-1999 12",
            "20.12.34 12",
            "49.171.0.12345",
            "90.0.212.555",
            "(12.34.56.78",
        ] {
            assert_eq!(kinds(all, &o), [(all.to_string(), MatchKind::Phone)]);
        }
        // One number with slashes stays one.
        for one in ["030/1234567", "030 / 1234567", "+49 (0)30 / 123 45 67"] {
            assert_eq!(kinds(one, &o), [(one.to_string(), MatchKind::Phone)]);
        }
    }

    /// 12.34.56.78 is an IP address to look at, and the most of a phone number.
    #[test]
    fn a_dotted_phone_number_is_no_ip_address() {
        for text in ["06 12.34.56.78", "45 20.30.40.50", "12 20.12.34.12"] {
            let lines = [line(text, 0.0), line(&format!("Tel. {text}"), 40.0)];
            for o in [only(|o| o.phones = true), all()] {
                let found = find_redactions(&lines, &o);
                let whole = lines[1].words[1].rect.union(&lines[1].words[2].rect);
                assert_eq!(found, [lines[0].rect, whole], "{text}");
            }
        }
    }

    #[test]
    fn rows_of_numbers_are_no_phones() {
        let o = only(|o| o.phones = true);
        for text in [
            "1200 3400 5600 7800 9000",
            "1250000 3400000 5600000",
            "1250000 / 3400000 / 5600000",
            "100 200 300 400 500 600",
            "12999.00 14999.00 15999.00",
            "12999.00 / 14999.00 / 15999.00",
            "1.234.567 2.345.678 3.456.789",
            "0.1234567 0.2345678",
            "-12999.00 -14999.00 -15999.00",
            "(12999.00) (14999.00) (15999.00)",
            "(12999.00) 14999.00 (15999.00)",
            "-1.234.567 -2.345.678 -3.456.789",
            "1.234.567- 2.345.678- 3.456.789-",
            "40.7127837 -74.0059413",
            "2019/2020 2020/2021 2021/2022",
            "100 200 3000 400 500 6000",
            "128 256 1024 2048 4096 8192",
            "10.0.22621.1234 10.0.22631.5678",
            "2019-2020 2020-2021 2021-2022",
            "2024-01-31 2024-02-28 2024-03-31",
            "2024-01-31 1200 3400 5600",
            "1200 3400 - 5600 7800",
            "1920 / 1080 / 2560 / 1440",
            "0012 0034 0056 0078 0090",
            "01 02 03 04 05 06 07 08 09 10 11 12",
            "01 / 02 / 03 / 04 / 05 / 06 / 07 / 08",
            "4111 1111 1111 1111",
            "192.168.100.10 192.168.100.20",
            "65000 72000 81000 93000",
            "01 05 09 13 17 21 25 29",
            // Dates with their time, versions and addresses.
            "2024-01-31 12",
            "1/1/2024 2/1/2024",
            "2024-01-31, 12:30:45.123",
            "31.01.2024 12:30-14:00",
            "2024-01-31 12:30:45",
            "12:30:45 2024-01-31 12:31",
            "31.01.2024 12:30",
            "01/31/2024 09:15",
            "31.01.24 12:30",
            "2024-01-31 2024-02-28",
            "10.0.22621.1234",
            "(10.0.22621.1234)",
            "120.0.6099.130",
            "17.9.34728.123",
            "192.168.100.10/24",
            "(192.168.100.10)",
            "192.168.100.10/24 192.168.100.11/24",
            "10.0.0.1/255.255.255.0",
            "10.0.0.1 10.0.0.2",
        ] {
            assert!(kinds(text, &o).is_empty(), "{text}: {:?}", kinds(text, &o));
        }
    }

    /// With both looked for, it was taken for a card by the one and for no
    /// card by the other.
    #[test]
    fn a_phone_with_the_checksum_of_a_card_is_found() {
        let phone = "0049 (30) 1234560";
        assert!(luhn_valid(phone));
        assert_eq!(kinds(phone, &all()), [(phone.into(), MatchKind::Phone)]);
        // Taken for a card as well: covered with either of the two left out.
        let phone = line("0049 170 73330764", 0.0);
        let found = find_matches(std::slice::from_ref(&phone), &all());
        for kind in [MatchKind::Phone, MatchKind::Card] {
            let boxes = cover(found.iter().filter(|f| f.kind == kind));
            assert_eq!(boxes, [phone.rect], "{kind:?}");
        }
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

    /// The numbers beside it were taken with it, and it was no card then.
    #[test]
    fn cards_beside_other_numbers_are_found() {
        let o = only(|o| o.cards = true);
        let visa = "4111 1111 1111 1111";
        for text in [
            "1 4111 1111 1111 1111",
            "12 4111 1111 1111 1111",
            "2024-01-31 4111 1111 1111 1111",
            "7 4111 1111 1111 1111 2024-01-31",
            "0171 1234567 4111 1111 1111 1111",
            "4111 1111 1111 1111 12",
            "12 4111 1111 1111 1111 12345",
            "4111 1111 1111 1111 3782 822463 10005",
            "7 5500 0000 0000 0004 4111 1111 1111 1111",
        ] {
            let found = kinds(text, &o);
            assert!(
                found.iter().any(|(s, _)| s.contains(visa)),
                "{text}: {found:?}"
            );
        }
        for (text, card) in [
            ("7 4111-1111-1111-1111 9", "4111-1111-1111-1111"),
            // With a misread digit.
            ("7 4111-1111-1111-1112 9", "4111-1111-1111-1112"),
            ("4111111111111111 123", "4111111111111111"),
            ("12 3782 822463 10005 12", "3782 822463 10005"),
            ("4111 1111 1111 1111 3782 822463 10005", "3782 822463 10005"),
            ("12 6304 0000 0000 0000 000 7", "6304 0000 0000 0000 000"),
        ] {
            let found = kinds(text, &o);
            assert!(found.iter().any(|(s, _)| s == card), "{text}: {found:?}");
        }
        // A phone beside a card is still one.
        let k = kinds("0172 1234567 4111 1111 1111 1111", &all());
        assert!(
            k.contains(&("0172 1234567".into(), MatchKind::Phone)),
            "{k:?}"
        );
        // Rows with the checksum in them, but not as a card has it.
        for text in [
            "1200 3400 5600 7800",
            "2019 2020 2021 2022",
            "7 1200 3400 5600 7809 12",
            "12 41111 11111 111111 5",
            "9 8 4111 1111 1111 1112 7",
            "12 4111 1111 1111 1111 1200",
        ] {
            assert!(kinds(text, &o).is_empty(), "{text}: {:?}", kinds(text, &o));
        }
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

    /// What the custom `words` find in `text`.
    fn custom(words: &str, text: &str) -> Vec<String> {
        let o = only(|o| o.keywords = words.into());
        kinds(text, &o).into_iter().map(|(s, _)| s).collect()
    }

    /// A custom word is not found inside another one, but beside anything
    /// that is no part of its word.
    #[test]
    fn keywords_are_whole_words() {
        for text in ["Annual", "Joann", "JoAnne", "Änn", "Anné", "Ann\u{301}"] {
            assert!(custom("Ann", text).is_empty(), "{text}");
        }
        for text in [
            "Ann",
            "(ann)",
            "Ann's",
            "ann_smith",
            "x-Ann:",
            "Ann2024",
            "7ANN",
        ] {
            assert_eq!(custom("Ann", text).len(), 1, "{text}");
        }
        assert_eq!(custom("Ann", "Annual Ann, ann"), ["Ann", "ann"]);
        assert!(custom("4711", "14711 47110").is_empty());
        // Entries that begin or end with a sign.
        assert_eq!(custom("C++", "a C++ and C++11"), ["C++", "C++"]);
        assert_eq!(custom("@ann", "x@ann @anna"), ["@ann"]);
        assert_eq!(custom("$5", "$5 US$5 $50"), ["$5", "$5"]);
        assert_eq!(custom("--", "a--b"), ["--"]);
        // Entries that share letters are each found.
        assert_eq!(
            custom("Ann Smith, Ann, Smith Street", "Ann Smith Street"),
            ["Ann", "Ann Smith", "Smith Street"]
        );
        // No spaces between words in these.
        assert_eq!(custom("田中", "担当は田中さん"), ["田中"]);
    }

    /// OCR may lose the space.
    #[test]
    fn keywords_are_found_in_words_run_together() {
        assert_eq!(custom("smith", "JohnSmith"), ["Smith"]);
        assert_eq!(custom("John", "JohnSmith"), ["John"]);
        assert_eq!(custom("password", "UserPassword:x"), ["Password"]);
    }

    #[test]
    fn keywords_match_in_any_case_and_with_any_turkish_i() {
        for word in ["ısı", "ISI", "isi", "İSİ"] {
            for text in ["ısı", "ISI", "isi", "İSİ", "I\u{307}SI\u{307}"] {
                assert_eq!(custom(word, text).len(), 1, "{word} in {text}");
            }
        }
        assert_eq!(custom("DIYARBAKIR", "Diyarbakır'da"), ["Diyarbakır"]);
        assert_eq!(custom("müller", "MÜLLER"), ["MÜLLER"]);
        assert_eq!(custom("Weißbach", "WEISSBACH"), ["WEISSBACH"]);
        assert_eq!(custom("νίκος", "ΝΊΚΟΣ"), ["ΝΊΚΟΣ"]);
    }

    #[test]
    fn keyword_phrases_match_with_any_space() {
        for text in ["Project X", "project   x", "Project\u{a0}\tX", "ProjectX"] {
            assert_eq!(custom("Project X", text), [text]);
            assert_eq!(custom("Project \t X", text), [text]);
        }
        assert!(custom("Project X", "Project Xy").is_empty());
        assert!(custom("ProjectX", "Project X").is_empty());
        // Every word of it is covered.
        let lines = [line("the Project X plan", 0.0)];
        let o = only(|o| o.keywords = "project x".into());
        let w = &lines[0].words;
        assert_eq!(find_redactions(&lines, &o), [w[1].rect.union(&w[2].rect)]);
    }

    /// A long list is made ready once, not for every line: minutes with the
    /// window frozen.
    #[test]
    fn thousands_of_keywords_are_quick() {
        let words: Vec<String> = (0..5000).map(|i| format!("name{i}")).collect();
        let o = only(|o| o.keywords = words.join("\n"));
        let lines: Vec<TextLine> = (0..2000)
            .map(|i| line(&format!("row {i} of name{i}"), i as f32 * 20.0))
            .collect();
        let start = std::time::Instant::now();
        assert_eq!(find_redactions(&lines, &o).len(), 2000);
        let took = start.elapsed();
        assert!(took.as_secs() < 10, "{took:?}");
    }

    #[test]
    fn keywords_match_with_any_quote() {
        for quote in ["'", "’", "‘", "`", "´", "′", "ʼ"] {
            for other in ["'", "’", "ʼ"] {
                let (word, text) = (format!("O{quote}Brien"), format!("O{other}BRIEN"));
                assert_eq!(custom(&word, &text), [text.as_str()], "{word}");
            }
            // It is no part of a word, whatever Unicode says of ʼ.
            assert_eq!(custom("Ann", &format!("Ann{quote}s")), ["Ann"]);
        }
        assert_eq!(custom("the \"X\" plan", "The “X” plan"), ["The “X” plan"]);
        assert!(custom("O'Brien", "OBrien").is_empty());
    }

    /// Both pieces of a phrase that goes on in the line under it are covered.
    #[test]
    fn a_phrase_that_wraps_is_covered_on_both_lines() {
        let o = only(|o| o.keywords = "Project Blue Sky\nplan".into());
        let lines = [
            line("about the project", 0.0),
            line("Blue Sky, and more", 16.0),
        ];
        let (a, b) = (&lines[0].words, &lines[1].words);
        assert_eq!(
            find_redactions(&lines, &o),
            [a[2].rect, b[0].rect.union(&b[1].rect)]
        );
        for [over, under] in [
            // Another word, a word on the way, a phrase in one of them only.
            ["about the project", "Blue Skyline"],
            ["about the subproject", "Blue Sky"],
            ["the project today", "Blue Sky"],
            ["the project", "is Blue Sky"],
            ["project", "Blue"],
        ] {
            let lines = [line(over, 0.0), line(under, 16.0)];
            assert!(find_redactions(&lines, &o).is_empty(), "{over} / {under}");
        }
        // Another block, and the line above.
        for y in [60.0, -16.0] {
            let lines = [line("the project", 0.0), line("Blue Sky", y)];
            assert!(find_redactions(&lines, &o).is_empty(), "{y}");
        }
        // Words are not put together from two lines.
        let o = only(|o| o.keywords = "Smithson".into());
        let lines = [line("Smith", 0.0), line("son", 16.0)];
        assert!(find_redactions(&lines, &o).is_empty());
    }

    /// As `thousands_of_keywords_are_quick`, with phrases that may wrap.
    #[test]
    fn thousands_of_phrases_are_quick() {
        let words: Vec<String> = (0..5000).map(|i| format!("name{i} smith")).collect();
        let o = only(|o| o.keywords = words.join("\n"));
        let lines: Vec<TextLine> = (0..2000)
            .map(|i| line(&format!("smith row {i} of name{i}"), i as f32 * 20.0))
            .collect();
        let start = std::time::Instant::now();
        // All but the last line's go on in the next.
        assert_eq!(find_redactions(&lines, &o).len(), 2 * 1999);
        let took = start.elapsed();
        assert!(took.as_secs() < 10, "{took:?}");
    }

    #[test]
    fn a_keyword_given_twice_is_looked_for_once() {
        assert_eq!(custom("ann, Ann\nANN;ann", "Ann"), ["Ann"]);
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
        assert_eq!(found(&apart), 3);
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
        for (lines, covered, what) in [
            // Four digits, or a line between, and a street that begins like one.
            (&["Im Winkel 4", "8001 Zürich"][..], 2, ""),
            (&["Im Winkel 4", "Hinterhaus", "8001 Zürich"], 3, ""),
            (&["am Markt 5", "8001 Zürich"], 2, ""),
            (&["Im Januar 15", "1500 Besucher"], 0, "a month"),
            (&["In Progress 4", "1500 Points"], 0, "a board"),
            (&["Im Umlauf 12", "1500 Stück"], 0, "a count"),
            (&["Im Büro 12", "1500 Euro"], 0, "a count"),
            (&["Zum Artikel 12", "1500 Bewertungen"], 0, "a count"),
            (&["Im Store 24", "Verfügbar", "5000 Produkte"], 0, "a count"),
            (&["In der Warteschlange 14", "3500 Aufträge"], 0, "a count"),
            (&["Main Street", "20000 Downloads"], 0, "a count"),
            (&["Fast Lane", "12345 Steps"], 0, "a count"),
            (&["Im Winkel 4", "2024 Januar"], 0, "a year"),
            // No house number.
            (&["Hauptstraße", "10115 Berlin"], 2, ""),
            (&["Abbey Road", "London NW8 9AY"], 2, ""),
            (&["Straße", "20000 Downloads"], 0, "a field name"),
            // The town first.
            (&["10115 Berlin", "Hauptstraße 5"], 2, ""),
            (&["8001 Zürich", "Im Winkel 4"], 2, ""),
            (&["20000 Downloads today", "Hauptstraße 5"], 1, "more words"),
            // Between two addresses is something else.
            (
                &[
                    "Hauptstraße 5",
                    "10115 Berlin",
                    "Erika Muster",
                    "Lindenweg 3",
                    "80331 München",
                ],
                4,
                "a name",
            ),
            // Postcodes that may be something else, under a street.
            (&["5 Deansgate Road", "Manchester M32AY"], 2, ""),
            (&["Laptop 15", "Model HP155DA"], 0, "a part number"),
        ] {
            let mut y = 0.0;
            let lines: Vec<TextLine> = lines
                .iter()
                .map(|t| {
                    y += 16.0;
                    line(t, y)
                })
                .collect();
            assert_eq!(found(&lines), covered, "{lines:?} {what}");
        }
    }

    /// How many of each kind there are, and the boxes over all.
    fn counts(lines: &[&str], opts: &RedactOptions) -> (Vec<(MatchKind, usize)>, usize) {
        let lines: Vec<TextLine> = (0u8..)
            .zip(lines)
            .map(|(i, t)| line(t, f32::from(i) * 16.0))
            .collect();
        let found = find_matches(&lines, opts);
        let mut kinds: Vec<MatchKind> = found.iter().map(|f| f.kind).collect();
        kinds.sort();
        let n = |k: MatchKind| kinds.iter().filter(|o| **o == k).count();
        let mut each: Vec<_> = kinds.iter().map(|k| (*k, n(*k))).collect();
        each.dedup();
        (each, cover(&found).len())
    }

    #[test]
    fn a_person_counts_as_many() {
        use MatchKind::*;
        let o = RedactOptions {
            keywords: "Ann, Ann Smith, Smith Street, Project Blue Sky, Sky".into(),
            ..all()
        };
        for (lines, each, boxes) in [
            // Of many words; two in one word.
            (&["+49 (0)30 / 123 45 67"][..], &[(Phone, 1)][..], 1),
            (&["a@example.org,b@example.org"], &[(Email, 2)], 1),
            // Custom words that share letters, over two lines too.
            (&["Ann Smith Street"], &[(Keyword, 1)], 2),
            (&["Ann and Ann"], &[(Keyword, 2)], 2),
            (&["the project", "Blue Sky"], &[(Keyword, 1)], 2),
            // A street and its town.
            (&["Hauptstraße 5, 10115 Berlin"], &[(Address, 1)], 1),
            (&["Hauptstraße 5", "10115 Berlin"], &[(Address, 1)], 2),
            (&["Unter den Linden 77", "10117 Berlin"], &[(Address, 1)], 2),
            (
                &["Hauptstraße 5", "Hinterhaus", "10115 Berlin"],
                &[(Address, 1)],
                3,
            ),
            (&["10115 Berlin", "Hauptstraße 5"], &[(Address, 1)], 2),
            // "Apt 4" is like a street too, and nearer to the town.
            (
                &["123 Main Street", "Apt 4", "Springfield, IL 62704"],
                &[(Address, 1)],
                3,
            ),
            // Lists of them.
            (
                &[
                    "Hauptstraße 5",
                    "10115 Berlin",
                    "Lindenweg 3",
                    "80331 München",
                    "Bergstraße 7",
                    "50667 Köln",
                ],
                &[(Address, 3)],
                6,
            ),
            (
                &["Hauptstraße 5", "Lindenweg 3", "Bergstraße 7"],
                &[(Address, 3)],
                3,
            ),
            // Claimed by two kinds: once for each.
            (
                &["Ann@example.org", "4111 1111 1111 1111"],
                &[(Email, 1), (Card, 1), (Keyword, 1)],
                2,
            ),
        ] {
            let (found, covering) = counts(lines, &o);
            assert_eq!((found.as_slice(), covering), (each, boxes), "{lines:?}");
        }
    }

    /// Covered for one kind, a word stays covered without the other one.
    #[test]
    fn what_two_kinds_claim_is_covered_for_either() {
        let o = RedactOptions {
            keywords: "Berlin".into(),
            ..all()
        };
        let lines = [line("Hauptstraße 5, 10115 Berlin", 0.0)];
        let found = find_matches(&lines, &o);
        let boxes = |kind| cover(found.iter().filter(|f| f.kind == kind));
        let w = &lines[0].words;
        assert_eq!(boxes(MatchKind::Address), [lines[0].rect]);
        assert_eq!(boxes(MatchKind::Keyword), [w[3].rect]);
        assert_eq!(cover(&found), [lines[0].rect]);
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
