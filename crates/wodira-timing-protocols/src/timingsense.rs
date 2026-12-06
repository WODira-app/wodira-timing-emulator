//! timingsense TSConnector "Socket export", format **TsV1** (the reads that
//! end up in Copérnico).
//!
//! Reference: timingsense help centre, *Socket Export Guide*.
//!
//! * TSConnector is the **TCP server** in TsV1; clients connect and receive
//!   JSON arrays, each terminated by a carriage return (`\r`):
//!
//! ```text
//! [{"Chip":123456,"Moment":"2026-04-22T10:15:42.1234567Z","TimingPoint":"Finish","Type":2,"Antenna":2,"Source":"Reader-01"}]
//! ```
//!
//! * `Type`: `0` wave/gun, `1` first seen, `2` best seen (recommended for
//!   official results).
//! * "TsV1 and TsV2 use local time by default": a `Moment` without offset is
//!   the TSConnector computer's wall clock.
//!
//! TsV2 (alphanumeric tags, RSSI, EPC) is not publicly specified; unknown
//! fields are ignored and alphanumeric `Chip` values are accepted.

use chrono::{DateTime, NaiveDateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ParseError;

/// Frame terminator on the wire.
pub const FRAME_END: char = '\r';

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadType {
    Gun,
    FirstSeen,
    BestSeen,
    Other(i64),
}

impl ReadType {
    pub fn from_code(code: i64) -> Self {
        match code {
            0 => ReadType::Gun,
            1 => ReadType::FirstSeen,
            2 => ReadType::BestSeen,
            n => ReadType::Other(n),
        }
    }

    pub fn code(self) -> i64 {
        match self {
            ReadType::Gun => 0,
            ReadType::FirstSeen => 1,
            ReadType::BestSeen => 2,
            ReadType::Other(n) => n,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Moment {
    Utc(DateTime<Utc>),
    /// No offset: TSConnector local time.
    Local(NaiveDateTime),
}

#[derive(Debug, Clone, PartialEq)]
pub struct TsRead {
    pub chip: String,
    pub moment: Moment,
    pub timing_point: Option<String>,
    pub read_type: ReadType,
    pub antenna: Option<String>,
    pub source: Option<String>,
    /// TsV2 only (field name unconfirmed: `Rssi`).
    pub rssi: Option<f64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Raw {
    chip: Value,
    moment: String,
    #[serde(default)]
    timing_point: Option<String>,
    #[serde(rename = "Type", default)]
    read_type: Option<i64>,
    #[serde(default)]
    antenna: Option<Value>,
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    rssi: Option<f64>,
    #[serde(default, rename = "UtcMoment")]
    utc_moment: Option<String>,
}

fn scalar(value: &Value) -> Option<String> {
    match value {
        Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

pub fn parse_moment(value: &str) -> Result<Moment, ParseError> {
    let value = value.trim();
    if let Ok(t) = DateTime::parse_from_rfc3339(value) {
        return Ok(Moment::Utc(t.with_timezone(&Utc)));
    }
    NaiveDateTime::parse_from_str(value, "%Y-%m-%dT%H:%M:%S%.f")
        .map(Moment::Local)
        .map_err(|_| crate::invalid("Moment", value))
}

/// Parses one `\r`-terminated frame (a JSON array of reads).
pub fn parse_frame(frame: &str) -> Result<Vec<TsRead>, ParseError> {
    let frame = frame.trim_matches(|c: char| c.is_whitespace() || c == '\0');
    if frame.is_empty() {
        return Err(ParseError::Empty);
    }
    let raws: Vec<Raw> = serde_json::from_str(frame).map_err(|e| ParseError::Json(e.to_string()))?;
    raws.into_iter()
        .map(|raw| {
            // TsV2 carries the UTC instant separately; prefer it.
            let moment = match raw.utc_moment.as_deref().map(parse_moment) {
                Some(Ok(m @ Moment::Utc(_))) => m,
                _ => parse_moment(&raw.moment)?,
            };
            Ok(TsRead {
                chip: scalar(&raw.chip).ok_or(ParseError::Missing("Chip"))?,
                moment,
                timing_point: raw.timing_point.filter(|t| !t.trim().is_empty()),
                read_type: ReadType::from_code(raw.read_type.unwrap_or(2)),
                antenna: raw.antenna.as_ref().and_then(scalar),
                source: raw.source.filter(|s| !s.trim().is_empty()),
                rssi: raw.rssi,
            })
        })
        .collect()
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct Out<'a> {
    chip: Value,
    moment: String,
    timing_point: &'a str,
    #[serde(rename = "Type")]
    read_type: i64,
    antenna: Value,
    source: &'a str,
}

fn seven_digits(t: NaiveDateTime) -> String {
    use chrono::Timelike;
    format!("{}.{:07}", t.format("%Y-%m-%dT%H:%M:%S"), t.nanosecond() % 1_000_000_000 / 100)
}

/// Emits a TsV1 frame including the `\r` terminator (emulator side).
pub fn format_frame(reads: &[TsRead]) -> String {
    let out: Vec<Out> = reads
        .iter()
        .map(|r| Out {
            chip: r.chip.parse::<u64>().map(Value::from).unwrap_or_else(|_| Value::from(r.chip.clone())),
            // .NET "o" style: 7 fractional digits.
            moment: match r.moment {
                Moment::Utc(t) => format!("{}Z", seven_digits(t.naive_utc())),
                Moment::Local(t) => seven_digits(t),
            },
            timing_point: r.timing_point.as_deref().unwrap_or(""),
            read_type: r.read_type.code(),
            antenna: r
                .antenna
                .as_deref()
                .map(|a| a.parse::<u64>().map(Value::from).unwrap_or_else(|_| Value::from(a)))
                .unwrap_or(Value::Null),
            source: r.source.as_deref().unwrap_or(""),
        })
        .collect();
    format!("{}{FRAME_END}", serde_json::to_string(&out).unwrap_or_else(|_| "[]".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn parses_the_guide_example() {
        let reads = parse_frame(
            "[{\"Chip\":123456,\"Moment\":\"2026-04-22T10:15:42.1234567Z\",\"TimingPoint\":\"Finish\",\"Type\":2,\"Antenna\":2,\"Source\":\"Reader-01\"}]\r",
        )
        .unwrap();
        assert_eq!(reads.len(), 1);
        let r = &reads[0];
        assert_eq!(r.chip, "123456");
        assert_eq!(
            r.moment,
            Moment::Utc(
                Utc.with_ymd_and_hms(2026, 4, 22, 10, 15, 42).unwrap() + chrono::Duration::nanoseconds(123_456_700)
            )
        );
        assert_eq!(r.timing_point.as_deref(), Some("Finish"));
        assert_eq!(r.read_type, ReadType::BestSeen);
        assert_eq!((r.antenna.as_deref(), r.source.as_deref()), (Some("2"), Some("Reader-01")));
    }

    #[test]
    fn keeps_local_moments_local() {
        let reads = parse_frame(r#"[{"Chip":"A1B2","Moment":"2026-04-22T12:15:42.5","Type":1}]"#).unwrap();
        assert!(matches!(reads[0].moment, Moment::Local(_)));
        assert_eq!(reads[0].read_type, ReadType::FirstSeen);
    }

    #[test]
    fn prefers_the_tsv2_utc_moment() {
        let reads = parse_frame(
            r#"[{"Chip":"E28011","Moment":"2026-04-22T12:15:42.5","UtcMoment":"2026-04-22T10:15:42.5Z","Type":2,"Rssi":-61.5}]"#,
        )
        .unwrap();
        assert!(matches!(reads[0].moment, Moment::Utc(_)));
        assert_eq!(reads[0].rssi, Some(-61.5));
    }

    #[test]
    fn rejects_broken_frames() {
        assert!(parse_frame("[{\"Moment\":\"2026-04-22T10:15:42Z\"}]").is_err());
        assert!(parse_frame("[{").is_err());
        assert_eq!(parse_frame("\r"), Err(ParseError::Empty));
    }

    #[test]
    fn formatting_round_trips() {
        let original = parse_frame(
            "[{\"Chip\":123456,\"Moment\":\"2026-04-22T10:15:42.1234567Z\",\"TimingPoint\":\"Finish\",\"Type\":2,\"Antenna\":2,\"Source\":\"Reader-01\"}]",
        )
        .unwrap();
        let wire = format_frame(&original);
        assert!(wire.ends_with('\r'));
        assert_eq!(parse_frame(&wire).unwrap(), original);
    }
}
