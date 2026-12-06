//! RACE RESULT System Decoder TCP/IP protocol (text, `;`-separated, CRLF).
//!
//! Reference: RACE RESULT knowledge base article 19 "Decoder TCP/IP"
//! (<https://www.raceresult.com/en/support/kbexport2?id=19>).
//!
//! * The decoder listens on TCP **3601** (since protocol 1.5 it can also
//!   connect out to a configured host in "client mode").
//! * Every command and response line ends with CRLF.
//! * A passing record (protocol 1.6+), `[]` = may be empty:
//!
//! ```text
//! PassingNo;Bib/TranspCode;Date;Time;[EventID];Hits;MaxRSSI;InternalData;IsActive;
//! [Channel];[LoopID];[LoopOnly];[WakeupCounter];[Battery];[Temperature];[InternalActiveData];
//! BoxName;FileNumber;[MaxRSSIAntenna];BoxId
//! ```
//!
//! Field history: 1.0 PassingNo..Hits, 1.1 MaxRSSI/InternalData, 1.4 active
//! fields, 1.6 BoxName, 2.5 FileNumber, 2.6 MaxRSSIAntenna/BoxId. Pushed
//! passings are prefixed with `#P;`, pre-warnings with `#W;`.
//!
//! `Date` is `yyyy-MM-dd`; without GPS the decoder counts days from power-on
//! (`0000-00-00`, `0000-00-01`, ...). `Time` is `hh:mm:ss.kkk`, decoder local
//! wall clock.

use chrono::{NaiveDate, NaiveTime};

use crate::{ParseError, invalid};

/// TCP port of the decoder protocol.
pub const DEFAULT_PORT: u16 = 3601;
/// Line terminator on the wire.
pub const CRLF: &str = "\r\n";
/// Highest protocol version whose record layout this module knows.
pub const MAX_SUPPORTED_PROTOCOL: ProtocolVersion = ProtocolVersion { major: 2, minor: 6 };
pub const PUSH_PASSING_PREFIX: &str = "#P;";
pub const PUSH_PREWARN_PREFIX: &str = "#W;";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ProtocolVersion {
    pub major: u8,
    pub minor: u8,
}

impl ProtocolVersion {
    pub const fn new(major: u8, minor: u8) -> Self {
        Self { major, minor }
    }

    pub fn parse(value: &str) -> Option<Self> {
        let (major, minor) = value.trim().split_once('.')?;
        Some(Self { major: major.parse().ok()?, minor: minor.parse().ok()? })
    }

    /// Number of `;` fields of a passing record in this version.
    pub fn record_fields(self) -> usize {
        match (self.major, self.minor) {
            (1, 0) => 6,
            (1, 1..=3) => 8,
            (1, 4..=5) => 16,
            (1, _) | (2, 0..=4) => 17,
            (2, 5) => 18,
            _ => 20,
        }
    }
}

impl std::fmt::Display for ProtocolVersion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)
    }
}

/// `Date` column: a calendar date (GPS synced) or days since power-on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecoderDate {
    Calendar(NaiveDate),
    DaysSinceStart(u32),
}

impl DecoderDate {
    pub fn parse(value: &str) -> Result<Self, ParseError> {
        if let Some(rest) = value.strip_prefix("0000-") {
            // `0000-00-00` = day 0, `0000-00-01` = day 1 ... encoded as MM-dd.
            let (month, day) = rest.split_once('-').ok_or_else(|| invalid("date", value))?;
            let month: u32 = month.parse().map_err(|_| invalid("date", value))?;
            let day: u32 = day.parse().map_err(|_| invalid("date", value))?;
            return Ok(DecoderDate::DaysSinceStart(month * 100 + day));
        }
        NaiveDate::parse_from_str(value, "%Y-%m-%d").map(DecoderDate::Calendar).map_err(|_| invalid("date", value))
    }

    /// Resolves to a calendar date; `start` is the day the decoder was
    /// started (used only without GPS).
    pub fn resolve(self, start: NaiveDate) -> NaiveDate {
        match self {
            DecoderDate::Calendar(d) => d,
            DecoderDate::DaysSinceStart(n) => start + chrono::Days::new(n as u64),
        }
    }
}

impl std::fmt::Display for DecoderDate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DecoderDate::Calendar(d) => write!(f, "{}", d.format("%Y-%m-%d")),
            DecoderDate::DaysSinceStart(n) => write!(f, "0000-{:02}-{:02}", n / 100, n % 100),
        }
    }
}

/// One passing record.
#[derive(Debug, Clone, PartialEq)]
pub struct Passing {
    pub passing_no: u64,
    /// Bib (disposable tags) or transponder code (reusable/active tags).
    pub code: String,
    pub date: DecoderDate,
    pub time: NaiveTime,
    pub event_id: Option<String>,
    pub hits: Option<u32>,
    pub max_rssi: Option<f64>,
    pub internal_data: Option<String>,
    pub is_active: Option<bool>,
    pub channel: Option<u8>,
    pub loop_id: Option<u8>,
    pub loop_only: Option<bool>,
    pub wakeup_counter: Option<u32>,
    pub battery: Option<f64>,
    pub temperature: Option<f64>,
    pub internal_active_data: Option<String>,
    pub box_name: Option<String>,
    pub file_number: Option<u32>,
    pub max_rssi_antenna: Option<String>,
    pub box_id: Option<String>,
}

impl Passing {
    /// Heuristic used by RACE RESULT itself: disposable tags carry the bib
    /// (digits only); reusable and active tags carry an alphanumeric code.
    pub fn code_looks_like_bib(&self) -> bool {
        !self.code.is_empty() && self.code.bytes().all(|b| b.is_ascii_digit())
    }

    /// Antenna/loop that produced the passing, when known.
    pub fn antenna(&self) -> Option<String> {
        self.max_rssi_antenna.clone().or_else(|| self.loop_id.map(|l| l.to_string()))
    }

    /// Serialises the record as the decoder sends it for `version`
    /// (no prefix, no CRLF).
    pub fn to_line(&self, version: ProtocolVersion) -> String {
        fn opt<T: ToString>(v: &Option<T>) -> String {
            v.as_ref().map(ToString::to_string).unwrap_or_default()
        }
        fn flag(v: Option<bool>) -> String {
            v.map(|b| if b { "1" } else { "0" }.to_string()).unwrap_or_default()
        }
        let all = [
            self.passing_no.to_string(),
            self.code.clone(),
            self.date.to_string(),
            self.time.format("%H:%M:%S%.3f").to_string(),
            opt(&self.event_id),
            opt(&self.hits),
            self.max_rssi.map(|r| format!("{r:.6}")).unwrap_or_default(),
            opt(&self.internal_data),
            flag(self.is_active),
            opt(&self.channel),
            opt(&self.loop_id),
            flag(self.loop_only),
            opt(&self.wakeup_counter),
            self.battery.map(|b| format!("{b:.2}")).unwrap_or_default(),
            self.temperature.map(|t| format!("{t:.2}")).unwrap_or_default(),
            opt(&self.internal_active_data),
            opt(&self.box_name),
            opt(&self.file_number),
            opt(&self.max_rssi_antenna),
            opt(&self.box_id),
        ];
        all[..version.record_fields().min(all.len())].join(";")
    }

    /// Parses a record (without `#P;` prefix). Accepts any protocol version
    /// from 1.0 (6 fields) up; extra trailing fields are ignored.
    pub fn parse(line: &str) -> Result<Self, ParseError> {
        let line = line.trim_end_matches(['\r', '\n']);
        if line.trim().is_empty() {
            return Err(ParseError::Empty);
        }
        let mut f: Vec<&str> = line.split(';').collect();
        // KB 19's active example omits LoopOnly (16 fields ending in BoxName,
        // WakeupCounter where LoopOnly should be). Accept that layout too.
        if f.len() == 16 && !matches!(f[11].trim(), "" | "0" | "1") {
            f.insert(11, "");
        }
        if f.len() < 6 {
            return Err(ParseError::TooFewFields { expected: 6, got: f.len() });
        }
        let get = |i: usize| f.get(i).map(|v| v.trim()).filter(|v| !v.is_empty());
        fn num<T: std::str::FromStr>(field: &'static str, v: Option<&str>) -> Result<Option<T>, ParseError> {
            v.map(|v| v.parse::<T>().map_err(|_| invalid(field, v))).transpose()
        }
        fn boolean(field: &'static str, v: Option<&str>) -> Result<Option<bool>, ParseError> {
            match v {
                None => Ok(None),
                Some("1") => Ok(Some(true)),
                Some("0") => Ok(Some(false)),
                Some(other) => Err(invalid(field, other)),
            }
        }
        let passing_no = get(0)
            .ok_or(ParseError::Missing("passing number"))?
            .parse()
            .map_err(|_| invalid("passing number", f[0]))?;
        let code = get(1).ok_or(ParseError::Missing("bib/transponder code"))?.to_string();
        let date = DecoderDate::parse(get(2).ok_or(ParseError::Missing("date"))?)?;
        let raw_time = get(3).ok_or(ParseError::Missing("time"))?;
        let time = NaiveTime::parse_from_str(raw_time, "%H:%M:%S%.f").map_err(|_| invalid("time", raw_time))?;
        Ok(Passing {
            passing_no,
            code,
            date,
            time,
            event_id: get(4).map(String::from),
            hits: num("hits", get(5))?,
            max_rssi: num("max rssi", get(6))?,
            internal_data: get(7).map(String::from),
            is_active: boolean("is active", get(8))?,
            channel: num("channel", get(9))?,
            loop_id: num("loop id", get(10))?,
            loop_only: boolean("loop only", get(11))?,
            wakeup_counter: num("wakeup counter", get(12))?,
            battery: num("battery", get(13))?,
            temperature: num("temperature", get(14))?,
            internal_active_data: get(15).map(String::from),
            box_name: get(16).map(String::from),
            file_number: num("file number", get(17))?,
            max_rssi_antenna: get(18).map(String::from),
            box_id: get(19).map(String::from),
        })
    }
}

/// A line received from a decoder, classified.
#[derive(Debug, Clone, PartialEq)]
pub enum DecoderLine {
    /// `#P;<record>` (push mode).
    PushedPassing(Passing),
    /// Bare record (reply to `<n>` or `<s>:<c>`).
    Passing(Passing),
    /// `#W;<code>` pre-warning.
    Prewarn(String),
    /// `PASSINGS;<count>;<file>`.
    PassingsCount { count: u64, file_number: Option<u32> },
    /// `ONLY;<n>` / `ONLY <n>`: requested passing does not exist yet.
    Only(u64),
    /// `GETPROTOCOL;<cur>;<min>;<max>`.
    Protocol { current: ProtocolVersion, min: ProtocolVersion, max: ProtocolVersion },
    /// `GETMODE;OPERATION|TEST`.
    Mode { operation: bool },
    /// Blank line terminating a multi-line reply.
    EndOfReply,
    /// Any other command echo (`SETPUSHPASSINGS;1;0`, `PING;PONG`, ...).
    Reply { command: String, args: Vec<String> },
}

impl DecoderLine {
    pub fn parse(line: &str) -> Result<Self, ParseError> {
        let line = line.trim_end_matches(['\r', '\n']);
        if line.trim().is_empty() {
            return Ok(DecoderLine::EndOfReply);
        }
        if let Some(rest) = line.strip_prefix(PUSH_PASSING_PREFIX) {
            return Passing::parse(rest).map(DecoderLine::PushedPassing);
        }
        if let Some(rest) = line.strip_prefix(PUSH_PREWARN_PREFIX) {
            return Ok(DecoderLine::Prewarn(rest.trim().to_string()));
        }
        if line.as_bytes()[0].is_ascii_digit() {
            return Passing::parse(line).map(DecoderLine::Passing);
        }
        if let Some(rest) = line.strip_prefix("ONLY") {
            let n = rest.trim_start_matches([';', ' ']).trim();
            return n.parse().map(DecoderLine::Only).map_err(|_| invalid("ONLY count", n));
        }
        let mut parts = line.split(';');
        let command = parts.next().unwrap_or_default().trim().to_string();
        let args: Vec<String> = parts.map(|s| s.trim().to_string()).collect();
        match command.as_str() {
            "PASSINGS" => {
                let count = args.first().and_then(|c| c.parse().ok()).ok_or_else(|| invalid("PASSINGS count", line))?;
                let file_number = args.get(1).and_then(|f| f.parse().ok());
                Ok(DecoderLine::PassingsCount { count, file_number })
            }
            "GETPROTOCOL" if args.len() >= 3 => {
                let v = |i: usize| ProtocolVersion::parse(&args[i]).ok_or_else(|| invalid("protocol version", line));
                Ok(DecoderLine::Protocol { current: v(0)?, min: v(1)?, max: v(2)? })
            }
            "GETMODE" if !args.is_empty() => Ok(DecoderLine::Mode { operation: args[0] == "OPERATION" }),
            _ => Ok(DecoderLine::Reply { command, args }),
        }
    }
}

/// Commands a host sends to a decoder (subset used for reading passings).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    GetProtocol,
    SetProtocol(ProtocolVersion),
    GetMode,
    GetTime,
    StartOperation,
    StopOperation,
    /// `PASSINGS`: number of stored passings in the current file.
    Passings,
    /// `<n>`: one passing by number.
    Passing(u64),
    /// `<start>:<count>`: up to `count` passings starting at `start`.
    Range {
        start: u64,
        count: u64,
    },
    /// `SETPUSHPASSINGS;<enable>;<push existing>`.
    SetPushPassings {
        enable: bool,
        push_existing: bool,
    },
    Ping,
    /// Unknown/unsupported command, kept verbatim.
    Other(String),
}

impl Command {
    pub fn to_wire(&self) -> String {
        let body = match self {
            Command::GetProtocol => "GETPROTOCOL".to_string(),
            Command::SetProtocol(v) => format!("SETPROTOCOL;{v}"),
            Command::GetMode => "GETMODE".to_string(),
            Command::GetTime => "GETTIME".to_string(),
            Command::StartOperation => "STARTOPERATION".to_string(),
            Command::StopOperation => "STOPOPERATION".to_string(),
            Command::Passings => "PASSINGS".to_string(),
            Command::Passing(n) => n.to_string(),
            Command::Range { start, count } => format!("{start}:{count}"),
            Command::SetPushPassings { enable, push_existing } => {
                format!("SETPUSHPASSINGS;{};{}", u8::from(*enable), u8::from(*push_existing))
            }
            Command::Ping => "PING".to_string(),
            Command::Other(raw) => raw.clone(),
        };
        body + CRLF
    }

    /// Parses a command line as received by a decoder (used by the emulator).
    pub fn parse(line: &str) -> Self {
        let line = line.trim();
        let mut parts = line.split(';');
        let head = parts.next().unwrap_or_default();
        let args: Vec<&str> = parts.collect();
        let flag = |i: usize| args.get(i).map(|v| *v == "1");
        match head {
            "GETPROTOCOL" => Command::GetProtocol,
            "SETPROTOCOL" => args
                .first()
                .and_then(|v| ProtocolVersion::parse(v.trim_start_matches("<=")))
                .map(Command::SetProtocol)
                .unwrap_or_else(|| Command::Other(line.into())),
            "GETMODE" => Command::GetMode,
            "GETTIME" => Command::GetTime,
            "STARTOPERATION" => Command::StartOperation,
            "STOPOPERATION" => Command::StopOperation,
            "PASSINGS" => Command::Passings,
            "PING" => Command::Ping,
            "SETPUSHPASSINGS" => match (flag(0), flag(1)) {
                (Some(enable), Some(push_existing)) => Command::SetPushPassings { enable, push_existing },
                _ => Command::Other(line.into()),
            },
            _ => {
                if let Some((s, c)) = head.split_once(':') {
                    if let (Ok(start), Ok(count)) = (s.parse(), c.parse()) {
                        return Command::Range { start, count };
                    }
                } else if let Ok(n) = head.parse() {
                    return Command::Passing(n);
                }
                Command::Other(line.into())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Verbatim examples from RACE RESULT KB 19.
    const PASSIVE: &str = "1423;999;0000-00-00;12:30:45.492;888;4;-65.430000;c23fef;0;;;;;;;;D-4476";
    const ACTIVE: &str = "1;ZZZZZ52;0000-00-00;00:00:01.434;0;19;9;f2d3ef;1;0;0;10240;2.97;26.60;0;D-4476";
    const PUSHED: &str = "#P;1;592;0000-00-00;12:30:12.322;888;4;-52.778000;38cd1c;0;;;;;;;;D-4476";

    #[test]
    fn parses_documented_passive_record() {
        let p = Passing::parse(PASSIVE).unwrap();
        assert_eq!(p.passing_no, 1423);
        assert_eq!(p.code, "999");
        assert!(p.code_looks_like_bib());
        assert_eq!(p.date, DecoderDate::DaysSinceStart(0));
        assert_eq!(p.time, NaiveTime::from_hms_milli_opt(12, 30, 45, 492).unwrap());
        assert_eq!(p.event_id.as_deref(), Some("888"));
        assert_eq!(p.hits, Some(4));
        assert_eq!(p.max_rssi, Some(-65.43));
        assert_eq!(p.is_active, Some(false));
        assert_eq!(p.box_name.as_deref(), Some("D-4476"));
        assert_eq!(p.file_number, None);
    }

    #[test]
    fn parses_documented_active_record() {
        let p = Passing::parse(ACTIVE).unwrap();
        assert_eq!(p.code, "ZZZZZ52");
        assert!(!p.code_looks_like_bib());
        assert_eq!(p.is_active, Some(true));
        assert_eq!(p.channel, Some(0));
        assert_eq!(p.loop_only, None);
        assert_eq!(p.wakeup_counter, Some(10240));
        assert_eq!(p.battery, Some(2.97));
        assert_eq!(p.temperature, Some(26.6));
        assert_eq!(p.box_name.as_deref(), Some("D-4476"));
    }

    #[test]
    fn classifies_decoder_lines() {
        assert!(matches!(DecoderLine::parse(PUSHED).unwrap(), DecoderLine::PushedPassing(p) if p.code == "592"));
        assert!(matches!(DecoderLine::parse(PASSIVE).unwrap(), DecoderLine::Passing(_)));
        assert_eq!(
            DecoderLine::parse("PASSINGS;159;17\r\n").unwrap(),
            DecoderLine::PassingsCount { count: 159, file_number: Some(17) }
        );
        assert_eq!(DecoderLine::parse("#W;KCBKM93").unwrap(), DecoderLine::Prewarn("KCBKM93".into()));
        assert_eq!(DecoderLine::parse("\r\n").unwrap(), DecoderLine::EndOfReply);
        assert_eq!(DecoderLine::parse("ONLY 159").unwrap(), DecoderLine::Only(159));
        assert_eq!(
            DecoderLine::parse("GETPROTOCOL;1.1;1.0;1.1").unwrap(),
            DecoderLine::Protocol {
                current: ProtocolVersion::new(1, 1),
                min: ProtocolVersion::new(1, 0),
                max: ProtocolVersion::new(1, 1)
            }
        );
        assert_eq!(DecoderLine::parse("GETMODE;TEST").unwrap(), DecoderLine::Mode { operation: false });
        assert!(
            matches!(DecoderLine::parse("PING;PONG").unwrap(), DecoderLine::Reply { command, .. } if command == "PING")
        );
    }

    #[test]
    fn round_trips_every_protocol_layout() {
        let mut p = Passing::parse(PASSIVE).unwrap();
        p.date = DecoderDate::Calendar(NaiveDate::from_ymd_opt(2026, 12, 5).unwrap());
        p.file_number = Some(1);
        p.max_rssi_antenna = Some("2".into());
        p.box_id = Some("4476".into());
        let v26 = p.to_line(MAX_SUPPORTED_PROTOCOL);
        assert_eq!(v26, "1423;999;2026-12-05;12:30:45.492;888;4;-65.430000;c23fef;0;;;;;;;;D-4476;1;2;4476");
        assert_eq!(Passing::parse(&v26).unwrap(), p);
        assert_eq!(p.to_line(ProtocolVersion::new(1, 0)), "1423;999;2026-12-05;12:30:45.492;888;4");
        assert_eq!(p.antenna().as_deref(), Some("2"));
    }

    #[test]
    fn rejects_corrupt_records() {
        assert_eq!(Passing::parse("").unwrap_err(), ParseError::Empty);
        assert!(matches!(Passing::parse("12;999;2026-12-05").unwrap_err(), ParseError::TooFewFields { .. }));
        assert!(matches!(
            Passing::parse("x;999;2026-12-05;10:00:00.000;;1").unwrap_err(),
            ParseError::InvalidField { .. }
        ));
        assert!(matches!(
            Passing::parse("1;999;2026-13-05;10:00:00.000;;1").unwrap_err(),
            ParseError::InvalidField { field: "date", .. }
        ));
        assert!(matches!(
            Passing::parse("1;999;2026-12-05;25:00:00.000;;1").unwrap_err(),
            ParseError::InvalidField { field: "time", .. }
        ));
        assert!(matches!(Passing::parse("1;;2026-12-05;10:00:00.000;;1").unwrap_err(), ParseError::Missing(_)));
        assert!(matches!(
            Passing::parse("1;9;2026-12-05;10:00:00.000;;many").unwrap_err(),
            ParseError::InvalidField { field: "hits", .. }
        ));
    }

    #[test]
    fn days_since_start_dates() {
        let d = DecoderDate::parse("0000-00-01").unwrap();
        assert_eq!(d, DecoderDate::DaysSinceStart(1));
        assert_eq!(d.to_string(), "0000-00-01");
        assert_eq!(
            d.resolve(NaiveDate::from_ymd_opt(2026, 12, 5).unwrap()),
            NaiveDate::from_ymd_opt(2026, 12, 6).unwrap()
        );
    }

    #[test]
    fn parses_commands() {
        assert_eq!(
            Command::parse("SETPUSHPASSINGS;1;0"),
            Command::SetPushPassings { enable: true, push_existing: false }
        );
        assert_eq!(Command::parse("1:3"), Command::Range { start: 1, count: 3 });
        assert_eq!(Command::parse("1423"), Command::Passing(1423));
        assert_eq!(Command::parse("SETPROTOCOL;<=2.6"), Command::SetProtocol(ProtocolVersion::new(2, 6)));
        assert_eq!(Command::Range { start: 5, count: 10 }.to_wire(), "5:10\r\n");
        assert!(matches!(Command::parse("GETCONFIG;X"), Command::Other(_)));
    }
}
