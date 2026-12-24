//! Postal addresses in recognized text: streets, post boxes, and postcodes
//! with their towns, as written in Germany, Austria, Switzerland, the
//! Netherlands, Scandinavia, Britain, Ireland, North America, Australia,
//! France, Italy, Spain, Poland and Turkey.
//!
//! "10115 Berlin" may as well be "20000 Downloads". So a postcode and town
//! that could be something else count only next to a street, on the same line
//! beside it or a little below, and a street without a word that says so ("Unter
//! den Linden 77") only next to such a town.

use crate::TextLine;
use crate::redact::re;
use regex::Regex;
use std::ops::Range;
use std::sync::LazyLock;

/// What of an address is in one line of text.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Found {
    /// Certainly (part of) an address.
    pub sure: Vec<Range<usize>>,
    /// `sure` has a street.
    street: bool,
    /// The whole line may be a street.
    maybe_street: Option<Range<usize>>,
    /// Each may be a postcode and a town.
    maybe_towns: Vec<Town>,
}

#[derive(Debug, PartialEq)]
struct Town {
    range: Range<usize>,
    /// All of the line, with a postcode of more than four digits: enough
    /// to go with a line that may be a street.
    clear: bool,
}

/// A word with a capital, as in names.
const NAME: &str = r"\p{Lu}[\p{L}\p{M}.'’\-]*";
/// A house number: 5, 12a, 7-9, 14/3.
const HOUSE: &str = r"\d{1,4}\s?[a-zA-Z]?(?:\s?[-–/]\s?\d{1,4}[a-zA-Z]?)?\b";

static STREETS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    vec![
        // Hauptstraße 5, Berliner Str. 12a (ß is often read as B).
        re(&format!(
            r"\b(?:{NAME}\s+){{0,2}}(?i:[\p{{L}}\-]*stra(?:ß|ss|b)e|[\p{{L}}\-]*str\.)\s*(?:Nr\.?\s*)?{HOUSE}"
        )),
        // Lindenweg 3, Potsdamer Platz 1, Prinsengracht 263, Storgatan 4.
        re(&format!(
            r"\b(?:\p{{Lu}}[\p{{L}}\-]+(?i:weg|platz|allee|gasse|-ring|damm|ufer|chaussee|steig|pfad|markt|straat|laan|gracht|plein|kade|dijk|gade|gatan|gata|vägen|vej|vejen|veien)|(?:{NAME}(?:er|en|es|s)\s+)(?:Weg|Platz|Allee|Gasse|Ring|Damm|Ufer|Chaussee|Markt))\s+{HOUSE}"
        )),
        // 221B Baker Street, 350 W 5th Ave, Apt 12.
        re(&format!(
            r"\b\d{{1,5}}[A-Za-z]?(?:\s?[-–]\s?\d{{1,5}})?,?\s+(?:[NSEW]{{1,2}}\.?\s+)?(?:(?:{NAME}|\d{{1,3}}(?:st|nd|rd|th))\s+){{1,4}}(?:STREET|ST|AVENUE|AVE|ROAD|RD|BOULEVARD|BLVD|LANE|LN|DRIVE|DR|COURT|CT|Street|St|Avenue|Ave|Road|Rd|Boulevard|Blvd|Lane|Ln|Drive|Dr|Court|Ct|Place|Pl|Square|Sq|Terrace|Parkway|Pkwy|Highway|Hwy|Crescent|Gardens)\b\.?(?:,?\s+(?:[NSEW]{{1,2}}\b|(?i:Apt|Apartment|Suite|Ste|Unit|Floor|Flat)\b\.?\s*\w{{1,6}}|#\s?\w{{1,6}}))*"
        )),
        // 12 bis, rue de la Paix.
        re(&format!(
            r"\b\d{{1,4}}(?:\s?(?:bis|ter))?,?\s+(?i:rue|avenue|av\.|boulevard|bd\.?|place|chemin|impasse|allée|quai|route|cours)\s+(?:(?:de|du|des|la|le|les|en|au|aux)\s+|[dlDL]['’])*{NAME}(?:\s+(?:(?:de|du|des|la|le|les|et|en|sur)\s+|[dlDL]['’])*{NAME}){{0,4}}"
        )),
        // Via Roma 12, Calle de Alcalá, 45, ul. Długa 7.
        re(&format!(
            r"(?:\b(?:Via|Viale|Piazza|Corso|Calle|Avenida|Avda\.?|Plaza|Paseo|[Uu]l\.|[Aa]l\.)|\bC/)\s*(?:(?:de|del|della|dei|la|las|los|el)\s+)*{NAME}(?:\s+(?:(?:de|del|della|la)\s+)?{NAME}){{0,3}},?\s+(?:[Nn][.ºo°]*\s*)?{HOUSE}"
        )),
        // Atatürk Mah. İstiklal Cad. No: 12/4 D: 3.
        re(&format!(
            r"\b(?:(?:{NAME}|\d{{1,5}}\.?)\s+){{1,3}}(?:Mahallesi|MAHALLESİ|Mah\.|MAH\.|Caddesi|CADDESİ|Cad\.|CAD\.|Cd\.|CD\.|Sokağı|SOKAĞI|Sokak|SOKAK|Sok\.|SOK\.|Sk\.|SK\.|Bulvarı|BULVARI|Blv\.|BLV\.)(?:\s+\d{{1,4}}\b(?:\s?/\s?\w{{1,4}})?)?(?:,?\s*(?i:No|D|Daire|Kat|K)\b\s?[:.]?\s?\d{{1,4}}\b(?:\s?/\s?\w{{1,4}})?)*"
        )),
        re(r"\b(?i:P\.?\s?O\.?\s?Box|Postfach|Postbus|Apartado)\s+\d(?:[\d ]{0,8}\d)?\b"),
    ]
});

/// Words before a number, or a number and "Drive", that are no street.
static NO_STREET: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?i)\b(?:arbeits|speicher|sitz|steh|park|stell|steck|lager|einsatz)platz\s+\d\S*\s*$|\bvia\s+(?:usb|bluetooth|wi-?fi|e-?mail|hdmi|lan|vpn)\b|\b(?:google|hard|flash|one|disk|usb|pen|thumb)\s+drive\b|\b(?:supermarkt|aktienmarkt|arbeitsmarkt)\s+\d\S*\s*$",
    )
});

/// Without ID and OK, which are words as well ("Error, ID 12345").
const US_STATE: &str = "(?:A[KLRZ]|C[AOT]|D[CE]|FL|GA|HI|I[ALN]|K[SY]|LA|M[ADEINOST]|N[CDEHJMVY]|O[HR]|PA|RI|S[CD]|T[NX]|UT|V[AT]|W[AIVY])";

/// Postcodes that are nothing else, with the town where it is beside them.
static TOWNS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    vec![
        // Springfield, IL 62704.
        re(&format!(
            r"\b{NAME}(?:\s+{NAME}){{0,2}},\s*{US_STATE}\s+\d{{5}}(?:-\d{{4}})?\b"
        )),
        // London SW1A 1AA.
        re(&format!(
            r"\b(?:{NAME}(?:\s+(?:(?:upon|on|under|by)\s+)?{NAME}){{0,2}},?\s+)?[A-PR-UWYZ][A-HK-Y]?\d[A-Z\d]?\s\d[ABD-HJLNP-UW-Z]{{2}}\b"
        )),
        // Ottawa, ON K1A 0B1.
        re(&format!(
            r"\b(?:{NAME},?\s+){{0,3}}[ABCEGHJ-NPRSTVXY]\d[ABCEGHJ-NPRSTV-Z]\s\d[ABCEGHJ-NPRSTV-Z]\d\b"
        )),
        // D-10115 Berlin.
        re(&format!(
            r"\b(?:D-\d{{5}}|CH-\d{{4}})\s+{NAME}(?:[\s/]+{NAME}){{0,2}}"
        )),
    ]
});

/// "3GB" and "2TB" read like the end of a British postcode.
static MEMORY_SIZE: LazyLock<Regex> = LazyLock::new(|| re(r"\s\d[GT]B$"));

/// 10115 Berlin, 1012 AB Amsterdam, 114 55 Stockholm, 00-950 Warszawa,
/// 34433 Beyoğlu/İstanbul, 60311 Frankfurt am Main, Springfield IL 62704.
static MAYBE_TOWN: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r"\b(?:(?:DE?|AT?|CH|FR?|NL|BE?|PL|SE?|DK|L)[-\s])?(?:\d{{5}}\s?|(?:\d{{4}}(?:\s?[A-Z]{{2}})?|\d{{3}}\s\d{{2}}|\d{{2}}-\d{{3}})\s+){NAME}(?:(?:\s*/\s*|\s+(?:(?:am|an|der|im|in|ob|bei|de|la|sur|le)\s+)*){NAME}){{0,3}}|\b{NAME}(?:\s+{NAME}){{0,2}},?\s+(?:{US_STATE}|ID|OK)\s+\d{{5}}(?:-\d{{4}})?\b"
    ))
});

/// What has a number beside it on every screen, and is no street.
static NO_NAME: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?i)^(?:\d+\s+)?(?:users?|items?|files?|levels?|pages?|versions?|windows|orders?|invoices?|tasks?|sprints?|total|chapters?|steps?|rooms?|figures?|tables?|sections?|builds?|errors?|lines?|rows?|weeks?|days?|tickets?|issues?|points?|results?|seiten?|rechnung|bestellung|aufgaben?|kapitel|schritte?|raum|tabelle|abbildung|woche|tage?|zeilen?|fehler|benutzer|nutzer|dateien)\b",
    )
});

/// Four digits and a town: a year and a month look the same.
static LIKE_A_YEAR: LazyLock<Regex> =
    LazyLock::new(|| re(r"^(?:19|20)\d\d\s+\p{Lu}\p{L}*[^A-Z\s]"));

/// A postcode of four digits, which may be any number.
static FOUR_DIGITS: LazyLock<Regex> = LazyLock::new(|| re(r"^\d{4}\s+\p{Lu}\p{L}*[^A-Z\s]"));

static MAYBE_STREET: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r"(?:^|:\s+)(?:{NAME}(?:\s+[\p{{L}}.'’\-]+){{0,4}}\s+{HOUSE}|\d{{1,5}}[a-zA-Z]?,?\s+{NAME}(?:\s+[\p{{L}}.'’\-]+){{0,4}})$"
    ))
});

/// "Unter den Linden 77, 10117 Berlin": the street part, up to the comma.
static STREET_BEFORE_TOWN: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r"(?:\b{NAME}(?:\s+[\p{{L}}.'’\-]+){{0,4}}\s+{HOUSE}|\b\d{{1,5}}[a-zA-Z]?,?\s+{NAME}(?:\s+[\p{{L}}.'’\-]+){{0,4}})(?:,\s+{NAME}(?:\s+{NAME}){{0,2}})?\s*[,.;·|]\s*$"
    ))
});

/// The street that ends at `end`, where a town begins.
fn street_before(text: &str, end: usize) -> Option<Range<usize>> {
    let m = STREET_BEFORE_TOWN.find(text.get(..end)?)?;
    named(text, m.range())
}

/// `range` from its first letter or digit, if it can be a street's name.
fn named(text: &str, range: Range<usize>) -> Option<Range<usize>> {
    let street = text.get(range.clone())?;
    let skip = street.find(char::is_alphanumeric)?;
    let name = street.get(skip..)?;
    (!NO_NAME.is_match(name)).then_some(range.start + skip..range.end)
}

/// What of an address is in `text`, one line of it.
pub(crate) fn find(text: &str) -> Found {
    let mut found = Found::default();
    for street in STREETS.iter() {
        for m in street.find_iter(text) {
            if !NO_STREET.is_match(m.as_str()) {
                found.sure.push(m.range());
                found.street = true;
            }
        }
    }
    for town in TOWNS.iter() {
        for m in town.find_iter(text) {
            if !MEMORY_SIZE.is_match(m.as_str()) {
                found.sure.push(m.range());
                if let Some(street) = street_before(text, m.start()) {
                    found.sure.push(street);
                    found.street = true;
                }
            }
        }
    }
    for m in MAYBE_TOWN.find_iter(text) {
        let street = Some(m)
            .filter(|m| !LIKE_A_YEAR.is_match(m.as_str()))
            .and_then(|m| street_before(text, m.start()));
        if let Some(street) = street {
            found.sure.push(street.start..m.end());
            found.street = true;
        } else if found.street {
            found.sure.push(m.range());
        } else {
            let (before, after) = (text.get(..m.start()), text.get(m.end()..));
            found.maybe_towns.push(Town {
                range: m.range(),
                clear: !FOUR_DIGITS.is_match(m.as_str())
                    && before.is_some_and(|t| t.trim().is_empty())
                    && after.is_some_and(|t| t.trim().is_empty() || t.starts_with(',')),
            });
        }
    }
    if !found.street {
        found.maybe_street = MAYBE_STREET
            .find(text.trim_end())
            .and_then(|m| named(text, m.range()));
    }
    found
}

/// The parts of `lines` that are an address only together with the line
/// under or over them, as (line, range in its text). `found` is what
/// [`find`] found in each line.
pub(crate) fn across_lines(lines: &[TextLine], found: &[Found]) -> Vec<(usize, Range<usize>)> {
    let mut out = Vec::new();
    for (i, (line, here)) in lines.iter().zip(found).enumerate() {
        let sure_town = !here.sure.is_empty() && !here.street;
        let clear = here.maybe_towns.iter().any(|t| t.clear);
        if !sure_town && here.maybe_towns.is_empty() {
            continue;
        }
        for (j, (over, above)) in lines.iter().zip(found).enumerate() {
            let goes_with = if above.street {
                // "Hinterhaus" or "Apt 4" may be between.
                is_under(line, over, 3.5) || is_right_of(line, over)
            } else {
                // "20000 Downloads" over "30000 Views" are two of a kind.
                above.maybe_street.is_some()
                    && (sure_town || (clear && above.maybe_towns.is_empty()))
                    && is_under(line, over, 1.2)
            };
            if i == j || !goes_with {
                continue;
            }
            out.extend(above.maybe_street.clone().map(|r| (j, r)));
            out.extend(here.maybe_towns.iter().map(|t| (i, t.range.clone())));
        }
    }
    out
}

/// Whether `line` is under `over`, at most `far` line heights down.
pub(crate) fn is_under(line: &TextLine, over: &TextLine, far: f32) -> bool {
    let (a, b) = (&over.rect, &line.rect);
    let height = a.height().max(b.height());
    let gap = b.min.y - a.max.y;
    b.center().y > a.max.y
        && (-0.5 * height..=far * height).contains(&gap)
        && a.min.x < b.max.x
        && b.min.x < a.max.x
}

/// Whether `line` is on the row of `left`, after it: the next table column.
fn is_right_of(line: &TextLine, left: &TextLine) -> bool {
    let (a, b) = (&left.rect, &line.rect);
    b.min.x >= a.max.x && (a.min.y..=a.max.y).contains(&b.center().y)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sure(text: &str) -> Vec<&str> {
        let mut found = find(text).sure;
        // Parts of one another count once.
        let all = found.clone();
        found.retain(|r| {
            !all.iter()
                .any(|o| o != r && o.start <= r.start && r.end <= o.end)
        });
        found.sort_by_key(|r| r.start);
        found.dedup();
        found.into_iter().map(|r| text.get(r).unwrap()).collect()
    }

    #[test]
    fn streets_are_found_in_every_style() {
        for street in [
            "Hauptstraße 5",
            "HauptstraBe 5",
            "Berliner Str. 12a",
            "hauptstr. 7-9",
            "Lindenweg 3",
            "Potsdamer Platz 1",
            "Prinsengracht 263",
            "Storgatan 4",
            "221B Baker Street",
            "1600 Pennsylvania Avenue NW",
            "350 W 5th Ave, Apt 12",
            "12 bis, rue de la Paix",
            "3 rue d'Alésia",
            "Via Roma 12",
            "Calle de Alcalá, 45",
            "ul. Długa 7",
            "Atatürk Mah. İstiklal Cad. No: 12/4",
            "P.O. Box 1234",
            "Postfach 12 34 56",
            "P.O. Box 7",
            "Karl-Marx-Allee 34",
            "Albert-Einstein-Ring 12",
            "LINDENWEG 3",
            "Hauptstraße Nr. 5",
            "123 MAIN ST APT 4",
            "10 DOWNING STREET",
            "ATATÜRK MAH. İSTİKLAL CAD. NO:12 D:4",
            "İstiklal Caddesi 12",
            "Atatürk Mahallesi İstiklal Caddesi No 12 Daire 4",
            "8 place de l'Hôtel de Ville",
            "12 rue Jean de La Fontaine",
        ] {
            assert_eq!(sure(street), [street]);
            let text = format!("lives at {street}, since then");
            let found = sure(&text);
            assert!(
                found.len() == 1 && found[0].contains(street),
                "{text}: {found:?}"
            );
        }
    }

    #[test]
    fn a_town_is_found_beside_its_street() {
        for address in [
            "Hauptstraße 5, 10115 Berlin",
            "Unter den Linden 77, 10117 Berlin",
            "Prinsengracht 263, 1016 GV Amsterdam",
            "Bahnhofstrasse 1, 8001 Zürich",
            "10 Downing Street, London SW1A 2AA",
            "742 Evergreen Terrace, Springfield, IL 62704",
            "1 Main St, Springfield IL 62704",
            "Königsallee 60, 60311 Frankfurt am Main",
            "123 Broadway, New York, NY 10001",
            "456 Elm Cir, Boise, ID 83702",
            "15 Acacia Close, Newcastle upon Tyne NE1 1AA",
            "123 MAIN ST, SPRINGFIELD, IL 62704",
            "Unter den Linden 77. 10117 Berlin",
            "Graben 5, 1010 Wien",
            "7 Acacia Close, Westminster, London SW1A 1AA",
            "Hotel Parkplatz Hauptstraße 5, D 10115 Berlin",
        ] {
            let covered: usize = sure(address).iter().map(|s| s.len()).sum();
            assert!(
                covered + 2 >= address.len(),
                "{address}: {:?}",
                sure(address)
            );
        }
        for town in [
            "Springfield, IL 62704-1234",
            "London SW1A 1AA",
            "D-10115 Berlin",
        ] {
            assert_eq!(sure(town), [town]);
        }
        assert_eq!(sure("Ottawa, ON K1A 0B1"), ["Ottawa, ON K1A 0B1"]);
    }

    #[test]
    fn other_numbers_beside_words_are_no_address() {
        for text in [
            "20000 Downloads",
            "10115 Berlin",
            "Version 12",
            "Platz 3",
            "Speicherplatz 500 MB",
            "5 Google Drive files",
            "Windows 11",
            "2024 January",
            "Im Januar 15",
            "S3 5GB",
            "Page 3 of 12",
            "Room 12, 2024 March",
            "RTX 4090",
            "via Bluetooth 5",
            "10 Users",
            "During 2024",
            "Spring 2024",
            "Monitoring 5 services",
            "BE-1234 Fix Login",
            "SE-12345 Crash",
            "Error, ID 12345",
            "Order 12, Invoice, ID 12345",
            "Via Bluetooth 5",
            "Via USB 3",
            "10 Best Way",
            "3 Tabs Close",
        ] {
            assert!(sure(text).is_empty(), "{text}: {:?}", sure(text));
        }
    }
}
