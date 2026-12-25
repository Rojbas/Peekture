//! Postal addresses in recognized text: streets, post boxes, and postcodes
//! with their towns, as written in Germany, Austria, Switzerland, the
//! Netherlands, Scandinavia, Britain, Ireland, North America, Australia,
//! France, Italy, Spain, Poland and Turkey.
//!
//! "10115 Berlin" may as well be "20000 Downloads". So a postcode and town
//! that could be something else count only next to a street, on the same line
//! beside it, a little below or right above, and a street without a word that
//! says so ("Unter den Linden 77") only next to such a town.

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
    /// `maybe_street` begins like one ([`LITTLE_STREET`]): enough to go with
    /// a town whose postcode has four digits only.
    begins_like_one: bool,
    /// Each may be a postcode and a town.
    maybe_towns: Vec<Town>,
    /// The line is a street, and nothing else.
    only_street: bool,
    /// The line is a postcode and a town, and nothing else.
    only_town: bool,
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
        // Straße des 17. Juni 135, Platz der Republik 1.
        re(&format!(
            r"\b(?:(?i:stra(?:ß|ss|b)e)\s+(?i:des|der|am|zum|zur)|(?i:platz|allee)\s+(?i:des|der))\s+(?:\d{{1,2}}\.\s*)?{NAME}(?:\s+{NAME})?\s+{HOUSE}"
        )),
        re(r"\b(?i:P\.?\s?O\.?\s?Box|Postfach|Postbus|Apartado)\s+\d(?:[\d ]{0,8}\d)?\b"),
    ]
});

/// Words before a number, or a number and "Drive", that are no street.
static NO_STREET: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?i)\b(?:arbeits|speicher|sitz|steh|park|stell|steck|lager|einsatz)platz\s+\d\S*\s*$|\bplatz\s+de[rs]\s+(?:woche|monats|jahres|tages|saison|liga|tabelle|rangliste|gruppe)\b|\bvia\s+(?:usb|bluetooth|wi-?fi|e-?mail|hdmi|lan|vpn)\b|\b(?:google|hard|flash|one|disk|usb|pen|thumb)\s+drive\b|\b(?:supermarkt|aktienmarkt|arbeitsmarkt)\s+\d\S*\s*$",
    )
});

/// Without ID and OK, which are words as well ("Error, ID 12345").
const US_STATE: &str = "(?:A[KLRZ]|C[AOT]|D[CE]|FL|GA|HI|I[ALN]|K[SY]|LA|M[ADEINOST]|N[CDEHJMVY]|O[HR]|PA|RI|S[CD]|T[NX]|UT|V[AT]|W[AIVY])";

const STATE_NAME: &str = r"Alabama|Alaska|Arizona|Arkansas|California|Colorado|Connecticut|Delaware|Florida|Georgia|Hawaii|Idaho|Illinois|Indiana|Iowa|Kansas|Kentucky|Louisiana|Maine|Maryland|Massachusetts|Michigan|Minnesota|Mississippi|Missouri|Montana|Nebraska|Nevada|New\s+(?:Hampshire|Jersey|Mexico|York)|(?:North|South)\s+(?:Carolina|Dakota)|Ohio|Oklahoma|Oregon|Pennsylvania|Rhode\s+Island|Tennessee|Texas|Utah|Vermont|(?:West\s+)?Virginia|Washington|Wisconsin|Wyoming";

/// A British postcode without its space.
const COMPACT_POSTCODE: &str = r"[A-PR-UWYZ][A-HK-Y]?\d[A-Z\d]?\d[ABD-HJLNP-UW-Z]{2}\b";

/// Postcodes that are nothing else, with the town where it is beside them.
static TOWNS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    vec![
        // Springfield, IL 62704.
        re(&format!(
            r"\b{NAME}(?:\s+{NAME}){{0,2}},\s*{US_STATE}\s+\d{{5}}(?:-\d{{4}})?\b"
        )),
        // Springfield, Illinois 62704, with no other word after it.
        re(&format!(
            r"\b{NAME}(?:\s+{NAME}){{0,2}},\s*(?i:{STATE_NAME})\s+\d{{5}}(?:-\d{{4}})?(?:,?\s+(?:USA|U\.S\.A?\.?|United States))?\s*(?:$|[,;.|)])"
        )),
        // Sydney NSW 2000: each state has its own first digits.
        re(&format!(
            r"\b{NAME}(?:\s+{NAME}){{0,2}},?\s+(?:NSW\s+[12]\d|VIC\s+[38]\d|QLD\s+[49]\d|WA\s+6\d|TAS\s+7\d|ACT\s+2[69]|NT\s+08)\d\d\b"
        )),
        // London SW1A2AA: the space is lost. Elsewhere it may be any code.
        re(&format!(r"\b(?i:London),?\s+{COMPACT_POSTCODE}")),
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

/// "3GB" and "2TB" read like the end of a British postcode, which "N1 3GB"
/// after London is.
static MEMORY_SIZE: LazyLock<Regex> = LazyLock::new(|| re(r"\s\d[GT]B$"));
static IN_LONDON: LazyLock<Regex> = LazyLock::new(|| re(r"(?i)\blondon,?\s+\S+\s+\S+$"));

/// Part numbers, company names and sales read like these (Model AB123CD,
/// Muster SA 5000, Dallas Texas 10000 units), so they count beside or under a
/// sure street only.
static DOUBTFUL_TOWNS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    vec![
        re(&format!(
            r"\b(?:{NAME}(?:\s+{NAME}){{0,2}},?\s+)?{COMPACT_POSTCODE}"
        )),
        re(&format!(
            r"\b{NAME}(?:\s+{NAME}){{0,2}},?\s+SA\s+5\d{{3}}\b"
        )),
        re(&format!(
            r"\b{NAME}(?:\s+{NAME}){{0,2}},?\s+(?i:{STATE_NAME})\s+\d{{5}}\b"
        )),
    ]
});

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

/// A number and what is counted, not a postcode and a town: 1500 Stück,
/// 20000 Downloads.
static COUNT: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?i)^[\d\s\-]+(?:stück|euro?|dollars?|franken|prozent|percent|artikel|produkte?|products?|kunden|customers?|gäste|guests?|besucher|visitors?|visits?|nutzer|benutzer|users?|läufer|spieler|players?|personen|people|mitglieder|members?|teilnehmer|participants?|mitarbeiter|employees?|abonnenten|subscribers?|follower|followers|leads?|downloads?|installs?|installationen|aufrufe|views?|klicks|clicks?|likes?|shares?|impressions?|impressionen|streams?|plays?|schritte|steps?|kalorien|calories|punkte|points?|stimmen|votes?|bewertungen|reviews?|ratings?|kommentare|comments?|beiträge|posts?|nachrichten|messages?|aufträge|bestellungen|orders?|verkäufe|sales|umsatz|revenue|rechnungen|invoices?|lieferungen|pakete|packages?|vorgänge|aufgaben|tasks?|tickets?|issues?|dateien|files?|seiten|pages?|zeilen|lines?|rows?|einträge|entries|datensätze|records?|ergebnisse|results?|treffer|hits?|elemente|items?|einheiten|units?|exemplare|copies|pieces?|wörter|words?|zeichen|characters?|bilder|images?|fotos?|photos?|videos?|fehler|errors?|warnungen|warnings?|ereignisse|events?|anfragen|requests?|sitzungen|sessions?|tage|days?|stunden|hours?|minuten|minutes?|sekunden|seconds?|jahre|years?|meter|meters?|kilometer|kilometers?|miles?)\b",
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

/// Am Markt 5, Unter den Linden 77, An der Alten Eiche 3a: no word for street,
/// but a German name that begins like one. Words that do so in English (In
/// Progress 4) need their article.
static LITTLE_STREET: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"\b(?:(?i:am|im|zum|zur|beim)|(?i:an|auf|in|unter|hinter|vor|bei|über|neben)\s+(?i:der|den|dem|die|das))(?:\s+\p{Lu}[\p{L}\-]*){1,3}\s+\d{1,3}(?:\s?[a-zA-Z])?\b",
    )
});

/// What follows those words and is no street: Im Januar 15, Am Montag 5.
static NO_LITTLE_STREET: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"(?i)^\p{L}+\s+(?:(?:der|den|dem|die|das)\s+)?(?:januar|jänner|februar|märz|april|mai|juni|juli|august|september|oktober|november|dezember|(?:mon|diens|donners|frei|sams|sonn)tag|mittwoch|wochenende|frühjahr|frühling|sommer|herbst|winter|jahre?|monat|quartal|woche|tag|stunde|minute|moment|ende|anfang|lager|bestand|warenkorb|angebot|preis|kasse|auswahl|durchschnitt|schnitt|mittel|vergleich|ziel|spiel|einsatz|test|gruppe|liste|tabelle|klasse|version|kapitel|abschnitt|bild|seite|zeile|raum|level|stufe|phase|kategorie|datei|ordner|projekt|team)\b",
    )
});

/// The little streets in `text`.
fn little_streets(text: &str) -> Vec<Range<usize>> {
    LITTLE_STREET
        .find_iter(text)
        .filter(|m| !NO_LITTLE_STREET.is_match(m.as_str()))
        // 9:30 AM Meeting 5.
        .filter(|m| {
            let before = text.get(..m.start()).unwrap_or_default().trim_end();
            !(m.as_str().starts_with("AM ") && before.ends_with(|c: char| c.is_ascii_digit()))
        })
        .map(|m| m.range())
        .collect()
}

/// A line, or what of it is before a comma, that is a street without a house
/// number: Hauptstraße, Abbey Road. The word alone is the name of a field.
static UNNUMBERED: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r"(?:^|[,:]\s+)((?:{NAME}\s+){{0,2}}\p{{Lu}}[\p{{L}}\-]+(?i:stra(?:ß|ss|b)e|gasse|allee)|(?:{NAME}\s+){{1,2}}(?i:straße|strasse|street|road|avenue|lane|boulevard))$"
    ))
});

fn unnumbered_street(text: &str) -> Option<Range<usize>> {
    Some(UNNUMBERED.captures(text)?.get(1)?.range())
}

/// "Unter den Linden 77, 10117 Berlin": the street part, up to the comma.
static STREET_BEFORE_TOWN: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r"(?:\b{NAME}(?:\s+[\p{{L}}.'’\-]+){{0,4}}\s+{HOUSE}|\b\d{{1,5}}[a-zA-Z]?,?\s+{NAME}(?:\s+[\p{{L}}.'’\-]+){{0,4}})(?:,\s+{NAME}(?:\s+{NAME}){{0,2}})?\s*[,.;·|]\s*$"
    ))
});

/// The street that ends at `end`, where a town begins. Without a comma
/// between them only one that begins like a street: "Total Items 12 20000
/// Downloads" is none.
fn street_before(text: &str, little: &[Range<usize>], end: usize) -> Option<Range<usize>> {
    let before = text.get(..end)?;
    if let Some(m) = STREET_BEFORE_TOWN.find(before) {
        return named(text, m.range());
    }
    let street = before.trim_end();
    if let Some(r) = little.iter().find(|r| r.end == street.len()) {
        return Some(r.clone());
    }
    unnumbered_street(street.strip_suffix([',', ';', '·', '|'])?)
}

/// The street that begins like one right after `town`. The match of a town
/// may have taken its first word: "10117 Berlin Unter den Linden 77".
fn street_after(text: &str, little: &[Range<usize>], town: &Range<usize>) -> Option<Range<usize>> {
    little
        .iter()
        .find(|r| {
            let between = text.get(town.end.min(r.start)..r.start);
            r.start > town.start
                && r.end > town.end
                && between.is_some_and(|t| !t.contains(char::is_alphanumeric))
        })
        .cloned()
}

/// Whether `range` is all of `text`, but for a label ("Address: ") and signs.
fn is_all(text: &str, range: &Range<usize>) -> bool {
    let (before, after) = (text.get(..range.start), text.get(range.end..));
    before.is_some_and(|t| t.trim().is_empty() || t.trim_end().ends_with(':'))
        && after.is_some_and(|t| !t.contains(char::is_alphanumeric))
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
    let little = little_streets(text);
    let mut doubtful: Vec<Range<usize>> = Vec::new();
    for street in STREETS.iter() {
        for m in street.find_iter(text) {
            if !NO_STREET.is_match(m.as_str()) {
                found.only_street |= is_all(text, &m.range());
                found.sure.push(m.range());
                found.street = true;
            }
        }
    }
    for town in TOWNS.iter() {
        for m in town.find_iter(text) {
            if MEMORY_SIZE.is_match(m.as_str()) && !IN_LONDON.is_match(m.as_str()) {
                doubtful.push(m.range());
                continue;
            }
            found.only_town |= is_all(text, &m.range());
            found.sure.push(m.range());
            let street = street_before(text, &little, m.start())
                .or_else(|| street_after(text, &little, &m.range()));
            if let Some(street) = street {
                found.sure.push(street);
                found.street = true;
            }
        }
    }
    for town in DOUBTFUL_TOWNS.iter() {
        doubtful.extend(town.find_iter(text).map(|m| m.range()));
    }
    let towns = MAYBE_TOWN.find_iter(text);
    for m in towns.filter(|m| !COUNT.is_match(m.as_str())) {
        let year = LIKE_A_YEAR.is_match(m.as_str());
        let street = if year {
            None
        } else {
            street_before(text, &little, m.start())
                .or_else(|| street_after(text, &little, &m.range()))
        };
        if let Some(street) = street {
            found
                .sure
                .push(street.start.min(m.start())..street.end.max(m.end()));
            found.street = true;
        } else if found.street {
            found.sure.push(m.range());
        } else {
            found.only_town |= !year && is_all(text, &m.range());
            let (before, after) = (text.get(..m.start()), text.get(m.end()..));
            found.maybe_towns.push(Town {
                range: m.range(),
                clear: !FOUR_DIGITS.is_match(m.as_str())
                    && before.is_some_and(|t| t.trim().is_empty())
                    && after.is_some_and(|t| t.trim().is_empty() || t.starts_with(',')),
            });
        }
    }
    if found.street {
        found.sure.append(&mut doubtful);
    } else {
        let line = text.trim_end();
        found.maybe_street = MAYBE_STREET
            .find(line)
            .and_then(|m| named(text, m.range()))
            .or_else(|| unnumbered_street(line))
            .or_else(|| little.iter().find(|r| is_all(text, r)).cloned());
        found.begins_like_one = little.iter().any(|r| is_all(text, r));
        found
            .maybe_towns
            .extend(doubtful.into_iter().map(|range| Town {
                range,
                clear: false,
            }));
    }
    // Both on one line: no part of an address on several.
    found.only_town &= !found.street;
    found
}

/// Parts of lines, as (line, range in its text).
type Parts = Vec<(usize, Range<usize>)>;

/// The parts of `lines` that are an address only together with the line
/// under or over them, and the lines between a street and its town
/// ("Hinterhaus"). `found` is what [`find`] found in each line. The parts of
/// one address are together, with what [`find`] was sure of in its lines: a
/// town belongs to the first street that goes with it, not to an "Apt 4"
/// between them (`a_person_counts_as_many` in `redact.rs`).
pub(crate) fn across_lines(lines: &[TextLine], found: &[Found]) -> Vec<Parts> {
    let mut out = Vec::new();
    for (i, (line, here)) in lines.iter().zip(found).enumerate() {
        let sure_town = !here.sure.is_empty() && !here.street;
        let clear = here.maybe_towns.iter().any(|t| t.clear);
        if !sure_town && here.maybe_towns.is_empty() {
            continue;
        }
        let mut has_street = false;
        for (j, (over, above)) in lines.iter().zip(found).enumerate() {
            // The town may come first, right over the street.
            let town_first = || here.only_town && is_under(over, line, 1.2);
            let goes_with = if above.street {
                // "Hinterhaus" or "Apt 4" may be between.
                is_under(line, over, 3.5)
                    || is_right_of(line, over)
                    || (above.only_street && town_first())
            } else if above.begins_like_one && here.only_town {
                is_under(line, over, 3.5) || town_first()
            } else {
                // "20000 Downloads" over "30000 Views" are two of a kind.
                above.maybe_street.is_some()
                    && (sure_town || (clear && above.maybe_towns.is_empty()))
                    && is_under(line, over, 1.2)
            };
            if i == j || !goes_with {
                continue;
            }
            let mut parts = Vec::new();
            if here.only_town && (above.only_street || above.begins_like_one) {
                parts.extend(between(lines, found, over, line));
            }
            parts.extend(above.maybe_street.clone().map(|r| (j, r)));
            parts.extend(here.maybe_towns.iter().map(|t| (i, t.range.clone())));
            if has_street {
                // Another street: covered as well, each part by itself.
                out.extend(parts.into_iter().map(|p| vec![p]));
            } else {
                let sure = [(i, here), (j, above)].into_iter();
                parts.extend(sure.flat_map(|(n, f)| f.sure.iter().map(move |r| (n, r.clone()))));
                out.push(parts);
                has_street = true;
            }
        }
    }
    out
}

/// The lines from `street` down to `town`, whole, unless they have another
/// address in them: then the two are not of one.
fn between(lines: &[TextLine], found: &[Found], street: &TextLine, town: &TextLine) -> Parts {
    let mut out = Vec::new();
    for (i, (line, has)) in lines.iter().zip(found).enumerate() {
        if is_under(line, street, 3.5) && is_under(town, line, 3.5) {
            if has.street || has.only_town {
                return Vec::new();
            }
            out.push((i, 0..usize::MAX));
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
            "Straße des 17. Juni 135",
            "Strasse der Nationen 12",
            "Platz der Republik 1",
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
            // Only a space between them.
            "Unter den Linden 77 10117 Berlin",
            "Im Winkel 4 8001 Zürich",
            "An der Alten Eiche 3a D-10117 Berlin",
            // The town first.
            "10117 Berlin, Unter den Linden 77",
            "10117 Berlin Unter den Linden 77",
            "10115 Berlin, Hauptstraße 5",
            // No house number.
            "Hauptstraße, 10115 Berlin",
            "Abbey Road, London NW8 9AY",
            // Its postcode is doubtful, its street is not.
            "10 Downing Street, London SW1A2AA",
            "5 Deansgate Road, Manchester M32AY",
            "10 Upper Street, Islington N1 3GB",
            "5 King William Street, Adelaide SA 5000",
            "742 Evergreen Terrace, Springfield Illinois 62704",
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
            "London SW1A2AA",
            "London N1 3GB",
            "Springfield, Illinois 62704",
            "Buffalo, New York 14201, USA",
            "Sydney NSW 2000",
            "St Kilda, VIC 3182",
            "Brisbane QLD 4000",
            "Perth WA 6000",
            "Hobart TAS 7000",
            "Canberra ACT 2601",
            "Darwin NT 0800",
        ] {
            assert_eq!(sure(town), [town]);
        }
        assert_eq!(sure("Ottawa, ON K1A 0B1"), ["Ottawa, ON K1A 0B1"]);
    }

    #[test]
    fn every_american_state_is_known_by_its_name() {
        let states = "Alabama, Alaska, Arizona, Arkansas, California, Colorado, Connecticut, \
            Delaware, Florida, Georgia, Hawaii, Idaho, Illinois, Indiana, Iowa, Kansas, Kentucky, \
            Louisiana, Maine, Maryland, Massachusetts, Michigan, Minnesota, Mississippi, Missouri, \
            Montana, Nebraska, Nevada, New Hampshire, New Jersey, New Mexico, New York, \
            North Carolina, North Dakota, Ohio, Oklahoma, Oregon, Pennsylvania, Rhode Island, \
            South Carolina, South Dakota, Tennessee, Texas, Utah, Vermont, Virginia, Washington, \
            West Virginia, Wisconsin, Wyoming";
        assert_eq!(states.split(", ").count(), 50);
        for state in states.split(", ") {
            let town = format!("Springfield, {state} 62704");
            assert_eq!(sure(&town), [town.as_str()]);
        }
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
            "Total Items 12 20000 Downloads",
            "Im Januar 15 20000 Downloads",
            "Am Montag 12 20000 Besucher",
            "In Progress 4 10000 Points",
            "9:30 AM Meeting 5 10000 Points",
            "Am Markt 5",
            "20000 Downloads, Version 12",
            "20000 Besucher am Montag 12",
            "Model AB123CD",
            "Laptop 15, Model HP155DA",
            "Cache L2 4GB",
            "Windows 11, RAM S3 5GB",
            "Windows NT 2000",
            "FREEDOM OF INFORMATION ACT 2000",
            "Muster SA 5000",
            "Sales in Dallas, Texas 10000 units",
            "Platz der Woche 5",
            "Hauptstraße",
            "Abbey Road",
        ] {
            assert!(sure(text).is_empty(), "{text}: {:?}", sure(text));
        }
    }
}
