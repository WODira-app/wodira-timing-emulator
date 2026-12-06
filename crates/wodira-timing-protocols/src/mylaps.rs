//! MYLAPS Timing & Scoring TCP/IP exporter ("TCP-IP V2 Protocol").
//!
//! Reference: *MYLAPS T&S TCP-IP V2 Protocol Documentation* v1.3 (2021).
//!
//! * T&S is the **socket client**: it connects to a server (the agent) on
//!   TCP **3097** and pushes passings of one or more *locations*.
//! * Grammar: `SourceName@Function[@Data…]@$`. On the wire T&S appends CRLF
//!   and may insert runs of NUL bytes between messages; the server drops
//!   NUL/CR/LF and splits on `$`.
//! * Handshake: `Loc@Pong@$` → `Server@AckPong@Version2.1@$` selects V2
//!   (`Passing`, key/value records); a plain `AckPong` keeps V1 (`Store`,
//!   fixed-width "ReadLite" records).
//! * Reliability: T&S resends a `Passing`/`Store`/`Marker` message every 20 s
//!   until the matching `Ack…@<messageNumber>` arrives; up to 10 V2 messages
//!   may be in flight, acknowledged in any order.
//!
//! Times are the T&S computer's local wall clock (no zone).

use chrono::{NaiveDate, NaiveTime};

use crate::{ParseError, invalid};

/// TCP port the exporter connects to by default.
pub const DEFAULT_PORT: u16 = 3097;
/// Version token that makes T&S switch to the V2 protocol.
pub const VERSION_2: &str = "Version2.1";

/// Splits the byte stream into messages: drops NUL/CR/LF, cuts on `$`.
#[derive(Debug, Default)]
pub struct Framer {
    buf: Vec<u8>,
}

impl Framer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds bytes; returns the complete messages (without the final `$`).
    pub fn push(&mut self, bytes: &[u8]) -> Vec<String> {
        let mut out = Vec::new();
        for &b in bytes {
            match b {
                0 | b'\r' | b'\n' => {}
                b'$' => {
                    let message = String::from_utf8_lossy(&self.buf).trim().to_string();
                    self.buf.clear();
                    if !message.is_empty() {
                        out.push(message);
                    }
                }
                _ => self.buf.push(b),
            }
        }
        out
    }

    /// Bytes of an unfinished message (bounded by the caller).
    pub fn pending(&self) -> usize {
        self.buf.len()
    }
}

/// A V1 "ReadLite" record: 39 fixed-width characters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadLite {
    /// 7-character chip code.
    pub chip: String,
    pub time: NaiveTime,
    pub device: Option<u16>,
    pub reader: Option<u16>,
    /// Antenna (LF loops) or detection counter clipped to 16 (ChipX).
    pub antenna_or_hits: u8,
    pub lap: Option<u32>,
    pub sequence: Option<u32>,
    pub date: NaiveDate,
}

/// A V2 passing record: `key=value|…`, keys in any order.
#[derive(Debug, Clone, PartialEq)]
pub struct V2Passing {
    pub chip: String,
    pub chip_type: Option<String>,
    pub time: NaiveTime,
    /// `None` when T&S did not send `d` (time-of-day only).
    pub date: Option<NaiveDate>,
    pub lap: Option<u32>,
    pub device: Option<u32>,
    pub reader: Option<u32>,
    pub antenna: Option<String>,
    pub group: Option<String>,
    /// `b`; `None` when absent or `-1`.
    pub bib: Option<String>,
    /// `n`, bib text.
    pub bib_text: Option<String>,
    pub hits: Option<u32>,
    /// `amd`, amplitude in dBm.
    pub amplitude_dbm: Option<f64>,
}

/// A timing marker (gunshot, manual marker…).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Marker {
    pub marker_type: String,
    pub name: String,
    /// Raw `t` value: time, or date and time depending on the T&S version.
    pub time: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    Pong {
        location: String,
    },
    Ping {
        location: String,
    },
    AckPing {
        location: String,
    },
    /// V1 passings.
    Store {
        location: String,
        records: Vec<ReadLite>,
        message_number: String,
    },
    /// V2 passings.
    Passing {
        location: String,
        records: Vec<V2Passing>,
        message_number: String,
    },
    Marker {
        location: String,
        markers: Vec<Marker>,
        message_number: String,
    },
    /// Anything else (`AckGetInfo`, `GetLocations`…), kept for logging.
    Other {
        location: String,
        function: String,
        data: Vec<String>,
    },
}

impl Message {
    pub fn location(&self) -> &str {
        match self {
            Message::Pong { location }
            | Message::Ping { location }
            | Message::AckPing { location }
            | Message::Store { location, .. }
            | Message::Passing { location, .. }
            | Message::Marker { location, .. }
            | Message::Other { location, .. } => location,
        }
    }
}

/// `sum(ASCII bytes 0..37) & 0xFF` of a ReadLite record.
pub fn read_lite_checksum(record: &str) -> u8 {
    record.bytes().take(37).fold(0u8, |acc, b| acc.wrapping_add(b))
}

fn opt_num<T: std::str::FromStr>(value: &str) -> Option<T> {
    let value = value.trim();
    if value.is_empty() { None } else { value.parse().ok() }
}

/// `HH:MM:SS[.f…]`, possibly left-padded with blanks.
fn parse_time(field: &'static str, value: &str) -> Result<NaiveTime, ParseError> {
    NaiveTime::parse_from_str(value.trim(), "%H:%M:%S%.f").map_err(|_| invalid(field, value))
}

/// `yyMMdd` in the 2000s.
fn parse_date(field: &'static str, value: &str) -> Result<NaiveDate, ParseError> {
    let ok = value.len() == 6 && value.bytes().all(|b| b.is_ascii_digit());
    if !ok {
        return Err(invalid(field, value));
    }
    let n = |r: std::ops::Range<usize>| value[r].parse::<u32>().unwrap_or(0);
    NaiveDate::from_ymd_opt(2000 + n(0..2) as i32, n(2..4), n(4..6)).ok_or_else(|| invalid(field, value))
}

pub fn parse_read_lite(record: &str) -> Result<ReadLite, ParseError> {
    if record.len() != 39 || !record.is_ascii() {
        return Err(invalid("read_lite", record));
    }
    let expected = u8::from_str_radix(&record[37..39], 16).map_err(|_| invalid("checksum", record))?;
    if read_lite_checksum(record) != expected {
        return Err(invalid("checksum", record));
    }
    let chip = record[0..7].trim().to_string();
    if chip.is_empty() {
        return Err(ParseError::Missing("chip"));
    }
    Ok(ReadLite {
        chip,
        time: parse_time("time", &record[7..19])?,
        device: opt_num(&record[19..21]),
        reader: opt_num(&record[21..23]),
        antenna_or_hits: u8::from_str_radix(&record[23..24], 16).map_err(|_| invalid("antenna", record))?,
        lap: opt_num(&record[24..27]),
        sequence: u32::from_str_radix(record[27..31].trim(), 16).ok(),
        date: parse_date("date", &record[31..37])?,
    })
}

/// Emits a ReadLite record with its checksum (emulator side).
pub fn format_read_lite(r: &ReadLite) -> String {
    let millis = r.time.format("%H:%M:%S%.3f").to_string();
    let body = format!(
        "{:<7.7}{:>12}{:>2}{:>2}{:X}{:>3}{:04X}{}",
        r.chip,
        millis,
        r.device.map(|d| d.to_string()).unwrap_or_default(),
        r.reader.map(|d| d.to_string()).unwrap_or_default(),
        r.antenna_or_hits & 0x0f,
        r.lap.map(|l| (l % 1000).to_string()).unwrap_or_default(),
        r.sequence.unwrap_or(0) & 0xffff,
        r.date.format("%y%m%d"),
    );
    format!("{body}{:02X}", read_lite_checksum(&body))
}

pub fn parse_v2_passing(record: &str) -> Result<V2Passing, ParseError> {
    let mut chip = None;
    let mut time = None;
    let mut p = V2Passing {
        chip: String::new(),
        chip_type: None,
        time: NaiveTime::MIN,
        date: None,
        lap: None,
        device: None,
        reader: None,
        antenna: None,
        group: None,
        bib: None,
        bib_text: None,
        hits: None,
        amplitude_dbm: None,
    };
    let text = |v: &str| {
        let v = v.trim();
        (!v.is_empty() && v != "-1").then(|| v.to_string())
    };
    for pair in record.split('|') {
        let Some((key, value)) = pair.split_once('=') else {
            continue;
        };
        match key.trim() {
            "c" => chip = text(value),
            "t" => time = Some(parse_time("t", value)?),
            "d" => p.date = Some(parse_date("d", value.trim())?),
            "ct" => p.chip_type = text(value),
            "l" => p.lap = opt_num(value),
            "dv" => p.device = opt_num(value),
            "re" => p.reader = opt_num(value),
            "an" => p.antenna = text(value),
            "g" => p.group = text(value),
            "b" => p.bib = text(value).filter(|b| b != "0"),
            "n" => p.bib_text = text(value),
            "h" => p.hits = opt_num(value),
            "amd" => p.amplitude_dbm = opt_num(value),
            _ => {}
        }
    }
    p.chip = chip.ok_or(ParseError::Missing("c"))?;
    p.time = time.ok_or(ParseError::Missing("t"))?;
    Ok(p)
}

/// Emits a V2 passing record (emulator side).
pub fn format_v2_passing(p: &V2Passing) -> String {
    let mut fields = vec![format!("c={}", p.chip), format!("t={}", p.time.format("%H:%M:%S%.3f"))];
    let mut push = |key: &str, value: Option<String>| {
        if let Some(v) = value {
            fields.push(format!("{key}={v}"));
        }
    };
    push("ct", p.chip_type.clone());
    push("d", p.date.map(|d| d.format("%y%m%d").to_string()));
    push("l", p.lap.map(|v| v.to_string()));
    push("dv", p.device.map(|v| v.to_string()));
    push("re", p.reader.map(|v| v.to_string()));
    push("an", p.antenna.clone());
    push("g", p.group.clone());
    push("b", p.bib.clone());
    push("n", p.bib_text.clone());
    push("h", p.hits.map(|v| v.to_string()));
    push("amd", p.amplitude_dbm.map(|v| format!("{v:.0}")));
    fields.join("|")
}

fn parse_marker(record: &str) -> Marker {
    if record.contains('=') {
        let mut m = Marker { marker_type: String::new(), name: String::new(), time: String::new() };
        for pair in record.split('|') {
            match pair.split_once('=') {
                Some(("mt", v)) => m.marker_type = v.to_string(),
                Some(("n", v)) => m.name = v.to_string(),
                Some(("t", v)) => m.time = v.to_string(),
                _ => {}
            }
        }
        return m;
    }
    // V1: `datetime|type|name`.
    let mut parts = record.splitn(3, '|');
    let time = parts.next().unwrap_or_default().to_string();
    Marker {
        time,
        marker_type: parts.next().unwrap_or_default().to_string(),
        name: parts.next().unwrap_or_default().to_string(),
    }
}

/// Parses one framed message (as returned by [`Framer::push`]).
pub fn parse_message(raw: &str) -> Result<Message, ParseError> {
    let mut parts: Vec<&str> = raw.split('@').collect();
    // `…@$` leaves an empty last field.
    if parts.last().is_some_and(|p| p.is_empty()) {
        parts.pop();
    }
    if parts.len() < 2 {
        return Err(ParseError::TooFewFields { expected: 2, got: parts.len() });
    }
    let location = parts[0].to_string();
    let function = parts[1];
    let data = &parts[2..];
    let numbered = |data: &[&str]| -> Result<(Vec<String>, String), ParseError> {
        let (number, records) = data.split_last().ok_or(ParseError::Missing("message number"))?;
        Ok((records.iter().map(|r| r.to_string()).collect(), number.trim().to_string()))
    };
    Ok(match function {
        "Pong" => Message::Pong { location },
        "Ping" => Message::Ping { location },
        "AckPing" => Message::AckPing { location },
        "Store" => {
            let (records, message_number) = numbered(data)?;
            let records = records.iter().map(|r| parse_read_lite(r)).collect::<Result<_, _>>()?;
            Message::Store { location, records, message_number }
        }
        "Passing" => {
            let (records, message_number) = numbered(data)?;
            let records = records.iter().map(|r| parse_v2_passing(r)).collect::<Result<_, _>>()?;
            Message::Passing { location, records, message_number }
        }
        "Marker" => {
            let (records, message_number) = numbered(data)?;
            Message::Marker { location, markers: records.iter().map(|r| parse_marker(r)).collect(), message_number }
        }
        other => {
            Message::Other { location, function: other.to_string(), data: data.iter().map(|d| d.to_string()).collect() }
        }
    })
}

/// Server replies. Every reply ends in `@$` (no CRLF, as T&S servers do).
pub mod reply {
    use super::VERSION_2;

    pub fn ack_pong(server: &str, v2: bool) -> String {
        if v2 { format!("{server}@AckPong@{VERSION_2}@$") } else { format!("{server}@AckPong@$") }
    }
    pub fn ping(server: &str) -> String {
        format!("{server}@Ping@$")
    }
    pub fn ack_ping(server: &str) -> String {
        format!("{server}@AckPing@$")
    }
    pub fn ack_passing(server: &str, message_number: &str) -> String {
        format!("{server}@AckPassing@{message_number}@$")
    }
    pub fn ack_store(server: &str, message_number: &str) -> String {
        format!("{server}@AckStore@{message_number}@$")
    }
    pub fn ack_marker(server: &str, message_number: &str) -> String {
        format!("{server}@AckMarker@{message_number}@$")
    }
}

/// Client messages (emulator side: the emulator plays T&S).
pub mod client {
    use super::{ReadLite, V2Passing, format_read_lite, format_v2_passing};

    pub fn pong(location: &str) -> String {
        format!("{location}@Pong@$\r\n")
    }
    pub fn ack_ping(location: &str) -> String {
        format!("{location}@AckPing@$\r\n")
    }
    pub fn passing(location: &str, records: &[V2Passing], message_number: u64) -> String {
        let body: Vec<String> = records.iter().map(format_v2_passing).collect();
        format!("{location}@Passing@{}@{message_number}@$\r\n", body.join("@"))
    }
    pub fn store(location: &str, records: &[ReadLite], message_number: u64) -> String {
        let body: Vec<String> = records.iter().map(format_read_lite).collect();
        format!("{location}@Store@{}@{message_number}@$\r\n", body.join("@"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(h: u32, m: u32, s: u32, ms: u32) -> NaiveTime {
        NaiveTime::from_hms_milli_opt(h, m, s, ms).unwrap()
    }

    #[test]
    fn parses_production_read_lite_records() {
        let r = parse_read_lite("LZ6302115:37:40.704 5 0F  1000125030862").unwrap();
        assert_eq!(
            r,
            ReadLite {
                chip: "LZ63021".into(),
                time: t(15, 37, 40, 704),
                device: Some(5),
                reader: Some(0),
                antenna_or_hits: 15,
                lap: Some(1),
                sequence: Some(1),
                date: NaiveDate::from_ymd_opt(2025, 3, 8).unwrap(),
            }
        );
        let r = parse_read_lite("000000106:26:01.66011 01  1D6DD25041343").unwrap();
        assert_eq!((r.chip.as_str(), r.device, r.sequence), ("0000001", Some(11), Some(0xD6DD)));
    }

    #[test]
    fn accepts_blank_padded_times_from_the_manual() {
        // The manual's example with the double space it lost in print.
        let r = parse_read_lite("0RK9T6N 13:50:23.30 9323  1000009080387").unwrap();
        assert_eq!(r.time, t(13, 50, 23, 300));
        assert_eq!(r.date, NaiveDate::from_ymd_opt(2009, 8, 3).unwrap());
    }

    #[test]
    fn rejects_read_lite_with_a_bad_checksum() {
        assert!(parse_read_lite("LZ6302115:37:40.704 5 0F  1000125030863").is_err());
        assert!(parse_read_lite("LZ63021").is_err());
    }

    #[test]
    fn read_lite_round_trips() {
        let original = parse_read_lite("LZ6302115:37:40.704 5 0F  1000125030862").unwrap();
        assert_eq!(format_read_lite(&original), "LZ6302115:37:40.704 5 0F  1000125030862");
    }

    #[test]
    fn parses_the_manual_v2_passing_message() {
        let raw = "10KM@Passing@t=13:11:30.904|c=0000041|ct=UH|d=120606|l=13|dv=4|re=0|an=00001111|g=0|b=41|n=41@t=13:12:21.830|c=0000039|ct=UH|d=120606|l=30|dv=4|re=0|an=00001101|g=0|b=39|n=39@1016@";
        let Message::Passing { location, records, message_number } = parse_message(raw).unwrap() else {
            panic!("not a passing");
        };
        assert_eq!((location.as_str(), message_number.as_str(), records.len()), ("10KM", "1016", 2));
        let first = &records[0];
        assert_eq!(first.chip, "0000041");
        assert_eq!(first.time, t(13, 11, 30, 904));
        assert_eq!(first.date, NaiveDate::from_ymd_opt(2012, 6, 6));
        assert_eq!((first.lap, first.device, first.bib.as_deref()), (Some(13), Some(4), Some("41")));
    }

    #[test]
    fn treats_minus_one_as_absent() {
        let p = parse_v2_passing("c=GZ59052|ct=CX|t=13:59:56.452|d=230909|l=1|dv=7|re=0|an=-1|g=-1|n=GZ59052|b=-1")
            .unwrap();
        assert_eq!((p.bib, p.antenna, p.group), (None, None, None));
        assert_eq!(p.bib_text.as_deref(), Some("GZ59052"));
    }

    #[test]
    fn v2_passing_round_trips() {
        let p = parse_v2_passing("c=0000041|t=13:11:30.904|ct=UH|d=120606|l=13|dv=4|re=0|b=41|amd=-58").unwrap();
        assert_eq!(parse_v2_passing(&format_v2_passing(&p)).unwrap(), p);
    }

    #[test]
    fn parses_v1_store_and_control_messages() {
        let store = parse_message("Start@Store@LZ6302115:37:40.704 5 0F  1000125030862@1@").unwrap();
        assert!(matches!(store, Message::Store { ref records, ref message_number, .. }
            if records.len() == 1 && message_number == "1"));
        assert_eq!(parse_message("Start@Pong@").unwrap(), Message::Pong { location: "Start".into() });
        assert_eq!(parse_message("T&S@Ping@").unwrap(), Message::Ping { location: "T&S".into() });
        let info = parse_message("Start@AckGetInfo@PSD-0C0210@Unknown@Laptop-Hidde").unwrap();
        assert!(matches!(info, Message::Other { ref function, .. } if function == "AckGetInfo"));
    }

    #[test]
    fn parses_markers_of_both_versions() {
        let v2 = parse_message("Finish@Marker@t=11:03:40.347|mt=Gunshot|n=Gunshot 1@4@").unwrap();
        let Message::Marker { markers, message_number, .. } = v2 else { panic!() };
        assert_eq!((markers[0].marker_type.as_str(), message_number.as_str()), ("Gunshot", "4"));
        let v1 = parse_message("Start - Finish@Marker@2025-04-13 05:57:56.027|ext-gun|Extern gunshot@1@").unwrap();
        let Message::Marker { markers, .. } = v1 else { panic!() };
        assert_eq!(markers[0].marker_type, "ext-gun");
    }

    #[test]
    fn framer_drops_nul_and_crlf_and_handles_split_chunks() {
        let mut f = Framer::new();
        let mut out = f.push(b"Start@Pong@$\r\n\0\0\0MTB Split 4Km@Po");
        out.extend(f.push(b"ng@$\r\n"));
        assert_eq!(out, vec!["Start@Pong@", "MTB Split 4Km@Pong@"]);
        assert_eq!(f.pending(), 0);
    }

    #[test]
    fn replies_select_version_2() {
        assert_eq!(reply::ack_pong("Wodira", true), "Wodira@AckPong@Version2.1@$");
        assert_eq!(reply::ack_passing("Wodira", "1016"), "Wodira@AckPassing@1016@$");
    }
}
