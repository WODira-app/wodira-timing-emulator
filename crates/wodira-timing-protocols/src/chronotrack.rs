//! ChronoTrack Socket Protocol 1 (CTP01).
//!
//! Reference: *Chronotrack Socket Protocol 1 – rev 7* (official spec).
//! Everything here follows that document unless a comment says otherwise.
//!
//! * The ChronoTrack software is the **TCP client**; third-party software
//!   implements the **server** (default port **61611**).
//! * Lines end with CRLF; fields are separated by `~`.
//! * Client greeting: `<program>~<version>~CTP01`. The server answers
//!   `<program>~<version>~<n>` followed by `n` `<request>=<value>` lines
//!   (stream mode, time format, gun times…).
//! * Push mode: `start[~<location>[~<sequence>]]` / `stop[~<location>]`.
//!   Pull mode: `getdata~<max>[~<location>[~<sequence>]]` →
//!   `ack~getdata~<n>` + `n` observation lines.
//! * `CT01_33` observation: `format~sequence~location~tag~time~gator~reader~lap`.
//!   `guntime` / `newlocation` in the tag field mark gun times and new
//!   locations.
//!
//! **Not in the spec we had:** the CTFF01 text-file format document (which
//! names the CT01_33 fields) was not available. The field names used here are
//! exactly those the socket spec gives in its examples; nothing else is
//! inferred about them. Whether `start~<loc>~<seq>` includes `<seq>` itself
//! is not stated; the emulator treats it as inclusive and the agent filters
//! what it already has, so both readings are safe.

use chrono::{DateTime, NaiveDateTime, NaiveTime, Timelike, Utc};
use serde::{Deserialize, Serialize};

use crate::{ParseError, invalid};

/// Port the third-party server listens on by default.
pub const DEFAULT_PORT: u16 = 61611;
/// Protocol token of the client greeting.
pub const PROTOCOL_VERSION: &str = "CTP01";
/// The tag event format this module parses (and the spec's default).
pub const TAG_EVENT_FORMAT: &str = "CT01_33";
pub const CRLF: &str = "\r\n";
pub const SEPARATOR: char = '~';
/// Tag code of a gun time observation.
pub const GUNTIME_TAG: &str = "guntime";
/// Tag code of a new-location observation.
pub const NEWLOCATION_TAG: &str = "newlocation";

fn fields(line: &str) -> Vec<&str> {
    line.trim_end_matches(['\r', '\n']).split(SEPARATOR).collect()
}

/// `<program-name>~<program-version>~<protocol-version>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientGreeting {
    pub program: String,
    pub version: String,
    pub protocol: String,
}

impl ClientGreeting {
    pub fn new(program: &str, version: &str) -> Self {
        Self { program: program.into(), version: version.into(), protocol: PROTOCOL_VERSION.into() }
    }

    pub fn parse(line: &str) -> Result<Self, ParseError> {
        let f = fields(line);
        if f.len() < 3 {
            return Err(ParseError::TooFewFields { expected: 3, got: f.len() });
        }
        Ok(Self { program: f[0].into(), version: f[1].into(), protocol: f[2].trim().into() })
    }

    pub fn to_line(&self) -> String {
        format!("{}~{}~{}{CRLF}", self.program, self.version, self.protocol)
    }
}

/// `<program-name>~<program-version>~<number of request lines>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerHeader {
    pub program: String,
    pub version: String,
    pub request_count: usize,
}

impl ServerHeader {
    pub fn parse(line: &str) -> Result<Self, ParseError> {
        let f = fields(line);
        if f.len() < 3 {
            return Err(ParseError::TooFewFields { expected: 3, got: f.len() });
        }
        let request_count = f[2].trim().parse().map_err(|_| invalid("request count", f[2]))?;
        Ok(Self { program: f[0].into(), version: f[1].into(), request_count })
    }

    pub fn to_line(&self) -> String {
        format!("{}~{}~{}{CRLF}", self.program, self.version, self.request_count)
    }
}

macro_rules! wire_enum {
    ($(#[$m:meta])* $name:ident { $($variant:ident => $wire:literal),+ $(,)? } default $default:ident) => {
        $(#[$m])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
        pub enum $name {
            $(
                #[serde(rename = $wire)]
                $variant,
            )+
        }

        impl $name {
            pub fn as_str(self) -> &'static str {
                match self { $($name::$variant => $wire,)+ }
            }

            pub fn parse(value: &str) -> Option<Self> {
                match value.trim() { $($wire => Some($name::$variant),)+ _ => None }
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.as_str())
            }
        }

        impl Default for $name {
            fn default() -> Self {
                $name::$default
            }
        }
    };
}

wire_enum!(
    /// `location=`: one location per connection or several (default multi).
    LocationMode { Single => "single", Multi => "multi" } default Multi
);
wire_enum!(
    /// `stream-mode=`: the client pushes after `start`, or the server pulls
    /// with `getdata` (spec default: pull).
    StreamMode { Push => "push", Pull => "pull" } default Pull
);
wire_enum!(
    /// `authentication=` (default none).
    Authentication {
        None => "none",
        Plaintext => "plaintext",
        HmacSha1 => "hmac-sha1",
        HmacMd5 => "hmac-md5",
        SeedSha1 => "seed-sha1",
        SeedMd5 => "seed-md5",
    } default None
);
wire_enum!(
    /// `time-format=` (default normal).
    TimeFormat { Normal => "normal", Iso => "iso", Unix => "unix", Msecs => "msecs" } default Normal
);

/// One `<request>=<value>` line the server sends after its header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    Location(LocationMode),
    GunTimes(bool),
    NewLocations(bool),
    Authentication(Authentication),
    AuthenticationSeed(String),
    StreamMode(StreamMode),
    TagEventFormat(String),
    PushModeAck(bool),
    TimeFormat(TimeFormat),
    ConnectionId(bool),
}

impl std::fmt::Display for Request {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Request::Location(v) => write!(f, "location={v}"),
            Request::GunTimes(v) => write!(f, "guntimes={v}"),
            Request::NewLocations(v) => write!(f, "newlocations={v}"),
            Request::Authentication(v) => write!(f, "authentication={v}"),
            Request::AuthenticationSeed(v) => write!(f, "authentication-seed={v}"),
            Request::StreamMode(v) => write!(f, "stream-mode={v}"),
            Request::TagEventFormat(v) => write!(f, "tagevent-format={v}"),
            Request::PushModeAck(v) => write!(f, "pushmode-ack={v}"),
            Request::TimeFormat(v) => write!(f, "time-format={v}"),
            Request::ConnectionId(v) => write!(f, "connection-id={v}"),
        }
    }
}

/// Server header + request lines, ready to write.
pub fn server_handshake(program: &str, version: &str, requests: &[Request]) -> String {
    let mut out =
        ServerHeader { program: program.into(), version: version.into(), request_count: requests.len() }.to_line();
    for r in requests {
        out.push_str(&format!("{r}{CRLF}"));
    }
    out
}

/// Connection settings negotiated by the server's requests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub location: LocationMode,
    pub guntimes: bool,
    pub newlocations: bool,
    pub authentication: Authentication,
    pub authentication_seed: Option<String>,
    pub stream_mode: StreamMode,
    pub tagevent_format: String,
    pub pushmode_ack: bool,
    pub time_format: TimeFormat,
    /// Default not given by the spec; assumed `false`.
    pub connection_id: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            location: LocationMode::Multi,
            guntimes: false,
            newlocations: false,
            authentication: Authentication::None,
            authentication_seed: None,
            stream_mode: StreamMode::Pull,
            tagevent_format: TAG_EVENT_FORMAT.into(),
            pushmode_ack: false,
            time_format: TimeFormat::Normal,
            connection_id: false,
        }
    }
}

fn parse_bool(field: &'static str, value: &str) -> Result<bool, ParseError> {
    match value.trim() {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(invalid(field, value)),
    }
}

impl Settings {
    /// Applies one `<request>=<value>` line. `Ok(false)` for an unknown
    /// request (ignored, so newer servers still work).
    pub fn apply_request(&mut self, line: &str) -> Result<bool, ParseError> {
        let line = line.trim_end_matches(['\r', '\n']);
        let (key, value) = line.split_once('=').ok_or_else(|| invalid("request", line))?;
        let bad = |field: &'static str| invalid(field, value);
        match key.trim() {
            "location" => self.location = LocationMode::parse(value).ok_or_else(|| bad("location"))?,
            "guntimes" => self.guntimes = parse_bool("guntimes", value)?,
            "newlocations" => self.newlocations = parse_bool("newlocations", value)?,
            "authentication" => {
                self.authentication = Authentication::parse(value).ok_or_else(|| bad("authentication"))?
            }
            "authentication-seed" => self.authentication_seed = Some(value.to_string()),
            "stream-mode" => self.stream_mode = StreamMode::parse(value).ok_or_else(|| bad("stream-mode"))?,
            "tagevent-format" => self.tagevent_format = value.trim().to_string(),
            "pushmode-ack" => self.pushmode_ack = parse_bool("pushmode-ack", value)?,
            "time-format" => self.time_format = TimeFormat::parse(value).ok_or_else(|| bad("time-format"))?,
            "connection-id" => self.connection_id = parse_bool("connection-id", value)?,
            _ => return Ok(false),
        }
        Ok(true)
    }
}

/// A command the server sends to the client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerCommand {
    GetEventInfo,
    Ping,
    GetLocations,
    GetConnectionId,
    /// Push mode: no location = every location available now; no sequence
    /// = from the first observation.
    Start {
        location: Option<String>,
        sequence: Option<u64>,
    },
    Stop {
        location: Option<String>,
    },
    /// Pull mode.
    GetData {
        max_items: u32,
        location: Option<String>,
        sequence: Option<u64>,
    },
    Other {
        command: String,
        args: Vec<String>,
    },
}

impl ServerCommand {
    pub fn parse(line: &str) -> Self {
        let f = fields(line);
        let arg = |i: usize| f.get(i).map(|s| s.to_string()).filter(|s| !s.is_empty());
        let seq = |i: usize| f.get(i).and_then(|s| s.trim().parse::<u64>().ok());
        let other =
            || ServerCommand::Other { command: f[0].to_string(), args: f[1..].iter().map(|s| s.to_string()).collect() };
        match f[0].trim() {
            "geteventinfo" => ServerCommand::GetEventInfo,
            "ping" => ServerCommand::Ping,
            "getlocations" => ServerCommand::GetLocations,
            "getconnectionid" => ServerCommand::GetConnectionId,
            "start" => {
                if f.get(2).is_some_and(|s| !s.is_empty()) && seq(2).is_none() {
                    return other();
                }
                ServerCommand::Start { location: arg(1), sequence: seq(2) }
            }
            "stop" => ServerCommand::Stop { location: arg(1) },
            "getdata" => {
                let Some(max_items) = f.get(1).and_then(|s| s.trim().parse::<u32>().ok()) else {
                    return other();
                };
                if f.get(3).is_some_and(|s| !s.is_empty()) && seq(3).is_none() {
                    return other();
                }
                ServerCommand::GetData { max_items, location: arg(2), sequence: seq(3) }
            }
            _ => other(),
        }
    }

    /// Name used in `ack~<command>` / `err~<command>`.
    pub fn name(&self) -> &str {
        match self {
            ServerCommand::GetEventInfo => "geteventinfo",
            ServerCommand::Ping => "ping",
            ServerCommand::GetLocations => "getlocations",
            ServerCommand::GetConnectionId => "getconnectionid",
            ServerCommand::Start { .. } => "start",
            ServerCommand::Stop { .. } => "stop",
            ServerCommand::GetData { .. } => "getdata",
            ServerCommand::Other { command, .. } => command,
        }
    }

    pub fn to_line(&self) -> String {
        let mut parts = vec![self.name().to_string()];
        match self {
            ServerCommand::Start { location, sequence } => {
                parts.extend(location.clone());
                if let Some(s) = sequence {
                    if location.is_none() {
                        parts.push(String::new());
                    }
                    parts.push(s.to_string());
                }
            }
            ServerCommand::Stop { location } => parts.extend(location.clone()),
            ServerCommand::GetData { max_items, location, sequence } => {
                parts.push(max_items.to_string());
                parts.extend(location.clone());
                if let Some(s) = sequence {
                    if location.is_none() {
                        parts.push(String::new());
                    }
                    parts.push(s.to_string());
                }
            }
            ServerCommand::Other { args, .. } => parts.extend(args.iter().cloned()),
            _ => {}
        }
        format!("{}{CRLF}", parts.join("~"))
    }
}

/// Observation time as it appears on the wire.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CtTime {
    /// `normal` (`14:02:15.31`) and `msecs` (ms since local midnight).
    TimeOfDay(NaiveTime),
    /// `iso` (`2008-10-16T14:02:15.31`), local wall clock without zone.
    Local(NaiveDateTime),
    /// `unix` (`1224165735.31`): seconds since the Unix epoch.
    Unix(DateTime<Utc>),
}

fn hundredths(nanos: u32) -> u32 {
    (nanos % 1_000_000_000) / 10_000_000
}

impl CtTime {
    /// The value a client in `format` would send for this instant.
    pub fn from_instant(local: NaiveDateTime, utc: DateTime<Utc>, format: TimeFormat) -> Self {
        // Hundredths precision on the wire.
        let trunc = |n: u32| n - n % 10_000_000;
        let local = local.with_nanosecond(trunc(local.nanosecond())).unwrap_or(local);
        let utc = utc.with_nanosecond(trunc(utc.nanosecond())).unwrap_or(utc);
        match format {
            TimeFormat::Normal | TimeFormat::Msecs => CtTime::TimeOfDay(local.time()),
            TimeFormat::Iso => CtTime::Local(local),
            TimeFormat::Unix => CtTime::Unix(utc),
        }
    }

    /// Format of this value on the wire. `TimeOfDay` is written as `normal`
    /// unless `msecs` is asked for.
    pub fn to_wire_as(&self, format: TimeFormat) -> String {
        match self {
            CtTime::TimeOfDay(t) if format == TimeFormat::Msecs => {
                let ms = t.num_seconds_from_midnight() as u64 * 1000 + u64::from(hundredths(t.nanosecond())) * 10;
                ms.to_string()
            }
            CtTime::TimeOfDay(t) => format!("{}.{:02}", t.format("%H:%M:%S"), hundredths(t.nanosecond())),
            CtTime::Local(t) => format!("{}.{:02}", t.format("%Y-%m-%dT%H:%M:%S"), hundredths(t.nanosecond())),
            CtTime::Unix(t) => format!("{}.{:02}", t.timestamp(), hundredths(t.timestamp_subsec_nanos())),
        }
    }

    pub fn to_wire(&self) -> String {
        self.to_wire_as(self.natural_format())
    }

    fn natural_format(&self) -> TimeFormat {
        match self {
            CtTime::TimeOfDay(_) => TimeFormat::Normal,
            CtTime::Local(_) => TimeFormat::Iso,
            CtTime::Unix(_) => TimeFormat::Unix,
        }
    }

    /// Parses `value` as `format`; if that fails, by the shape of the value
    /// (a client that ignored the `time-format` request still works).
    pub fn parse(value: &str, format: TimeFormat) -> Result<Self, ParseError> {
        let value = value.trim();
        Self::parse_as(value, format)
            .or_else(|| Self::parse_as(value, Self::detect(value)?))
            .ok_or_else(|| invalid("time", value))
    }

    fn detect(value: &str) -> Option<TimeFormat> {
        if value.contains('T') {
            Some(TimeFormat::Iso)
        } else if value.contains(':') {
            Some(TimeFormat::Normal)
        } else if value.contains('.') {
            Some(TimeFormat::Unix)
        } else if !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()) {
            Some(TimeFormat::Msecs)
        } else {
            None
        }
    }

    fn parse_as(value: &str, format: TimeFormat) -> Option<Self> {
        match format {
            TimeFormat::Normal => NaiveTime::parse_from_str(value, "%H:%M:%S%.f").ok().map(CtTime::TimeOfDay),
            TimeFormat::Iso => NaiveDateTime::parse_from_str(value, "%Y-%m-%dT%H:%M:%S%.f").ok().map(CtTime::Local),
            TimeFormat::Msecs => {
                if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                let ms: u64 = value.parse().ok()?;
                if ms >= 86_400_000 {
                    return None;
                }
                NaiveTime::from_num_seconds_from_midnight_opt((ms / 1000) as u32, (ms % 1000) as u32 * 1_000_000)
                    .map(CtTime::TimeOfDay)
            }
            TimeFormat::Unix => {
                let (secs, frac) = value.split_once('.').unwrap_or((value, ""));
                if secs.is_empty() || !secs.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
                if !frac.bytes().all(|b| b.is_ascii_digit()) || frac.len() > 9 {
                    return None;
                }
                let secs: i64 = secs.parse().ok()?;
                let nanos: u32 = if frac.is_empty() { 0 } else { format!("{frac:0<9}").parse().ok()? };
                DateTime::from_timestamp(secs, nanos).map(CtTime::Unix)
            }
        }
    }
}

/// What a CT01_33 line reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObservationKind {
    Tag,
    /// Tag code `guntime`: the reader id field holds the controller id.
    GunTime,
    /// Tag code `newlocation` (only with `newlocations=true`).
    NewLocation,
}

/// One `CT01_33` observation line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagObservation {
    /// `CT01_33`.
    pub format: String,
    /// Location sequence number.
    pub sequence: u64,
    pub location: String,
    /// Tag code, or `guntime` / `newlocation`.
    pub tag: String,
    pub time: CtTime,
    /// Gator number (0 for gun times and new locations).
    pub gator: u32,
    /// Reader id (controller id for gun times), hex as sent.
    pub reader_id: String,
    pub lap: u32,
}

impl TagObservation {
    pub fn kind(&self) -> ObservationKind {
        match self.tag.as_str() {
            GUNTIME_TAG => ObservationKind::GunTime,
            NEWLOCATION_TAG => ObservationKind::NewLocation,
            _ => ObservationKind::Tag,
        }
    }

    pub fn parse(line: &str, format: TimeFormat) -> Result<Self, ParseError> {
        let f = fields(line);
        if f.len() < 8 {
            return Err(ParseError::TooFewFields { expected: 8, got: f.len() });
        }
        let num = |field: &'static str, v: &str| v.trim().parse::<u64>().map_err(|_| invalid(field, v));
        let tag = f[3].trim();
        if tag.is_empty() {
            return Err(ParseError::Missing("tag code"));
        }
        Ok(Self {
            format: f[0].trim().to_string(),
            sequence: num("sequence", f[1])?,
            location: f[2].to_string(),
            tag: tag.to_string(),
            time: CtTime::parse(f[4], format)?,
            gator: u32::try_from(num("gator", f[5])?).map_err(|_| invalid("gator", f[5]))?,
            reader_id: f[6].trim().to_string(),
            lap: u32::try_from(num("lap", f[7])?).map_err(|_| invalid("lap", f[7]))?,
        })
    }

    /// The line with the time in its own wire format (see [`CtTime::to_wire`]).
    pub fn to_line(&self) -> String {
        self.to_line_as(self.time.natural_format())
    }

    pub fn to_line_as(&self, format: TimeFormat) -> String {
        format!(
            "{}~{}~{}~{}~{}~{}~{}~{}{CRLF}",
            self.format,
            self.sequence,
            self.location,
            self.tag,
            self.time.to_wire_as(format),
            self.gator,
            self.reader_id,
            self.lap
        )
    }
}

/// A line the client sends after the handshake.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientLine {
    Observation(TagObservation),
    Ack { command: String, data: Vec<String> },
    Err { command: String, message: Option<String> },
    Authorize { user: String, authentication: String },
    Other(Vec<String>),
}

impl ClientLine {
    pub fn parse(line: &str, format: TimeFormat) -> Result<Self, ParseError> {
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.trim().is_empty() {
            return Err(ParseError::Empty);
        }
        let f = fields(trimmed);
        Ok(match f[0] {
            "ack" => ClientLine::Ack {
                command: f.get(1).unwrap_or(&"").to_string(),
                data: f.iter().skip(2).map(|s| s.to_string()).collect(),
            },
            "err" => ClientLine::Err {
                command: f.get(1).unwrap_or(&"").to_string(),
                message: (f.len() > 2).then(|| f[2..].join("~")),
            },
            "authorize" => ClientLine::Authorize {
                user: f.get(1).unwrap_or(&"").to_string(),
                authentication: f.get(2).unwrap_or(&"").to_string(),
            },
            // Tag event formats are named `CT??_??`.
            first if first.starts_with("CT") && first.contains('_') => {
                ClientLine::Observation(TagObservation::parse(trimmed, format)?)
            }
            _ => ClientLine::Other(f.iter().map(|s| s.to_string()).collect()),
        })
    }
}

/// `ack~<command>[~data…]` (client side).
pub fn ack(command: &str, data: &[String]) -> String {
    let mut parts = vec!["ack".to_string(), command.to_string()];
    parts.extend(data.iter().cloned());
    format!("{}{CRLF}", parts.join("~"))
}

/// `err~<command>~<message>`.
pub fn err(command: &str, message: &str) -> String {
    format!("err~{command}~{message}{CRLF}")
}

/// `authorize~<user-id>~<authentication-string>`.
pub fn authorize(user: &str, authentication: &str) -> String {
    format!("authorize~{user}~{authentication}{CRLF}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{NaiveDate, NaiveTime, TimeZone, Utc};

    fn t(h: u32, m: u32, s: u32, hundredths: u32) -> NaiveTime {
        NaiveTime::from_hms_milli_opt(h, m, s, hundredths * 10).unwrap()
    }

    #[test]
    fn greeting_and_server_header_round_trip() {
        let g = ClientGreeting::parse("TripleC~0.1.0~CTP01\r\n").unwrap();
        assert_eq!(g, ClientGreeting { program: "TripleC".into(), version: "0.1.0".into(), protocol: "CTP01".into() });
        assert_eq!(g.to_line(), "TripleC~0.1.0~CTP01\r\n");
        let h = ServerHeader::parse("RunScore~Version 6.5 Level 2007.09.26~2").unwrap();
        assert_eq!(h.request_count, 2);
        assert_eq!(h.program, "RunScore");
        assert_eq!(h.to_line(), "RunScore~Version 6.5 Level 2007.09.26~2\r\n");
        assert!(ServerHeader::parse("RunScore~6.5~two").is_err());
        assert!(ClientGreeting::parse("TripleC").is_err());
    }

    #[test]
    fn settings_have_the_spec_defaults_and_apply_requests() {
        let mut s = Settings::default();
        assert_eq!(s.location, LocationMode::Multi);
        assert!(!s.guntimes && !s.newlocations && !s.pushmode_ack && !s.connection_id);
        assert_eq!(s.authentication, Authentication::None);
        assert_eq!(s.stream_mode, StreamMode::Pull);
        assert_eq!(s.tagevent_format, "CT01_33");
        assert_eq!(s.time_format, TimeFormat::Normal);
        assert_eq!(s.apply_request("stream-mode=push"), Ok(true));
        assert_eq!(s.apply_request("time-format=iso"), Ok(true));
        assert_eq!(s.apply_request("guntimes=true"), Ok(true));
        assert_eq!(s.apply_request("location=single"), Ok(true));
        assert_eq!(s.apply_request("authentication=plaintext"), Ok(true));
        assert_eq!(s.apply_request("authentication-seed=abc"), Ok(true));
        assert_eq!(s.apply_request("some-future-option=1"), Ok(false), "unknown requests are ignored");
        assert!(s.apply_request("guntimes=maybe").is_err());
        assert!(s.apply_request("no equals sign").is_err());
        assert_eq!(
            (s.stream_mode, s.time_format, s.guntimes, s.location, s.authentication),
            (StreamMode::Push, TimeFormat::Iso, true, LocationMode::Single, Authentication::Plaintext)
        );
        assert_eq!(s.authentication_seed.as_deref(), Some("abc"));
    }

    #[test]
    fn server_handshake_lines() {
        let requests =
            vec![Request::StreamMode(StreamMode::Push), Request::GunTimes(true), Request::TimeFormat(TimeFormat::Iso)];
        let text = server_handshake("Wodira", "1.0", &requests);
        assert_eq!(text, "Wodira~1.0~3\r\nstream-mode=push\r\nguntimes=true\r\ntime-format=iso\r\n");
        let mut s = Settings::default();
        for r in &requests {
            s.apply_request(&r.to_string()).unwrap();
        }
        assert_eq!((s.stream_mode, s.guntimes, s.time_format), (StreamMode::Push, true, TimeFormat::Iso));
    }

    #[test]
    fn parses_server_commands() {
        assert_eq!(ServerCommand::parse("ping"), ServerCommand::Ping);
        assert_eq!(ServerCommand::parse("geteventinfo\r\n"), ServerCommand::GetEventInfo);
        assert_eq!(ServerCommand::parse("getlocations"), ServerCommand::GetLocations);
        assert_eq!(ServerCommand::parse("getconnectionid"), ServerCommand::GetConnectionId);
        assert_eq!(ServerCommand::parse("start"), ServerCommand::Start { location: None, sequence: None });
        assert_eq!(
            ServerCommand::parse("start~finish~42"),
            ServerCommand::Start { location: Some("finish".into()), sequence: Some(42) }
        );
        assert_eq!(ServerCommand::parse("stop~10k"), ServerCommand::Stop { location: Some("10k".into()) });
        assert_eq!(
            ServerCommand::parse("getdata~100~start~7"),
            ServerCommand::GetData { max_items: 100, location: Some("start".into()), sequence: Some(7) }
        );
        assert_eq!(
            ServerCommand::parse("getdata~5"),
            ServerCommand::GetData { max_items: 5, location: None, sequence: None }
        );
        assert!(
            matches!(ServerCommand::parse("dance~now"), ServerCommand::Other { ref command, .. } if command == "dance")
        );
        assert!(matches!(ServerCommand::parse("getdata~x"), ServerCommand::Other { .. }));
        for line in ["ping", "start", "start~finish~42", "stop", "stop~10k", "getdata~100~start~7", "getdata~5"] {
            assert_eq!(ServerCommand::parse(line).to_line(), format!("{line}\r\n"));
        }
    }

    #[test]
    fn parses_the_spec_tag_observations() {
        let o = TagObservation::parse("CT01_33~1~start~9478~08:29:10.29~0~0F2A38~1", TimeFormat::Normal).unwrap();
        assert_eq!(o.format, "CT01_33");
        assert_eq!((o.sequence, o.location.as_str(), o.tag.as_str()), (1, "start", "9478"));
        assert_eq!(o.time, CtTime::TimeOfDay(t(8, 29, 10, 29)));
        assert_eq!((o.gator, o.reader_id.as_str(), o.lap), (0, "0F2A38", 1));
        assert_eq!(o.kind(), ObservationKind::Tag);
        let o = TagObservation::parse("CT01_33~3~finish~2948~08:39:01.62~0~04BE82~2", TimeFormat::Normal).unwrap();
        assert_eq!((o.sequence, o.lap), (3, 2));

        let gun = TagObservation::parse("CT01_33~4~start~guntime~07:45:01.01~0~DF239A~0", TimeFormat::Normal).unwrap();
        assert_eq!(gun.kind(), ObservationKind::GunTime);
        let new =
            TagObservation::parse("CT01_33~2038~30k~newlocation~09:15:21.00~0~ED932A~0", TimeFormat::Normal).unwrap();
        assert_eq!((new.kind(), new.location.as_str(), new.sequence), (ObservationKind::NewLocation, "30k", 2038));

        assert!(TagObservation::parse("CT01_33~1~start~9478", TimeFormat::Normal).is_err());
        assert!(TagObservation::parse("CT01_33~x~start~9478~08:29:10.29~0~0F2A38~1", TimeFormat::Normal).is_err());
        assert!(TagObservation::parse("CT01_33~1~start~9478~99:99~0~0F2A38~1", TimeFormat::Normal).is_err());
    }

    #[test]
    fn observation_round_trips_in_every_time_format() {
        let local = NaiveDate::from_ymd_opt(2008, 10, 16).unwrap().and_time(t(14, 2, 15, 31));
        let utc = Utc.with_ymd_and_hms(2008, 10, 16, 14, 2, 15).unwrap() + chrono::Duration::milliseconds(310);
        let cases = [
            (TimeFormat::Normal, "14:02:15.31"),
            (TimeFormat::Iso, "2008-10-16T14:02:15.31"),
            (TimeFormat::Unix, "1224165735.31"),
            // The spec's own example (43455310) does not match 14:02:15.31;
            // milliseconds since local midnight is the reading that the name
            // suggests.
            (TimeFormat::Msecs, "50535310"),
        ];
        for (format, wire) in cases {
            let time = CtTime::from_instant(local, utc, format);
            assert_eq!(time.to_wire_as(format), wire, "{format:?}");
            let o = TagObservation {
                format: TAG_EVENT_FORMAT.into(),
                sequence: 9,
                location: "finish".into(),
                tag: "12".into(),
                time: time.clone(),
                gator: 0,
                reader_id: "0FA22E".into(),
                lap: 4,
            };
            let line = o.to_line_as(format);
            assert_eq!(line, format!("CT01_33~9~finish~12~{wire}~0~0FA22E~4\r\n"));
            assert_eq!(TagObservation::parse(&line, format).unwrap(), o, "{format:?}");
        }
        assert_eq!(CtTime::parse("2008-10-16T14:02:15.31", TimeFormat::Iso).unwrap(), CtTime::Local(local));
        assert_eq!(CtTime::parse("1224165735.31", TimeFormat::Unix).unwrap(), CtTime::Unix(utc));
        assert_eq!(CtTime::parse("50535310", TimeFormat::Msecs).unwrap(), CtTime::TimeOfDay(t(14, 2, 15, 31)));
    }

    #[test]
    fn time_falls_back_to_the_shape_of_the_value() {
        // A client that ignored `time-format=iso` still parses.
        assert_eq!(CtTime::parse("08:29:10.29", TimeFormat::Iso).unwrap(), CtTime::TimeOfDay(t(8, 29, 10, 29)));
        assert!(matches!(CtTime::parse("2008-10-16T14:02:15.31", TimeFormat::Normal).unwrap(), CtTime::Local(_)));
        assert!(CtTime::parse("soon", TimeFormat::Normal).is_err());
        assert!(CtTime::parse("", TimeFormat::Normal).is_err());
    }

    #[test]
    fn classifies_client_lines() {
        let obs = ClientLine::parse("CT01_33~1~start~9478~08:29:10.29~0~0F2A38~1\r\n", TimeFormat::Normal).unwrap();
        assert!(matches!(obs, ClientLine::Observation(ref o) if o.tag == "9478"));
        assert_eq!(
            ClientLine::parse("ack~getdata~2", TimeFormat::Normal).unwrap(),
            ClientLine::Ack { command: "getdata".into(), data: vec!["2".into()] }
        );
        assert_eq!(
            ClientLine::parse("ack~getlocations~start~10k~half~30k~finish", TimeFormat::Normal).unwrap(),
            ClientLine::Ack {
                command: "getlocations".into(),
                data: ["start", "10k", "half", "30k", "finish"].map(String::from).to_vec()
            }
        );
        assert_eq!(
            ClientLine::parse("err~~unknown command", TimeFormat::Normal).unwrap(),
            ClientLine::Err { command: String::new(), message: Some("unknown command".into()) }
        );
        assert_eq!(
            ClientLine::parse("authorize~timer~secret", TimeFormat::Normal).unwrap(),
            ClientLine::Authorize { user: "timer".into(), authentication: "secret".into() }
        );
        assert!(ClientLine::parse("", TimeFormat::Normal).is_err());
        assert!(ClientLine::parse("CT01_33~broken", TimeFormat::Normal).is_err());
        assert!(matches!(ClientLine::parse("hello~there", TimeFormat::Normal).unwrap(), ClientLine::Other(_)));
    }

    #[test]
    fn reply_builders() {
        assert_eq!(ack("ping", &[]), "ack~ping\r\n");
        assert_eq!(ack("getdata", &["0".to_string()]), "ack~getdata~0\r\n");
        assert_eq!(err("stop", "not started"), "err~stop~not started\r\n");
        assert_eq!(authorize("timer", "secret"), "authorize~timer~secret\r\n");
    }
}
