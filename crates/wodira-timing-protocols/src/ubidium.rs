//! RACE RESULT Ubidium gRPC API: passing stream messages.
//!
//! Reference: RACE RESULT knowledge base "Ubidium (API)" and the field
//! numbers of the Ubidium SDK `.proto` files (package `raceresult.ubidium`).
//! Only the messages needed to stream passings are modelled here, written
//! by hand with `prost` derives (no code generation, no vendored files).
//!
//! * The Ubidium listens on **443** (gRPC over HTTP/2 with TLS; its
//!   certificate is issued by the SDK CA and named after the device id, e.g.
//!   `u-40153`) and serves `TimingSystem`.
//! * `OpenPassingStream` is bidirectional: send `PassingRequest{get}` with a
//!   start (`start_ref`, file/passing `no` or passing `id`) and an end
//!   (`UNTIL_STOPPED` for live); the device answers `PassingResponse`s.
//! * Passing times are UTC (`google.protobuf.Timestamp`) plus the device's
//!   offset to local time in seconds.

use chrono::{DateTime, Utc};

/// gRPC method path of the passing stream.
pub const PASSING_STREAM_PATH: &str = "/raceresult.ubidium.TimingSystem/OpenPassingStream";
/// Default TLS port of the device.
pub const DEFAULT_PORT: u16 = 443;
/// UDP port of the `Shout` discovery broadcasts.
pub const DISCOVERY_PORT: u16 = 3603;

#[derive(Clone, PartialEq, prost::Message)]
pub struct Time {
    #[prost(message, optional, tag = "1")]
    pub utc: Option<prost_types::Timestamp>,
    /// Offset to local time in seconds.
    #[prost(int32, tag = "2")]
    pub offset: i32,
}

impl Time {
    pub fn from_utc(t: DateTime<Utc>, offset: i32) -> Self {
        Self {
            utc: Some(prost_types::Timestamp { seconds: t.timestamp(), nanos: t.timestamp_subsec_nanos() as i32 }),
            offset,
        }
    }

    pub fn to_utc(&self) -> Option<DateTime<Utc>> {
        let ts = self.utc.as_ref()?;
        DateTime::from_timestamp(ts.seconds, ts.nanos.max(0) as u32)
    }
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Location {
    #[prost(double, tag = "1")]
    pub lat: f64,
    #[prost(double, tag = "2")]
    pub long: f64,
    #[prost(double, tag = "3")]
    pub alt: f64,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Error {
    #[prost(string, tag = "1")]
    pub message: String,
    /// `5` = not found.
    #[prost(uint32, tag = "2")]
    pub code: u32,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Transponder {
    #[prost(string, tag = "1")]
    pub id: String,
    #[prost(oneof = "transponder::Data", tags = "3, 2, 4")]
    pub data: Option<transponder::Data>,
}

pub mod transponder {
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct ActiveData {
        #[prost(uint32, tag = "1")]
        pub wakeup_counter: u32,
        #[prost(uint32, tag = "2")]
        pub battery: u32,
        #[prost(int32, tag = "3")]
        pub temperature: i32,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct PassiveData {
        #[prost(uint32, tag = "1")]
        pub order_id: u32,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct MarkerData {}

    #[derive(Clone, PartialEq, prost::Oneof)]
    pub enum Data {
        #[prost(message, tag = "3")]
        Active(ActiveData),
        #[prost(message, tag = "2")]
        Passive(PassiveData),
        #[prost(message, tag = "4")]
        Marker(MarkerData),
    }
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Passing {
    /// Unique per Ubidium; increasing.
    #[prost(uint64, tag = "1")]
    pub id: u64,
    #[prost(message, optional, tag = "2")]
    pub no: Option<passing::No>,
    #[prost(message, optional, tag = "3")]
    pub src: Option<passing::Src>,
    #[prost(message, optional, tag = "4")]
    pub transponder: Option<Transponder>,
    #[prost(message, optional, tag = "5")]
    pub time: Option<Time>,
    #[prost(message, optional, tag = "14")]
    pub received: Option<Time>,
    #[prost(uint32, tag = "6")]
    pub hits: u32,
    #[prost(int32, tag = "7")]
    pub rssi: i32,
    #[prost(message, optional, tag = "8")]
    pub location: Option<Location>,
    #[prost(oneof = "passing::Data", tags = "10, 11, 13")]
    pub data: Option<passing::Data>,
}

impl Passing {
    pub fn is_marker(&self) -> bool {
        matches!(self.data, Some(passing::Data::Marker(_)))
    }
}

pub mod passing {
    #[derive(Clone, Copy, PartialEq, Eq, prost::Message)]
    pub struct No {
        #[prost(uint32, tag = "1")]
        pub file: u32,
        #[prost(uint32, tag = "2")]
        pub no: u32,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct Src {
        #[prost(string, tag = "1")]
        pub device_id: String,
        #[prost(string, tag = "2")]
        pub device_name: String,
        /// Input (sub-device) that produced the passing.
        #[prost(string, tag = "3")]
        pub input: String,
        #[prost(uint32, tag = "4")]
        pub no: u32,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct ActiveData {
        #[prost(bool, tag = "1")]
        pub loop_only: bool,
        #[prost(uint32, tag = "2")]
        pub loop_id: u32,
        #[prost(uint32, tag = "3")]
        pub channel: u32,
        #[prost(uint32, tag = "4")]
        pub flags: u32,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct PassiveData {}

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct MarkerData {
        #[prost(uint32, tag = "2")]
        pub loop_id: u32,
        #[prost(uint32, tag = "3")]
        pub channel: u32,
    }

    #[derive(Clone, PartialEq, prost::Oneof)]
    pub enum Data {
        #[prost(message, tag = "10")]
        Active(ActiveData),
        #[prost(message, tag = "11")]
        Passive(PassiveData),
        #[prost(message, tag = "13")]
        Marker(MarkerData),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, prost::Enumeration)]
#[repr(i32)]
pub enum StartReference {
    Unspecified = 0,
    Now = 1,
    BeginningOfCurrentFile = 2,
    BeginningOfFirstFile = 3,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, prost::Enumeration)]
#[repr(i32)]
pub enum EndReference {
    Unspecified = 0,
    UntilStopped = 1,
    CurrentlyExisting = 2,
    EndOfFile = 3,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct CmdGetPassings {
    #[prost(oneof = "cmd_get_passings::Start", tags = "1, 2, 3")]
    pub start: Option<cmd_get_passings::Start>,
    #[prost(oneof = "cmd_get_passings::End", tags = "4, 5")]
    pub end: Option<cmd_get_passings::End>,
}

pub mod cmd_get_passings {
    #[derive(Clone, PartialEq, prost::Oneof)]
    pub enum Start {
        #[prost(enumeration = "super::StartReference", tag = "1")]
        StartRef(i32),
        #[prost(message, tag = "2")]
        No(super::passing::No),
        #[prost(uint64, tag = "3")]
        Id(u64),
    }

    #[derive(Clone, PartialEq, prost::Oneof)]
    pub enum End {
        #[prost(enumeration = "super::EndReference", tag = "4")]
        EndRef(i32),
        #[prost(uint32, tag = "5")]
        Count(u32),
    }
}

impl CmdGetPassings {
    /// Live stream starting at passing `id` (the agent resumes from its cursor).
    pub fn live_from_id(id: u64) -> Self {
        Self {
            start: Some(cmd_get_passings::Start::Id(id)),
            end: Some(cmd_get_passings::End::EndRef(EndReference::UntilStopped as i32)),
        }
    }

    pub fn live_from(start: StartReference) -> Self {
        Self {
            start: Some(cmd_get_passings::Start::StartRef(start as i32)),
            end: Some(cmd_get_passings::End::EndRef(EndReference::UntilStopped as i32)),
        }
    }
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct CmdStopPassings {}

#[derive(Clone, PartialEq, prost::Message)]
pub struct CmdAckPassing {
    #[prost(oneof = "cmd_ack_passing::Latest", tags = "1, 2")]
    pub latest: Option<cmd_ack_passing::Latest>,
}

pub mod cmd_ack_passing {
    #[derive(Clone, PartialEq, prost::Oneof)]
    pub enum Latest {
        #[prost(uint64, tag = "1")]
        Id(u64),
        #[prost(message, tag = "2")]
        No(super::passing::No),
    }
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Welcome {
    #[prost(uint64, tag = "1")]
    pub current_id: u64,
    #[prost(message, optional, tag = "2")]
    pub current_no: Option<passing::No>,
    #[prost(uint32, tag = "3")]
    pub cust_no: u32,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct PassingRequest {
    #[prost(oneof = "passing_request::Cmd", tags = "1, 2, 3")]
    pub cmd: Option<passing_request::Cmd>,
}

pub mod passing_request {
    #[derive(Clone, PartialEq, prost::Oneof)]
    pub enum Cmd {
        #[prost(message, tag = "1")]
        Get(super::CmdGetPassings),
        #[prost(message, tag = "2")]
        Stop(super::CmdStopPassings),
        #[prost(message, tag = "3")]
        Ack(super::CmdAckPassing),
    }
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct PassingResponse {
    #[prost(oneof = "passing_response::Response", tags = "1, 2, 3")]
    pub response: Option<passing_response::Response>,
}

pub mod passing_response {
    // Mirrors the wire schema, as prost-build output does; boxing would
    // change the public shape for no gain on short-lived messages.
    #[allow(clippy::large_enum_variant)]
    #[derive(Clone, PartialEq, prost::Oneof)]
    pub enum Response {
        #[prost(message, tag = "1")]
        Error(super::Error),
        #[prost(message, tag = "2")]
        Passing(super::Passing),
        #[prost(message, tag = "3")]
        Welcome(super::Welcome),
    }
}

// ---------------------------------------------------------------------------
// Status stream (`OpenStatusStream`) and the UDP availability broadcast
// (`Shout`, port 3603). Only the fields useful to an operator are mapped;
// prost skips the others (beacon and antenna diagnostics).
// ---------------------------------------------------------------------------

pub const STATUS_STREAM_PATH: &str = "/raceresult.ubidium.TimingSystem/OpenStatusStream";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, prost::Enumeration)]
#[repr(i32)]
pub enum BatteryState {
    Unspecified = 0,
    Discharging = 1,
    Charging = 2,
    Idle = 3,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, prost::Enumeration)]
#[repr(i32)]
pub enum PowerSource {
    Unspecified = 0,
    None = 1,
    Ac = 2,
    Dc = 3,
    Usbpd = 4,
    Poe = 5,
}

/// Device status. Updates after the first one carry only the fields that
/// changed: merge them with [`Status::merge_update`].
#[derive(Clone, PartialEq, prost::Message)]
pub struct Status {
    #[prost(message, optional, tag = "1")]
    pub time: Option<Time>,
    #[prost(string, optional, tag = "2")]
    pub id: Option<String>,
    #[prost(string, optional, tag = "3")]
    pub name: Option<String>,
    #[prost(string, optional, tag = "4")]
    pub version: Option<String>,
    #[prost(uint32, optional, tag = "5")]
    pub cust_no: Option<u32>,
    #[prost(uint64, optional, tag = "6")]
    pub passing_id: Option<u64>,
    #[prost(message, optional, tag = "10")]
    pub gps: Option<status::Gps>,
    #[prost(message, optional, tag = "11")]
    pub battery_slot1: Option<status::BatterySlot>,
    #[prost(message, optional, tag = "12")]
    pub battery_slot2: Option<status::BatterySlot>,
    #[prost(double, optional, tag = "13")]
    pub temperature: Option<f64>,
    #[prost(message, optional, tag = "14")]
    pub power: Option<status::Power>,
}

pub mod status {
    #[derive(Clone, PartialEq, prost::Message)]
    pub struct Gps {
        #[prost(oneof = "gps::Data", tags = "1, 2")]
        pub data: Option<gps::Data>,
    }

    pub mod gps {
        #[derive(Clone, PartialEq, prost::Oneof)]
        pub enum Data {
            #[prost(bool, tag = "1")]
            NoFix(bool),
            #[prost(message, tag = "2")]
            Location(super::super::Location),
        }
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct BatteryData {
        #[prost(uint32, optional, tag = "1")]
        pub level: Option<u32>,
        #[prost(message, optional, tag = "2")]
        pub remaining: Option<prost_types::Duration>,
        #[prost(enumeration = "super::BatteryState", optional, tag = "3")]
        pub state: Option<i32>,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct BatterySlot {
        #[prost(oneof = "battery_slot::Data", tags = "1, 2")]
        pub data: Option<battery_slot::Data>,
    }

    pub mod battery_slot {
        #[derive(Clone, PartialEq, prost::Oneof)]
        pub enum Data {
            #[prost(bool, tag = "1")]
            Empty(bool),
            #[prost(message, tag = "2")]
            Battery(super::BatteryData),
        }
    }

    #[derive(Clone, PartialEq, prost::Message)]
    pub struct Power {
        #[prost(enumeration = "super::PowerSource", optional, tag = "1")]
        pub source: Option<i32>,
    }
}

fn merge<T>(into: &mut Option<T>, from: Option<T>) {
    if from.is_some() {
        *into = from;
    }
}

impl Status {
    /// Applies a partial update (only the fields it carries).
    pub fn merge_update(&mut self, update: Status) {
        merge(&mut self.time, update.time);
        merge(&mut self.id, update.id);
        merge(&mut self.name, update.name);
        merge(&mut self.version, update.version);
        merge(&mut self.cust_no, update.cust_no);
        merge(&mut self.passing_id, update.passing_id);
        merge(&mut self.gps, update.gps);
        merge(&mut self.battery_slot1, update.battery_slot1);
        merge(&mut self.battery_slot2, update.battery_slot2);
        merge(&mut self.temperature, update.temperature);
        merge(&mut self.power, update.power);
    }

    /// Lowest charge among the inserted batteries, in percent.
    pub fn battery_level(&self) -> Option<u32> {
        [&self.battery_slot1, &self.battery_slot2]
            .into_iter()
            .flatten()
            .filter_map(|slot| match &slot.data {
                Some(status::battery_slot::Data::Battery(b)) => b.level,
                _ => None,
            })
            .min()
    }

    pub fn charging(&self) -> bool {
        [&self.battery_slot1, &self.battery_slot2].into_iter().flatten().any(|slot| {
            matches!(&slot.data, Some(status::battery_slot::Data::Battery(b))
                if b.state == Some(BatteryState::Charging as i32))
        }) || self.power.as_ref().and_then(|p| p.source).is_some_and(|s| s > PowerSource::None as i32)
    }

    /// `Some(true)` with a GPS fix, `Some(false)` without, `None` unknown.
    pub fn gps_fix(&self) -> Option<bool> {
        match self.gps.as_ref()?.data.as_ref()? {
            status::gps::Data::NoFix(_) => Some(false),
            status::gps::Data::Location(_) => Some(true),
        }
    }
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct CmdGetStatus {
    /// `continue` in the SDK (a keyword in most languages).
    #[prost(bool, tag = "1")]
    pub continues: bool,
    #[prost(message, optional, tag = "2")]
    pub push_time: Option<prost_types::Duration>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct CmdStopStatus {}

#[derive(Clone, PartialEq, prost::Message)]
pub struct StatusRequest {
    #[prost(oneof = "status_request::Cmd", tags = "1, 2")]
    pub cmd: Option<status_request::Cmd>,
}

pub mod status_request {
    #[derive(Clone, PartialEq, prost::Oneof)]
    pub enum Cmd {
        #[prost(message, tag = "1")]
        Get(super::CmdGetStatus),
        #[prost(message, tag = "2")]
        Stop(super::CmdStopStatus),
    }
}

impl StatusRequest {
    /// Current status, then updates on every change and at least every `every_secs`.
    pub fn follow(every_secs: i64) -> Self {
        Self {
            cmd: Some(status_request::Cmd::Get(CmdGetStatus {
                continues: true,
                push_time: Some(prost_types::Duration { seconds: every_secs, nanos: 0 }),
            })),
        }
    }
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct StatusResponse {
    #[prost(oneof = "status_response::Response", tags = "1, 2")]
    pub response: Option<status_response::Response>,
}

pub mod status_response {
    #[allow(clippy::large_enum_variant)]
    #[derive(Clone, PartialEq, prost::Oneof)]
    pub enum Response {
        #[prost(message, tag = "1")]
        Error(super::Error),
        #[prost(message, tag = "2")]
        Status(super::Status),
    }
}

/// Where to reach a Ubidium that shouted from `sender_ip`: `(host, port, tls)`.
/// Real devices serve gRPC over TLS on 443 at the sender's address. A
/// plaintext test server (the Wodira emulator) puts `h2c://host:port` in
/// [`Shout::address`]; a plain `host:port` keeps TLS on that port.
pub fn shout_target(address: &str, sender_ip: &str) -> (String, u16, bool) {
    let (rest, tls) = match address.strip_prefix("h2c://") {
        Some(rest) => (rest, false),
        None => (address, true),
    };
    let port = rest.rsplit_once(':').and_then(|(_, p)| p.parse().ok()).unwrap_or(DEFAULT_PORT);
    (sender_ip.to_string(), port, tls)
}

/// UDP broadcast a Ubidium sends to port [`DISCOVERY_PORT`] to announce
/// itself on the local network.
#[derive(Clone, PartialEq, prost::Message)]
pub struct Shout {
    #[prost(message, optional, tag = "1")]
    pub status: Option<Status>,
    /// Address of the network the broadcast was sent on.
    #[prost(string, tag = "2")]
    pub address: String,
}

// ---------------------------------------------------------------------------
// Keep-alive (`Ping`, firmware with SDK >= 0.9.11) and the command stream.
// Only `CmdPing`/`CmdPong` are modelled; prost skips the other commands.
// ---------------------------------------------------------------------------

/// Unary keep-alive on the device (`TimingSystem.Ping`).
pub const PING_PATH: &str = "/raceresult.ubidium.TimingSystem/Ping";

#[derive(Clone, PartialEq, prost::Message)]
pub struct CmdPing {}

#[derive(Clone, PartialEq, prost::Message)]
pub struct CmdPong {}

/// A command for the Ubidium. On a `TimingServer` command stream the server
/// sends these and the device answers with [`CommandResponse`]s.
#[derive(Clone, PartialEq, prost::Message)]
pub struct CommandRequest {
    /// Echoed in the response's `request_id`.
    #[prost(uint32, tag = "1")]
    pub id: u32,
    #[prost(oneof = "command_request::Cmd", tags = "19")]
    pub cmd: Option<command_request::Cmd>,
}

pub mod command_request {
    #[derive(Clone, PartialEq, prost::Oneof)]
    pub enum Cmd {
        #[prost(message, tag = "19")]
        Ping(super::CmdPing),
    }
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct CommandResponse {
    #[prost(uint32, tag = "1")]
    pub request_id: u32,
    #[prost(oneof = "command_response::Response", tags = "6, 19")]
    pub response: Option<command_response::Response>,
}

pub mod command_response {
    #[derive(Clone, PartialEq, prost::Oneof)]
    pub enum Response {
        #[prost(message, tag = "6")]
        Error(super::Error),
        #[prost(message, tag = "19")]
        Pong(super::CmdPong),
    }
}

// ---------------------------------------------------------------------------
// `TimingServer`: the roles reversed. The Ubidium is configured with a
// "custom server" address, connects out to it (useful over a mobile network,
// where nobody can reach the device) and keeps one passing, status and
// command stream open. The device sends the *responses*
// ([`PassingResponse`], [`StatusResponse`], [`CommandResponse`]) and receives
// the *requests*. It names itself in the `device-id` request metadata.
// ---------------------------------------------------------------------------

pub const TIMING_SERVER_SERVICE: &str = "raceresult.ubidium.TimingServer";
pub const SERVER_PASSING_STREAM_PATH: &str = "/raceresult.ubidium.TimingServer/OpenPassingStream";
pub const SERVER_STATUS_STREAM_PATH: &str = "/raceresult.ubidium.TimingServer/OpenStatusStream";
pub const SERVER_COMMAND_STREAM_PATH: &str = "/raceresult.ubidium.TimingServer/OpenCommandStream";
/// Request metadata key with the connecting device's id.
pub const DEVICE_ID_METADATA: &str = "device-id";

#[cfg(test)]
mod tests {
    use super::*;
    use prost::Message as _;

    #[test]
    fn get_request_uses_the_sdk_field_numbers() {
        let request = PassingRequest { cmd: Some(passing_request::Cmd::Get(CmdGetPassings::live_from_id(5))) };
        // get = 1 (len 4) { id = 3: 5, end_ref = 4: UNTIL_STOPPED (1) }
        assert_eq!(request.encode_to_vec(), vec![0x0a, 0x04, 0x18, 0x05, 0x20, 0x01]);
    }

    #[test]
    fn decodes_a_passing_built_from_the_proto_layout() {
        let mut bytes = vec![0x08, 0x07]; // id = 7
        bytes.extend([0x22, 0x05, 0x0a, 0x03, b'A', b'B', b'C']); // transponder { id: "ABC" }
        bytes.extend([0x30, 0x0c]); // hits = 12
        bytes.extend([0x2a, 0x06, 0x0a, 0x04, 0x08, 0x80, 0xe3, 0x6b]); // time { utc { seconds: 1765760 } }
        bytes.extend([0x5a, 0x00]); // passive = 11 {}
        let response = PassingResponse::decode(
            [vec![0x12, bytes.len() as u8], bytes].concat().as_slice(), // passing = 2
        )
        .unwrap();
        let Some(passing_response::Response::Passing(p)) = response.response else { panic!("not a passing") };
        assert_eq!(p.id, 7);
        assert_eq!(p.transponder.unwrap().id, "ABC");
        assert_eq!(p.hits, 12);
        assert_eq!(p.time.unwrap().to_utc().unwrap().timestamp(), 1_765_760);
        assert!(matches!(p.data, Some(passing::Data::Passive(_))));
    }

    #[test]
    fn passing_round_trips_with_negative_rssi_and_offset() {
        let t = DateTime::parse_from_rfc3339("2026-12-06T09:30:01.250Z").unwrap().with_timezone(&Utc);
        let passing = Passing {
            id: 42,
            no: Some(passing::No { file: 3, no: 17 }),
            src: Some(passing::Src { device_id: "u-40153".into(), input: "A".into(), ..Default::default() }),
            transponder: Some(Transponder { id: "ZCMBG52".into(), data: None }),
            time: Some(Time::from_utc(t, 3600)),
            rssi: -75,
            data: Some(passing::Data::Passive(passing::PassiveData {})),
            ..Default::default()
        };
        let decoded = Passing::decode(passing.encode_to_vec().as_slice()).unwrap();
        assert_eq!(decoded, passing);
        assert_eq!(decoded.time.unwrap().to_utc(), Some(t));
    }

    #[test]
    fn status_updates_merge_and_summarise() {
        let battery = |level| status::BatterySlot {
            data: Some(status::battery_slot::Data::Battery(status::BatteryData {
                level: Some(level),
                remaining: None,
                state: Some(BatteryState::Discharging as i32),
            })),
        };
        let mut s = Status {
            id: Some("u-40153".into()),
            version: Some("1.4.2".into()),
            battery_slot1: Some(battery(81)),
            battery_slot2: Some(status::BatterySlot { data: Some(status::battery_slot::Data::Empty(true)) }),
            gps: Some(status::Gps { data: Some(status::gps::Data::NoFix(true)) }),
            temperature: Some(31.5),
            ..Default::default()
        };
        let wire = Status::decode(s.encode_to_vec().as_slice()).unwrap();
        assert_eq!(wire, s);
        s.merge_update(Status { battery_slot1: Some(battery(80)), ..Default::default() });
        assert_eq!(s.battery_level(), Some(80));
        assert_eq!(s.version.as_deref(), Some("1.4.2"));
        assert_eq!(s.gps_fix(), Some(false));
        assert!(!s.charging());
    }

    #[test]
    fn status_request_uses_the_sdk_field_numbers() {
        // get { continue: true, push_time { seconds: 10 } }
        assert_eq!(StatusRequest::follow(10).encode_to_vec(), vec![0x0a, 0x06, 0x08, 0x01, 0x12, 0x02, 0x08, 0x0a]);
    }

    #[test]
    fn shout_targets() {
        assert_eq!(shout_target("192.168.1.60", "192.168.1.60"), ("192.168.1.60".into(), 443, true));
        assert_eq!(shout_target("h2c://0.0.0.0:50051", "127.0.0.1"), ("127.0.0.1".into(), 50051, false));
    }
}
