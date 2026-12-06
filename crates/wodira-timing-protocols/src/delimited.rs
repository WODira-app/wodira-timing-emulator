//! Configurable delimited text rows (CSV, TSV, `|` or `;` separated).
//!
//! Covers simple tabular exports from timing software and readers that are not
//! served by a dedicated profile: the operator picks the separator, whether the
//! first line is a header, and which column holds the bib/chip, the time, the
//! antenna and the RSSI.

use chrono::{DateTime, NaiveDateTime, NaiveTime, TimeZone, Utc};
use serde::{Deserialize, Serialize};

use crate::{ParseError, invalid, split_delimited};

/// Where a value lives in a row: zero-based index or header name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ColumnRef {
    Index(usize),
    Name(String),
}

/// How the time column is written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TimestampFormat {
    /// `2026-12-05T10:15:23.418Z` or with offset.
    Rfc3339,
    /// Milliseconds since the Unix epoch.
    UnixMillis,
    /// Seconds since the Unix epoch, fractional part allowed.
    UnixSeconds,
    /// Wall-clock date and time without zone, `chrono` strftime pattern
    /// (e.g. `%Y-%m-%d %H:%M:%S%.f`). The caller applies the source time zone.
    LocalDateTime { pattern: String },
    /// Time of day only (e.g. `%H:%M:%S%.f`). The caller applies the race date
    /// and time zone.
    TimeOfDay { pattern: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DelimitedConfig {
    /// One of `,` `;` `|` `\t` (any char is accepted).
    pub separator: char,
    /// First non-empty line is a header row.
    #[serde(default)]
    pub has_header: bool,
    #[serde(default)]
    pub bib: Option<ColumnRef>,
    #[serde(default)]
    pub tag: Option<ColumnRef>,
    pub timestamp: ColumnRef,
    pub timestamp_format: TimestampFormat,
    #[serde(default)]
    pub antenna: Option<ColumnRef>,
    #[serde(default)]
    pub rssi: Option<ColumnRef>,
}

impl DelimitedConfig {
    /// The CSV layout written by the emulator's `csv` output:
    /// `bib,tag,timestamp,antenna,rssi_dbm` with RFC 3339 UTC timestamps.
    pub fn standard_csv() -> Self {
        Self {
            separator: ',',
            has_header: true,
            bib: Some(ColumnRef::Name("bib".into())),
            tag: Some(ColumnRef::Name("tag".into())),
            timestamp: ColumnRef::Name("timestamp".into()),
            timestamp_format: TimestampFormat::Rfc3339,
            antenna: Some(ColumnRef::Name("antenna".into())),
            rssi: Some(ColumnRef::Name("rssi_dbm".into())),
        }
    }

    pub const STANDARD_CSV_HEADER: &'static str = "bib,tag,timestamp,antenna,rssi_dbm";
}

/// A timestamp as written in the source, before zone resolution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RawTimestamp {
    Utc(DateTime<Utc>),
    Local(NaiveDateTime),
    TimeOfDay(NaiveTime),
}

impl RawTimestamp {
    /// Resolves to UTC using the source zone and, for time-of-day values, the
    /// race date. Ambiguous local times (DST fold) take the earliest instant.
    pub fn resolve<Tz: TimeZone>(&self, zone: &Tz, race_date: chrono::NaiveDate) -> Option<DateTime<Utc>> {
        let local = match *self {
            RawTimestamp::Utc(t) => return Some(t),
            RawTimestamp::Local(t) => t,
            RawTimestamp::TimeOfDay(t) => race_date.and_time(t),
        };
        zone.from_local_datetime(&local).earliest().map(|t| t.with_timezone(&Utc))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DelimitedRecord {
    pub bib: Option<String>,
    pub tag: Option<String>,
    pub timestamp: RawTimestamp,
    pub antenna: Option<String>,
    pub rssi_dbm: Option<f64>,
}

/// Outcome of feeding one line to a [`DelimitedParser`].
#[derive(Debug, Clone, PartialEq)]
pub enum LineOutcome {
    Record(DelimitedRecord),
    /// Header row consumed (or blank line skipped).
    Skipped,
}

/// Stateful parser: remembers the header once seen.
#[derive(Debug, Clone)]
pub struct DelimitedParser {
    config: DelimitedConfig,
    header: Option<Vec<String>>,
}

impl DelimitedParser {
    pub fn new(config: DelimitedConfig) -> Self {
        Self { config, header: None }
    }

    /// Restores a parser that already consumed the header (e.g. resuming a
    /// tailed file from a saved offset).
    pub fn with_header(config: DelimitedConfig, header_line: &str) -> Self {
        let header = split_delimited(header_line.trim_end_matches(['\r', '\n']), config.separator)
            .into_iter()
            .map(|h| h.trim().to_ascii_lowercase())
            .collect();
        Self { config, header: Some(header) }
    }

    pub fn config(&self) -> &DelimitedConfig {
        &self.config
    }

    pub fn needs_header(&self) -> bool {
        self.config.has_header && self.header.is_none()
    }

    pub fn parse_line(&mut self, line: &str) -> Result<LineOutcome, ParseError> {
        let line = line.trim_end_matches(['\r', '\n']);
        if line.trim().is_empty() {
            return Ok(LineOutcome::Skipped);
        }
        let fields = split_delimited(line, self.config.separator);
        if self.needs_header() {
            self.header = Some(fields.iter().map(|h| h.trim().to_ascii_lowercase()).collect());
            return Ok(LineOutcome::Skipped);
        }
        let get = |col: &Option<ColumnRef>| -> Result<Option<String>, ParseError> {
            match col {
                None => Ok(None),
                Some(c) => Ok(self.field(&fields, c)?.map(str::trim).filter(|v| !v.is_empty()).map(String::from)),
            }
        };
        let bib = get(&self.config.bib)?;
        let tag = get(&self.config.tag)?;
        if bib.is_none() && tag.is_none() {
            return Err(ParseError::Missing("bib or tag"));
        }
        let raw_time = self
            .field(&fields, &self.config.timestamp)?
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .ok_or(ParseError::Missing("timestamp"))?;
        let timestamp = parse_timestamp(raw_time, &self.config.timestamp_format)?;
        let antenna = get(&self.config.antenna)?;
        let rssi_dbm = match get(&self.config.rssi)? {
            None => None,
            Some(v) => Some(v.replace(',', ".").parse::<f64>().map_err(|_| invalid("rssi", v))?),
        };
        Ok(LineOutcome::Record(DelimitedRecord { bib, tag, timestamp, antenna, rssi_dbm }))
    }

    fn field<'a>(&self, fields: &'a [String], col: &ColumnRef) -> Result<Option<&'a str>, ParseError> {
        let index = match col {
            ColumnRef::Index(i) => *i,
            ColumnRef::Name(name) => {
                let header = self.header.as_ref().ok_or(ParseError::Missing("header row"))?;
                let wanted = name.to_ascii_lowercase();
                match header.iter().position(|h| *h == wanted) {
                    Some(i) => i,
                    None => return Err(ParseError::Missing("named column in header")),
                }
            }
        };
        Ok(fields.get(index).map(String::as_str))
    }
}

pub fn parse_timestamp(value: &str, format: &TimestampFormat) -> Result<RawTimestamp, ParseError> {
    let bad = || invalid("timestamp", value);
    match format {
        TimestampFormat::Rfc3339 => {
            DateTime::parse_from_rfc3339(value).map(|t| RawTimestamp::Utc(t.with_timezone(&Utc))).map_err(|_| bad())
        }
        TimestampFormat::UnixMillis => {
            let ms: i64 = value.parse().map_err(|_| bad())?;
            DateTime::from_timestamp_millis(ms).map(RawTimestamp::Utc).ok_or_else(bad)
        }
        TimestampFormat::UnixSeconds => {
            let secs: f64 = value.parse().map_err(|_| bad())?;
            if !secs.is_finite() {
                return Err(bad());
            }
            DateTime::from_timestamp_millis((secs * 1000.0).round() as i64).map(RawTimestamp::Utc).ok_or_else(bad)
        }
        TimestampFormat::LocalDateTime { pattern } => {
            NaiveDateTime::parse_from_str(value, pattern).map(RawTimestamp::Local).map_err(|_| bad())
        }
        TimestampFormat::TimeOfDay { pattern } => {
            NaiveTime::parse_from_str(value, pattern).map(RawTimestamp::TimeOfDay).map_err(|_| bad())
        }
    }
}

/// Formats one row of the emulator's standard CSV layout.
pub fn format_standard_csv(
    bib: Option<&str>,
    tag: Option<&str>,
    timestamp: DateTime<Utc>,
    antenna: Option<&str>,
    rssi_dbm: Option<f64>,
) -> String {
    format!(
        "{},{},{},{},{}",
        bib.unwrap_or(""),
        tag.unwrap_or(""),
        timestamp.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        antenna.unwrap_or(""),
        rssi_dbm.map(|r| format!("{r:.1}")).unwrap_or_default(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    #[test]
    fn standard_csv_round_trip() {
        let mut parser = DelimitedParser::new(DelimitedConfig::standard_csv());
        assert_eq!(parser.parse_line(DelimitedConfig::STANDARD_CSV_HEADER).unwrap(), LineOutcome::Skipped);
        let t = Utc.with_ymd_and_hms(2026, 12, 5, 10, 15, 23).unwrap() + chrono::Duration::milliseconds(418);
        let line = format_standard_csv(Some("1042"), None, t, Some("1"), Some(-54.0));
        assert_eq!(line, "1042,,2026-12-05T10:15:23.418Z,1,-54.0");
        let LineOutcome::Record(rec) = parser.parse_line(&line).unwrap() else { panic!() };
        assert_eq!(rec.bib.as_deref(), Some("1042"));
        assert_eq!(rec.tag, None);
        assert_eq!(rec.timestamp, RawTimestamp::Utc(t));
        assert_eq!(rec.rssi_dbm, Some(-54.0));
    }

    #[test]
    fn index_columns_with_local_time() {
        let config = DelimitedConfig {
            separator: '|',
            has_header: false,
            bib: Some(ColumnRef::Index(0)),
            tag: None,
            timestamp: ColumnRef::Index(1),
            timestamp_format: TimestampFormat::TimeOfDay { pattern: "%H:%M:%S%.f".into() },
            antenna: None,
            rssi: None,
        };
        let mut parser = DelimitedParser::new(config);
        let LineOutcome::Record(rec) = parser.parse_line("77|09:00:01.250\r\n").unwrap() else { panic!() };
        let utc = rec
            .timestamp
            .resolve(&chrono::FixedOffset::east_opt(3600).unwrap(), NaiveDate::from_ymd_opt(2026, 12, 5).unwrap())
            .unwrap();
        assert_eq!(utc.to_rfc3339_opts(chrono::SecondsFormat::Millis, true), "2026-12-05T08:00:01.250Z");
    }

    #[test]
    fn rejects_corrupt_rows() {
        let mut parser = DelimitedParser::new(DelimitedConfig::standard_csv());
        parser.parse_line(DelimitedConfig::STANDARD_CSV_HEADER).unwrap();
        assert_eq!(parser.parse_line(",,2026-12-05T10:00:00Z,,").unwrap_err(), ParseError::Missing("bib or tag"));
        assert!(matches!(
            parser.parse_line("12,,not-a-date,,").unwrap_err(),
            ParseError::InvalidField { field: "timestamp", .. }
        ));
        assert!(matches!(
            parser.parse_line("12,,2026-12-05T10:00:00Z,1,loud").unwrap_err(),
            ParseError::InvalidField { field: "rssi", .. }
        ));
        assert_eq!(parser.parse_line("   ").unwrap(), LineOutcome::Skipped);
    }

    #[test]
    fn named_columns_need_a_header() {
        let mut config = DelimitedConfig::standard_csv();
        config.has_header = false;
        let mut parser = DelimitedParser::new(config);
        assert_eq!(parser.parse_line("1,,2026-12-05T10:00:00Z,,").unwrap_err(), ParseError::Missing("header row"));
    }
}
