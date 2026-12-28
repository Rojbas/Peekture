//! Dates in the user's time zone, written to files as RFC 3339
//! (`2026-01-31T09:05:00.25+01:00`), as every version of Peekture did.

use jiff::tz::TimeZone;
use jiff::{Timestamp, Unit, Zoned};
use serde::{Deserialize, Deserializer, Serializer, de::Error};
use std::time::SystemTime;

pub fn now() -> Zoned {
    Zoned::now()
}

/// A file's time (1970 for one no calendar has).
pub fn local(at: SystemTime) -> Zoned {
    let at = Timestamp::try_from(at).unwrap_or(Timestamp::UNIX_EPOCH);
    at.to_zoned(TimeZone::system())
}

pub fn rfc3339(at: &Zoned) -> String {
    // RFC 3339 has no seconds in the offset, which zones had long ago: 0.1.0
    // could not read the whole index for one.
    let offset = at.offset().round(Unit::Minute).unwrap_or(at.offset());
    let at = at.with_time_zone(TimeZone::fixed(offset));
    at.strftime("%Y-%m-%dT%H:%M:%S%.f%:z").to_string()
}

pub(crate) fn parse(text: &str) -> Option<Zoned> {
    let at: Timestamp = text.parse().ok()?;
    Some(at.to_zoned(TimeZone::system()))
}

/// For `#[serde(with = "time")]`.
pub(crate) fn serialize<S: Serializer>(at: &Zoned, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(&rfc3339(at))
}

pub(crate) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Zoned, D::Error> {
    let text = String::deserialize(d)?;
    parse(&text).ok_or_else(|| D::Error::custom(format!("not a date: {text}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What version 0.1.0 wrote is read, and it can read what we write: no
    /// time zone name, which only some libraries know.
    #[test]
    fn dates_are_written_as_before() {
        for text in [
            "2026-12-28T18:20:01.123456700+01:00",
            "2026-07-01T09:05:00+02:00",
            "2026-07-01T07:05:00.5+00:00",
            "2026-07-01T07:05:00Z",
            "2026-07-01T01:35:00-05:30",
        ] {
            let at = parse(text).unwrap();
            assert_eq!(at.timestamp(), text.parse::<Timestamp>().unwrap());
            let again = rfc3339(&at);
            assert_eq!(parse(&again).unwrap(), at, "{again}");
        }
        let at = "2026-12-28T17:20:01.1234567Z".parse::<Timestamp>().unwrap();
        let at = at.to_zoned(TimeZone::fixed(jiff::tz::offset(1)));
        assert_eq!(rfc3339(&at), "2026-12-28T18:20:01.1234567+01:00");
        let berlin = TimeZone::fixed(jiff::tz::Offset::from_seconds(3208).unwrap());
        let long_ago = Timestamp::UNIX_EPOCH.to_zoned(berlin);
        assert_eq!(rfc3339(&long_ago), "1970-01-01T00:53:00+00:53");
        for text in [
            "",
            "yesterday",
            "2026-13-01T00:00:00Z",
            "2026-07-01T07:05:00",
        ] {
            assert!(parse(text).is_none(), "{text}");
        }
    }
}
