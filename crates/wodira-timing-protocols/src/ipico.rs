//! Ipico Sports readers (Lite / Elite), ASCII tag stream.
//!
//! References: *IPICO Reader Serial Protocol* v1.00 (2007) and the Elite
//! *Developer's Guide* (User Manual 2.3, 2008).
//!
//! * The reader is the **TCP server**: raw stream on **10000** (every read);
//!   the Elite adds first/last-seen on **10200** (`FS`/`LS` suffix).
//! * Tag line, lower-case hex, CRLF:
//!
//! ```text
//! aa RR TTTTTTTTTTTT II QQ yymmdd hhmmss hh [ix pg st] CC [FS|LS]
//! ```
//!
//!   `RR` reader id, `T…` 12-hex tag id, `II`/`QQ` I/Q channel counters,
//!   date/time decimal (reader local wall clock, century dropped), `hh`
//!   hundredths **in hex** (`00`–`63`), optional TTO index/page/status, `CC`
//!   LRC = `sum(bytes 2..CC) & 0xff`. The `FS`/`LS` suffix is not checksummed.
//! * Control replies start with `ab` and are not reads.

use chrono::{NaiveDate, NaiveDateTime, NaiveTime};

use crate::{ParseError, invalid};

/// Raw streaming port (every read).
pub const DEFAULT_PORT: u16 = 10000;
/// Elite first-seen/last-seen port.
pub const FIRST_LAST_SEEN_PORT: u16 = 10200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Seen {
    First,
    Last,
}

/// Tag-to-tag optional fields (format bit 7).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tto {
    pub index: u8,
    pub page: u8,
    pub status: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagRead {
    pub reader_id: u8,
    /// 12 lower-case hex digits.
    pub tag_id: String,
    pub i_counter: u8,
    pub q_counter: u8,
    /// Reader local wall clock, hundredths of a second precision.
    pub timestamp: NaiveDateTime,
    pub tto: Option<Tto>,
    /// From the `FS`/`LS` suffix or the TTO status flags.
    pub seen: Option<Seen>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Line {
    Tag(TagRead),
    /// `ab…` control frame (replies, trigger events).
    Control(String),
    /// Banner or other text.
    Other(String),
}

/// Modulo-256 sum of the bytes, as two lower-case hex digits on the wire.
pub fn lrc(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0u8, |acc, b| acc.wrapping_add(*b))
}

fn hex_u8(field: &'static str, s: &str) -> Result<u8, ParseError> {
    u8::from_str_radix(s, 16).map_err(|_| invalid(field, s))
}

fn dec(s: &str) -> Option<u32> {
    s.bytes().all(|b| b.is_ascii_digit()).then(|| s.parse().ok()).flatten()
}

pub fn parse_line(raw: &str) -> Result<Line, ParseError> {
    let line = raw.trim_matches(|c: char| c.is_whitespace() || c == '\0');
    if line.is_empty() {
        return Err(ParseError::Empty);
    }
    if line.starts_with("ab") || line.starts_with("ac") {
        return Ok(Line::Control(line.to_string()));
    }
    if !line.starts_with("aa") {
        return Ok(Line::Other(line.to_string()));
    }
    if !line.is_ascii() {
        return Err(invalid("line", line));
    }
    let (body, seen) = match line.len() {
        38 | 44 if line.ends_with("FS") => (&line[..line.len() - 2], Some(Seen::First)),
        38 | 44 if line.ends_with("LS") => (&line[..line.len() - 2], Some(Seen::Last)),
        _ => (line, None),
    };
    let tto_len = match body.len() {
        36 => 0,
        42 => 6,
        n => return Err(ParseError::TooFewFields { expected: 36, got: n }),
    };
    let lrc_at = 34 + tto_len;
    let expected = hex_u8("lrc", &body[lrc_at..lrc_at + 2])?;
    if lrc(&body.as_bytes()[2..lrc_at]) != expected {
        return Err(invalid("lrc", line));
    }
    let tag_id = body[4..16].to_ascii_lowercase();
    if !tag_id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(invalid("tag_id", &body[4..16]));
    }
    let (yy, mo, dd) = (dec(&body[20..22]), dec(&body[22..24]), dec(&body[24..26]));
    let (h, mi, s) = (dec(&body[26..28]), dec(&body[28..30]), dec(&body[30..32]));
    let hundredths = hex_u8("hundredths", &body[32..34])?;
    let date = match (yy, mo, dd) {
        (Some(y), Some(m), Some(d)) => NaiveDate::from_ymd_opt(2000 + y as i32, m, d),
        _ => None,
    }
    .ok_or_else(|| invalid("date", &body[20..26]))?;
    let time = match (h, mi, s) {
        (Some(h), Some(m), Some(s)) if hundredths < 100 => {
            NaiveTime::from_hms_milli_opt(h, m, s, hundredths as u32 * 10)
        }
        _ => None,
    }
    .ok_or_else(|| invalid("time", &body[26..34]))?;
    let tto = if tto_len > 0 {
        Some(Tto {
            index: hex_u8("tto_index", &body[34..36])?,
            page: hex_u8("tto_page", &body[36..38])?,
            status: hex_u8("tto_status", &body[38..40])?,
        })
    } else {
        None
    };
    // TTO status: bit 7 first seen, bit 6 last seen; 0xff means tamper only.
    let tto_seen = tto.and_then(|t| match t.status {
        0xff => None,
        s if s & 0x80 != 0 => Some(Seen::First),
        s if s & 0x40 != 0 => Some(Seen::Last),
        _ => None,
    });
    Ok(Line::Tag(TagRead {
        reader_id: hex_u8("reader_id", &body[2..4])?,
        tag_id,
        i_counter: hex_u8("i_counter", &body[16..18])?,
        q_counter: hex_u8("q_counter", &body[18..20])?,
        timestamp: date.and_time(time),
        tto,
        seen: seen.or(tto_seen),
    }))
}

/// Emits a tag line without CRLF (emulator side). Standard format; the
/// `FS`/`LS` suffix is added when `seen` is set (Elite port 10200).
pub fn format_tag_read(r: &TagRead) -> String {
    let hundredths = (r.timestamp.and_utc().timestamp_subsec_millis() / 10) as u8;
    let mut body = format!(
        "aa{:02x}{:0>12}{:02x}{:02x}{}{:02x}",
        r.reader_id,
        r.tag_id.to_ascii_lowercase(),
        r.i_counter,
        r.q_counter,
        r.timestamp.format("%y%m%d%H%M%S"),
        hundredths,
    );
    let sum = lrc(&body.as_bytes()[2..]);
    body.push_str(&format!("{sum:02x}"));
    match r.seen {
        Some(Seen::First) => body.push_str("FS"),
        Some(Seen::Last) => body.push_str("LS"),
        None => {}
    }
    body
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tag(line: &str) -> TagRead {
        match parse_line(line).unwrap() {
            Line::Tag(t) => t,
            other => panic!("not a tag: {other:?}"),
        }
    }

    fn at(y: i32, mo: u32, d: u32, h: u32, mi: u32, s: u32, ms: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(y, mo, d).unwrap().and_hms_milli_opt(h, mi, s, ms).unwrap()
    }

    #[test]
    fn decodes_the_serial_protocol_example() {
        let t = tag("aa400000000123450a2a01123018455927a7\r\n");
        assert_eq!(t.reader_id, 0x40);
        assert_eq!(t.tag_id, "000000012345");
        assert_eq!((t.i_counter, t.q_counter), (0x0a, 0x2a));
        // Hundredths are hex: 0x27 = .39
        assert_eq!(t.timestamp, at(2001, 12, 30, 18, 45, 59, 390));
        assert_eq!((t.tto, t.seen), (None, None));
    }

    #[test]
    fn decodes_elite_and_lite_captures() {
        assert_eq!(tag("aa0105800018f739010108082913095449a0").tag_id, "05800018f739");
        assert_eq!(tag("aa0005800012860800012603062027472353").timestamp, at(2026, 3, 6, 20, 27, 47, 350));
    }

    #[test]
    fn reads_first_and_last_seen_suffixes() {
        assert_eq!(tag("aa020580000ca9c1010008111714242204d6FS").seen, Some(Seen::First));
        assert_eq!(tag("aa020580000ca9c1010008111714242219dcLS").seen, Some(Seen::Last));
    }

    #[test]
    fn reads_tto_status_flags() {
        let t = tag("aa00058000123b3200012603081222022f060080cd");
        assert_eq!(t.tto, Some(Tto { index: 0x06, page: 0x00, status: 0x80 }));
        assert_eq!(t.seen, Some(Seen::First));
    }

    #[test]
    fn rejects_corrupted_lines() {
        assert!(parse_line("aa400000000123450a2a01123018455927a8").is_err());
        assert!(parse_line("aa4000000001234").is_err());
        // 0x64 hundredths does not exist.
        assert!(parse_line(&format!("aa400000000123450a2a011230184559{}", "64")).is_err());
    }

    #[test]
    fn passes_control_frames_and_banners_through() {
        assert_eq!(parse_line("ab00000121").unwrap(), Line::Control("ab00000121".into()));
        assert!(matches!(parse_line("ARM9 Controller for DF Dual DSP").unwrap(), Line::Other(_)));
        assert_eq!(parse_line("\0\0\r\n"), Err(ParseError::Empty));
    }

    #[test]
    fn formatting_round_trips_the_wire_examples() {
        for line in ["aa400000000123450a2a01123018455927a7", "aa020580000ca9c1010008111714242204d6FS"] {
            assert_eq!(format_tag_read(&tag(line)), line);
        }
    }
}
