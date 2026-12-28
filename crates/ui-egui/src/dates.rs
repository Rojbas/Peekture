//! How dates look in the app: as the computer's regional settings say, unless
//! Edit ▸ Editor Settings… says otherwise. Not in file names and files.

use crate::settings::{DateFormat, Settings, TimeFormat};
use jiff::fmt::strtime;
use std::sync::{Arc, OnceLock};

/// What a date is written in where the computer's settings are not known.
const ISO: (&str, &str) = ("%Y-%m-%d", "%H:%M");

/// The formats in use, for `strftime`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dates {
    date: Arc<str>,
    time: Arc<str>,
}

impl Dates {
    pub fn of(settings: &Settings) -> Self {
        let system = system();
        Self {
            date: match settings.date_format {
                DateFormat::System => system.0.as_str(),
                DateFormat::DayDots => "%d.%m.%Y",
                DateFormat::DaySlashes => "%d/%m/%Y",
                DateFormat::MonthSlashes => "%m/%d/%Y",
                DateFormat::YearFirst => ISO.0,
            }
            .into(),
            time: match settings.time_format {
                TimeFormat::System => system.1.as_str(),
                TimeFormat::Hours24 => ISO.1,
                TimeFormat::Hours12 => "%-I:%M %p",
            }
            .into(),
        }
    }

    /// Those of the app, which puts them there each frame.
    pub fn get(ctx: &egui::Context) -> Self {
        ctx.data(|d| d.get_temp(egui::Id::NULL))
            .unwrap_or_else(|| Self::of(&Settings::default()))
    }

    pub fn put(self, ctx: &egui::Context) {
        ctx.data_mut(|d| d.insert_temp(egui::Id::NULL, self));
    }

    pub fn date_and_time(&self, at: impl Into<strtime::BrokenDownTime>) -> String {
        let at = at.into();
        let text = |format: &str, plain: &str| {
            let text = at.to_string(format).or_else(|_| at.to_string(plain));
            text.unwrap_or_default()
        };
        format!("{} {}", text(&self.date, ISO.0), text(&self.time, ISO.1))
    }
}

/// The computer's formats, asked for once.
fn system() -> &'static (String, String) {
    static SYSTEM: OnceLock<(String, String)> = OnceLock::new();
    SYSTEM.get_or_init(|| {
        if let Some((date, time)) = peekture_capture::regional_formats() {
            let known = |f: &str, plain: &str| from_windows(f).unwrap_or_else(|| plain.to_owned());
            return (known(&date, ISO.0), known(&time, ISO.1));
        }
        // On Linux dates may have a language of their own.
        let own = ["LC_ALL", "LC_TIME"].map(|v| std::env::var(v).ok());
        let own = own.into_iter().flatten().find(|v| !v.is_empty());
        let (date, time) = for_locale(&own.or_else(sys_locale::get_locale).unwrap_or_default());
        (date.to_owned(), time.to_owned())
    })
}

/// A Windows format ("dd.MM.yyyy", "h:mm tt") for `strftime`; `None` for one
/// that shows nothing of the date.
fn from_windows(format: &str) -> Option<String> {
    let mut out = String::new();
    let mut found = false;
    let mut chars = format.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\'' {
            // 'text'; two quotes are one.
            if chars.next_if_eq(&'\'').is_some() {
                out.push('\'');
                continue;
            }
            for c in chars.by_ref().take_while(|c| *c != '\'') {
                push_text(&mut out, c);
            }
            continue;
        }
        let mut n = 1;
        while c.is_ascii_alphabetic() && chars.next_if_eq(&c).is_some() {
            n += 1;
        }
        out += match (c, n) {
            ('d', 1) => "%-d",
            ('d', 2) => "%d",
            ('d', 3) => "%a",
            ('d', _) => "%A",
            ('M', 1) => "%-m",
            ('M', 2) => "%m",
            ('M', 3) => "%b",
            ('M', _) => "%B",
            ('y', 1 | 2) => "%y",
            ('y', _) => "%Y",
            ('h', 1) => "%-I",
            ('h', _) => "%I",
            ('H', 1) => "%-H",
            ('H', _) => "%H",
            ('m', 1) => "%-M",
            ('m', _) => "%M",
            ('s', 1) => "%-S",
            ('s', _) => "%S",
            ('t', _) => "%p",
            // The era.
            ('g', _) => continue,
            _ => {
                for _ in 0..n {
                    push_text(&mut out, c);
                }
                continue;
            }
        };
        found = true;
    }
    found.then_some(out)
}

fn push_text(out: &mut String, c: char) {
    if c == '%' {
        out.push('%');
    }
    out.push(c);
}

/// What is usual for a locale like "de_DE.UTF-8" or "en-US".
fn for_locale(locale: &str) -> (&'static str, &'static str) {
    let name = locale.split(['.', '@']).next().unwrap_or_default();
    let mut parts = name.split(['-', '_']);
    let language = parts.next().unwrap_or_default().to_ascii_lowercase();
    // Not a script ("zh-Hant-TW").
    let region = parts.find(|p| p.len() == 2).unwrap_or_default();
    let region = region.to_ascii_uppercase();
    let date = match (language.as_str(), region.as_str()) {
        ("en", "US" | "") => "%-m/%-d/%Y",
        ("en", "CA" | "ZA") | ("fr", "CA") | ("sv" | "lt", _) => ISO.0,
        ("de", "CH") => "%d.%m.%Y",
        ("nl", "BE") => "%-d/%m/%Y",
        ("nl", _) => "%d-%m-%Y",
        ("da", _) => "%d.%m.%Y",
        ("ja" | "zh", _) => "%Y/%m/%d",
        ("ko" | "hu", _) => "%Y. %m. %d.",
        ("fr" | "it", "CH")
        | (
            "de" | "pl" | "cs" | "sk" | "sl" | "hr" | "sr" | "bs" | "ru" | "uk" | "be" | "bg"
            | "ro" | "tr" | "ku" | "az" | "fi" | "et" | "lv" | "no" | "nb" | "nn" | "is" | "mk",
            _,
        ) => "%d.%m.%Y",
        (
            "en" | "fr" | "es" | "it" | "pt" | "ca" | "el" | "vi" | "id" | "ms" | "th" | "hi"
            | "ar" | "he" | "ga" | "cy",
            _,
        ) => "%d/%m/%Y",
        _ => ISO.0,
    };
    let noon = match (language.as_str(), region.as_str()) {
        ("en", "GB" | "IE" | "ZA") => false,
        ("en" | "hi" | "ar", _) => true,
        ("es", "MX" | "CO" | "US") => true,
        _ => false,
    };
    (date, if noon { "%-I:%M %p" } else { ISO.1 })
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;

    #[test]
    fn the_formats_of_windows_are_understood() {
        let at = date(2026, 1, 5).at(15, 7, 9, 0);
        for (format, text) in [
            ("dd.MM.yyyy", "05.01.2026"),
            ("M/d/yyyy", "1/5/2026"),
            ("yyyy-MM-dd", "2026-01-05"),
            ("yy/M/d", "26/1/5"),
            ("ddd d MMM yyyy", "Mon 5 Jan 2026"),
            ("dddd, d. MMMM yyyy", "Monday, 5. January 2026"),
            ("d 'de' MMMM", "5 de January"),
            ("yyyy 'г.'", "2026 г."),
            ("d ''yy", "5 '26"),
            ("d % 'M%'", "5 % M%"),
            ("gg d", " 5"),
            ("HH:mm", "15:07"),
            ("H:mm:ss", "15:07:09"),
            ("h:mm tt", "3:07 PM"),
            ("hh.mm t", "03.07 PM"),
        ] {
            let format = from_windows(format).unwrap();
            assert_eq!(strtime::format(&format, at).unwrap(), text, "{format}");
        }
        for nothing in ["", "'d'", "gg", "'"] {
            assert_eq!(from_windows(nothing), None, "{nothing}");
        }
    }

    #[test]
    fn a_locale_has_its_usual_format() {
        let at = date(2026, 1, 5).at(15, 7, 0, 0);
        for (locale, text) in [
            ("de_DE.UTF-8", "05.01.2026 15:07"),
            ("de-DE", "05.01.2026 15:07"),
            ("tr_TR", "05.01.2026 15:07"),
            ("en_US.UTF-8", "1/5/2026 3:07 PM"),
            ("en-GB", "05/01/2026 15:07"),
            ("nl_NL@euro", "05-01-2026 15:07"),
            ("zh-Hant-TW", "2026/01/05 15:07"),
            ("C", "2026-01-05 15:07"),
            ("", "2026-01-05 15:07"),
            ("überall_X", "2026-01-05 15:07"),
        ] {
            let (date, time) = for_locale(locale);
            let dates = Dates {
                date: date.into(),
                time: time.into(),
            };
            assert_eq!(dates.date_and_time(at), text, "{locale}");
        }
    }

    #[test]
    fn the_settings_go_before_the_computer() {
        let at = date(2026, 1, 25).at(0, 7, 0, 0);
        let shown = |date_format, time_format| {
            let settings = Settings {
                date_format,
                time_format,
                ..Settings::default()
            };
            Dates::of(&settings).date_and_time(at)
        };
        use {DateFormat as D, TimeFormat as T};
        assert_eq!(shown(D::DayDots, T::Hours24), "25.01.2026 00:07");
        assert_eq!(shown(D::DaySlashes, T::Hours12), "25/01/2026 12:07 AM");
        assert_eq!(shown(D::MonthSlashes, T::Hours24), "01/25/2026 00:07");
        assert_eq!(shown(D::YearFirst, T::Hours24), "2026-01-25 00:07");
        // Whatever it is here, it is a date.
        assert!(shown(D::System, T::System).contains("25"));
    }

    /// A format the library does not know is not a crash.
    #[test]
    fn a_format_that_fails_shows_the_plain_date() {
        let dates = Dates {
            date: "%!".into(),
            time: "%".into(),
        };
        let at = date(2026, 1, 25).at(9, 7, 0, 0);
        assert_eq!(dates.date_and_time(at), "2026-01-25 09:07");
    }
}
