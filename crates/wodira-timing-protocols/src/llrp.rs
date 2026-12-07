//! EPCglobal **Low Level Reader Protocol** (LLRP) 1.0.1 and 1.1, the binary
//! protocol most generic UHF RFID readers speak: Impinj Speedway/R420/R700,
//! Zebra FX7500/FX9600, ThingMagic, RFID Race Timing Systems in LLRP mode…
//!
//! Reference: EPCglobal *Low Level Reader Protocol (LLRP)* Version 1.0.1
//! (2007) and 1.1 (2010). The subset modelled here is what a client needs to
//! run an inventory and receive tag reports.
//!
//! * The reader is the **TCP server** on port **5084** (client-initiated
//!   connection). On accept it sends a `READER_EVENT_NOTIFICATION` with a
//!   `ConnectionAttemptEvent` (status 0 = success); only one client at a time.
//! * Every message starts with a 10-byte big-endian header:
//!
//! ```text
//! | rsvd:3 | version:3 | type:10 | length:u32 (incl. header) | message id:u32 |
//! ```
//!
//!   version 1 = LLRP 1.0.1, 2 = LLRP 1.1. Responses echo the request id.
//! * Parameters are either **TLV** (`rsvd:6 | type:10 | length:u16` incl. the
//!   4-byte header) or **TV** (`1 | type:7` followed by a value whose length
//!   is fixed by the type). Unknown TLV parameters are skipped by length; an
//!   unknown TV parameter cannot be skipped, so it is a decode error.
//! * [`Framer`] splits a TCP byte stream into [`Frame`]s (partial reads, many
//!   messages per read); [`Message`] encodes/decodes the bodies.

use chrono::{DateTime, Utc};

/// IANA-assigned LLRP port (TLS: 5085, not modelled).
pub const DEFAULT_PORT: u16 = 5084;
/// Header `version` field for LLRP 1.0.1.
pub const VERSION_1_0_1: u8 = 1;
/// Header `version` field for LLRP 1.1.
pub const VERSION_1_1: u8 = 2;
/// Bytes in a message header.
pub const HEADER_LEN: usize = 10;
/// Largest message the [`Framer`] accepts. Not from the spec (lengths are
/// u32): a sanity cap so a desynchronised stream cannot make us allocate
/// gigabytes.
pub const MAX_MESSAGE_LEN: u32 = 16 * 1024 * 1024;

/// Message types (10 bits).
pub mod msg {
    pub const GET_READER_CAPABILITIES: u16 = 1;
    pub const GET_READER_CONFIG: u16 = 2;
    pub const SET_READER_CONFIG: u16 = 3;
    pub const CLOSE_CONNECTION_RESPONSE: u16 = 4;
    pub const GET_READER_CAPABILITIES_RESPONSE: u16 = 11;
    pub const GET_READER_CONFIG_RESPONSE: u16 = 12;
    pub const SET_READER_CONFIG_RESPONSE: u16 = 13;
    pub const CLOSE_CONNECTION: u16 = 14;
    pub const ADD_ROSPEC: u16 = 20;
    pub const DELETE_ROSPEC: u16 = 21;
    pub const START_ROSPEC: u16 = 22;
    pub const STOP_ROSPEC: u16 = 23;
    pub const ENABLE_ROSPEC: u16 = 24;
    pub const DISABLE_ROSPEC: u16 = 25;
    pub const GET_ROSPECS: u16 = 26;
    pub const ADD_ROSPEC_RESPONSE: u16 = 30;
    pub const DELETE_ROSPEC_RESPONSE: u16 = 31;
    pub const START_ROSPEC_RESPONSE: u16 = 32;
    pub const STOP_ROSPEC_RESPONSE: u16 = 33;
    pub const ENABLE_ROSPEC_RESPONSE: u16 = 34;
    pub const DISABLE_ROSPEC_RESPONSE: u16 = 35;
    pub const GET_ROSPECS_RESPONSE: u16 = 36;
    pub const GET_REPORT: u16 = 60;
    pub const RO_ACCESS_REPORT: u16 = 61;
    pub const KEEPALIVE: u16 = 62;
    pub const READER_EVENT_NOTIFICATION: u16 = 63;
    pub const ENABLE_EVENTS_AND_REPORTS: u16 = 64;
    pub const KEEPALIVE_ACK: u16 = 72;
    pub const ERROR_MESSAGE: u16 = 100;
    pub const CUSTOM_MESSAGE: u16 = 1023;
}

/// TLV parameter types (10 bits).
pub mod param {
    pub const UTC_TIMESTAMP: u16 = 128;
    pub const UPTIME: u16 = 129;
    pub const ROSPEC: u16 = 177;
    pub const RO_BOUNDARY_SPEC: u16 = 178;
    pub const ROSPEC_START_TRIGGER: u16 = 179;
    pub const PERIODIC_TRIGGER_VALUE: u16 = 180;
    pub const GPI_TRIGGER_VALUE: u16 = 181;
    pub const ROSPEC_STOP_TRIGGER: u16 = 182;
    pub const AI_SPEC: u16 = 183;
    pub const AI_SPEC_STOP_TRIGGER: u16 = 184;
    pub const TAG_OBSERVATION_TRIGGER: u16 = 185;
    pub const INVENTORY_PARAMETER_SPEC: u16 = 186;
    pub const KEEPALIVE_SPEC: u16 = 220;
    pub const EVENTS_AND_REPORTS: u16 = 226;
    pub const RO_REPORT_SPEC: u16 = 237;
    pub const TAG_REPORT_CONTENT_SELECTOR: u16 = 238;
    pub const TAG_REPORT_DATA: u16 = 240;
    pub const EPC_DATA: u16 = 241;
    pub const RF_SURVEY_REPORT_DATA: u16 = 242;
    pub const READER_EVENT_NOTIFICATION_SPEC: u16 = 244;
    pub const READER_EVENT_NOTIFICATION_DATA: u16 = 246;
    pub const ANTENNA_EVENT: u16 = 255;
    pub const CONNECTION_ATTEMPT_EVENT: u16 = 256;
    pub const CONNECTION_CLOSE_EVENT: u16 = 257;
    pub const LLRP_STATUS: u16 = 287;
    pub const FIELD_ERROR: u16 = 288;
    pub const PARAMETER_ERROR: u16 = 289;
    pub const CUSTOM: u16 = 1023;
}

/// TV parameter types (7 bits) and their fixed value lengths.
pub mod tv {
    pub const ANTENNA_ID: u8 = 1;
    pub const FIRST_SEEN_TIMESTAMP_UTC: u8 = 2;
    pub const FIRST_SEEN_TIMESTAMP_UPTIME: u8 = 3;
    pub const LAST_SEEN_TIMESTAMP_UTC: u8 = 4;
    pub const LAST_SEEN_TIMESTAMP_UPTIME: u8 = 5;
    pub const PEAK_RSSI: u8 = 6;
    pub const CHANNEL_INDEX: u8 = 7;
    pub const TAG_SEEN_COUNT: u8 = 8;
    pub const ROSPEC_ID: u8 = 9;
    pub const INVENTORY_PARAMETER_SPEC_ID: u8 = 10;
    pub const C1G2_CRC: u8 = 11;
    pub const C1G2_PC: u8 = 12;
    pub const EPC_96: u8 = 13;
    pub const SPEC_INDEX: u8 = 14;
    pub const CLIENT_REQUEST_OP_SPEC_RESULT: u8 = 15;
    pub const ACCESS_SPEC_ID: u8 = 16;
    pub const OP_SPEC_ID: u8 = 17;
    pub const C1G2_SINGULATION_DETAILS: u8 = 18;
    /// LLRP 1.1 only.
    pub const C1G2_XPC_W1: u8 = 19;
    /// LLRP 1.1 only.
    pub const C1G2_XPC_W2: u8 = 20;

    /// Value length (excluding the type byte) of a TV parameter, if known.
    pub fn value_len(ty: u8) -> Option<usize> {
        Some(match ty {
            ANTENNA_ID
            | CHANNEL_INDEX
            | TAG_SEEN_COUNT
            | INVENTORY_PARAMETER_SPEC_ID
            | C1G2_CRC
            | C1G2_PC
            | SPEC_INDEX
            | CLIENT_REQUEST_OP_SPEC_RESULT
            | OP_SPEC_ID
            | C1G2_XPC_W1
            | C1G2_XPC_W2 => 2,
            PEAK_RSSI => 1,
            ROSPEC_ID | ACCESS_SPEC_ID | C1G2_SINGULATION_DETAILS => 4,
            FIRST_SEEN_TIMESTAMP_UTC
            | FIRST_SEEN_TIMESTAMP_UPTIME
            | LAST_SEEN_TIMESTAMP_UTC
            | LAST_SEEN_TIMESTAMP_UPTIME => 8,
            EPC_96 => 12,
            _ => return None,
        })
    }
}

/// `LLRPStatus` status codes (subset).
pub mod status {
    pub const M_SUCCESS: u16 = 0;
    pub const M_PARAMETER_ERROR: u16 = 100;
    pub const M_FIELD_ERROR: u16 = 101;
    pub const M_UNEXPECTED_PARAMETER: u16 = 102;
    pub const M_MISSING_PARAMETER: u16 = 103;
    pub const M_DUPLICATE_PARAMETER: u16 = 104;
    pub const M_OVERFLOW_PARAMETER: u16 = 105;
    pub const M_OVERFLOW_FIELD: u16 = 106;
    pub const M_UNKNOWN_PARAMETER: u16 = 107;
    pub const M_UNKNOWN_FIELD: u16 = 108;
    pub const M_UNSUPPORTED_MESSAGE: u16 = 109;
    pub const M_UNSUPPORTED_VERSION: u16 = 110;
    pub const M_UNSUPPORTED_PARAMETER: u16 = 111;
    pub const P_PARAMETER_ERROR: u16 = 200;
    pub const P_FIELD_ERROR: u16 = 201;
    pub const A_INVALID: u16 = 300;
    pub const A_OUT_OF_RANGE: u16 = 301;
    pub const R_DEVICE_ERROR: u16 = 401;
}

/// `ConnectionAttemptEvent` status values.
pub mod connection_attempt {
    pub const SUCCESS: u16 = 0;
    pub const FAILED_READER_INITIATED_CONNECTION_EXISTS: u16 = 1;
    pub const FAILED_CLIENT_INITIATED_CONNECTION_EXISTS: u16 = 2;
    pub const FAILED_OTHER: u16 = 3;
    pub const ANOTHER_CONNECTION_ATTEMPTED: u16 = 4;
}

/// `ROSpecStartTrigger` types.
pub const START_TRIGGER_NULL: u8 = 0;
pub const START_TRIGGER_IMMEDIATE: u8 = 1;
pub const START_TRIGGER_PERIODIC: u8 = 2;
pub const START_TRIGGER_GPI: u8 = 3;
/// `ROSpecStopTrigger` types.
pub const STOP_TRIGGER_NULL: u8 = 0;
pub const STOP_TRIGGER_DURATION: u8 = 1;
/// `AISpecStopTrigger` types (0 null, 1 duration, 2 GPI with timeout, 3 tag observation).
pub const AI_STOP_TRIGGER_NULL: u8 = 0;
pub const AI_STOP_TRIGGER_DURATION: u8 = 1;
/// ROSpec `CurrentState`.
pub const ROSPEC_DISABLED: u8 = 0;
pub const ROSPEC_INACTIVE: u8 = 1;
pub const ROSPEC_ACTIVE: u8 = 2;
/// `ROReportTrigger` values.
pub const REPORT_TRIGGER_NONE: u8 = 0;
pub const REPORT_UPON_N_TAGS_OR_END_OF_AISPEC: u8 = 1;
pub const REPORT_UPON_N_TAGS_OR_END_OF_ROSPEC: u8 = 2;
/// `InventoryParameterSpec` protocol id: EPCglobal Class 1 Gen 2.
pub const PROTOCOL_EPC_C1G2: u8 = 1;
/// `KeepaliveSpec` trigger types.
pub const KEEPALIVE_NULL: u8 = 0;
pub const KEEPALIVE_PERIODIC: u8 = 1;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LlrpError {
    #[error("truncated {0}")]
    Truncated(&'static str),
    #[error("invalid message length {0}")]
    MessageLength(u32),
    #[error("invalid length {length} for parameter type {ty}")]
    ParamLength { ty: u16, length: u16 },
    #[error("unknown TV parameter type {0}")]
    UnknownTv(u8),
    #[error("missing {0}")]
    Missing(&'static str),
}

type Result<T> = std::result::Result<T, LlrpError>;

/// LLRP timestamps are microseconds since the Unix epoch.
pub fn utc_from_micros(us: u64) -> Option<DateTime<Utc>> {
    DateTime::from_timestamp_micros(i64::try_from(us).ok()?)
}

pub fn micros_from_utc(t: DateTime<Utc>) -> u64 {
    t.timestamp_micros().max(0) as u64
}

// ---------------------------------------------------------------------------
// Framing
// ---------------------------------------------------------------------------

/// One message: header fields plus the raw body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub version: u8,
    pub message_type: u16,
    pub message_id: u32,
    pub body: Vec<u8>,
}

impl Frame {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(HEADER_LEN + self.body.len());
        out.extend_from_slice(&((u16::from(self.version & 0x07) << 10) | (self.message_type & 0x3FF)).to_be_bytes());
        out.extend_from_slice(&((HEADER_LEN + self.body.len()) as u32).to_be_bytes());
        out.extend_from_slice(&self.message_id.to_be_bytes());
        out.extend_from_slice(&self.body);
        out
    }

    /// Decodes exactly one message (`bytes` must be the whole message).
    pub fn decode(bytes: &[u8]) -> Result<Frame> {
        let (version, message_type, length, message_id) = parse_header(bytes)?;
        if length as usize != bytes.len() {
            return Err(LlrpError::MessageLength(length));
        }
        Ok(Frame { version, message_type, message_id, body: bytes[HEADER_LEN..].to_vec() })
    }
}

fn parse_header(bytes: &[u8]) -> Result<(u8, u16, u32, u32)> {
    if bytes.len() < HEADER_LEN {
        return Err(LlrpError::Truncated("message header"));
    }
    let word = u16::from_be_bytes([bytes[0], bytes[1]]);
    let length = u32::from_be_bytes([bytes[2], bytes[3], bytes[4], bytes[5]]);
    let id = u32::from_be_bytes([bytes[6], bytes[7], bytes[8], bytes[9]]);
    if (length as usize) < HEADER_LEN || length > MAX_MESSAGE_LEN {
        return Err(LlrpError::MessageLength(length));
    }
    Ok((((word >> 10) & 0x07) as u8, word & 0x3FF, length, id))
}

/// Splits a byte stream into messages. Feed it whatever the socket returns;
/// an error means the stream is desynchronised and the connection should be
/// dropped (LLRP has no resynchronisation marker).
#[derive(Debug, Default)]
pub struct Framer {
    buf: Vec<u8>,
    /// Start of the first unread message: consumed bytes are dropped in one
    /// go, not message by message (quadratic on a burst of reports).
    start: usize,
}

impl Framer {
    pub fn push(&mut self, data: &[u8]) {
        if self.start > 0 && self.start * 2 >= self.buf.len() {
            self.buf.drain(..self.start);
            self.start = 0;
        }
        self.buf.extend_from_slice(data);
    }

    /// Next complete message, `Ok(None)` if more bytes are needed.
    pub fn next_frame(&mut self) -> Result<Option<Frame>> {
        let pending = &self.buf[self.start..];
        if pending.len() < HEADER_LEN {
            return Ok(None);
        }
        let (_, _, length, _) = parse_header(pending)?;
        let length = length as usize;
        if pending.len() < length {
            return Ok(None);
        }
        let frame = Frame::decode(&pending[..length]);
        self.start += length;
        if self.start == self.buf.len() {
            self.buf.clear();
            self.start = 0;
        }
        frame.map(Some)
    }

    /// Bytes waiting for the rest of their message.
    pub fn buffered(&self) -> usize {
        self.buf.len() - self.start
    }
}

// ---------------------------------------------------------------------------
// Byte helpers
// ---------------------------------------------------------------------------

#[derive(Default)]
struct Writer(Vec<u8>);

impl Writer {
    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    fn u16(&mut self, v: u16) {
        self.0.extend_from_slice(&v.to_be_bytes());
    }
    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_be_bytes());
    }
    fn u64(&mut self, v: u64) {
        self.0.extend_from_slice(&v.to_be_bytes());
    }
    fn bytes(&mut self, v: &[u8]) {
        self.0.extend_from_slice(v);
    }
    /// TLV parameter; the length is patched in once the body is written.
    fn tlv(&mut self, ty: u16, body: impl FnOnce(&mut Writer)) {
        let at = self.0.len();
        self.u16(ty & 0x3FF);
        self.u16(0);
        body(self);
        let len = (self.0.len() - at) as u16;
        self.0[at + 2..at + 4].copy_from_slice(&len.to_be_bytes());
    }
    fn tv_u8(&mut self, ty: u8, v: u8) {
        self.u8(0x80 | ty);
        self.u8(v);
    }
    fn tv_u16(&mut self, ty: u8, v: u16) {
        self.u8(0x80 | ty);
        self.u16(v);
    }
    fn tv_u32(&mut self, ty: u8, v: u32) {
        self.u8(0x80 | ty);
        self.u32(v);
    }
    fn tv_u64(&mut self, ty: u8, v: u64) {
        self.u8(0x80 | ty);
        self.u64(v);
    }
}

struct Reader<'a> {
    buf: &'a [u8],
    what: &'static str,
}

impl<'a> Reader<'a> {
    fn new(buf: &'a [u8], what: &'static str) -> Self {
        Self { buf, what }
    }
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        if self.buf.len() < n {
            return Err(LlrpError::Truncated(self.what));
        }
        let (head, tail) = self.buf.split_at(n);
        self.buf = tail;
        Ok(head)
    }
    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16> {
        let b = self.take(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }
    fn u32(&mut self) -> Result<u32> {
        let b = self.take(4)?;
        Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn u64(&mut self) -> Result<u64> {
        let b = self.take(8)?;
        let mut a = [0u8; 8];
        a.copy_from_slice(b);
        Ok(u64::from_be_bytes(a))
    }
    fn rest(&mut self) -> &'a [u8] {
        std::mem::take(&mut self.buf)
    }
}

/// A raw parameter: its type and value bytes (without the header).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Param<'a> {
    Tlv { ty: u16, body: &'a [u8] },
    Tv { ty: u8, value: &'a [u8] },
}

/// Iterates the parameters in `buf`. Stops after the first error.
pub fn params(buf: &[u8]) -> Params<'_> {
    Params { buf, failed: false }
}

pub struct Params<'a> {
    buf: &'a [u8],
    failed: bool,
}

impl<'a> Params<'a> {
    fn next_param(&mut self) -> Result<Param<'a>> {
        let first = self.buf[0];
        if first & 0x80 != 0 {
            let ty = first & 0x7F;
            let len = tv::value_len(ty).ok_or(LlrpError::UnknownTv(ty))?;
            if self.buf.len() < 1 + len {
                return Err(LlrpError::Truncated("TV parameter"));
            }
            let value = &self.buf[1..1 + len];
            self.buf = &self.buf[1 + len..];
            return Ok(Param::Tv { ty, value });
        }
        if self.buf.len() < 4 {
            return Err(LlrpError::Truncated("TLV parameter header"));
        }
        let ty = u16::from_be_bytes([self.buf[0], self.buf[1]]) & 0x3FF;
        let length = u16::from_be_bytes([self.buf[2], self.buf[3]]);
        if (length as usize) < 4 || length as usize > self.buf.len() {
            return Err(LlrpError::ParamLength { ty, length });
        }
        let body = &self.buf[4..length as usize];
        self.buf = &self.buf[length as usize..];
        Ok(Param::Tlv { ty, body })
    }
}

impl<'a> Iterator for Params<'a> {
    type Item = Result<Param<'a>>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.failed || self.buf.is_empty() {
            return None;
        }
        let item = self.next_param();
        self.failed = item.is_err();
        Some(item)
    }
}

fn tv_u16(value: &[u8]) -> u16 {
    u16::from_be_bytes([value[0], value[1]])
}
fn tv_u32(value: &[u8]) -> u32 {
    u32::from_be_bytes([value[0], value[1], value[2], value[3]])
}
fn tv_u64(value: &[u8]) -> u64 {
    let mut a = [0u8; 8];
    a.copy_from_slice(&value[..8]);
    u64::from_be_bytes(a)
}

// ---------------------------------------------------------------------------
// Parameters
// ---------------------------------------------------------------------------

/// `LLRPStatus` (287). Nested `FieldError`/`ParameterError` are skipped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LlrpStatus {
    pub code: u16,
    pub description: String,
}

impl LlrpStatus {
    pub fn success() -> Self {
        Self { code: status::M_SUCCESS, description: String::new() }
    }

    pub fn new(code: u16, description: impl Into<String>) -> Self {
        Self { code, description: description.into() }
    }

    pub fn is_success(&self) -> bool {
        self.code == status::M_SUCCESS
    }

    fn write(&self, w: &mut Writer) {
        w.tlv(param::LLRP_STATUS, |w| {
            let text = self.description.as_bytes();
            let text = &text[..text.len().min(u16::MAX as usize - 16)];
            w.u16(self.code);
            w.u16(text.len() as u16);
            w.bytes(text);
        });
    }

    fn read(body: &[u8]) -> Result<Self> {
        let mut r = Reader::new(body, "LLRPStatus");
        let code = r.u16()?;
        let n = r.u16()? as usize;
        let description = String::from_utf8_lossy(r.take(n)?).into_owned();
        for p in params(r.rest()) {
            p?;
        }
        Ok(Self { code, description })
    }

    /// First `LLRPStatus` among `body`'s parameters.
    fn find(body: &[u8]) -> Result<Self> {
        for p in params(body) {
            if let Param::Tlv { ty: param::LLRP_STATUS, body } = p? {
                return Self::read(body);
            }
        }
        Err(LlrpError::Missing("LLRPStatus"))
    }
}

/// `KeepaliveSpec` (220).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeepaliveSpec {
    pub trigger: u8,
    /// Milliseconds between `KEEPALIVE` messages.
    pub period_ms: u32,
}

impl KeepaliveSpec {
    pub fn periodic(period_ms: u32) -> Self {
        Self { trigger: KEEPALIVE_PERIODIC, period_ms }
    }

    pub fn disabled() -> Self {
        Self { trigger: KEEPALIVE_NULL, period_ms: 0 }
    }
}

/// `SET_READER_CONFIG` fields we model. Other parameters (antenna
/// configuration, event notification spec…) are skipped on decode.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SetReaderConfig {
    pub reset_to_factory_default: bool,
    pub keepalive: Option<KeepaliveSpec>,
    /// `EventsAndReports` (226) `HoldEventsAndReportsUponReconnect`.
    pub hold_events_and_reports: Option<bool>,
}

/// `ReaderEventNotificationData` (246): timestamp plus the events we model.
/// Other events (antenna, ROSpec, AISpec, GPI…) are skipped.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReaderEventNotificationData {
    /// `UTCTimestamp` (128), µs since the epoch.
    pub timestamp_utc_us: Option<u64>,
    /// `Uptime` (129), µs since reader boot.
    pub uptime_us: Option<u64>,
    /// `ConnectionAttemptEvent` (256) status, see [`connection_attempt`].
    pub connection_attempt: Option<u16>,
    /// `ConnectionCloseEvent` (257): the reader is closing the connection.
    pub connection_close: bool,
}

impl ReaderEventNotificationData {
    pub fn connection_attempt(status: u16, utc_us: u64) -> Self {
        Self { timestamp_utc_us: Some(utc_us), connection_attempt: Some(status), ..Self::default() }
    }

    fn write(&self, w: &mut Writer) {
        w.tlv(param::READER_EVENT_NOTIFICATION_DATA, |w| {
            match (self.timestamp_utc_us, self.uptime_us) {
                (Some(t), _) => w.tlv(param::UTC_TIMESTAMP, |w| w.u64(t)),
                (None, Some(t)) => w.tlv(param::UPTIME, |w| w.u64(t)),
                // The timestamp is mandatory; 0 rather than an invalid message.
                (None, None) => w.tlv(param::UTC_TIMESTAMP, |w| w.u64(0)),
            }
            if let Some(status) = self.connection_attempt {
                w.tlv(param::CONNECTION_ATTEMPT_EVENT, |w| w.u16(status));
            }
            if self.connection_close {
                w.tlv(param::CONNECTION_CLOSE_EVENT, |_| {});
            }
        });
    }

    fn read(body: &[u8]) -> Result<Self> {
        let mut data = Self::default();
        for p in params(body) {
            match p? {
                Param::Tlv { ty: param::UTC_TIMESTAMP, body } => {
                    data.timestamp_utc_us = Some(Reader::new(body, "UTCTimestamp").u64()?)
                }
                Param::Tlv { ty: param::UPTIME, body } => data.uptime_us = Some(Reader::new(body, "Uptime").u64()?),
                Param::Tlv { ty: param::CONNECTION_ATTEMPT_EVENT, body } => {
                    data.connection_attempt = Some(Reader::new(body, "ConnectionAttemptEvent").u16()?)
                }
                Param::Tlv { ty: param::CONNECTION_CLOSE_EVENT, .. } => data.connection_close = true,
                _ => {}
            }
        }
        Ok(data)
    }
}

/// `TagReportContentSelector` (238): which optional fields each
/// `TagReportData` carries. On the wire: ten flags from the MSB of a u16, in
/// this field order, then six reserved bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TagReportContentSelector {
    pub rospec_id: bool,
    pub spec_index: bool,
    pub inventory_parameter_spec_id: bool,
    pub antenna_id: bool,
    pub channel_index: bool,
    pub peak_rssi: bool,
    pub first_seen_timestamp: bool,
    pub last_seen_timestamp: bool,
    pub tag_seen_count: bool,
    pub access_spec_id: bool,
}

impl TagReportContentSelector {
    /// What race timing needs: antenna, peak RSSI, first/last seen, count.
    pub fn timing() -> Self {
        Self {
            antenna_id: true,
            peak_rssi: true,
            first_seen_timestamp: true,
            last_seen_timestamp: true,
            tag_seen_count: true,
            ..Self::default()
        }
    }

    fn flags(&self) -> [bool; 10] {
        [
            self.rospec_id,
            self.spec_index,
            self.inventory_parameter_spec_id,
            self.antenna_id,
            self.channel_index,
            self.peak_rssi,
            self.first_seen_timestamp,
            self.last_seen_timestamp,
            self.tag_seen_count,
            self.access_spec_id,
        ]
    }

    pub fn bits(&self) -> u16 {
        self.flags().iter().enumerate().fold(0, |acc, (i, on)| if *on { acc | (0x8000 >> i) } else { acc })
    }

    pub fn from_bits(bits: u16) -> Self {
        let on = |i: u16| bits & (0x8000 >> i) != 0;
        Self {
            rospec_id: on(0),
            spec_index: on(1),
            inventory_parameter_spec_id: on(2),
            antenna_id: on(3),
            channel_index: on(4),
            peak_rssi: on(5),
            first_seen_timestamp: on(6),
            last_seen_timestamp: on(7),
            tag_seen_count: on(8),
            access_spec_id: on(9),
        }
    }
}

/// `ROReportSpec` (237).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoReportSpec {
    /// See `REPORT_*` constants.
    pub trigger: u8,
    pub n: u16,
    pub content: TagReportContentSelector,
}

/// `InventoryParameterSpec` (186). Antenna configurations are not modelled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InventoryParameterSpec {
    pub id: u16,
    pub protocol_id: u8,
}

/// `AISpec` (183).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiSpec {
    /// Antenna ids; a `0` means every antenna.
    pub antenna_ids: Vec<u16>,
    /// `AISpecStopTrigger` type and duration (ms, for type 1).
    pub stop_trigger: u8,
    pub stop_duration_ms: u32,
    pub inventory_parameter_specs: Vec<InventoryParameterSpec>,
}

impl AiSpec {
    pub fn includes_antenna(&self, antenna: u16) -> bool {
        self.antenna_ids.is_empty() || self.antenna_ids.iter().any(|a| *a == 0 || *a == antenna)
    }
}

/// `ROSpec` (177). Periodic/GPI start triggers, GPI stop triggers, RF survey
/// and loop specs are not modelled: their parameters are skipped on decode
/// and never emitted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoSpec {
    /// Non-zero (0 addresses every ROSpec in the ROSpec commands).
    pub rospec_id: u32,
    pub priority: u8,
    /// See `ROSPEC_*` states; `ADD_ROSPEC` requires [`ROSPEC_DISABLED`].
    pub current_state: u8,
    pub start_trigger: u8,
    pub stop_trigger: u8,
    pub stop_duration_ms: u32,
    pub ai_specs: Vec<AiSpec>,
    pub report: Option<RoReportSpec>,
}

impl RoSpec {
    /// Continuous Gen2 inventory: starts as soon as it is enabled, never
    /// stops on its own, and reports every tag as soon as it is seen
    /// (`N = 1`) with antenna, peak RSSI, first/last seen and seen count.
    /// Empty `antennas` = every antenna.
    pub fn inventory(rospec_id: u32, antennas: &[u16]) -> Self {
        Self {
            rospec_id,
            priority: 0,
            current_state: ROSPEC_DISABLED,
            start_trigger: START_TRIGGER_IMMEDIATE,
            stop_trigger: STOP_TRIGGER_NULL,
            stop_duration_ms: 0,
            ai_specs: vec![AiSpec {
                antenna_ids: if antennas.is_empty() { vec![0] } else { antennas.to_vec() },
                stop_trigger: AI_STOP_TRIGGER_NULL,
                stop_duration_ms: 0,
                inventory_parameter_specs: vec![InventoryParameterSpec { id: 1, protocol_id: PROTOCOL_EPC_C1G2 }],
            }],
            report: Some(RoReportSpec {
                trigger: REPORT_UPON_N_TAGS_OR_END_OF_ROSPEC,
                n: 1,
                content: TagReportContentSelector::timing(),
            }),
        }
    }

    fn write(&self, w: &mut Writer) {
        w.tlv(param::ROSPEC, |w| {
            w.u32(self.rospec_id);
            w.u8(self.priority);
            w.u8(self.current_state);
            w.tlv(param::RO_BOUNDARY_SPEC, |w| {
                w.tlv(param::ROSPEC_START_TRIGGER, |w| w.u8(self.start_trigger));
                w.tlv(param::ROSPEC_STOP_TRIGGER, |w| {
                    w.u8(self.stop_trigger);
                    w.u32(self.stop_duration_ms);
                });
            });
            for ai in &self.ai_specs {
                w.tlv(param::AI_SPEC, |w| {
                    w.u16(ai.antenna_ids.len() as u16);
                    for a in &ai.antenna_ids {
                        w.u16(*a);
                    }
                    w.tlv(param::AI_SPEC_STOP_TRIGGER, |w| {
                        w.u8(ai.stop_trigger);
                        w.u32(ai.stop_duration_ms);
                    });
                    for ips in &ai.inventory_parameter_specs {
                        w.tlv(param::INVENTORY_PARAMETER_SPEC, |w| {
                            w.u16(ips.id);
                            w.u8(ips.protocol_id);
                        });
                    }
                });
            }
            if let Some(report) = &self.report {
                w.tlv(param::RO_REPORT_SPEC, |w| {
                    w.u8(report.trigger);
                    w.u16(report.n);
                    w.tlv(param::TAG_REPORT_CONTENT_SELECTOR, |w| w.u16(report.content.bits()));
                });
            }
        });
    }

    fn read(body: &[u8]) -> Result<Self> {
        let mut r = Reader::new(body, "ROSpec");
        let mut spec = RoSpec {
            rospec_id: r.u32()?,
            priority: r.u8()?,
            current_state: r.u8()?,
            start_trigger: START_TRIGGER_NULL,
            stop_trigger: STOP_TRIGGER_NULL,
            stop_duration_ms: 0,
            ai_specs: Vec::new(),
            report: None,
        };
        let mut boundary = false;
        for p in params(r.rest()) {
            match p? {
                Param::Tlv { ty: param::RO_BOUNDARY_SPEC, body } => {
                    boundary = true;
                    for p in params(body) {
                        match p? {
                            Param::Tlv { ty: param::ROSPEC_START_TRIGGER, body } => {
                                spec.start_trigger = Reader::new(body, "ROSpecStartTrigger").u8()?
                            }
                            Param::Tlv { ty: param::ROSPEC_STOP_TRIGGER, body } => {
                                let mut r = Reader::new(body, "ROSpecStopTrigger");
                                spec.stop_trigger = r.u8()?;
                                spec.stop_duration_ms = r.u32()?;
                            }
                            _ => {}
                        }
                    }
                }
                Param::Tlv { ty: param::AI_SPEC, body } => spec.ai_specs.push(read_ai_spec(body)?),
                Param::Tlv { ty: param::RO_REPORT_SPEC, body } => {
                    let mut r = Reader::new(body, "ROReportSpec");
                    let trigger = r.u8()?;
                    let n = r.u16()?;
                    let mut content = TagReportContentSelector::default();
                    for p in params(r.rest()) {
                        if let Param::Tlv { ty: param::TAG_REPORT_CONTENT_SELECTOR, body } = p? {
                            content = TagReportContentSelector::from_bits(
                                Reader::new(body, "TagReportContentSelector").u16()?,
                            );
                        }
                    }
                    spec.report = Some(RoReportSpec { trigger, n, content });
                }
                _ => {}
            }
        }
        if !boundary {
            return Err(LlrpError::Missing("ROBoundarySpec"));
        }
        Ok(spec)
    }
}

fn read_ai_spec(body: &[u8]) -> Result<AiSpec> {
    let mut r = Reader::new(body, "AISpec");
    let count = r.u16()?;
    let antenna_ids = (0..count).map(|_| r.u16()).collect::<Result<Vec<_>>>()?;
    let mut ai = AiSpec {
        antenna_ids,
        stop_trigger: AI_STOP_TRIGGER_NULL,
        stop_duration_ms: 0,
        inventory_parameter_specs: Vec::new(),
    };
    for p in params(r.rest()) {
        match p? {
            Param::Tlv { ty: param::AI_SPEC_STOP_TRIGGER, body } => {
                let mut r = Reader::new(body, "AISpecStopTrigger");
                ai.stop_trigger = r.u8()?;
                ai.stop_duration_ms = r.u32()?;
            }
            Param::Tlv { ty: param::INVENTORY_PARAMETER_SPEC, body } => {
                let mut r = Reader::new(body, "InventoryParameterSpec");
                ai.inventory_parameter_specs.push(InventoryParameterSpec { id: r.u16()?, protocol_id: r.u8()? });
            }
            _ => {}
        }
    }
    Ok(ai)
}

/// `TagReportData` (240): one tag (or one tag/antenna pair, depending on
/// the reader's report accumulation) in an `RO_ACCESS_REPORT`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TagReportData {
    /// EPC bytes (bit length rounded up to whole bytes).
    pub epc: Vec<u8>,
    pub epc_bits: u16,
    pub rospec_id: Option<u32>,
    pub spec_index: Option<u16>,
    pub inventory_parameter_spec_id: Option<u16>,
    pub antenna_id: Option<u16>,
    /// dBm.
    pub peak_rssi: Option<i8>,
    pub channel_index: Option<u16>,
    /// µs since the Unix epoch.
    pub first_seen_utc_us: Option<u64>,
    /// µs since reader boot.
    pub first_seen_uptime_us: Option<u64>,
    pub last_seen_utc_us: Option<u64>,
    pub last_seen_uptime_us: Option<u64>,
    pub tag_seen_count: Option<u16>,
    /// Gen2 protocol control word (`C1G2-PC`, TV 12).
    pub pc: Option<u16>,
    /// Gen2 CRC (`C1G2-CRC`, TV 11).
    pub crc: Option<u16>,
    pub access_spec_id: Option<u32>,
}

impl TagReportData {
    /// Upper-case hex EPC.
    pub fn epc_hex(&self) -> String {
        self.epc.iter().map(|b| format!("{b:02X}")).collect()
    }

    pub fn first_seen(&self) -> Option<DateTime<Utc>> {
        self.first_seen_utc_us.and_then(utc_from_micros)
    }

    pub fn last_seen(&self) -> Option<DateTime<Utc>> {
        self.last_seen_utc_us.and_then(utc_from_micros)
    }

    /// Fields are written in the order of the spec's `TagReportData`
    /// definition; EPC-96 (TV 13) when the EPC is exactly 96 bits.
    fn write(&self, w: &mut Writer) {
        w.tlv(param::TAG_REPORT_DATA, |w| {
            if self.epc_bits == 96 && self.epc.len() == 12 {
                w.u8(0x80 | tv::EPC_96);
                w.bytes(&self.epc);
            } else {
                w.tlv(param::EPC_DATA, |w| {
                    w.u16(self.epc_bits);
                    w.bytes(&self.epc);
                });
            }
            if let Some(v) = self.rospec_id {
                w.tv_u32(tv::ROSPEC_ID, v);
            }
            if let Some(v) = self.spec_index {
                w.tv_u16(tv::SPEC_INDEX, v);
            }
            if let Some(v) = self.inventory_parameter_spec_id {
                w.tv_u16(tv::INVENTORY_PARAMETER_SPEC_ID, v);
            }
            if let Some(v) = self.antenna_id {
                w.tv_u16(tv::ANTENNA_ID, v);
            }
            if let Some(v) = self.peak_rssi {
                w.tv_u8(tv::PEAK_RSSI, v as u8);
            }
            if let Some(v) = self.channel_index {
                w.tv_u16(tv::CHANNEL_INDEX, v);
            }
            if let Some(v) = self.first_seen_utc_us {
                w.tv_u64(tv::FIRST_SEEN_TIMESTAMP_UTC, v);
            }
            if let Some(v) = self.first_seen_uptime_us {
                w.tv_u64(tv::FIRST_SEEN_TIMESTAMP_UPTIME, v);
            }
            if let Some(v) = self.last_seen_utc_us {
                w.tv_u64(tv::LAST_SEEN_TIMESTAMP_UTC, v);
            }
            if let Some(v) = self.last_seen_uptime_us {
                w.tv_u64(tv::LAST_SEEN_TIMESTAMP_UPTIME, v);
            }
            if let Some(v) = self.tag_seen_count {
                w.tv_u16(tv::TAG_SEEN_COUNT, v);
            }
            // AirProtocolTagData. Readers send PC then CRC; decoding does not
            // depend on the order.
            if let Some(v) = self.pc {
                w.tv_u16(tv::C1G2_PC, v);
            }
            if let Some(v) = self.crc {
                w.tv_u16(tv::C1G2_CRC, v);
            }
            if let Some(v) = self.access_spec_id {
                w.tv_u32(tv::ACCESS_SPEC_ID, v);
            }
        });
    }

    fn read(body: &[u8]) -> Result<Self> {
        let mut t = TagReportData::default();
        let mut has_epc = false;
        for p in params(body) {
            match p? {
                Param::Tlv { ty: param::EPC_DATA, body } => {
                    let mut r = Reader::new(body, "EPCData");
                    t.epc_bits = r.u16()?;
                    t.epc = r.take(usize::from(t.epc_bits).div_ceil(8))?.to_vec();
                    has_epc = true;
                }
                Param::Tv { ty: tv::EPC_96, value } => {
                    t.epc = value.to_vec();
                    t.epc_bits = 96;
                    has_epc = true;
                }
                Param::Tv { ty: tv::ROSPEC_ID, value } => t.rospec_id = Some(tv_u32(value)),
                Param::Tv { ty: tv::SPEC_INDEX, value } => t.spec_index = Some(tv_u16(value)),
                Param::Tv { ty: tv::INVENTORY_PARAMETER_SPEC_ID, value } => {
                    t.inventory_parameter_spec_id = Some(tv_u16(value))
                }
                Param::Tv { ty: tv::ANTENNA_ID, value } => t.antenna_id = Some(tv_u16(value)),
                Param::Tv { ty: tv::PEAK_RSSI, value } => t.peak_rssi = Some(value[0] as i8),
                Param::Tv { ty: tv::CHANNEL_INDEX, value } => t.channel_index = Some(tv_u16(value)),
                Param::Tv { ty: tv::FIRST_SEEN_TIMESTAMP_UTC, value } => t.first_seen_utc_us = Some(tv_u64(value)),
                Param::Tv { ty: tv::FIRST_SEEN_TIMESTAMP_UPTIME, value } => {
                    t.first_seen_uptime_us = Some(tv_u64(value))
                }
                Param::Tv { ty: tv::LAST_SEEN_TIMESTAMP_UTC, value } => t.last_seen_utc_us = Some(tv_u64(value)),
                Param::Tv { ty: tv::LAST_SEEN_TIMESTAMP_UPTIME, value } => t.last_seen_uptime_us = Some(tv_u64(value)),
                Param::Tv { ty: tv::TAG_SEEN_COUNT, value } => t.tag_seen_count = Some(tv_u16(value)),
                Param::Tv { ty: tv::C1G2_PC, value } => t.pc = Some(tv_u16(value)),
                Param::Tv { ty: tv::C1G2_CRC, value } => t.crc = Some(tv_u16(value)),
                Param::Tv { ty: tv::ACCESS_SPEC_ID, value } => t.access_spec_id = Some(tv_u32(value)),
                // OpSpec results, custom parameters, XPC words…
                _ => {}
            }
        }
        if !has_epc {
            return Err(LlrpError::Missing("EPC"));
        }
        Ok(t)
    }
}

// ---------------------------------------------------------------------------
// Messages
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    /// `RequestedData`: 0 all, 1 general device, 2 LLRP, 3 regulatory, 4 air protocol.
    GetReaderCapabilities {
        requested_data: u8,
    },
    /// Capability parameters after the status are skipped.
    GetReaderCapabilitiesResponse {
        status: LlrpStatus,
    },
    SetReaderConfig(SetReaderConfig),
    SetReaderConfigResponse {
        status: LlrpStatus,
    },
    CloseConnection,
    CloseConnectionResponse {
        status: LlrpStatus,
    },
    AddRospec(RoSpec),
    AddRospecResponse {
        status: LlrpStatus,
    },
    /// `rospec_id` 0 = every ROSpec.
    DeleteRospec {
        rospec_id: u32,
    },
    DeleteRospecResponse {
        status: LlrpStatus,
    },
    StartRospec {
        rospec_id: u32,
    },
    StartRospecResponse {
        status: LlrpStatus,
    },
    StopRospec {
        rospec_id: u32,
    },
    StopRospecResponse {
        status: LlrpStatus,
    },
    EnableRospec {
        rospec_id: u32,
    },
    EnableRospecResponse {
        status: LlrpStatus,
    },
    DisableRospec {
        rospec_id: u32,
    },
    DisableRospecResponse {
        status: LlrpStatus,
    },
    /// Tag reports; RF survey and custom parameters are skipped.
    RoAccessReport {
        tags: Vec<TagReportData>,
    },
    Keepalive,
    KeepaliveAck,
    ReaderEventNotification(ReaderEventNotificationData),
    EnableEventsAndReports,
    ErrorMessage {
        status: LlrpStatus,
    },
    /// Any other message type, body untouched.
    Other {
        message_type: u16,
        body: Vec<u8>,
    },
}

/// Response type for a request type, if it has one.
pub fn response_type(request: u16) -> Option<u16> {
    Some(match request {
        msg::GET_READER_CAPABILITIES => msg::GET_READER_CAPABILITIES_RESPONSE,
        msg::GET_READER_CONFIG => msg::GET_READER_CONFIG_RESPONSE,
        msg::SET_READER_CONFIG => msg::SET_READER_CONFIG_RESPONSE,
        msg::CLOSE_CONNECTION => msg::CLOSE_CONNECTION_RESPONSE,
        msg::ADD_ROSPEC..=msg::GET_ROSPECS => request + 10,
        _ => return None,
    })
}

impl Message {
    pub fn message_type(&self) -> u16 {
        match self {
            Message::GetReaderCapabilities { .. } => msg::GET_READER_CAPABILITIES,
            Message::GetReaderCapabilitiesResponse { .. } => msg::GET_READER_CAPABILITIES_RESPONSE,
            Message::SetReaderConfig(_) => msg::SET_READER_CONFIG,
            Message::SetReaderConfigResponse { .. } => msg::SET_READER_CONFIG_RESPONSE,
            Message::CloseConnection => msg::CLOSE_CONNECTION,
            Message::CloseConnectionResponse { .. } => msg::CLOSE_CONNECTION_RESPONSE,
            Message::AddRospec(_) => msg::ADD_ROSPEC,
            Message::AddRospecResponse { .. } => msg::ADD_ROSPEC_RESPONSE,
            Message::DeleteRospec { .. } => msg::DELETE_ROSPEC,
            Message::DeleteRospecResponse { .. } => msg::DELETE_ROSPEC_RESPONSE,
            Message::StartRospec { .. } => msg::START_ROSPEC,
            Message::StartRospecResponse { .. } => msg::START_ROSPEC_RESPONSE,
            Message::StopRospec { .. } => msg::STOP_ROSPEC,
            Message::StopRospecResponse { .. } => msg::STOP_ROSPEC_RESPONSE,
            Message::EnableRospec { .. } => msg::ENABLE_ROSPEC,
            Message::EnableRospecResponse { .. } => msg::ENABLE_ROSPEC_RESPONSE,
            Message::DisableRospec { .. } => msg::DISABLE_ROSPEC,
            Message::DisableRospecResponse { .. } => msg::DISABLE_ROSPEC_RESPONSE,
            Message::RoAccessReport { .. } => msg::RO_ACCESS_REPORT,
            Message::Keepalive => msg::KEEPALIVE,
            Message::KeepaliveAck => msg::KEEPALIVE_ACK,
            Message::ReaderEventNotification(_) => msg::READER_EVENT_NOTIFICATION,
            Message::EnableEventsAndReports => msg::ENABLE_EVENTS_AND_REPORTS,
            Message::ErrorMessage { .. } => msg::ERROR_MESSAGE,
            Message::Other { message_type, .. } => *message_type,
        }
    }

    /// The `LLRPStatus` of a response or error message.
    pub fn status(&self) -> Option<&LlrpStatus> {
        match self {
            Message::GetReaderCapabilitiesResponse { status }
            | Message::SetReaderConfigResponse { status }
            | Message::CloseConnectionResponse { status }
            | Message::AddRospecResponse { status }
            | Message::DeleteRospecResponse { status }
            | Message::StartRospecResponse { status }
            | Message::StopRospecResponse { status }
            | Message::EnableRospecResponse { status }
            | Message::DisableRospecResponse { status }
            | Message::ErrorMessage { status } => Some(status),
            _ => None,
        }
    }

    pub fn encode_body(&self) -> Vec<u8> {
        let mut w = Writer::default();
        match self {
            Message::GetReaderCapabilities { requested_data } => w.u8(*requested_data),
            Message::SetReaderConfig(c) => {
                w.u8(if c.reset_to_factory_default { 0x80 } else { 0 });
                if let Some(k) = c.keepalive {
                    w.tlv(param::KEEPALIVE_SPEC, |w| {
                        w.u8(k.trigger);
                        w.u32(k.period_ms);
                    });
                }
                if let Some(hold) = c.hold_events_and_reports {
                    w.tlv(param::EVENTS_AND_REPORTS, |w| w.u8(if hold { 0x80 } else { 0 }));
                }
            }
            Message::AddRospec(spec) => spec.write(&mut w),
            Message::DeleteRospec { rospec_id }
            | Message::StartRospec { rospec_id }
            | Message::StopRospec { rospec_id }
            | Message::EnableRospec { rospec_id }
            | Message::DisableRospec { rospec_id } => w.u32(*rospec_id),
            Message::RoAccessReport { tags } => {
                for t in tags {
                    t.write(&mut w);
                }
            }
            Message::ReaderEventNotification(data) => data.write(&mut w),
            Message::CloseConnection | Message::Keepalive | Message::KeepaliveAck | Message::EnableEventsAndReports => {
            }
            Message::Other { body, .. } => w.bytes(body),
            other => {
                if let Some(status) = other.status() {
                    status.write(&mut w);
                }
            }
        }
        w.0
    }

    /// LLRP 1.0.1 frame with this message.
    pub fn to_frame(&self, message_id: u32) -> Frame {
        Frame { version: VERSION_1_0_1, message_type: self.message_type(), message_id, body: self.encode_body() }
    }

    /// Wire bytes (LLRP 1.0.1 header).
    pub fn encode(&self, message_id: u32) -> Vec<u8> {
        self.to_frame(message_id).encode()
    }

    pub fn decode(frame: &Frame) -> Result<Message> {
        let body = frame.body.as_slice();
        let rospec_id = || Reader::new(body, "ROSpecID").u32();
        let status = || LlrpStatus::find(body);
        Ok(match frame.message_type {
            msg::GET_READER_CAPABILITIES => {
                Message::GetReaderCapabilities { requested_data: Reader::new(body, "RequestedData").u8()? }
            }
            msg::GET_READER_CAPABILITIES_RESPONSE => Message::GetReaderCapabilitiesResponse { status: status()? },
            msg::SET_READER_CONFIG => {
                let mut r = Reader::new(body, "SET_READER_CONFIG");
                let mut c = SetReaderConfig { reset_to_factory_default: r.u8()? & 0x80 != 0, ..Default::default() };
                for p in params(r.rest()) {
                    match p? {
                        Param::Tlv { ty: param::KEEPALIVE_SPEC, body } => {
                            let mut r = Reader::new(body, "KeepaliveSpec");
                            c.keepalive = Some(KeepaliveSpec { trigger: r.u8()?, period_ms: r.u32()? });
                        }
                        Param::Tlv { ty: param::EVENTS_AND_REPORTS, body } => {
                            c.hold_events_and_reports = Some(Reader::new(body, "EventsAndReports").u8()? & 0x80 != 0);
                        }
                        _ => {}
                    }
                }
                Message::SetReaderConfig(c)
            }
            msg::SET_READER_CONFIG_RESPONSE => Message::SetReaderConfigResponse { status: status()? },
            msg::CLOSE_CONNECTION => Message::CloseConnection,
            msg::CLOSE_CONNECTION_RESPONSE => Message::CloseConnectionResponse { status: status()? },
            msg::ADD_ROSPEC => {
                let mut spec = None;
                for p in params(body) {
                    if let Param::Tlv { ty: param::ROSPEC, body } = p? {
                        spec = Some(RoSpec::read(body)?);
                    }
                }
                Message::AddRospec(spec.ok_or(LlrpError::Missing("ROSpec"))?)
            }
            msg::ADD_ROSPEC_RESPONSE => Message::AddRospecResponse { status: status()? },
            msg::DELETE_ROSPEC => Message::DeleteRospec { rospec_id: rospec_id()? },
            msg::DELETE_ROSPEC_RESPONSE => Message::DeleteRospecResponse { status: status()? },
            msg::START_ROSPEC => Message::StartRospec { rospec_id: rospec_id()? },
            msg::START_ROSPEC_RESPONSE => Message::StartRospecResponse { status: status()? },
            msg::STOP_ROSPEC => Message::StopRospec { rospec_id: rospec_id()? },
            msg::STOP_ROSPEC_RESPONSE => Message::StopRospecResponse { status: status()? },
            msg::ENABLE_ROSPEC => Message::EnableRospec { rospec_id: rospec_id()? },
            msg::ENABLE_ROSPEC_RESPONSE => Message::EnableRospecResponse { status: status()? },
            msg::DISABLE_ROSPEC => Message::DisableRospec { rospec_id: rospec_id()? },
            msg::DISABLE_ROSPEC_RESPONSE => Message::DisableRospecResponse { status: status()? },
            msg::RO_ACCESS_REPORT => {
                let mut tags = Vec::new();
                for p in params(body) {
                    if let Param::Tlv { ty: param::TAG_REPORT_DATA, body } = p? {
                        tags.push(TagReportData::read(body)?);
                    }
                }
                Message::RoAccessReport { tags }
            }
            msg::KEEPALIVE => Message::Keepalive,
            msg::KEEPALIVE_ACK => Message::KeepaliveAck,
            msg::READER_EVENT_NOTIFICATION => {
                let mut data = None;
                for p in params(body) {
                    if let Param::Tlv { ty: param::READER_EVENT_NOTIFICATION_DATA, body } = p? {
                        data = Some(ReaderEventNotificationData::read(body)?);
                    }
                }
                Message::ReaderEventNotification(data.ok_or(LlrpError::Missing("ReaderEventNotificationData"))?)
            }
            msg::ENABLE_EVENTS_AND_REPORTS => Message::EnableEventsAndReports,
            msg::ERROR_MESSAGE => Message::ErrorMessage { status: status()? },
            message_type => Message::Other { message_type, body: body.to_vec() },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        let s: String = s.split_whitespace().collect();
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }

    fn roundtrip(message: &Message) -> Message {
        let bytes = message.encode(42);
        let frame = Frame::decode(&bytes).unwrap();
        assert_eq!(frame.message_id, 42);
        assert_eq!(frame.version, VERSION_1_0_1);
        assert_eq!(frame.message_type, message.message_type());
        Message::decode(&frame).unwrap()
    }

    #[test]
    fn keepalive_and_ack_are_bare_headers() {
        assert_eq!(Message::Keepalive.encode(7), hex("043E 0000000A 00000007"));
        assert_eq!(Message::KeepaliveAck.encode(7), hex("0448 0000000A 00000007"));
        assert_eq!(Message::CloseConnection.encode(1), hex("040E 0000000A 00000001"));
        assert_eq!(Message::EnableEventsAndReports.encode(2), hex("0440 0000000A 00000002"));
    }

    #[test]
    fn rospec_commands_carry_the_rospec_id() {
        assert_eq!(Message::DeleteRospec { rospec_id: 0 }.encode(1), hex("0415 0000000E 00000001 00000000"));
        assert_eq!(Message::StartRospec { rospec_id: 1 }.encode(5), hex("0416 0000000E 00000005 00000001"));
        assert_eq!(Message::StopRospec { rospec_id: 1 }.encode(5)[..2], hex("0417"));
        assert_eq!(Message::EnableRospec { rospec_id: 1 }.encode(5)[..2], hex("0418"));
        assert_eq!(Message::DisableRospec { rospec_id: 1 }.encode(5)[..2], hex("0419"));
        for m in [
            Message::DeleteRospec { rospec_id: 9 },
            Message::StartRospec { rospec_id: 9 },
            Message::StopRospec { rospec_id: 9 },
            Message::EnableRospec { rospec_id: 9 },
            Message::DisableRospec { rospec_id: 9 },
        ] {
            assert_eq!(roundtrip(&m), m);
        }
    }

    #[test]
    fn status_responses_encode_llrp_status() {
        let ok = Message::AddRospecResponse { status: LlrpStatus::success() };
        assert_eq!(ok.encode(3), hex("041E 00000012 00000003 011F 0008 0000 0000"));
        let err = Message::ErrorMessage { status: LlrpStatus::new(status::M_UNSUPPORTED_MESSAGE, "nope") };
        assert_eq!(err.encode(4), hex("0464 00000016 00000004 011F 000C 006D 0004 6E6F7065"));
        assert_eq!(roundtrip(&err), err);
        assert!(!err.status().unwrap().is_success());
        for m in [
            Message::GetReaderCapabilitiesResponse { status: LlrpStatus::success() },
            Message::SetReaderConfigResponse { status: LlrpStatus::success() },
            Message::CloseConnectionResponse { status: LlrpStatus::success() },
            Message::DeleteRospecResponse { status: LlrpStatus::new(status::M_FIELD_ERROR, "ROSpec 7 désconnu") },
            Message::StartRospecResponse { status: LlrpStatus::success() },
            Message::StopRospecResponse { status: LlrpStatus::success() },
            Message::EnableRospecResponse { status: LlrpStatus::success() },
            Message::DisableRospecResponse { status: LlrpStatus::success() },
        ] {
            assert_eq!(roundtrip(&m), m);
            assert_eq!(response_type(request_type_of(&m)), Some(m.message_type()));
        }
        assert_eq!(response_type(msg::GET_READER_CAPABILITIES), Some(msg::GET_READER_CAPABILITIES_RESPONSE));
        assert_eq!(response_type(msg::CLOSE_CONNECTION), Some(msg::CLOSE_CONNECTION_RESPONSE));
        assert_eq!(response_type(msg::KEEPALIVE), None);
    }

    /// Request type matching a response, for the table check above.
    fn request_type_of(m: &Message) -> u16 {
        match m.message_type() {
            msg::GET_READER_CAPABILITIES_RESPONSE => msg::GET_READER_CAPABILITIES,
            msg::SET_READER_CONFIG_RESPONSE => msg::SET_READER_CONFIG,
            msg::CLOSE_CONNECTION_RESPONSE => msg::CLOSE_CONNECTION,
            t => t - 10,
        }
    }

    #[test]
    fn status_response_skips_field_and_parameter_errors() {
        // LLRPStatus with a nested FieldError (288) after the description.
        let bytes = hex("041F 0000001C 00000009 011F 0012 0065 0002 6869 0120 0008 0001 0065");
        let m = Message::decode(&Frame::decode(&bytes).unwrap()).unwrap();
        assert_eq!(m, Message::DeleteRospecResponse { status: LlrpStatus::new(101, "hi") });
    }

    #[test]
    fn reader_event_notification_connection_attempt() {
        let m = Message::ReaderEventNotification(ReaderEventNotificationData {
            timestamp_utc_us: Some(0x0005_E0A1_B2C3_D4E5),
            uptime_us: None,
            connection_attempt: Some(connection_attempt::SUCCESS),
            connection_close: false,
        });
        assert_eq!(m.encode(0), hex("043F 00000020 00000000 00F6 0016 0080 000C 0005E0A1B2C3D4E5 0100 0006 0000"),);
        assert_eq!(roundtrip(&m), m);
        let close = Message::ReaderEventNotification(ReaderEventNotificationData {
            timestamp_utc_us: Some(1),
            uptime_us: None,
            connection_attempt: None,
            connection_close: true,
        });
        assert_eq!(roundtrip(&close), close);
    }

    #[test]
    fn reader_event_skips_other_events_and_accepts_uptime() {
        // Uptime (129) timestamp, an AntennaEvent (255) and a custom (1023) event, then the connection attempt.
        let body = hex("00F6 0026 0081 000C 0000000000001234 00FF 0007 01 0001 03FF 0009 00006A9F 00 0100 0006 0004");
        let mut bytes = hex("043F 00000000 00000001");
        bytes.extend(&body);
        let len = bytes.len() as u32;
        bytes[2..6].copy_from_slice(&len.to_be_bytes());
        let Message::ReaderEventNotification(data) = Message::decode(&Frame::decode(&bytes).unwrap()).unwrap() else {
            panic!("not an event")
        };
        assert_eq!(data.uptime_us, Some(0x1234));
        assert_eq!(data.timestamp_utc_us, None);
        assert_eq!(data.connection_attempt, Some(connection_attempt::ANOTHER_CONNECTION_ATTEMPTED));
    }

    #[test]
    fn add_rospec_inventory_is_byte_exact() {
        let spec = RoSpec::inventory(1, &[]);
        let bytes = Message::AddRospec(spec.clone()).encode(3);
        let expected = hex(concat!(
            "0414 0000004B 00000003",
            "00B1 0041 00000001 00 00", // ROSpec id 1, priority 0, Disabled
            "00B2 0012 00B3 0005 01 00B6 0009 00 00000000", // ROBoundarySpec: immediate / null
            "00B7 0018 0001 0000 00B8 0009 00 00000000 00BA 0007 0001 01", // AISpec: antenna 0, null, C1G2
            "00ED 000D 02 0001 00EE 0006 1780", // ROReportSpec: N=1, selector
        ));
        assert_eq!(bytes, expected);
        assert_eq!(roundtrip(&Message::AddRospec(spec.clone())), Message::AddRospec(spec));
    }

    #[test]
    fn add_rospec_with_antennas_roundtrips() {
        let spec = RoSpec::inventory(77, &[1, 2, 4]);
        assert_eq!(spec.ai_specs[0].antenna_ids, vec![1, 2, 4]);
        assert_eq!(roundtrip(&Message::AddRospec(spec.clone())), Message::AddRospec(spec));
    }

    #[test]
    fn tag_report_content_selector_bits() {
        let all = TagReportContentSelector {
            rospec_id: true,
            spec_index: true,
            inventory_parameter_spec_id: true,
            antenna_id: true,
            channel_index: true,
            peak_rssi: true,
            first_seen_timestamp: true,
            last_seen_timestamp: true,
            tag_seen_count: true,
            access_spec_id: true,
        };
        assert_eq!(all.bits(), 0xFFC0);
        assert_eq!(TagReportContentSelector::from_bits(0xFFC0), all);
        assert_eq!(TagReportContentSelector::timing().bits(), 0x1780);
        assert_eq!(TagReportContentSelector::from_bits(0x1780), TagReportContentSelector::timing());
    }

    #[test]
    fn set_reader_config_and_capabilities_roundtrip() {
        let m = Message::SetReaderConfig(SetReaderConfig {
            reset_to_factory_default: false,
            keepalive: Some(KeepaliveSpec::periodic(10_000)),
            hold_events_and_reports: Some(false),
        });
        assert_eq!(m.encode(2), hex("0403 00000019 00000002 00 00DC 0009 01 00002710 00E2 0005 00"));
        assert_eq!(roundtrip(&m), m);
        let reset = Message::SetReaderConfig(SetReaderConfig {
            reset_to_factory_default: true,
            keepalive: None,
            hold_events_and_reports: None,
        });
        assert_eq!(reset.encode(2), hex("0403 0000000B 00000002 80"));
        let caps = Message::GetReaderCapabilities { requested_data: 0 };
        assert_eq!(caps.encode(1), hex("0401 0000000B 00000001 00"));
        assert_eq!(roundtrip(&caps), caps);
    }

    fn sample_tag() -> TagReportData {
        TagReportData {
            epc: hex("E2801160 60000209 2D3A1B4C"),
            epc_bits: 96,
            antenna_id: Some(2),
            peak_rssi: Some(-60),
            first_seen_utc_us: Some(1_796_547_600_250_000),
            last_seen_utc_us: Some(1_796_547_600_262_000),
            tag_seen_count: Some(3),
            ..TagReportData::default()
        }
    }

    #[test]
    fn ro_access_report_with_epc96_is_byte_exact() {
        let m = Message::RoAccessReport { tags: vec![sample_tag()] };
        let expected = hex(concat!(
            "043D 00000035 00000042",
            "00F0 002B",
            "8D E28011606000020 92D3A1B4C",
            "81 0002",
            "86 C4",
            "82 000661F35588F490",
            "84 000661F355892370",
            "88 0003",
        ));
        assert_eq!(m.encode(0x42), expected);
        assert_eq!(roundtrip(&m), m);
        let tag = &sample_tag();
        assert_eq!(tag.epc_hex(), "E2801160600002092D3A1B4C");
        assert_eq!(tag.first_seen().unwrap().timestamp_micros(), 1_796_547_600_250_000);
    }

    #[test]
    fn epc_data_parameter_for_other_lengths() {
        // 128-bit EPC in an EPCData (241) TLV, with uptime timestamps, PC/CRC,
        // a channel index, ROSpecID/SpecIndex/InventoryParameterSpecID,
        // AccessSpecID and an unknown custom parameter in the middle.
        let body = hex(concat!(
            "00F0 0052",
            "00F1 0016 0080 3034257BF7194E4000001A85 0000002A",
            "89 00000001 8E 0001 8A 0001",
            "81 0001 86 B5 87 0007",
            "83 0000000000ABCDEF 85 0000000000ABCDF0",
            "03FF 0008 00006A9F",
            "8C 3000 8B 1234 90 00000005",
        ));
        let mut bytes = hex("043D 00000000 00000001");
        bytes.extend(&body);
        let len = bytes.len() as u32;
        bytes[2..6].copy_from_slice(&len.to_be_bytes());
        let Message::RoAccessReport { tags } = Message::decode(&Frame::decode(&bytes).unwrap()).unwrap() else {
            panic!("not a report")
        };
        let t = &tags[0];
        assert_eq!(t.epc_bits, 128);
        assert_eq!(t.epc_hex(), "3034257BF7194E4000001A850000002A");
        assert_eq!((t.rospec_id, t.spec_index, t.inventory_parameter_spec_id), (Some(1), Some(1), Some(1)));
        assert_eq!((t.antenna_id, t.peak_rssi, t.channel_index), (Some(1), Some(-75), Some(7)));
        assert_eq!((t.first_seen_uptime_us, t.last_seen_uptime_us), (Some(0xABCDEF), Some(0xABCDF0)));
        assert_eq!((t.first_seen_utc_us, t.first_seen()), (None, None));
        assert_eq!((t.pc, t.crc, t.access_spec_id), (Some(0x3000), Some(0x1234), Some(5)));
        // Re-encoding a non-96-bit EPC uses EPCData again.
        assert_eq!(roundtrip(&Message::RoAccessReport { tags: tags.clone() }), Message::RoAccessReport { tags });
    }

    #[test]
    fn report_skips_unknown_tlv_parameters() {
        let mut m = Message::RoAccessReport { tags: vec![sample_tag(), sample_tag()] }.encode(1);
        // A custom parameter (1023) and an RFSurveyReportData (242) between the two tags.
        let extra = hex("03FF 000C 00006A9F 00000001 00F2 0004");
        let at = 10 + 0x2B;
        m.splice(at..at, extra.iter().copied());
        let len = m.len() as u32;
        m[2..6].copy_from_slice(&len.to_be_bytes());
        let Message::RoAccessReport { tags } = Message::decode(&Frame::decode(&m).unwrap()).unwrap() else { panic!() };
        assert_eq!(tags, vec![sample_tag(), sample_tag()]);
    }

    #[test]
    fn unknown_messages_are_kept_raw() {
        let bytes = hex("07FF 0000000E 00000001 DEADBEEF");
        let frame = Frame::decode(&bytes).unwrap();
        assert_eq!(frame.version, 1);
        assert_eq!(Message::decode(&frame).unwrap(), Message::Other { message_type: 1023, body: hex("DEADBEEF") });
        // LLRP 1.1 header (version 2).
        let v2 = Frame::decode(&hex("083E 0000000A 00000001")).unwrap();
        assert_eq!((v2.version, v2.message_type), (VERSION_1_1, msg::KEEPALIVE));
        assert_eq!(Message::decode(&v2).unwrap(), Message::Keepalive);
    }

    #[test]
    fn corrupt_input_is_an_error_never_a_panic() {
        // Parameter longer than the message.
        let bad = hex("043D 00000010 00000001 00F0 00FF 8D00");
        assert!(Message::decode(&Frame::decode(&bad).unwrap()).is_err());
        // Unknown TV parameter type: its length is unknowable.
        let bad_tv = hex("043D 00000013 00000001 00F0 0009 FF 01020304");
        assert!(matches!(Message::decode(&Frame::decode(&bad_tv).unwrap()), Err(LlrpError::UnknownTv(0x7F))));
        // Tag without EPC.
        let no_epc = hex("043D 00000011 00000001 00F0 0007 81 0001");
        assert!(Message::decode(&Frame::decode(&no_epc).unwrap()).is_err());
        // TLV length below its own header.
        let tiny = hex("043D 0000000E 00000001 00F0 0002");
        assert!(Message::decode(&Frame::decode(&tiny).unwrap()).is_err());
        // Frame length mismatches.
        assert!(Frame::decode(&hex("043E 00000009 00000001")).is_err());
        assert!(Frame::decode(&hex("043E 0000000B 00000001")).is_err());

        // Every prefix and every single-byte corruption of valid messages.
        let samples = [
            Message::RoAccessReport { tags: vec![sample_tag()] }.encode(1),
            Message::AddRospec(RoSpec::inventory(1, &[1, 2])).encode(2),
            Message::SetReaderConfig(SetReaderConfig {
                reset_to_factory_default: false,
                keepalive: Some(KeepaliveSpec::periodic(5000)),
                hold_events_and_reports: Some(true),
            })
            .encode(3),
            Message::ErrorMessage { status: LlrpStatus::new(100, "x") }.encode(4),
        ];
        for sample in samples {
            for cut in 0..sample.len() {
                let _ = Frame::decode(&sample[..cut]);
                let mut f = Frame::decode(&sample).unwrap();
                f.body.truncate(cut.saturating_sub(HEADER_LEN));
                let _ = Message::decode(&f);
            }
            for i in HEADER_LEN..sample.len() {
                for v in [0x00, 0x80, 0xFF, 0x7F, 0x01] {
                    let mut f = Frame::decode(&sample).unwrap();
                    f.body[i - HEADER_LEN] = v;
                    let _ = Message::decode(&f);
                }
            }
        }
    }

    #[test]
    fn framer_reassembles_fragmented_streams() {
        let a = Message::ReaderEventNotification(ReaderEventNotificationData::connection_attempt(0, 1)).encode(1);
        let b = Message::RoAccessReport { tags: vec![sample_tag()] }.encode(2);
        let c = Message::Keepalive.encode(3);
        let stream: Vec<u8> = [a.clone(), b.clone(), c.clone()].concat();

        // Byte by byte.
        let mut framer = Framer::default();
        let mut frames = Vec::new();
        for byte in &stream {
            framer.push(std::slice::from_ref(byte));
            while let Some(f) = framer.next_frame().unwrap() {
                frames.push(f);
            }
        }
        assert_eq!(frames.iter().map(|f| f.message_id).collect::<Vec<_>>(), vec![1, 2, 3]);
        assert_eq!(frames[1].encode(), b);
        assert_eq!(framer.buffered(), 0);

        // All at once, and in uneven chunks straddling headers.
        for chunk in [stream.len(), 7, 11, 3] {
            let mut framer = Framer::default();
            let mut ids = Vec::new();
            for part in stream.chunks(chunk) {
                framer.push(part);
                while let Some(f) = framer.next_frame().unwrap() {
                    ids.push(f.message_id);
                }
            }
            assert_eq!(ids, vec![1, 2, 3], "chunk {chunk}");
        }

        // Partial header / body: nothing yet.
        let mut framer = Framer::default();
        framer.push(&c[..9]);
        assert_eq!(framer.next_frame().unwrap(), None);
        framer.push(&c[9..]);
        assert_eq!(framer.next_frame().unwrap().unwrap().message_type, msg::KEEPALIVE);
    }

    #[test]
    fn framer_rejects_impossible_lengths() {
        let mut framer = Framer::default();
        framer.push(&hex("043E 00000004 00000001"));
        assert!(framer.next_frame().is_err());
        let mut framer = Framer::default();
        framer.push(&hex("043E FFFFFFFF 00000001"));
        assert!(framer.next_frame().is_err());
    }

    #[test]
    fn micros_convert_both_ways() {
        let t = utc_from_micros(1_796_547_600_250_000).unwrap();
        assert_eq!(t.to_rfc3339(), "2026-12-06T09:00:00.250+00:00");
        assert_eq!(micros_from_utc(t), 1_796_547_600_250_000);
        assert_eq!(utc_from_micros(u64::MAX), None);
    }
}
